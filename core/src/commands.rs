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
use tsclientlib::{data, ChannelId, ClientId, MessageTarget, OutCommandExt, Reason};

use crate::events::PreparedEvent;
use crate::{Inner, TsEventKind};

/// One action requested by the UI.
#[derive(Debug)]
pub(crate) enum Command {
    InputMuted(bool),
    OutputMuted(bool),
    Away(bool),
    Nickname(String),
    ClientDescription(String),
    EnterChannel(ChannelId),
    CreateChannel { name: String, parent: ChannelId },
    EditChannel { id: ChannelId, name: String },
    DeleteChannel(ChannelId),
    ChannelMessage(String),
    PrivateMessage { id: ClientId, text: String },
    Poke { id: ClientId, message: String },
    /// Local per-user playback volume, not implementable before the audio
    /// stage exists.
    SetUserVolume(ClientId),
    /// Local mute of another user, same situation as `SetUserVolume`.
    MuteUser { id: ClientId, muted: bool },
    KickUser { id: ClientId, reason: String },
    BanUser { id: ClientId, reason: String },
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
    if let Err(e) = execute_inner(con, cmd) {
        tracing::warn!("Command failed: {e}");
        inner.set_last_error(&e);
        inner.dispatch(PreparedEvent::text(TsEventKind::Error, e));
    }
}

fn execute_inner(con: &mut SyncConnection, cmd: Command) -> Result<(), String> {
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
        Command::ClientDescription(description) => {
            // The description is changed with `clientedit`, not `clientupdate`.
            let client_id = own_client(con)?;
            let part = c2s::OutClientEditPart {
                client_id,
                description: Some(description.into()),
                talk_power_granted: None,
            };
            send(con, c2s::OutClientEditMessage::new(&mut once(part)))
        }
        Command::EnterChannel(channel_id) => {
            let client_id = own_client(con)?;
            let part =
                c2s::OutClientMovePart { client_id, channel_id, channel_password: None };
            send(con, c2s::OutClientMoveMessage::new(&mut once(part)))
        }
        Command::CreateChannel { name, parent } => {
            let cmd = {
                let state = get_state(con)?;
                state.server.add_channel(data::ChannelOptions::new(&name).parent_id(parent))
            };
            send(con, cmd)
        }
        Command::EditChannel { id, name } => {
            let mut part = channel_edit(id);
            part.name = Some(name.into());
            send(con, c2s::OutChannelEditMessage::new(&mut once(part)))
        }
        Command::DeleteChannel(id) => {
            // Never force-delete channels.
            let part = c2s::OutChannelDeletePart { channel_id: id, force: false };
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
        Command::SetUserVolume(id) => Err(not_implemented(
            &format!("set_user_volume(id={})", id.0),
            "needs the audio output stage (local only, no protocol support)",
        )),
        Command::MuteUser { id, muted } => Err(not_implemented(
            &format!("mute_user(id={}, muted={muted})", id.0),
            "tsclientlib does not implement the client-side `clientmute` command yet; \
             the mute list must be applied by the audio stage",
        )),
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
            let part =
                c2s::OutBanClientPart { client_id: id, time: None, ban_reason: Some(reason.into()) };
            send(con, c2s::OutBanClientMessage::new(&mut once(part)))
        }
        Command::Disconnect => {
            // Handled by the connection task itself.
            Ok(())
        }
    }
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

/// Report an unimplemented command. The message mentions what is missing so
/// the gap can be tracked (see README "API gaps").
fn not_implemented(name: &str, why: &str) -> String {
    format!("{name} is not implemented yet: {why}")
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
