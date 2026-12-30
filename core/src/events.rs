//! The connection task: owns the `tsclientlib` connection, translates its
//! events into `TsEvent`s and executes commands from the FFI layer.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures::TryStreamExt;
use tokio::sync::mpsc::UnboundedReceiver;
use tsclientlib::events::{Event, PropertyId};
use tsclientlib::sync::SyncConnection;
use tsclientlib::{data, ClientId, Connection, DisconnectOptions, MessageTarget, Reason};

use crate::commands::{self, Command};
use crate::{Inner, TsChannel, TsEvent, TsEventKind, TsUser};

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
}

impl PreparedEvent {
    pub(crate) fn simple(kind: TsEventKind) -> Self {
        Self { kind, text: None, target_id: 0, level: 0.0, channels: None, users: None }
    }

    pub(crate) fn text(kind: TsEventKind, text: impl Into<String>) -> Self {
        Self { text: Some(text.into()), ..Self::simple(kind) }
    }

    fn text_id(kind: TsEventKind, text: impl Into<String>, target_id: u64) -> Self {
        Self { target_id, ..Self::text(kind, text) }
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
struct CStringOrEmpty(std::ffi::CString);

impl CStringOrEmpty {
    fn new(s: &str) -> Self {
        // NUL bytes cannot appear in C strings; replace them instead of failing.
        let cleaned: String = s.chars().filter(|&c| c != '\0').collect();
        Self(std::ffi::CString::new(cleaned).unwrap_or_default())
    }

    fn empty() -> Self { Self(std::ffi::CString::default()) }

    fn as_ptr(&self) -> *const std::ffi::c_char { self.0.as_ptr() }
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
    let con = match options.connect() {
        Ok(con) => SyncConnection::from(con),
        Err(e) => {
            // Only identity generation can fail here; everything else happens
            // asynchronously on the event stream.
            let msg = e.to_string();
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
                Some(cmd) => commands::execute(&mut con, &inner, cmd),
            },
            item = con.try_next() => match item {
                Ok(None) => break TaskEnd::StreamEnded,
                Ok(Some(item)) => {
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
            _ = &mut deadline_fut => break TaskEnd::DisconnectedByUs,
        }
    };

    // We are done: mark us disconnected and release the command channel so
    // FFI calls report "not connected" and a new `ts_connect` can start.
    inner.set_connected(false);
    drop(inner.cmd_tx.lock().unwrap().take());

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
        // Audio packets: handled in a later phase, see README "API gaps".
        SyncStreamItem::Audio(_) => Ok(()),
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
        PropertyId::Server
        | PropertyId::OptionalServerData
        | PropertyId::ConnectionServerData => Scope::Server,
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
                        subscribe_all(con, inner);
                    }
                }
                match scope(&id) {
                    Scope::Channel => batch.channel_dirty = true,
                    Scope::Client => batch.user_dirty = true,
                    _ => {}
                }
            }
            Event::PropertyChanged { id, .. } => {
                match scope(&id) {
                    Scope::Server => batch.server_dirty = true,
                    Scope::Channel => batch.channel_dirty = true,
                    Scope::Client => match client_id_of(&id) {
                        Some(id) => batch.user_updates.push(id),
                        None => batch.user_dirty = true,
                    },
                    Scope::Other => {}
                }
            }
            Event::PropertyRemoved { id, .. } => match scope(&id) {
                Scope::Channel => batch.channel_dirty = true,
                Scope::Client => {
                    if let PropertyId::Client(id) = id {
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
            Event::Message { target, invoker, message } => {
                // Both channel/server messages and private messages arrive as
                // `Message`; pokes are distinguishable by the target.
                let kind = match target {
                    MessageTarget::Poke(_) => TsEventKind::PokeReceived,
                    _ => TsEventKind::MessageReceived,
                };
                inner
                    .dispatch(PreparedEvent::text_id(kind, message, invoker.id.0 as u64));
            }
        }
    }

    // Emit the accumulated state changes once per batch so a burst of events
    // (like the initial channellist/clientslist) produces one list event.
    if batch.server_dirty {
        let name = con.get_state().map(|s| s.server.name.clone()).unwrap_or_default();
        inner.dispatch(PreparedEvent::text(TsEventKind::ServerUpdated, name));
    }
    if batch.channel_dirty || batch.user_dirty {
        let state = con.get_state().map_err(|e| e.to_string())?;
        if batch.channel_dirty {
            inner.dispatch(build_channel_list_event(state));
        }
        if batch.user_dirty {
            inner.dispatch(build_user_list_event(state));
        }
    }
    for id in batch.user_updates {
        if let Some(user) = con.get_state().ok().and_then(|state| build_user(state, id)) {
            inner.dispatch(PreparedEvent {
                users: Some(vec![user]),
                target_id: id.0 as u64,
                ..PreparedEvent::simple(TsEventKind::UserUpdated)
            });
        }
    }
    Ok(())
}

/// Subscribe to all channels so the user list covers the whole server, like
/// the official client does. Also makes tsclientlib auto-subscribe to new
/// channels.
fn subscribe_all(con: &mut SyncConnection, _inner: &Arc<Inner>) {
    use tsclientlib::OutCommandExt;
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
                    let extra =
                        err.extra_message.as_deref().unwrap_or_default();
                    let msg = if extra.is_empty() {
                        format!("Server error: {}", err.id)
                    } else {
                        format!("Server error: {} ({extra})", err.id)
                    };
                    tracing::warn!("{msg}");
                    inner.dispatch(PreparedEvent::text(TsEventKind::Error, msg));
                }
            }
            Ok(())
        }
        other => {
            tracing::debug!(message = ?other, "Unhandled message event");
            Ok(())
        }
    }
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
            order: ch.order.0.clamp(i32::MIN as u64, i32::MAX as u64) as i32,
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
    let index_of: HashMap<u64, usize> =
        channels.iter().enumerate().map(|(i, c)| (c.id, i)).collect();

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
    channels.sort_by_key(|c| (c.parent_id, rank.get(&c.id).copied().unwrap_or(usize::MAX), c.id));
}

fn build_user_list_event(state: &data::Connection) -> PreparedEvent {
    let users: Vec<OwnedUser> = state.clients.values().map(client_to_user).collect();
    PreparedEvent {
        kind: TsEventKind::UserListUpdated,
        users: Some(users),
        ..PreparedEvent::simple(TsEventKind::UserListUpdated)
    }
}

fn build_user(state: &data::Connection, id: ClientId) -> Option<OwnedUser> {
    state.clients.get(&id).map(client_to_user)
}

fn client_to_user(client: &data::Client) -> OwnedUser {
    OwnedUser {
        id: client.id.0 as u64,
        channel_id: client.channel.0,
        nickname: client.name.clone(),
        input_muted: client.input_muted,
        output_muted: client.output_muted,
        // The book stores an away message while the client is away.
        away: client.away_message.is_some(),
        talking: false, // needs the audio stage, see README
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
            OwnedChannel { id: 1, parent_id: 0, order: 0, user_count: 0, has_password: false, name: "first".into() },
            OwnedChannel { id: 2, parent_id: 0, order: 3, user_count: 0, has_password: false, name: "third".into() },
            OwnedChannel { id: 3, parent_id: 0, order: 1, user_count: 0, has_password: false, name: "second".into() },
            OwnedChannel { id: 4, parent_id: 3, order: 3, user_count: 0, has_password: false, name: "child of 3".into() },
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
            OwnedChannel { id: 5, parent_id: 0, order: 6, user_count: 0, has_password: false, name: "a".into() },
            OwnedChannel { id: 6, parent_id: 0, order: 5, user_count: 0, has_password: false, name: "b".into() },
            OwnedChannel { id: 7, parent_id: 0, order: 42, user_count: 0, has_password: false, name: "c".into() },
        ];
        sort_channels_like_server(&mut channels);
        let mut ids: Vec<u64> = channels.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![5, 6, 7]);
    }

    #[test]
    fn client_ids_are_extracted_from_property_ids() {
        assert_eq!(client_id_of(&PropertyId::Client(ClientId(3))), Some(ClientId(3)));
        assert_eq!(client_id_of(&PropertyId::ClientName(ClientId(42))), Some(ClientId(42)));
        // Two-argument variant: the client id comes first.
        assert_eq!(
            client_id_of(&PropertyId::ClientServerGroup(ClientId(9), tsclientlib::ServerGroupId(2))),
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
        assert_eq!(scope(&PropertyId::ChannelOrder(ChannelId(1))), Scope::Channel);
        assert_eq!(scope(&PropertyId::Client(ClientId(1))), Scope::Client);
        assert_eq!(scope(&PropertyId::ClientInputMuted(ClientId(1))), Scope::Client);
        assert_eq!(scope(&PropertyId::ServerGroup(tsclientlib::ServerGroupId(1))), Scope::Other);
        assert_eq!(scope(&PropertyId::Connection), Scope::Other);
    }
}
