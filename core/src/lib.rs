//! tomospeak core — the Rust feature layer of the tomospeak TeamSpeak client.
//!
//! This crate exports the C ABI declared in `include/tomospeak.h` as a static
//! library (`libtomospeak_core.a`). The Qt Widgets UI (src/) links against it.
//!
//! Architecture overview (see README.md for details):
//!
//! * One tokio multi-thread runtime is owned by `TsCore`.
//! * `ts_connect` spawns a *connection task* which owns the
//!   `tsclientlib::sync::SyncConnection` (an owned `Stream` of events). All
//!   tsclientlib interaction happens on that task.
//! * FFI command functions (poke, messages, mute, ...) never touch the
//!   connection directly. They push a [`Command`] into an unbounded tokio
//!   mpsc channel; the connection task polls it next to the event stream.
//! * tsclientlib events are translated into [`TsEvent`] structs (with all
//!   strings/arrays materialised into a temporary arena) and delivered
//!   through the user callback, wrapped in `catch_unwind` so no panic can
//!   cross the FFI boundary.

#![deny(rust_2018_idioms)]
// FFI code needs unsafe by definition; keep it contained and reviewed.
#![allow(clippy::missing_safety_doc)]

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::mpsc;
use tsclientlib::{ChannelGroupId, ChannelId, ClientDbId, ClientId, ServerGroupId};

mod audio;
mod commands;
mod dsp;
mod events;
mod identity;
mod notify;

use audio::AudioEngine;
use commands::Command;
use identity::IdentityStore;

/// Cached per-user group information, updated on the connection task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UserMeta {
    pub(crate) db_id: u64,
    pub(crate) server_groups: Vec<u64>,
    pub(crate) channel_group: u64,
}

/// The event callback type from `include/tomospeak.h`.
pub type TsEventCallback = unsafe extern "C" fn(event: *const TsEvent, userdata: *mut c_void);

// ---------------------------------------------------------------------------
// C ABI data structures — must match include/tomospeak.h exactly.
// ---------------------------------------------------------------------------

/// Mirrors `TsEventKind` (a C enum, i.e. `int`).
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TsEventKind {
    Connected = 0,
    ConnectFailed,
    Disconnected,
    ServerUpdated,
    ChannelListUpdated,
    UserListUpdated,
    UserUpdated,
    UserLeft,
    MessageReceived,
    PokeReceived,
    MicLevel,
    Error,
    UserGroups,
    UserPermissions,
}

/// Mirrors `TsChannel`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TsChannel {
    pub id: u64,
    pub parent_id: u64,
    pub order: i32,
    pub user_count: u32,
    pub has_password: bool,
    pub name: *const c_char,
}

/// Mirrors `TsUser`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TsUser {
    pub id: u64,
    pub channel_id: u64,
    pub nickname: *const c_char,
    pub input_muted: bool,
    pub output_muted: bool,
    pub away: bool,
    pub talking: bool,
    pub whispering: bool,
}

/// Mirrors `TsEvent`.
#[repr(C)]
pub struct TsEvent {
    pub kind: TsEventKind,
    pub text: *const c_char,
    pub target_id: u64,
    pub level: f32,
    pub channels: *const TsChannel,
    pub channel_count: u32,
    pub users: *const TsUser,
    pub user_count: u32,
}

// Compile time layout checks against the C header (C ABI: int = 4 bytes,
// pointers/uint64 = 8 bytes on the supported 64 bit Linux targets).
const _: () = assert!(std::mem::size_of::<TsChannel>() == 40);
const _: () = assert!(std::mem::size_of::<TsUser>() == 32);
const _: () = assert!(std::mem::size_of::<TsEvent>() == 64);
const _: () = assert!(std::mem::size_of::<TsEventKind>() == 4);

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

/// State shared between the FFI entry points and the connection task.
///
/// The callback pointers are handed in through `ts_core_create`; we have to
/// trust the caller that they stay valid until `ts_core_destroy` returns.
pub(crate) struct Inner {
    cb: TsEventCallback,
    userdata: *mut c_void,
    /// Set by `ts_core_destroy`; the connection task stops delivering events
    /// once it observes this.
    shutdown: AtomicBool,
    /// True while a connection to a server is established.
    connected: AtomicBool,
    /// Own client id, cached from the connection task (0 = unknown).
    own_client: AtomicU64,
    /// While true, background init (channelsubscribeall) permission errors
    /// are not surfaced as UI errors. Cleared by the first user command.
    pub(crate) init_error_grace: AtomicBool,
    /// Command channel to the currently active connection task. `None` while
    /// disconnected. Taking the value out of the mutex also closes the
    /// channel, which makes the connection task exit.
    cmd_tx: Mutex<Option<mpsc::UnboundedSender<Command>>>,
    /// Description of the last error, returned by `ts_last_error`.
    last_error: Mutex<Option<CString>>,
    /// The audio engine (capture/playback), created right after the core.
    /// Set once through this `OnceLock` (the engine holds a weak back
    /// reference to the core).
    audio: OnceLock<Arc<AudioEngine>>,
    /// Cached device lists for the FFI (stable pointers until the next call
    /// on the same core, per direction).
    input_devices: Mutex<CString>,
    output_devices: Mutex<CString>,
    /// Persistent identities and the active selection.
    identity: Mutex<IdentityStore>,
    /// Server/channel groups from the book, rebuilt after each event batch.
    server_groups: Mutex<Vec<(u64, String)>>,
    channel_groups: Mutex<Vec<(u64, String)>>,
    /// Cached group membership per client id (u64 client id).
    user_meta: Mutex<HashMap<u64, UserMeta>>,
    /// Pending `clientpermlist` requests: database id -> client id.
    pending_perms: Mutex<HashMap<ClientDbId, ClientId>>,
    /// Cached strings for the FFI queries.
    server_groups_c: Mutex<CString>,
    channel_groups_c: Mutex<CString>,
    user_server_groups_c: Mutex<CString>,
    user_channel_group_c: Mutex<CString>,
    identity_names_c: Mutex<CString>,
    identity_active_c: Mutex<CString>,
    identity_uid_c: Mutex<CString>,
}

// The raw callback pointers are only dereferenced on the connection task, and
// `ts_core_destroy` guarantees they are dropped before `Inner` dies.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    pub(crate) fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::Release);
    }

    /// The audio engine, if it was created.
    pub(crate) fn audio(&self) -> Option<&Arc<AudioEngine>> {
        self.audio.get()
    }

    pub(crate) fn set_last_error(&self, msg: impl AsRef<str>) {
        let msg = msg.as_ref();
        let mut last = self.last_error.lock().unwrap();
        *last = if msg.is_empty() {
            None
        } else {
            // NUL bytes can't be represented in C strings; strip them.
            let cleaned: String = msg.chars().filter(|&c| c != '\0').collect();
            Some(CString::new(cleaned).unwrap_or_else(|_| CString::new("invalid error").unwrap()))
        };
    }
}

/// The core handle handed out to C.
pub struct TsCore {
    runtime: tokio::runtime::Runtime,
    inner: Arc<Inner>,
}

// TsCore is used from any thread the UI likes (all entry points are
// thread-safe). The runtime handle is Send.
unsafe impl Send for TsCore {}
unsafe impl Sync for TsCore {}

// ---------------------------------------------------------------------------
// FFI: lifecycle
// ---------------------------------------------------------------------------

/// Create a new core instance. Returns NULL on failure.
///
/// # Safety
/// `cb` and `userdata` must stay valid until `ts_core_destroy` is called.
/// `cb` must not be called re-entrantly (as documented in the header).
#[no_mangle]
pub unsafe extern "C" fn ts_core_create(cb: TsEventCallback, userdata: *mut c_void) -> *mut TsCore {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("Failed to create tokio runtime: {e}");
            return std::ptr::null_mut();
        }
    };
    let inner = Arc::new(Inner {
        cb,
        userdata,
        shutdown: AtomicBool::new(false),
        connected: AtomicBool::new(false),
        own_client: AtomicU64::new(0),
        init_error_grace: AtomicBool::new(false),
        cmd_tx: Mutex::new(None),
        last_error: Mutex::new(None),
        audio: OnceLock::new(),
        input_devices: Mutex::new(CString::default()),
        output_devices: Mutex::new(CString::default()),
        identity: Mutex::new(IdentityStore::load(IdentityStore::default_dir())),
        server_groups: Mutex::new(Vec::new()),
        channel_groups: Mutex::new(Vec::new()),
        user_meta: Mutex::new(HashMap::new()),
        pending_perms: Mutex::new(HashMap::new()),
        server_groups_c: Mutex::new(CString::default()),
        channel_groups_c: Mutex::new(CString::default()),
        user_server_groups_c: Mutex::new(CString::default()),
        user_channel_group_c: Mutex::new(CString::default()),
        identity_names_c: Mutex::new(CString::default()),
        identity_active_c: Mutex::new(CString::default()),
        identity_uid_c: Mutex::new(CString::default()),
    });
    // Start the audio engine (capture runs immediately so the mic meter works
    // before/without a connection). The core stays usable if it fails.
    let engine = AudioEngine::new(&inner);
    let _ = inner.audio.set(Arc::new(engine));
    Box::into_raw(Box::new(TsCore { runtime, inner }))
}

/// Destroy a core instance. Must not be called from inside the event callback.
///
/// # Safety
/// `core` must have been returned by `ts_core_create` and not been destroyed
/// before.
#[no_mangle]
pub unsafe extern "C" fn ts_core_destroy(core: *mut TsCore) {
    if core.is_null() {
        return;
    }
    let core = Box::from_raw(core);
    core.inner.shutdown.store(true, Ordering::Release);
    // Close the command channel: the connection task exits its loop as soon as
    // it observes the closed channel (or gets aborted during shutdown).
    drop(core.inner.cmd_tx.lock().unwrap().take());
    // Stop the audio engine and join its threads before the runtime goes down
    // so no callback/packet can fire afterwards.
    if let Some(engine) = core.inner.audio() {
        engine.shutdown();
    }
    // Give the connection task a moment to shut down gracefully (e.g. finish
    // writing the current event), then force it down.
    core.runtime.shutdown_timeout(Duration::from_secs(2));
}

// ---------------------------------------------------------------------------
// FFI: connection
// ---------------------------------------------------------------------------

fn str_or_empty(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

/// `None` for NULL/empty, `Some(name)` otherwise.
fn str_or_opt(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// `None` only for NULL; empty strings stay `Some("")`.
fn str_or_null_opt(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        None
    } else {
        Some(str_or_empty(ptr))
    }
}

/// Start connecting to `address` ("host[:port]").
///
/// Returns 0 once the connection attempt was started. The result of the
/// attempt is reported asynchronously through `TsEvent_Connected` /
/// `TsEvent_ConnectFailed`.
///
/// # Safety
/// `core` must be a valid core handle; `address`/`nickname`/`password` must be
/// valid NUL-terminated UTF-8 strings (or NULL for nickname/password).
#[no_mangle]
pub unsafe extern "C" fn ts_connect(
    core: *mut TsCore,
    address: *const c_char,
    nickname: *const c_char,
    password: *const c_char,
) -> c_int {
    let Some(core) = core.as_ref() else {
        return err_no_core();
    };
    let address = str_or_empty(address);
    if address.is_empty() {
        core.inner.set_last_error("address must not be empty");
        return 1;
    }
    let nickname = str_or_empty(nickname);
    let password = if password.is_null() {
        None
    } else {
        Some(str_or_empty(password))
    };

    let mut cmd_tx = core.inner.cmd_tx.lock().unwrap();
    if cmd_tx.is_some() {
        core.inner.set_last_error("already connected or connecting");
        return 1;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    *cmd_tx = Some(tx);
    drop(cmd_tx);

    core.inner.set_connected(false);
    core.inner.own_client.store(0, Ordering::Release);
    core.inner.init_error_grace.store(false, Ordering::Release);
    let inner = core.inner.clone();
    core.runtime.spawn(events::connection_task(
        inner, rx, address, nickname, password,
    ));
    0
}

/// Disconnect from the server (no-op when not connected).
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_disconnect(core: *mut TsCore) {
    let Some(core) = core.as_ref() else { return };
    // Fire and forget: the connection task sends the disconnect packet and
    // reports `TsEvent_Disconnected` once the server acknowledged it.
    let _ = commands::submit(&core.inner, Command::Disconnect);
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_is_connected(core: *mut TsCore) -> bool {
    core.as_ref()
        .is_some_and(|c| c.inner.connected.load(Ordering::Acquire))
}

// ---------------------------------------------------------------------------
// FFI: everything else forwards into the command channel
// ---------------------------------------------------------------------------

/// Toggle the local microphone mute.
///
/// Always updates the local audio state (gates transmission), and sends the
/// `clientupdate` to the server when connected.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_input_mute(core: *mut TsCore, muted: bool) {
    let Some(core) = core.as_ref() else { return };
    if let Some(engine) = core.inner.audio() {
        engine.set_input_muted(muted);
    }
    if core.inner.connected.load(Ordering::Acquire) {
        let _ = commands::submit(&core.inner, Command::InputMuted(muted));
    }
}

/// Toggle the local output mute.
///
/// Always updates the local audio state (zeroes playback), and sends the
/// `clientupdate` to the server when connected.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_output_mute(core: *mut TsCore, muted: bool) {
    let Some(core) = core.as_ref() else { return };
    if let Some(engine) = core.inner.audio() {
        engine.set_output_muted(muted);
    }
    if core.inner.connected.load(Ordering::Acquire) {
        let _ = commands::submit(&core.inner, Command::OutputMuted(muted));
    }
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_away(core: *mut TsCore, away: bool) {
    if let Some(core) = core.as_ref() {
        let _ = commands::submit(&core.inner, Command::Away(away));
    }
}

/// # Safety
/// `core` must be a valid core handle; `nickname` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_set_nickname(core: *mut TsCore, nickname: *const c_char) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::Nickname(str_or_empty(nickname))),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `description` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_set_client_description(
    core: *mut TsCore,
    client_id: u64,
    description: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::ClientDescription {
                id: client_id,
                description: str_or_empty(description),
            },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `password` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_enter_channel(
    core: *mut TsCore,
    channel_id: u64,
    password: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::EnterChannel {
                id: ChannelId(channel_id),
                password: str_or_opt(password),
            },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `name` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_create_channel(
    core: *mut TsCore,
    name: *const c_char,
    parent_id: u64,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::CreateChannel {
                name: str_or_empty(name),
                parent: ChannelId(parent_id),
            },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; arguments may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_edit_channel(
    core: *mut TsCore,
    channel_id: u64,
    name: *const c_char,
    topic: *const c_char,
    password: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::EditChannel {
                id: ChannelId(channel_id),
                name: str_or_null_opt(name),
                topic: str_or_null_opt(topic),
                password: str_or_null_opt(password),
            },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_delete_channel(core: *mut TsCore, channel_id: u64) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::DeleteChannel(ChannelId(channel_id))),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `text` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_send_channel_message(core: *mut TsCore, text: *const c_char) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::ChannelMessage(str_or_empty(text))),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `text` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_send_private_message(
    core: *mut TsCore,
    client_id: u64,
    text: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::PrivateMessage {
                id: ClientId(client_id as u16),
                text: str_or_empty(text),
            },
        ),
        None => err_no_core(),
    }
}

/// Poke a user with the default poke message.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_poke(core: *mut TsCore, client_id: u64) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::Poke {
                id: ClientId(client_id as u16),
                message: "poke".to_owned(),
            },
        ),
        None => err_no_core(),
    }
}

/// Local (client side only) playback volume for one user, in dB
/// (`pow(10, db/20)`, clamped to -60..+30 dB).
///
/// Works even when disconnected: the setting is stored and applied to future
/// playback queues. Always returns 0.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_user_volume(core: *mut TsCore, client_id: u64, db: f32) -> c_int {
    match core.as_ref().and_then(|c| c.inner.audio().cloned()) {
        Some(engine) => {
            engine.set_user_volume(client_id, db);
            0
        }
        None => err_no_core(),
    }
}

/// Locally mute another user's playback (volume 0).
///
/// Works even when disconnected, like `ts_set_user_volume`. Always returns 0.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_mute_user(core: *mut TsCore, client_id: u64, muted: bool) -> c_int {
    match core.as_ref().and_then(|c| c.inner.audio().cloned()) {
        Some(engine) => {
            engine.set_user_muted(client_id, muted);
            0
        }
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `reason` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_kick_user(
    core: *mut TsCore,
    client_id: u64,
    reason: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::KickUser {
                id: ClientId(client_id as u16),
                reason: str_or_empty(reason),
            },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `reason` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_ban_user(
    core: *mut TsCore,
    client_id: u64,
    reason: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::BanUser {
                id: ClientId(client_id as u16),
                reason: str_or_empty(reason),
            },
        ),
        None => err_no_core(),
    }
}

// ---------------------------------------------------------------------------
// FFI: audio (M2)
// ---------------------------------------------------------------------------

/// Device list helper: compute, cache and return a stable pointer.
fn device_list_ptr(core: &TsCore, input: bool) -> *const c_char {
    let list = match core.inner.audio() {
        Some(engine) => engine.device_list(input),
        None => String::new(),
    };
    let cleaned: String = list.chars().filter(|&c| c != '\0').collect();
    let cstr = CString::new(cleaned).unwrap_or_default();
    let cache = if input {
        &core.inner.input_devices
    } else {
        &core.inner.output_devices
    };
    let mut guard = cache.lock().unwrap();
    *guard = cstr;
    guard.as_ptr()
}

/// `'\n'`-separated input device display names (default device first).
///
/// The returned pointer stays valid until the next call of the device list
/// functions on the same core. Empty string when no device is available.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_audio_input_devices(core: *mut TsCore) -> *const c_char {
    match core.as_ref() {
        Some(core) => device_list_ptr(core, true),
        None => std::ptr::null(),
    }
}

/// `'\n'`-separated output device display names (default device first).
///
/// See `ts_audio_input_devices` for the lifetime rules.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_audio_output_devices(core: *mut TsCore) -> *const c_char {
    match core.as_ref() {
        Some(core) => device_list_ptr(core, false),
        None => std::ptr::null(),
    }
}

/// Select the capture device by display name (NULL/empty = system default).
///
/// Restarts the capture stream; the mic meter keeps working meanwhile.
///
/// # Safety
/// `core` must be a valid core handle; `name` must be NUL-terminated UTF-8 or
/// NULL.
#[no_mangle]
pub unsafe extern "C" fn ts_set_audio_input_device(
    core: *mut TsCore,
    name: *const c_char,
) -> c_int {
    match core.as_ref().and_then(|c| c.inner.audio().cloned()) {
        Some(engine) => match engine.set_device(true, str_or_opt(name).as_deref()) {
            Ok(()) => 0,
            Err(e) => {
                core.as_ref().unwrap().inner.set_last_error(&e);
                1
            }
        },
        None => err_no_core(),
    }
}

/// Select the playback device by display name (NULL/empty = system default).
///
/// # Safety
/// `core` must be a valid core handle; `name` must be NUL-terminated UTF-8 or
/// NULL.
#[no_mangle]
pub unsafe extern "C" fn ts_set_audio_output_device(
    core: *mut TsCore,
    name: *const c_char,
) -> c_int {
    match core.as_ref().and_then(|c| c.inner.audio().cloned()) {
        Some(engine) => match engine.set_device(false, str_or_opt(name).as_deref()) {
            Ok(()) => 0,
            Err(e) => {
                core.as_ref().unwrap().inner.set_last_error(&e);
                1
            }
        },
        None => err_no_core(),
    }
}

/// Set the volume gate threshold in dBFS (clamped to -50..+50). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_gate_threshold_db(core: *mut TsCore, db: f32) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_gate_threshold_db(db);
        }
    }
}

/// Enable/disable push-to-talk. NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_ptt_enabled(core: *mut TsCore, enabled: bool) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_ptt_enabled(enabled);
        }
    }
}

/// Set the push-to-talk pressed state (only relevant while enabled). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_ptt_pressed(core: *mut TsCore, pressed: bool) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_ptt_pressed(pressed);
        }
    }
}

// ---------------------------------------------------------------------------
// FFI: whisper / targeted voice (M5)
// ---------------------------------------------------------------------------

/// Configure whisper (targeted voice) recipients. Lists are copied and
/// deduplicated; NULL pointers with a zero count are treated as empty.
/// Passing no targets at all clears whisper mode.
///
/// # Safety
/// `client_ids`/`channel_ids` must be valid for their counts (or NULL when
/// the count is 0).
#[no_mangle]
pub unsafe extern "C" fn ts_set_whisper_targets(
    core: *mut TsCore,
    client_ids: *const u64,
    client_count: u32,
    channel_ids: *const u64,
    channel_count: u32,
) -> c_int {
    let Some(core) = core.as_ref() else {
        return err_no_core();
    };
    if client_count > 0 && client_ids.is_null() {
        core.inner
            .set_last_error("client_ids must not be NULL when client_count > 0");
        return 1;
    }
    if channel_count > 0 && channel_ids.is_null() {
        core.inner
            .set_last_error("channel_ids must not be NULL when channel_count > 0");
        return 1;
    }
    if client_count > 255 || channel_count > 255 {
        core.inner
            .set_last_error("at most 255 whisper targets per kind are supported");
        return 1;
    }
    let raw_clients: &[u64] = if client_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(client_ids, client_count as usize)
    };
    let raw_channels: &[u64] = if channel_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(channel_ids, channel_count as usize)
    };

    let mut clients: Vec<u16> = Vec::with_capacity(raw_clients.len());
    for &id in raw_clients {
        match u16::try_from(id) {
            Ok(id) if id != 0 => clients.push(id),
            _ => {
                core.inner
                    .set_last_error(format!("invalid whisper client id {id}"));
                return 1;
            }
        }
    }
    clients.sort_unstable();
    clients.dedup();

    let mut channels: Vec<u64> = Vec::with_capacity(raw_channels.len());
    for &id in raw_channels {
        if id == 0 {
            core.inner.set_last_error("invalid whisper channel id 0");
            return 1;
        }
        channels.push(id);
    }
    channels.sort_unstable();
    channels.dedup();

    match core.inner.audio() {
        Some(engine) => {
            engine.set_whisper_targets(clients, channels);
            0
        }
        None => err_no_core(),
    }
}

// ---------------------------------------------------------------------------
// FFI: DSP (M4)
// ---------------------------------------------------------------------------

/// Enable/disable capture noise reduction (default on). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_noise_reduction(core: *mut TsCore, enabled: bool) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_noise_reduction(enabled);
        }
    }
}

/// Enable/disable capture transient (keyboard click) suppression (default
/// on). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_transient_suppression(core: *mut TsCore, enabled: bool) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_transient_suppression(enabled);
        }
    }
}

/// Enable/disable the experimental single-channel echo canceller (default
/// off). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_echo_cancellation(core: *mut TsCore, enabled: bool) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_echo_cancellation(enabled);
        }
    }
}

/// Attenuate playback by this many dB while transmitting (0 = off, clamped to
/// 0..40). NULL-safe.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_playback_duck_db(core: *mut TsCore, db: f32) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_playback_duck_db(db);
        }
    }
}

// ---------------------------------------------------------------------------
// FFI: notification sounds (M4)
// ---------------------------------------------------------------------------

/// Set the notification sound folder (`NULL`/empty disables sounds). The
/// directory is only checked lazily when a sound is triggered.
///
/// # Safety
/// `core` must be a valid core handle; `dir` may be NULL or NUL-terminated
/// UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_set_notification_dir(core: *mut TsCore, dir: *const c_char) -> c_int {
    let Some(core) = core.as_ref() else {
        return err_no_core();
    };
    let dir = str_or_opt(dir);
    if let Some(engine) = core.inner.audio() {
        engine.set_notification_dir(dir.as_deref());
    }
    0
}

/// Play `"<dir>/<event>.wav"` once. Errors are silent by design; `event` is a
/// sanitized filename stem (path separators/extensions are rejected).
///
/// # Safety
/// `core` must be a valid core handle; `event` may be NULL or NUL-terminated
/// UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_play_notification(core: *mut TsCore, event: *const c_char) {
    let Some(core) = core.as_ref() else { return };
    let event = str_or_empty(event);
    if let Some(engine) = core.inner.audio() {
        engine.play_notification(&event);
    }
}

/// Set notification playback volume (0.0 = silent, 1.0 = full, clamped;
/// NaN ignored). Defaults to 1.0.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_notification_volume(core: *mut TsCore, volume: f32) {
    if let Some(core) = core.as_ref() {
        if let Some(engine) = core.inner.audio() {
            engine.set_notification_volume(volume);
        }
    }
}

// ---------------------------------------------------------------------------
// Group formatting helpers (also unit-tested)
// ---------------------------------------------------------------------------

/// `"id\tname"` lines joined with `'\n'`.
pub(crate) fn format_group_lines(groups: &[(u64, String)]) -> String {
    groups
        .iter()
        .map(|(id, name)| format!("{id}\t{name}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Resolve a user's server group ids to `"id\tname"` lines (unknown ids are
/// rendered as `"id\t(id)"`).
pub(crate) fn format_user_server_groups(ids: &[u64], groups: &[(u64, String)]) -> String {
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
        .iter()
        .map(|id| match groups.iter().find(|(gid, _)| gid == id) {
            Some((_, name)) => format!("{id}\t{name}"),
            None => format!("{id}\t({id})"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Resolve a user's channel group id to `"id\tname"` (empty for id 0 or if
/// the group is unknown).
pub(crate) fn format_user_channel_group(id: u64, groups: &[(u64, String)]) -> String {
    if id == 0 {
        return String::new();
    }
    match groups.iter().find(|(gid, _)| *gid == id) {
        Some((_, name)) => format!("{id}\t{name}"),
        None => format!("{id}\t({id})"),
    }
}

/// Compute, cache and return a stable C string pointer.
fn cache_cstring(slot: &Mutex<CString>, value: &str) -> *const c_char {
    let cleaned: String = value.chars().filter(|&c| c != '\0').collect();
    let mut guard = slot.lock().unwrap();
    *guard = CString::new(cleaned).unwrap_or_default();
    guard.as_ptr()
}

// ---------------------------------------------------------------------------
// FFI: groups & permissions (M3)
// ---------------------------------------------------------------------------

/// `'\n'`-separated `"id\tname"` server group lines.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_server_groups(core: *mut TsCore) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let text = {
        let groups = core.inner.server_groups.lock().unwrap();
        format_group_lines(&groups)
    };
    cache_cstring(&core.inner.server_groups_c, &text)
}

/// `'\n'`-separated `"id\tname"` channel group lines.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_channel_groups(core: *mut TsCore) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let text = {
        let groups = core.inner.channel_groups.lock().unwrap();
        format_group_lines(&groups)
    };
    cache_cstring(&core.inner.channel_groups_c, &text)
}

/// A user's server groups as `"id\tname"` lines.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_user_server_groups(core: *mut TsCore, client_id: u64) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let ids = core
        .inner
        .user_meta
        .lock()
        .unwrap()
        .get(&client_id)
        .map(|m| m.server_groups.clone())
        .unwrap_or_default();
    let groups = core.inner.server_groups.lock().unwrap().clone();
    let text = if ids.is_empty() {
        String::new()
    } else {
        format_user_server_groups(&ids, &groups)
    };
    cache_cstring(&core.inner.user_server_groups_c, &text)
}

/// A user's channel group as `"id\tname"` (or empty).
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_user_channel_group(core: *mut TsCore, client_id: u64) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let channel_group = core
        .inner
        .user_meta
        .lock()
        .unwrap()
        .get(&client_id)
        .map(|m| m.channel_group)
        .unwrap_or(0);
    let groups = core.inner.channel_groups.lock().unwrap().clone();
    let text = format_user_channel_group(channel_group, &groups);
    cache_cstring(&core.inner.user_channel_group_c, &text)
}

/// Add (`add = true`) or remove a server group from a user.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_user_server_group(
    core: *mut TsCore,
    client_id: u64,
    group_id: u64,
    add: bool,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::SetUserServerGroup {
                id: ClientId(client_id as u16),
                group: ServerGroupId(group_id),
                add,
            },
        ),
        None => err_no_core(),
    }
}

/// Set a user's channel group for the channel they are currently in.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_user_channel_group(
    core: *mut TsCore,
    client_id: u64,
    group_id: u64,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::SetUserChannelGroup {
                id: ClientId(client_id as u16),
                group: ChannelGroupId(group_id),
            },
        ),
        None => err_no_core(),
    }
}

/// Request a user's explicit permissions (`TsEvent_UserPermissions`).
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_request_user_permissions(core: *mut TsCore, client_id: u64) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::RequestPermissions {
                id: ClientId(client_id as u16),
            },
        ),
        None => err_no_core(),
    }
}

// ---------------------------------------------------------------------------
// FFI: identities (M3)
// ---------------------------------------------------------------------------

/// Override the identity storage directory (`NULL` restores the default).
///
/// # Safety
/// `core` must be a valid core handle; `dir` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_set_dir(core: *mut TsCore, dir: *const c_char) -> c_int {
    let Some(core) = core.as_ref() else {
        return err_no_core();
    };
    let path = match str_or_opt(dir) {
        Some(dir) => std::path::PathBuf::from(dir),
        None => IdentityStore::default_dir(),
    };
    let store = IdentityStore::load(path);
    *core.inner.identity.lock().unwrap() = store;
    0
}

/// `'\n'`-separated identity names.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_identities(core: *mut TsCore) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let text = { core.inner.identity.lock().unwrap().names() };
    cache_cstring(&core.inner.identity_names_c, &text)
}

/// Name of the active identity.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_active(core: *mut TsCore) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let text = { core.inner.identity.lock().unwrap().active_name().to_owned() };
    cache_cstring(&core.inner.identity_active_c, &text)
}

/// TeamSpeak unique id of an identity (empty when unknown).
///
/// # Safety
/// `core` must be a valid core handle; `name` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_uid(core: *mut TsCore, name: *const c_char) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    let name = str_or_empty(name);
    let text = {
        core.inner
            .identity
            .lock()
            .unwrap()
            .uid(&name)
            .unwrap_or_default()
    };
    cache_cstring(&core.inner.identity_uid_c, &text)
}

fn identity_update(
    core: *mut TsCore,
    f: impl FnOnce(&mut IdentityStore) -> Result<(), String>,
) -> c_int {
    let Some(core) = (unsafe { core.as_ref() }) else {
        return err_no_core();
    };
    let res = {
        let mut store = core.inner.identity.lock().unwrap();
        f(&mut store)
    };
    match res {
        Ok(()) => 0,
        Err(e) => {
            core.inner.set_last_error(e);
            1
        }
    }
}

/// Switch the active identity.
///
/// # Safety
/// `core` must be a valid core handle; `name` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_select(core: *mut TsCore, name: *const c_char) -> c_int {
    let name = str_or_empty(name);
    identity_update(core, move |store| store.select(&name))
}

/// Create and persist a new identity (selecting it).
///
/// # Safety
/// `core` must be a valid core handle; `name` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_create(core: *mut TsCore, name: *const c_char) -> c_int {
    let name = str_or_empty(name);
    identity_update(core, move |store| store.create(&name))
}

/// Delete an identity by name.
///
/// # Safety
/// `core` must be a valid core handle; `name` may be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_identity_delete(core: *mut TsCore, name: *const c_char) -> c_int {
    let name = str_or_empty(name);
    identity_update(core, move |store| store.delete(&name))
}

/// Own client id, or 0 while unknown / not connected.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_self_id(core: *mut TsCore) -> u64 {
    core.as_ref()
        .map(|c| c.inner.own_client.load(Ordering::Acquire))
        .unwrap_or(0)
}

/// Get a description of the last error on this core.
///
/// The returned pointer stays valid until the next core function is called on
/// the same handle (or the core is destroyed). Returns NULL if there is no
/// error.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_last_error(core: *mut TsCore) -> *const c_char {
    let Some(core) = core.as_ref() else {
        return std::ptr::null();
    };
    match core.inner.last_error.lock().unwrap().as_ref() {
        Some(s) => s.as_ptr(),
        None => std::ptr::null(),
    }
}

/// Helper for calls without a valid core handle.
fn err_no_core() -> c_int {
    tracing::error!("Called a tomospeak function with a NULL/invalid core handle");
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_kind_values_match_the_header() {
        assert_eq!(TsEventKind::Error as i32, 11);
        assert_eq!(TsEventKind::UserGroups as i32, 12);
        assert_eq!(TsEventKind::UserPermissions as i32, 13);
    }

    #[test]
    fn group_lines_format_as_id_tab_name() {
        let groups = vec![(1, "Guest".to_owned()), (8, "Admin".to_owned())];
        assert_eq!(format_group_lines(&groups), "1\tGuest\n8\tAdmin");
        assert_eq!(format_group_lines(&[]), "");
    }

    #[test]
    fn user_group_lines_resolve_names_and_fall_back_for_unknown_ids() {
        let groups = vec![(1, "Guest".to_owned()), (8, "Admin".to_owned())];
        assert_eq!(
            format_user_server_groups(&[8, 1], &groups),
            "1\tGuest\n8\tAdmin"
        );
        assert_eq!(
            format_user_server_groups(&[9, 1], &groups),
            "1\tGuest\n9\t(9)"
        );
        assert_eq!(format_user_server_groups(&[], &groups), "");
    }

    #[test]
    fn user_channel_group_formats_and_falls_back() {
        let groups = vec![(5, "Channel Admin".to_owned())];
        assert_eq!(format_user_channel_group(5, &groups), "5\tChannel Admin");
        assert_eq!(format_user_channel_group(7, &groups), "7\t(7)");
        assert_eq!(format_user_channel_group(0, &groups), "");
    }

    #[test]
    fn null_argument_helpers_follow_the_abi_rules() {
        assert!(str_or_empty(std::ptr::null()).is_empty());
        assert_eq!(str_or_opt(std::ptr::null()), None);
        assert_eq!(str_or_null_opt(std::ptr::null()), None);
        let empty = CString::new("").unwrap();
        assert_eq!(str_or_opt(empty.as_ptr()), None);
        assert_eq!(str_or_null_opt(empty.as_ptr()), Some(String::new()));
        let pw = CString::new("secret").unwrap();
        assert_eq!(str_or_opt(pw.as_ptr()), Some("secret".to_owned()));
    }
}
