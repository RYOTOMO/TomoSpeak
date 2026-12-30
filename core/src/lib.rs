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

mod commands;
mod events;

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;

pub use commands::Command;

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
}

/// Mirrors `TsChannel`.
#[repr(C)]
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
pub struct TsUser {
    pub id: u64,
    pub channel_id: u64,
    pub nickname: *const c_char,
    pub input_muted: bool,
    pub output_muted: bool,
    pub away: bool,
    pub talking: bool,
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
    /// Command channel to the currently active connection task. `None` while
    /// disconnected. Taking the value out of the mutex also closes the
    /// channel, which makes the connection task exit.
    cmd_tx: Mutex<Option<mpsc::UnboundedSender<Command>>>,
    /// Description of the last error, returned by `ts_last_error`.
    last_error: Mutex<Option<CString>>,
}

// The raw callback pointers are only dereferenced on the connection task, and
// `ts_core_destroy` guarantees they are dropped before `Inner` dies.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    /// Deliver an event to the UI callback.
    ///
    /// The `prepare` closure builds the payload; everything it allocates is
    /// kept alive for the duration of the callback and dropped afterwards
    /// (pointers in `TsEvent` are only valid during the callback).
    pub(crate) fn dispatch<F>(&self, prepare: F)
    where
        F: FnOnce() -> events::PreparedEvent,
    {
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let ev = prepare();
        // The struct handed to C must not move during the callback: build it
        // once and pass a stable pointer.
        let ev = ev.into_event();
        // Never let a panic inside UI code cross the FFI boundary.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            (self.cb)(&ev, self.userdata);
        }));
        if res.is_err() {
            tracing::error!("The event callback panicked; the panic was contained");
        }
    }

    pub(crate) fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::Release);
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
pub extern "C" fn ts_core_create(cb: TsEventCallback, userdata: *mut c_void) -> *mut TsCore {
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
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
        cmd_tx: Mutex::new(None),
        last_error: Mutex::new(None),
    });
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
    let Some(core) = core.as_ref() else { return err_no_core() };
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
    let inner = core.inner.clone();
    core.runtime.spawn(events::connection_task(inner, rx, address, nickname, password));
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
    core.as_ref().is_some_and(|c| c.inner.connected.load(Ordering::Acquire))
}

// ---------------------------------------------------------------------------
// FFI: everything else forwards into the command channel
// ---------------------------------------------------------------------------

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_input_mute(core: *mut TsCore, muted: bool) {
    if let Some(core) = core.as_ref() {
        let _ = commands::submit(&core.inner, Command::InputMuted(muted));
    }
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_output_mute(core: *mut TsCore, muted: bool) {
    if let Some(core) = core.as_ref() {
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
    description: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => {
            commands::submit(&core.inner, Command::ClientDescription(str_or_empty(description)))
        }
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_enter_channel(core: *mut TsCore, channel_id: u64) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::EnterChannel(channel_id.into())),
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
            Command::CreateChannel { name: str_or_empty(name), parent: parent_id.into() },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle; `name` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn ts_edit_channel(
    core: *mut TsCore,
    channel_id: u64,
    name: *const c_char,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::EditChannel { id: channel_id.into(), name: str_or_empty(name) },
        ),
        None => err_no_core(),
    }
}

/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_delete_channel(core: *mut TsCore, channel_id: u64) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::DeleteChannel(channel_id.into())),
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
            Command::PrivateMessage { id: client_id.into(), text: str_or_empty(text) },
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
            Command::Poke { id: client_id.into(), message: "poke".to_owned() },
        ),
        None => err_no_core(),
    }
}

/// Local (client side only) volume adjustment for one user, in dB.
///
/// Not implemented yet: this needs the audio output stage which is scheduled
/// for a later phase. See README.md ("API gaps").
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_set_user_volume(
    core: *mut TsCore,
    client_id: u64,
    _db: f32,
) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(&core.inner, Command::SetUserVolume(client_id.into())),
        None => err_no_core(),
    }
}

/// Locally mute another user.
///
/// Not implemented yet, see `ts_set_user_volume`.
///
/// # Safety
/// `core` must be a valid core handle.
#[no_mangle]
pub unsafe extern "C" fn ts_mute_user(core: *mut TsCore, client_id: u64, muted: bool) -> c_int {
    match core.as_ref() {
        Some(core) => commands::submit(
            &core.inner,
            Command::MuteUser { id: client_id.into(), muted },
        ),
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
            Command::KickUser { id: client_id.into(), reason: str_or_empty(reason) },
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
            Command::BanUser { id: client_id.into(), reason: str_or_empty(reason) },
        ),
        None => err_no_core(),
    }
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
    let Some(core) = core.as_ref() else { return std::ptr::null() };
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
