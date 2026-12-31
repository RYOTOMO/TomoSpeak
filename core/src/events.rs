//! The connection task: owns the `tsclientlib` connection, translates its
//! events into `TsEvent`s and executes commands from the FFI layer.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures::TryStreamExt;
use tokio::sync::mpsc::UnboundedReceiver;
use tsclientlib::events::{Event, PropertyId};
use tsclientlib::messages::s2c::InClientPermListPart;
use tsclientlib::sync::SyncConnection;
use tsclientlib::{
    data, ClientDbId, ClientId, Connection, DisconnectOptions, MessageTarget, Reason,
};

use crate::commands::{self, Command};
use crate::{format_user_server_groups, Inner, TsChannel, TsEvent, TsEventKind, TsUser, UserMeta};

/// How long to wait for the server to acknowledge our disconnect before
/// tearing the connection down anyway.
const DISCONNECT_TIMEOUT: Duration = Duration::from_millis(1500);

/// A fully prepared event: all data is owned and only converted to the
/// pointer-based `TsEvent` right before the callback invocation.
pub(crate) struct PreparedEvent {
    kind: TsEventKind,
    text: Option<String>,
    target_id: u64,
    level: f32,
    channels: Option<Vec<OwnedChannel>>,
    users: Option<Vec<OwnedUser>>,
}

pub(crate) struct OwnedChannel {
    pub id: u64,
    pub parent_id: u64,
    pub order: i32,
    pub user_count: u32,
    pub has_password: bool,
    pub name: String,
}

pub(crate) struct OwnedUser {
    pub id: u64,
    pub channel_id: u64,
    pub nickname: String,
    pub input_muted: bool,
    pub output_muted: bool,
    pub away: bool,
    pub talking: bool,
    pub whispering: bool,
}

impl PreparedEvent {
    pub(crate) fn simple(kind: TsEventKind) -> Self {
        Self {
            kind,
            text: None,
            target_id: 0,
            level: 0.0,
            channels: None,
            users: None,
        }
    }

    pub(crate) fn text(kind: TsEventKind, text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::simple(kind)
        }
    }

    /// A live microphone level report (0..1).
    pub(crate) fn mic_level(level: f32) -> Self {
        Self {
            level,
            ..Self::simple(TsEventKind::MicLevel)
        }
    }

    fn text_id(kind: TsEventKind, text: impl Into<String>, target_id: u64) -> Self {
        Self {
            target_id,
            ..Self::text(kind, text)
        }
    }
}

impl Inner {
    /// Convert a prepared event into the C representation, call the callback
    /// and drop everything afterwards. Strings and arrays are only guaranteed
    /// to live for the duration of the callback (documented in the header).
    pub(crate) fn dispatch(&self, ev: PreparedEvent) {
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }

        // Arena: keep every allocation alive until the callback returned.
        let text = ev
            .text
            .as_deref()
            .map(CStringOrEmpty::new)
            .unwrap_or(CStringOrEmpty::empty());
        let channel_names: Vec<CStringOrEmpty> = ev
            .channels
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|c| CStringOrEmpty::new(&c.name))
            .collect();
        let channels: Vec<TsChannel> = ev
            .channels
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .zip(channel_names.iter())
            .map(|(c, name)| TsChannel {
                id: c.id,
                parent_id: c.parent_id,
                order: c.order,
                user_count: c.user_count,
                has_password: c.has_password,
                name: name.as_ptr(),
            })
            .collect();
        let user_names: Vec<CStringOrEmpty> = ev
            .users
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|u| CStringOrEmpty::new(&u.nickname))
            .collect();
        let users: Vec<TsUser> = ev
            .users
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .zip(user_names.iter())
            .map(|(u, name)| TsUser {
                id: u.id,
                channel_id: u.channel_id,
                nickname: name.as_ptr(),
                input_muted: u.input_muted,
                output_muted: u.output_muted,
                away: u.away,
                talking: u.talking,
                whispering: u.whispering,
            })
            .collect();

        let event = TsEvent {
            kind: ev.kind,
            text: text.as_ptr(),
            target_id: ev.target_id,
            level: ev.level,
            channels: channels.as_ptr(),
            channel_count: channels.len() as u32,
            users: users.as_ptr(),
            user_count: users.len() as u32,
        };

        // A panic in UI code must not cross the FFI boundary.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            (self.cb)(&event, self.userdata);
        }));
        if res.is_err() {
            tracing::error!("The event callback panicked, the panic was contained");
        }
    }
}

/// A `CString` which is allowed to be empty (pointing to a NUL byte).
struct CStringOrEmpty(Option<std::ffi::CString>);

impl CStringOrEmpty {
    fn new(s: &str) -> Self {
        // NUL bytes cannot appear in C strings; replace them instead of failing.
        let cleaned: String = s.chars().filter(|&c| c != '\0').collect();
        Self(Some(std::ffi::CString::new(cleaned).unwrap_or_default()))
    }

    fn empty() -> Self {
        Self(None)
    }

    /// NULL when there is no text, a NUL-terminated string otherwise.
    fn as_ptr(&self) -> *const std::ffi::c_char {
        self.0.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())
    }
}

/// How the connection task ended.
enum TaskEnd {
    /// The command channel closed: the core is shutting down (or a new
    /// connection was requested), deliver no more events.
    CoreDropped,
    /// We sent a disconnect and the server acknowledged it.
    DisconnectedByUs,
    /// The user disconnected while the connection was still being
    /// established, the attempt was aborted.
    ConnectCancelled,
    /// The event stream ended without us asking for it.
    StreamEnded,
    /// A terminal error (message is the description).
    Failed(String),
}

/// Spawned by `ts_connect`: build the connection and run until it ends.
pub(crate) async fn connection_task(
    inner: Arc<Inner>,
    cmd_rx: UnboundedReceiver<Command>,
    address: String,
    nickname: String,
    password: Option<String>,
) {
    // Building the options is cheap; the actual connecting happens while the
    // event stream is polled (in `run_connection`).
    let mut options = Connection::build(address).name(nickname);
    if let Some(password) = password {
        options = options.password(password);
    }
    if let Some(identity) = inner.identity.lock().unwrap().active_identity() {
        options = options.identity(identity);
    }
    // Debug knob (not part of the C ABI): set TS_TOMOSPEAK_LOG_COMMANDS=1 to
    // dump all protocol commands through the tracing logger.
    if std::env::var_os("TS_TOMOSPEAK_LOG_COMMANDS").is_some() {
        options = options.log_commands(true);
    }
    let con = match options.connect() {
        Ok(con) => SyncConnection::from(con),
        Err(e) => {
            // Only identity generation can fail here; everything else happens
            // asynchronously on the event stream. Release the command channel
            // so a new `ts_connect` is possible.
            let msg = e.to_string();
            inner.set_connected(false);
            drop(inner.cmd_tx.lock().unwrap().take());
            inner.set_last_error(&msg);
            inner.dispatch(PreparedEvent::text(TsEventKind::ConnectFailed, msg));
            return;
        }
    };
    run_connection(inner, con, cmd_rx).await;
}

async fn run_connection(
    inner: Arc<Inner>,
    mut con: SyncConnection,
    mut cmd_rx: UnboundedReceiver<Command>,
) {
    let mut ever_connected = false;
    let mut disconnecting = false;
    let mut disconnect_deadline: Option<tokio::time::Instant> = None;
    let mut talking_tick = tokio::time::interval(Duration::from_millis(250));

    let end = loop {
        // Resolved once the disconnect deadline is reached; stays pending
        // otherwise.
        let deadline = disconnect_deadline;
        let deadline_fut = async move {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(deadline_fut);

        tokio::select! {
            biased;
            cmd = cmd_rx.recv() => match cmd {
                None => break TaskEnd::CoreDropped,
                Some(Command::Disconnect) => {
                    if !disconnecting {
                        disconnecting = true;
                        if con.get_state().is_ok() {
                            match con.disconnect(
                                DisconnectOptions::new().reason(Reason::Clientdisconnect),
                            ) {
                                Ok(()) => {
                                    // Give the server time to acknowledge the
                                    // disconnect, then tear down regardless.
                                    disconnect_deadline = Some(
                                        tokio::time::Instant::now() + DISCONNECT_TIMEOUT,
                                    );
                                }
                                Err(e) => {
                                    let msg = format!("Failed to disconnect: {e}");
                                    inner.set_last_error(&msg);
                                    break TaskEnd::Failed(msg);
                                }
                            }
                        } else {
                            // Not established yet: nothing to send, abort the
                            // connection attempt directly.
                            break TaskEnd::ConnectCancelled;
                        }
                    }
                }
                Some(Command::SendAudio(packet)) => {
                    // From the audio engine: not a user command, so do not
                    // touch the init-error grace period and never report
                    // errors (packets are dropped when not connected).
                    let _ = con.send_audio(packet);
                }
                Some(cmd) => commands::execute(&mut con, &inner, cmd),
            },
            item = con.try_next() => match item {
                Ok(None) => break TaskEnd::StreamEnded,
                Ok(Some(item)) => {
                    if let Ok(state) = con.get_state() {
                        inner
                            .own_client
                            .store(state.own_client.0 as u64, Ordering::Release);
                    }
                    if let Err(msg) = handle_stream_item(&mut con, item, &inner, &mut ever_connected)
                    {
                        inner.set_last_error(&msg);
                        break TaskEnd::Failed(msg);
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    inner.set_last_error(&msg);
                    break TaskEnd::Failed(msg);
                }
            },
            _ = talking_tick.tick() => {
                drain_talking_changes(&con, &inner);
            }
            _ = &mut deadline_fut => break TaskEnd::DisconnectedByUs,
        }
    };

    // We are done: mark us disconnected and release the command channel so
    // FFI calls report "not connected" and a new `ts_connect` can start.
    inner.set_connected(false);
    let own_before_reset = inner.own_client.load(Ordering::Acquire);
    inner.own_client.store(0, Ordering::Release);
    drop(inner.cmd_tx.lock().unwrap().take());
    // Group caches only reflect a live connection.
    inner.server_groups.lock().unwrap().clear();
    inner.channel_groups.lock().unwrap().clear();
    inner.user_meta.lock().unwrap().clear();
    inner.pending_perms.lock().unwrap().clear();
    // Persist the possibly increased identity counter/level.
    if ever_connected {
        if let Some(identity) = con.get_options().get_identity().cloned() {
            let res = inner
                .identity
                .lock()
                .unwrap()
                .update_active_identity(identity);
            if let Err(e) = res {
                tracing::warn!("Failed to persist identity after disconnect: {e}");
            }
        }
    }
    // Clear talking/whisper flags for every client still marked active,
    // before the Disconnected event reaches the UI. Then reset the audio
    // engine's VAD/playback state and whisper targets.
    if let Some(engine) = inner.audio() {
        let still_active = engine.reset_talking();
        if let Ok(state) = con.get_state() {
            for id in still_active {
                let user = match state.clients.get(&ClientId(id as u16)) {
                    Some(client) => Some(client_to_user(client, false, false)),
                    None if id == own_before_reset => Some(OwnedUser {
                        id,
                        channel_id: 0,
                        nickname: String::new(),
                        input_muted: false,
                        output_muted: false,
                        away: false,
                        talking: false,
                        whispering: false,
                    }),
                    None => None,
                };
                if let Some(user) = user {
                    inner.dispatch(PreparedEvent {
                        users: Some(vec![user]),
                        target_id: id,
                        ..PreparedEvent::simple(TsEventKind::UserUpdated)
                    });
                }
            }
        }
        engine.reset_mixer();
    }

    let reason = match end {
        // Shutting down: no more events, the callback might be gone.
        TaskEnd::CoreDropped => return,
        TaskEnd::DisconnectedByUs => "disconnect requested".to_owned(),
        TaskEnd::ConnectCancelled => "connect attempt cancelled".to_owned(),
        TaskEnd::StreamEnded => "connection closed by server".to_owned(),
        TaskEnd::Failed(msg) => msg,
    };
    if ever_connected {
        inner.dispatch(PreparedEvent::text(TsEventKind::Disconnected, reason));
    } else {
        // The connection attempt never completed: report it as failed.
        inner.dispatch(PreparedEvent::text(TsEventKind::ConnectFailed, reason));
    }
}

/// Drain the talking state changes collected by the audio engine and dispatch
/// one `TsEvent_UserUpdated` per change for clients known to the connection.
fn drain_talking_changes(con: &SyncConnection, inner: &Arc<Inner>) {
    let Some(engine) = inner.audio() else { return };
    let changes = engine.take_talking_changes();
    if changes.is_empty() {
        return;
    }
    let own = inner.own_client.load(Ordering::Acquire);
    let state = match con.get_state() {
        Ok(state) => state,
        Err(_) => return,
    };
    for change in changes {
        let id = change.client_id;
        let user = match state.clients.get(&ClientId(id as u16)) {
            Some(client) => client_to_user(client, change.talking, change.whispering),
            None if id == own => OwnedUser {
                id,
                channel_id: 0,
                nickname: String::new(),
                input_muted: false,
                output_muted: false,
                away: false,
                talking: change.talking,
                whispering: change.whispering,
            },
            None => continue,
        };
        inner.dispatch(PreparedEvent {
            users: Some(vec![user]),
            target_id: id,
            ..PreparedEvent::simple(TsEventKind::UserUpdated)
        });
    }
}

/// Translate one `tsclientlib` stream item into `TsEvent`s.
///
/// Returns `Err` with a description if the connection must be considered dead.
fn handle_stream_item(
    con: &mut SyncConnection,
    item: tsclientlib::sync::SyncStreamItem,
    inner: &Arc<Inner>,
    ever_connected: &mut bool,
) -> Result<(), String> {
    use tsclientlib::sync::SyncStreamItem;

    match item {
        SyncStreamItem::BookEvents(events) => {
            handle_book_events(con, events, inner, ever_connected)
        }
        SyncStreamItem::MessageEvent(msg) => handle_message_event(msg, inner),
        // Reconnects automatically; surfaced to the UI as an error event.
        SyncStreamItem::DisconnectedTemporarily(reason) => {
            inner.set_connected(false);
            inner.dispatch(PreparedEvent::text(
                TsEventKind::Error,
                format!("Connection lost ({reason:?}), trying to reconnect"),
            ));
            Ok(())
        }
        // Identity level increases can happen during connect; nothing to do
        // for the UI (tsclientlib handles it internally).
        SyncStreamItem::IdentityLevelIncreasing(level) => {
            tracing::info!("Increasing identity level to {level}");
            Ok(())
        }
        SyncStreamItem::IdentityLevelIncreased => Ok(()),
        // Audio packets: feed them into the shared mixer for playback.
        SyncStreamItem::Audio(packet) => {
            let (sender, is_whisper, has_payload) = match packet.data().data() {
                tsproto_packets::packets::AudioData::S2C { from, data, .. } => {
                    (ClientId(*from), false, data.len() > 1)
                }
                tsproto_packets::packets::AudioData::S2CWhisper { from, data, .. } => {
                    (ClientId(*from), true, data.len() > 1)
                }
                // `SyncStreamItem::Audio` only carries S2C packets.
                other => {
                    tracing::debug!(?other, "Ignoring non-S2C audio packet");
                    return Ok(());
                }
            };
            let Some(engine) = inner.audio() else {
                return Ok(());
            };
            // Track incoming whisper state for the UI (a normal packet or an
            // end-of-stream marker clears it).
            engine.note_incoming_packet(sender.0 as u64, is_whisper, has_payload);
            // Read the user's gain before locking the mixer (lock ordering).
            let gain = engine.gain_for(sender.0 as u64);
            let mut handler = match engine.mixer().lock() {
                Ok(h) => h,
                Err(_) => return Ok(()),
            };
            match handler.handle_packet(sender, packet) {
                // A new queue was created: apply the stored per-user volume.
                Ok(Some(id)) => {
                    if let Some(queue) = handler.get_mut_queues().get_mut(&id) {
                        queue.volume = gain;
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("Failed to handle audio packet: {e}"),
            }
            Ok(())
        }
        SyncStreamItem::AudioChange(change) => {
            tracing::debug!("Audio change: {change:?}");
            Ok(())
        }
        SyncStreamItem::NetworkStatsUpdated => Ok(()),
    }
}

/// Which part of the state a `PropertyId` refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Server,
    Channel,
    Client,
    Other,
}

fn scope(id: &PropertyId) -> Scope {
    match id {
        // Server/channel groups are separate objects, not server properties.
        PropertyId::ServerGroup(_) | PropertyId::ChannelGroup(_) => Scope::Other,
        PropertyId::Server | PropertyId::OptionalServerData | PropertyId::ConnectionServerData => {
            Scope::Server
        }
        PropertyId::Channel(_) | PropertyId::OptionalChannelData(_) => Scope::Channel,
        PropertyId::Client(_)
        | PropertyId::OptionalClientData(_)
        | PropertyId::ConnectionClientData(_) => Scope::Client,
        // `PropertyId` is `#[non_exhaustive]`: classify unknown variants by
        // their Debug name so new upstream properties keep working.
        _ => {
            let s = format!("{id:?}");
            if s.starts_with("ServerGroup") || s.starts_with("ChannelGroup") {
                Scope::Other
            } else if s.starts_with("Server") {
                Scope::Server
            } else if s.starts_with("Channel") {
                Scope::Channel
            } else if s.starts_with("Client") {
                Scope::Client
            } else {
                Scope::Other
            }
        }
    }
}

/// Extract the client id of a client property event.
///
/// `PropertyId::Client(id)` is matched directly, everything else (e.g.
/// `ClientName(ClientId(42))`) is parsed from the Debug representation,
/// including the two-argument `ClientServerGroup(ClientId(..), ..)` variant.
fn client_id_of(id: &PropertyId) -> Option<ClientId> {
    match id {
        PropertyId::Client(id) => Some(*id),
        _ => {
            let s = format!("{id:?}");
            if !s.starts_with("Client") {
                return None;
            }
            let start = s.find("ClientId(")? + "ClientId(".len();
            let end = s[start..].find(')')? + start;
            s[start..end].parse().ok().map(ClientId)
        }
    }
}

#[derive(Default)]
struct Batch {
    server_dirty: bool,
    channel_dirty: bool,
    user_dirty: bool,
    /// Clients whose data changed, reported individually via `UserUpdated`.
    user_updates: Vec<ClientId>,
}

fn handle_book_events(
    con: &mut SyncConnection,
    events: Vec<Event>,
    inner: &Arc<Inner>,
    ever_connected: &mut bool,
) -> Result<(), String> {
    let mut batch = Batch::default();

    for event in events {
        match event {
            Event::PropertyAdded { id, .. } => {
                if matches!(id, PropertyId::Server) {
                    // The connection is established once the server object
                    // arrives (the very first book event of a connection).
                    if !*ever_connected {
                        *ever_connected = true;
                        inner.set_connected(true);
                        let name = con
                            .get_state()
                            .map(|state| state.server.name.clone())
                            .unwrap_or_default();
                        inner.dispatch(PreparedEvent::text(TsEventKind::Connected, name));
                        initialize_server_state(con, inner);
                    }
                }
                match scope(&id) {
                    Scope::Channel => batch.channel_dirty = true,
                    Scope::Client => batch.user_dirty = true,
                    _ => {}
                }
            }
            Event::PropertyChanged { id, .. } => match scope(&id) {
                Scope::Server => batch.server_dirty = true,
                Scope::Channel => batch.channel_dirty = true,
                Scope::Client => match client_id_of(&id) {
                    Some(id) => batch.user_updates.push(id),
                    None => batch.user_dirty = true,
                },
                Scope::Other => {}
            },
            Event::PropertyRemoved { id, .. } => match scope(&id) {
                Scope::Channel => batch.channel_dirty = true,
                Scope::Client => {
                    if let PropertyId::Client(id) = id {
                        inner.user_meta.lock().unwrap().remove(&(id.0 as u64));
                        inner.dispatch(PreparedEvent {
                            target_id: id.0 as u64,
                            ..PreparedEvent::simple(TsEventKind::UserLeft)
                        });
                    }
                    // The user counts in the channel list changed as well.
                    batch.channel_dirty = true;
                    batch.user_dirty = true;
                }
                _ => {}
            },
            Event::Message {
                target,
                invoker,
                message,
            } => {
                // Both channel/server messages and private messages arrive as
                // `Message`; pokes are distinguishable by the target.
                let kind = match target {
                    MessageTarget::Poke(_) => TsEventKind::PokeReceived,
                    _ => TsEventKind::MessageReceived,
                };
                inner.dispatch(PreparedEvent::text_id(kind, message, invoker.id.0 as u64));
            }
        }
    }

    // Rebuild the group caches from the book after every batch (group lists
    // arrive as property events of server/channel groups).
    if let Ok(state) = con.get_state() {
        update_group_caches(inner, state);
    }

    // Emit the accumulated state changes once per batch so a burst of events
    // (like the initial channellist/clientslist) produces one list event.
    if batch.server_dirty {
        let name = con
            .get_state()
            .map(|s| s.server.name.clone())
            .unwrap_or_default();
        inner.dispatch(PreparedEvent::text(TsEventKind::ServerUpdated, name));
    }
    if batch.channel_dirty || batch.user_dirty {
        let state = con.get_state().map_err(|e| e.to_string())?;
        if batch.user_dirty {
            for client in state.clients.values() {
                sync_user_meta(inner, client);
            }
        }
        if batch.channel_dirty {
            inner.dispatch(build_channel_list_event(state));
        }
        if batch.user_dirty {
            inner.dispatch(build_user_list_event(
                state,
                |id| inner.audio().is_some_and(|e| e.talking_state(id)),
                |id| inner.audio().is_some_and(|e| e.whispering_state(id)),
            ));
        }
    }
    for id in batch.user_updates {
        let user_info = con.get_state().ok().and_then(|state| {
            state.clients.get(&id).map(|client| {
                let groups_changed = sync_user_meta(inner, client);
                let talking = inner.audio().is_some_and(|e| e.talking_state(id.0 as u64));
                let whispering = inner
                    .audio()
                    .is_some_and(|e| e.whispering_state(id.0 as u64));
                (client_to_user(client, talking, whispering), groups_changed)
            })
        });
        let Some((user, groups_changed)) = user_info else {
            continue;
        };
        inner.dispatch(PreparedEvent {
            users: Some(vec![user]),
            target_id: id.0 as u64,
            ..PreparedEvent::simple(TsEventKind::UserUpdated)
        });
        if groups_changed {
            let ids = inner
                .user_meta
                .lock()
                .unwrap()
                .get(&(id.0 as u64))
                .map(|m| m.server_groups.clone())
                .unwrap_or_default();
            let groups = inner.server_groups.lock().unwrap().clone();
            let text = format_user_server_groups(&ids, &groups);
            inner.dispatch(PreparedEvent::text_id(
                TsEventKind::UserGroups,
                text,
                id.0 as u64,
            ));
        }
    }
    Ok(())
}

/// Rebuild the cached server/channel group lists from the book state.
fn update_group_caches(inner: &Inner, state: &data::Connection) {
    let mut server_groups: Vec<(u64, String)> = state
        .server_groups
        .values()
        .map(|g| (g.id.0, g.name.clone()))
        .collect();
    server_groups.sort_by_key(|(id, _)| *id);
    *inner.server_groups.lock().unwrap() = server_groups;

    let mut channel_groups: Vec<(u64, String)> = state
        .channel_groups
        .values()
        .map(|g| (g.id.0, g.name.clone()))
        .collect();
    channel_groups.sort_by_key(|(id, _)| *id);
    *inner.channel_groups.lock().unwrap() = channel_groups;
}

/// Update the cached group membership of one client; returns whether the
/// server group set changed compared to the previous cache entry.
fn sync_user_meta(inner: &Inner, client: &data::Client) -> bool {
    let mut server_groups: Vec<u64> = client.server_groups.iter().map(|g| g.0).collect();
    server_groups.sort_unstable();
    server_groups.dedup();
    let meta = UserMeta {
        db_id: client.database_id.0,
        server_groups,
        channel_group: client.channel_group.0,
    };
    let mut map = inner.user_meta.lock().unwrap();
    let changed = match map.get(&(client.id.0 as u64)) {
        Some(old) => old.server_groups != meta.server_groups,
        None => true,
    };
    map.insert(client.id.0 as u64, meta);
    changed
}

/// Kick off the initial state sync after connecting, like the official
/// client: request the full channel list (with all optional data flags) and
/// subscribe to all channels so we see every user. tsclientlib also
/// auto-subscribes to channels created later once it saw our
/// `channelsubscribeall`.
fn initialize_server_state(con: &mut SyncConnection, inner: &Arc<Inner>) {
    use tsclientlib::OutCommandExt;

    // Errors caused by these background requests (e.g. a server that denies
    // channelsubscribeall to guests) must not pop up as UI errors.
    inner.init_error_grace.store(true, Ordering::Release);

    // channellist -topic -flags -voice -limits -icon -secondsempty
    let mut cmd = tsclientlib::messages::c2s::OutChannelListRequestMessage::new();
    for flag in [
        "-topic",
        "-flags",
        "-voice",
        "-limits",
        "-icon",
        "-secondsempty",
    ] {
        // An argument with an empty value is written without `=`, i.e. a flag.
        cmd.write_arg(flag, &"");
    }
    if let Err(e) = cmd.send(con) {
        tracing::warn!("Failed to request the channel list: {e}");
    }

    // servergrouplist / channelgrouplist (may be denied by server permissions)
    if let Err(e) = tsclientlib::messages::c2s::OutServerGroupListRequestMessage::new().send(con) {
        tracing::warn!("Failed to request the server group list: {e}");
    }
    if let Err(e) = tsclientlib::messages::c2s::OutChannelGroupListRequestMessage::new().send(con) {
        tracing::warn!("Failed to request the channel group list: {e}");
    }

    // channelsubscribeall
    let cmd = match con.get_state() {
        Ok(state) => state.server.set_subscribed(true),
        Err(e) => {
            tracing::warn!("Cannot subscribe to all channels: {e}");
            return;
        }
    };
    if let Err(e) = cmd.send(con) {
        tracing::warn!("Failed to subscribe to all channels: {e}");
    }
}

fn handle_message_event(msg: tsclientlib::InMessage, inner: &Arc<Inner>) -> Result<(), String> {
    match msg {
        // Errors to commands we sent without a return code arrive here.
        tsclientlib::InMessage::CommandError(errs) => {
            for err in errs.iter() {
                // error id 0 is `Ok`, no need to report success.
                if err.id != tsclientlib::TsError::Ok {
                    let extra = err.extra_message.as_deref().unwrap_or_default();
                    let msg = if extra.is_empty() {
                        format!("Server error: {}", err.id)
                    } else {
                        format!("Server error: {} ({extra})", err.id)
                    };
                    // Background init request denied (no user command has
                    // been issued yet): log it but do not bother the UI.
                    if inner.init_error_grace.load(Ordering::Acquire)
                        && err.id == tsclientlib::TsError::PermissionsClientInsufficient
                    {
                        tracing::debug!("Ignoring background init error: {msg}");
                        continue;
                    }
                    tracing::warn!("{msg}");
                    inner.dispatch(PreparedEvent::text(TsEventKind::Error, msg));
                }
            }
            Ok(())
        }
        tsclientlib::InMessage::ClientPermList(msg) => {
            let mut target: Option<(ClientId, ClientDbId)> = None;
            let mut rows = Vec::new();
            for part in msg.iter() {
                match target {
                    None => {
                        let clid = inner
                            .pending_perms
                            .lock()
                            .unwrap()
                            .get(&part.client_db_id)
                            .copied();
                        let Some(clid) = clid else { continue };
                        target = Some((clid, part.client_db_id));
                        rows.push(permission_row(part));
                    }
                    Some((_, db_id)) => {
                        if part.client_db_id == db_id {
                            rows.push(permission_row(part));
                        }
                    }
                }
            }
            if let Some((clid, db_id)) = target {
                inner.pending_perms.lock().unwrap().remove(&db_id);
                inner.dispatch(PreparedEvent::text_id(
                    TsEventKind::UserPermissions,
                    rows.join("\n"),
                    clid.0 as u64,
                ));
            }
            Ok(())
        }
        other => {
            tracing::debug!(message = ?other, "Unhandled message event");
            Ok(())
        }
    }
}

/// Format one `clientpermlist` row: `"name = value"` plus `(negated)` /
/// `(skip)` suffixes.
fn permission_row(part: &InClientPermListPart) -> String {
    let name = match &part.permission_name_id {
        Some(name) if !name.is_empty() => name.clone(),
        _ => match part.permission_id {
            Some(id) => id.0.to_string(),
            None => "?".to_owned(),
        },
    };
    let mut row = format!("{name} = {}", part.permission_value);
    if part.permission_negated {
        row.push_str(" (negated)");
    }
    if part.permission_skip {
        row.push_str(" (skip)");
    }
    row
}

fn build_channel_list_event(state: &data::Connection) -> PreparedEvent {
    // Count visible clients per channel.
    let mut counts: HashMap<u64, u32> = HashMap::new();
    for client in state.clients.values() {
        *counts.entry(client.channel.0).or_insert(0) += 1;
    }

    let mut channels: Vec<OwnedChannel> = state
        .channels
        .values()
        .map(|ch| OwnedChannel {
            id: ch.id.0,
            parent_id: ch.parent.0,
            // Real channel ids are small; saturate instead of panicking on
            // nonsense values.
            order: i32::try_from(ch.order.0).unwrap_or(i32::MAX),
            user_count: counts.get(&ch.id.0).copied().unwrap_or(0),
            has_password: ch.has_password.unwrap_or(false),
            name: ch.name.clone(),
        })
        .collect();
    // `order` is "the preceding sibling id": resolve the linked list per
    // parent so the UI can render the channels top to bottom.
    sort_channels_like_server(&mut channels);
    PreparedEvent {
        kind: TsEventKind::ChannelListUpdated,
        channels: Some(channels),
        ..PreparedEvent::simple(TsEventKind::ChannelListUpdated)
    }
}

/// Order channels the same way the server orders them: within every parent,
/// siblings form a linked list through the `order` field (the id of the
/// preceding sibling; 0 = first). Broken links/cycles fall back to sorting by
/// id so nothing gets lost.
fn sort_channels_like_server(channels: &mut [OwnedChannel]) {
    // position of every channel id in `channels`
    let index_of: HashMap<u64, usize> = channels
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id, i))
        .collect();

    // Group children by parent, then order them via the `order` linked list.
    let mut by_parent: HashMap<u64, Vec<u64>> = HashMap::new();
    for c in channels.iter() {
        by_parent.entry(c.parent_id).or_default().push(c.id);
    }
    let ids_by_parent: HashMap<u64, Vec<u64>> = by_parent
        .into_iter()
        .map(|(parent, ids)| {
            let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
            // successor[s.order] = s.id: the sibling coming after the channel
            // with that id in the server's sort order.
            let successor: HashMap<u64, u64> = ids
                .iter()
                .map(|id| (channels[index_of[id]].order as u64, *id))
                .collect();
            // Head of the list: order points outside of this sibling set
            // (usually 0). Cycles are broken by taking the smallest id first.
            let mut head = ids.iter().copied().find(|id| {
                let order = channels[index_of[id]].order as u64;
                !set.contains(&order)
            });
            if head.is_none() && !ids.is_empty() {
                head = Some(*ids.iter().min().unwrap());
            }
            let mut ordered = Vec::with_capacity(ids.len());
            let mut visited = std::collections::HashSet::new();
            let mut cur = head;
            while let Some(id) = cur {
                if !visited.insert(id) {
                    break;
                }
                ordered.push(id);
                cur = successor.get(&id).copied();
            }
            // Append anything the linked list missed (cycles, weird orders).
            for id in ids {
                if !visited.contains(&id) {
                    ordered.push(id);
                }
            }
            (parent, ordered)
        })
        .collect();

    let rank: HashMap<u64, usize> = ids_by_parent
        .into_values()
        .flat_map(|ids| ids.into_iter().enumerate().map(|(i, id)| (id, i)))
        .collect();
    channels.sort_by_key(|c| {
        (
            c.parent_id,
            rank.get(&c.id).copied().unwrap_or(usize::MAX),
            c.id,
        )
    });
}

fn build_user_list_event(
    state: &data::Connection,
    talking: impl Fn(u64) -> bool,
    whispering: impl Fn(u64) -> bool,
) -> PreparedEvent {
    let users: Vec<OwnedUser> = state
        .clients
        .values()
        .map(|client| {
            let id = client.id.0 as u64;
            client_to_user(client, talking(id), whispering(id))
        })
        .collect();
    PreparedEvent {
        kind: TsEventKind::UserListUpdated,
        users: Some(users),
        ..PreparedEvent::simple(TsEventKind::UserListUpdated)
    }
}

fn client_to_user(client: &data::Client, talking: bool, whispering: bool) -> OwnedUser {
    OwnedUser {
        id: client.id.0 as u64,
        channel_id: client.channel.0,
        nickname: client.name.clone(),
        input_muted: client.input_muted,
        output_muted: client.output_muted,
        // The book stores an away message while the client is away.
        away: client.away_message.is_some(),
        talking,
        whispering,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsclientlib::ChannelId;

    #[test]
    fn channel_sorting_follows_the_server_linked_list() {
        // Server view: root(0) -> [c3 (order 1), c2 (order 3), c1 (order 0)]
        // and under parent c3: c4 (order 3).
        let mut channels = vec![
            OwnedChannel {
                id: 1,
                parent_id: 0,
                order: 0,
                user_count: 0,
                has_password: false,
                name: "first".into(),
            },
            OwnedChannel {
                id: 2,
                parent_id: 0,
                order: 3,
                user_count: 0,
                has_password: false,
                name: "third".into(),
            },
            OwnedChannel {
                id: 3,
                parent_id: 0,
                order: 1,
                user_count: 0,
                has_password: false,
                name: "second".into(),
            },
            OwnedChannel {
                id: 4,
                parent_id: 3,
                order: 3,
                user_count: 0,
                has_password: false,
                name: "child of 3".into(),
            },
        ];
        sort_channels_like_server(&mut channels);
        let ids: Vec<u64> = channels.iter().map(|c| c.id).collect();
        // Root level: 1 (order 0), 3 (order 1), 2 (order 3); children of 3 after.
        assert_eq!(ids, vec![1, 3, 2, 4]);
    }

    #[test]
    fn channel_sorting_survives_cycles_and_dangling_orders() {
        // Two channels pointing at each other (cycle), one pointing at a
        // nonexistent channel: everything must still be present afterwards.
        let mut channels = vec![
            OwnedChannel {
                id: 5,
                parent_id: 0,
                order: 6,
                user_count: 0,
                has_password: false,
                name: "a".into(),
            },
            OwnedChannel {
                id: 6,
                parent_id: 0,
                order: 5,
                user_count: 0,
                has_password: false,
                name: "b".into(),
            },
            OwnedChannel {
                id: 7,
                parent_id: 0,
                order: 42,
                user_count: 0,
                has_password: false,
                name: "c".into(),
            },
        ];
        sort_channels_like_server(&mut channels);
        let mut ids: Vec<u64> = channels.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![5, 6, 7]);
    }

    #[test]
    fn permission_rows_format_name_value_and_flags() {
        let base = InClientPermListPart {
            client_db_id: ClientDbId(1),
            permission_id: None,
            permission_name_id: Some("i_client_private_text_messages_power".to_owned()),
            permission_value: 75,
            permission_negated: false,
            permission_skip: false,
        };
        assert_eq!(
            permission_row(&base),
            "i_client_private_text_messages_power = 75"
        );
        let mut negated = base.clone();
        negated.permission_negated = true;
        assert_eq!(
            permission_row(&negated),
            "i_client_private_text_messages_power = 75 (negated)"
        );
        let mut skip = base.clone();
        skip.permission_skip = true;
        assert_eq!(
            permission_row(&skip),
            "i_client_private_text_messages_power = 75 (skip)"
        );
        let mut both = base.clone();
        both.permission_negated = true;
        both.permission_skip = true;
        assert_eq!(
            permission_row(&both),
            "i_client_private_text_messages_power = 75 (negated) (skip)"
        );
        // Falls back to the numeric id when the name is absent.
        let numeric = InClientPermListPart {
            permission_id: Some(tsclientlib::Permission(42)),
            permission_name_id: None,
            ..base
        };
        assert_eq!(permission_row(&numeric), "42 = 75");
    }

    #[test]
    fn client_ids_are_extracted_from_property_ids() {
        assert_eq!(
            client_id_of(&PropertyId::Client(ClientId(3))),
            Some(ClientId(3))
        );
        assert_eq!(
            client_id_of(&PropertyId::ClientName(ClientId(42))),
            Some(ClientId(42))
        );
        // Two-argument variant: the client id comes first.
        assert_eq!(
            client_id_of(&PropertyId::ClientServerGroup(
                ClientId(9),
                tsclientlib::ServerGroupId(2)
            )),
            Some(ClientId(9))
        );
        assert_eq!(client_id_of(&PropertyId::ChannelName(ChannelId(42))), None);
        assert_eq!(client_id_of(&PropertyId::ServerName), None);
    }

    #[test]
    fn property_ids_are_classified_by_scope() {
        assert_eq!(scope(&PropertyId::Server), Scope::Server);
        assert_eq!(scope(&PropertyId::ServerName), Scope::Server);
        assert_eq!(scope(&PropertyId::Channel(ChannelId(1))), Scope::Channel);
        assert_eq!(
            scope(&PropertyId::ChannelOrder(ChannelId(1))),
            Scope::Channel
        );
        assert_eq!(scope(&PropertyId::Client(ClientId(1))), Scope::Client);
        assert_eq!(
            scope(&PropertyId::ClientInputMuted(ClientId(1))),
            Scope::Client
        );
        assert_eq!(
            scope(&PropertyId::ServerGroup(tsclientlib::ServerGroupId(1))),
            Scope::Other
        );
        assert_eq!(scope(&PropertyId::Connection), Scope::Other);
    }

    /// A real `initserver` packet, taken from the tsclientlib test suite.
    const INITSERVER: &[u8] = br#"initserver virtualserver_name=TeamSpeak\s]I[\sServer virtualserver_welcomemessage=Welcome\sto\sTeamSpeak,\scheck\s[URL]www.teamspeak.com[\/URL]\sfor\slatest\sinformation virtualserver_platform=Linux virtualserver_version=3.11.0\s[Build:\s1578903157] virtualserver_maxclients=32 virtualserver_created=1571572631 virtualserver_codec_encryption_mode=2 virtualserver_hostmessage virtualserver_hostmessage_mode=0 virtualserver_default_server_group=8 virtualserver_default_channel_group=8 virtualserver_hostbanner_url virtualserver_hostbanner_gfx_url virtualserver_hostbanner_gfx_interval=0 virtualserver_priority_speaker_dimm_modificator=-18.0000 virtualserver_id=1 virtualserver_hostbutton_tooltip virtualserver_hostbutton_url virtualserver_hostbutton_gfx_url virtualserver_name_phonetic virtualserver_ip=0.0.0.0,\s:: virtualserver_ask_for_privilegekey=0 virtualserver_hostbanner_mode=0 virtualserver_channel_temp_delete_delay_default=0 virtualserver_nickname client_nickname=TeamSpeakUser client_version=3.?.?\s[Build:\s5680278000] client_platform=Windows client_input_muted=0 client_output_muted=0 client_outputonly_muted=0 client_input_hardware=1 client_output_hardware=1 client_default_channel client_default_channel_password client_server_password client_meta_data client_version_sign=DX5NIYLvfJEUjuIbCidnoeozxIDRRkpq3I9vVMBmE9L2qnekOoBzSenkzsg2lC9CMv8K5hkEzhr2TYUYSwUXCg== client_security_hash client_key_offset=354 client_away=0 client_away_message client_nickname_phonetic client_default_token client_badges client_myteamspeak_id client_integrations client_active_integrations_info client_myteamspeak_avatar client_signed_badges acn=TeamSpeakUser aclid=2 pv=7 client_talk_power=75 client_needed_serverquery_view_power=75 virtualserver_icon_id=0"#;

    /// A real `channellist` answer (from the ts_bookkeeping benchmarks).
    const CHANNELLIST: &[u8] = b"channellist cid=2 cpid=0 channel_name=Trusted\\sChannel channel_topic channel_codec=0 channel_codec_quality=0 channel_maxclients=0 channel_maxfamilyclients=-1 channel_order=1 channel_flag_permanent=1 channel_flag_semi_permanent=0 channel_flag_default=0 channel_flag_password=0 channel_codec_latency_factor=1 channel_codec_is_unencrypted=1 channel_delete_delay=0 channel_flag_maxclients_unlimited=0 channel_flag_maxfamilyclients_unlimited=0 channel_flag_maxfamilyclients_inherited=1 channel_needed_talk_power=0 channel_forced_silence=0 channel_name_phonetic channel_icon_id=0 channel_flag_private=0|cid=4 cpid=2 channel_name=Ding channel_topic channel_codec=4 channel_codec_quality=7 channel_maxclients=-1 channel_maxfamilyclients=-1 channel_order=0 channel_flag_permanent=1 channel_flag_semi_permanent=0 channel_flag_default=0 channel_flag_password=0 channel_codec_latency_factor=1 channel_codec_is_unencrypted=1 channel_delete_delay=0 channel_flag_maxclients_unlimited=1 channel_flag_maxfamilyclients_unlimited=0 channel_flag_maxfamilyclients_inherited=1 channel_needed_talk_power=0 channel_forced_silence=0 channel_name_phonetic=Neo channel_icon_id=0 channel_flag_private=0|cid=6 cpid=2 channel_name=Heavy channel_topic channel_codec=2 channel_codec_quality=7 channel_maxclients=-1 channel_maxfamilyclients=-1 channel_order=4 channel_flag_permanent=1 channel_flag_semi_permanent=0 channel_flag_default=0 channel_flag_password=0 channel_codec_latency_factor=1 channel_codec_is_unencrypted=1 channel_delete_delay=0 channel_flag_maxclients_unlimited=1 channel_flag_maxfamilyclients_unlimited=0 channel_flag_maxfamilyclients_inherited=1 channel_needed_talk_power=0 channel_forced_silence=0 channel_name_phonetic=Not\\senough\\sChannels channel_icon_id=0 channel_flag_private=0";

    /// A real `cliententerview` packet for a user in channel 2.
    const CLIENT_ENTER_VIEW: &[u8] = b"notifycliententerview reasonid=0 ctid=2 clid=5 client_database_id=1 client_nickname=Tester client_type=0 cfid=0 client_unique_identifier=abcdef client_flag_avatar client_description client_icon_id=0 client_input_muted=1 client_output_muted=0 client_outputonly_muted=0 client_input_hardware=1 client_output_hardware=1 client_meta_data client_is_recording=0 client_channel_group_id=8 client_channel_group_inherited_channel_id=2 client_servergroups=8 client_away=0 client_away_message client_talk_power=0 client_talk_request=0 client_talk_request_msg client_is_talker=0 client_is_priority_speaker=0 client_unread_messages=0 client_nickname_phonetic client_needed_serverquery_view_power=75 client_is_channel_commander=0 client_country client_badges=overwolf=0 client_myteamspeak_id client_integrations";

    #[test]
    fn channellist_request_serializes_with_flags() {
        // A flag is an argument with an empty value; the `=` is dropped.
        let mut cmd = tsclientlib::messages::c2s::OutChannelListRequestMessage::new();
        for flag in [
            "-topic",
            "-flags",
            "-voice",
            "-limits",
            "-icon",
            "-secondsempty",
        ] {
            cmd.write_arg(flag, &"");
        }
        let content = cmd.0.content();
        let text = std::str::from_utf8(content).unwrap();
        assert_eq!(
            text,
            "channellist -topic -flags -voice -limits -icon -secondsempty"
        );
    }

    #[test]
    fn channellist_and_clients_reach_the_ts_events() {
        use tsproto_packets::packets::{Direction, Flags, OutPacket, PacketType};

        let p = OutPacket::new_with_dir(Direction::S2C, Flags::empty(), PacketType::Command);
        let header = p.header();

        // Build the book from the initserver packet, like a real connection.
        let init = tsclientlib::InMessage::new(&header, INITSERVER).unwrap();
        let tsclientlib::InMessage::InitServer(initserver) = init else {
            panic!("expected initserver");
        };
        let identity = tsclientlib::Identity::create();
        let mut book = tsclientlib::data::Connection::new(identity.key().to_pub(), &initserver);

        // Feed the channellist answer and the client enter view.
        let msg = tsclientlib::InMessage::new(&header, CHANNELLIST).unwrap();
        let (events, handled) = book.handle_command(&msg).unwrap();
        assert!(handled);
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::PropertyAdded {
                    id: PropertyId::Channel(_),
                    ..
                }
            )),
            "channellist must add channels, got {events:?}"
        );

        let msg = tsclientlib::InMessage::new(&header, CLIENT_ENTER_VIEW).unwrap();
        let (events, handled) = book.handle_command(&msg).unwrap();
        assert!(handled);
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::PropertyAdded {
                    id: PropertyId::Client(_),
                    ..
                }
            )),
            "cliententerview must add a client, got {events:?}"
        );

        // The channel list event: 3 channels (2, 4, 6) with the root as
        // parent for channel 2, children under 2, correctly ordered.
        let ev = build_channel_list_event(&book);
        let channels = ev.channels.unwrap();
        assert_eq!(channels.len(), 3);
        let ids: Vec<u64> = channels.iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![2, 4, 6]);
        let ch4 = channels.iter().find(|c| c.id == 4).unwrap();
        assert_eq!(ch4.parent_id, 2);
        assert!(!ch4.has_password);
        // The user sits in channel 2.
        let ch2 = channels.iter().find(|c| c.id == 2).unwrap();
        assert_eq!(ch2.user_count, 1);

        // The user list event: one user with the muted input flag set.
        let ev = build_user_list_event(&book, |_| false, |_| false);
        let users = ev.users.unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].nickname, "Tester");
        assert_eq!(users[0].channel_id, 2);
        assert!(users[0].input_muted);
        assert!(!users[0].output_muted);
        assert!(!users[0].away);
    }
}
