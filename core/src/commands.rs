//! Commands from the FFI layer, executed on the connection task.
//!
//! FFI functions push a `Command` into an unbounded tokio mpsc channel (never
//! blocking for long) and the connection task executes it while it polls the
//! event stream. Errors that can only be detected on the connection task are
//! reported through `TsEvent_Error` and `ts_last_error`.

use std::iter::once;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use tsclientlib::messages::c2s;
use tsclientlib::sync::SyncConnection;
use tsclientlib::{
    data, ChannelGroupId, ChannelId, ClientId, MessageTarget, OutCommandExt, Reason, ServerGroupId,
};

use crate::events::PreparedEvent;
use crate::{Inner, TsEventKind};

/// One action requested by the UI.
#[derive(Debug)]
pub(crate) enum Command {
    InputMuted(bool),
    OutputMuted(bool),
    Away(bool),
    Nickname(String),
    ClientDescription {
        id: u64,
        description: String,
    },
    EnterChannel {
        id: ChannelId,
        password: Option<String>,
    },
    CreateChannel {
        name: String,
        parent: ChannelId,
    },
    EditChannel {
        id: ChannelId,
        name: Option<String>,
        topic: Option<String>,
        password: Option<String>,
    },
    DeleteChannel(ChannelId),
    /// Deprecated per the header (channel/server chat is not used by the UI);
    /// kept functional as a placeholder.
    ChannelMessage(String),
    PrivateMessage {
        id: ClientId,
        text: String,
    },
    Poke {
        id: ClientId,
        message: String,
    },
    /// An encoded opus packet from the audio engine, forwarded via
    /// `con.send_audio` (quietly dropped when the connection is not ready).
    SendAudio(tsproto_packets::packets::OutPacket),
    KickUser {
        id: ClientId,
        reason: String,
    },
    BanUser {
        id: ClientId,
        reason: String,
    },
    SetUserServerGroup {
        id: ClientId,
        group: ServerGroupId,
        add: bool,
    },
    SetUserChannelGroup {
        id: ClientId,
        group: ChannelGroupId,
    },
    RequestPermissions {
        id: ClientId,
    },
    Disconnect,
}

/// Submit a command from an FFI entry point.
///
/// Returns 0 if the command was queued, non-zero otherwise (with
/// `ts_last_error` set).
pub(crate) fn submit(inner: &Arc<Inner>, cmd: Command) -> i32 {
    if inner.shutdown.load(Ordering::Acquire) {
        inner.set_last_error("the core is shutting down");
        return -1;
    }
    if !inner.connected.load(Ordering::Acquire) && !matches!(cmd, Command::Disconnect) {
        inner.set_last_error("not connected");
        return 1;
    }
    let tx = match inner.cmd_tx.lock().unwrap().clone() {
        Some(tx) => tx,
        None => {
            inner.set_last_error("not connected");
            return 1;
        }
    };
    if tx.send(cmd).is_err() {
        // The connection task is gone (e.g. connection just died).
        inner.set_connected(false);
        inner.set_last_error("not connected");
        return 1;
    }
    0
}

/// Execute one command on the connection task. Errors are reported to the UI
/// as `TsEvent_Error`.
pub(crate) fn execute(con: &mut SyncConnection, inner: &Arc<Inner>, cmd: Command) {
    // From now on the user is interacting; surface every server error.
    inner.init_error_grace.store(false, Ordering::Release);
    if let Err(e) = execute_inner(con, inner, cmd) {
        tracing::warn!("Command failed: {e}");
        inner.set_last_error(&e);
        inner.dispatch(PreparedEvent::text(TsEventKind::Error, e));
    }
}

fn execute_inner(con: &mut SyncConnection, inner: &Arc<Inner>, cmd: Command) -> Result<(), String> {
    match cmd {
        Command::InputMuted(muted) => {
            let mut part = client_update();
            part.input_muted = Some(muted);
            send(con, c2s::OutClientUpdateMessage::new(&mut once(part)))
        }
        Command::OutputMuted(muted) => {
            let mut part = client_update();
            part.output_muted = Some(muted);
            send(con, c2s::OutClientUpdateMessage::new(&mut once(part)))
        }
        Command::Away(away) => {
            let mut part = client_update();
            part.is_away = Some(away);
            send(con, c2s::OutClientUpdateMessage::new(&mut once(part)))
        }
        Command::Nickname(nickname) => {
            let mut part = client_update();
            part.name = Some(nickname.into());
            send(con, c2s::OutClientUpdateMessage::new(&mut once(part)))
        }
        Command::ClientDescription { id, description } => {
            // The description is changed with `clientedit`, not `clientupdate`.
            // id 0 targets our own client, anything else the given client id.
            let client_id = if id == 0 {
                own_client(con)?
            } else {
                ClientId(id as u16)
            };
            let part = c2s::OutClientEditPart {
                client_id,
                description: Some(description.into()),
                talk_power_granted: None,
            };
            send(con, c2s::OutClientEditMessage::new(&mut once(part)))
        }
        Command::EnterChannel { id, password } => {
            let client_id = own_client(con)?;
            let part = c2s::OutClientMovePart {
                client_id,
                channel_id: id,
                channel_password: password.map(Into::into),
            };
            send(con, c2s::OutClientMoveMessage::new(&mut once(part)))
        }
        Command::CreateChannel { name, parent } => {
            let cmd = {
                let state = get_state(con)?;
                state
                    .server
                    .add_channel(data::ChannelOptions::new(&name).parent_id(parent))
            };
            send(con, cmd)
        }
        Command::EditChannel {
            id,
            name,
            topic,
            password,
        } => {
            let mut part = channel_edit(id);
            part.name = name.map(Into::into);
            part.topic = topic.map(Into::into);
            match password {
                // NULL = leave unchanged.
                None => {}
                // Empty string = clear the password.
                Some(pw) if pw.is_empty() => {
                    part.has_password = Some(false);
                    part.password = Some(String::new().into());
                }
                Some(pw) => {
                    part.has_password = Some(true);
                    part.password = Some(pw.into());
                }
            }
            send(con, c2s::OutChannelEditMessage::new(&mut once(part)))
        }
        Command::DeleteChannel(id) => {
            // Never force-delete channels.
            let part = c2s::OutChannelDeletePart {
                channel_id: id,
                force: false,
            };
            send(con, c2s::OutChannelDeleteMessage::new(&mut once(part)))
        }
        Command::ChannelMessage(text) => {
            let cmd = { get_state(con)?.send_message(MessageTarget::Channel, &text) };
            send(con, cmd)
        }
        Command::PrivateMessage { id, text } => {
            let cmd = { get_state(con)?.send_message(MessageTarget::Client(id), &text) };
            send(con, cmd)
        }
        Command::Poke { id, message } => {
            let cmd = { get_state(con)?.send_message(MessageTarget::Poke(id), &message) };
            send(con, cmd)
        }
        Command::SendAudio(packet) => {
            // Handled by the caller (`run_connection`) so that audio packets
            // never surface as user commands/errors; unreachable here.
            let _ = packet;
            Ok(())
        }
        Command::KickUser { id, reason } => {
            // reasonid 5 = kick from server.
            let part = c2s::OutClientKickPart {
                client_id: id,
                reason: Reason::KickServer,
                reason_message: Some(reason.into()),
            };
            send(con, c2s::OutClientKickMessage::new(&mut once(part)))
        }
        Command::BanUser { id, reason } => {
            // No `time` = permanent ban.
            let part = c2s::OutBanClientPart {
                client_id: id,
                time: None,
                ban_reason: Some(reason.into()),
            };
            send(con, c2s::OutBanClientMessage::new(&mut once(part)))
        }
        Command::SetUserServerGroup { id, group, add } => {
            let db_id = client_db_id(con, id)?;
            if add {
                let part = c2s::OutServerGroupAddClientPart {
                    server_group_id: group,
                    client_db_id: db_id,
                };
                send(
                    con,
                    c2s::OutServerGroupAddClientMessage::new(&mut once(part)),
                )
            } else {
                let part = c2s::OutServerGroupDelClientPart {
                    server_group_id: group,
                    client_db_id: db_id,
                };
                send(
                    con,
                    c2s::OutServerGroupDelClientMessage::new(&mut once(part)),
                )
            }
        }
        Command::SetUserChannelGroup { id, group } => {
            let (db_id, channel_id) = {
                let state = get_state(con)?;
                let client = state
                    .clients
                    .get(&id)
                    .ok_or_else(|| "unknown client id".to_owned())?;
                (client.database_id, client.channel)
            };
            let part = c2s::OutSetClientChannelGroupPart {
                channel_group: group,
                channel_id,
                client_db_id: db_id,
            };
            send(
                con,
                c2s::OutSetClientChannelGroupMessage::new(&mut once(part)),
            )
        }
        Command::RequestPermissions { id } => {
            let db_id = client_db_id(con, id)?;
            // Record the client id before sending so a fast answer finds it.
            inner.pending_perms.lock().unwrap().insert(db_id, id);
            let mut cmd = c2s::OutClientPermListRequestMessage::new(&mut once(
                c2s::OutClientPermListRequestPart {
                    client_db_id: db_id,
                },
            ));
            cmd.write_arg("-permsid", &"");
            send(con, cmd)
        }
        Command::Disconnect => {
            // Handled by the connection task itself.
            Ok(())
        }
    }
}

fn client_db_id(con: &SyncConnection, id: ClientId) -> Result<tsclientlib::ClientDbId, String> {
    get_state(con)?
        .clients
        .get(&id)
        .map(|client| client.database_id)
        .ok_or_else(|| "unknown client id".to_owned())
}

fn send(con: &mut SyncConnection, cmd: impl OutCommandExt) -> Result<(), String> {
    cmd.send(con).map_err(|e| e.to_string())
}

fn get_state(con: &SyncConnection) -> Result<&data::Connection, String> {
    con.get_state().map_err(|e| e.to_string())
}

fn own_client(con: &SyncConnection) -> Result<ClientId, String> {
    Ok(get_state(con)?.own_client)
}

/// An empty `clientupdate` part; set the fields you want to change.
fn client_update() -> c2s::OutClientUpdatePart<'static> {
    c2s::OutClientUpdatePart {
        name: None,
        input_muted: None,
        output_muted: None,
        is_away: None,
        away_message: None,
        input_hardware_enabled: None,
        output_hardware_enabled: None,
        is_channel_commander: None,
        avatar_hash: None,
        phonetic_name: None,
        talk_power_request: None,
        talk_power_request_message: None,
        is_recording: None,
        badges: None,
    }
}

/// An empty `channeledit` part; set the fields you want to change.
fn channel_edit(id: ChannelId) -> c2s::OutChannelEditPart<'static> {
    c2s::OutChannelEditPart {
        channel_id: id,
        order: None,
        name: None,
        topic: None,
        is_default: None,
        has_password: None,
        password: None,
        is_permanent: None,
        is_semi_permanent: None,
        codec: None,
        codec_quality: None,
        needed_talk_power: None,
        max_clients: None,
        max_family_clients: None,
        codec_latency_factor: None,
        is_unencrypted: None,
        delete_delay: None,
        is_max_clients_unlimited: None,
        is_max_family_clients_unlimited: None,
        inherits_max_family_clients: None,
        phonetic_name: None,
        description: None,
    }
}
