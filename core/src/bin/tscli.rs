//! tscli — a dependency-free (of the UI) command line test client for the
//! tomospeak core protocol layer.
//!
//! Usage:
//! ```text
//! tscli --addr host[:port] --nick <nickname> [--password <pw>]
//! ```
//!
//! After connecting, every core event is printed to stdout. Commands can be
//! typed on stdin:
//!
//! ```text
//! poke <client_id>        poke a user
//! msg <text>              send a message to the current channel
//! pm <client_id> <text>   send a private message
//! nick <new nickname>     change your nickname
//! enter <channel_id>      move into a channel
//! create <name>           create a channel in the root
//! mute / unmute           toggle your own input mute
//! away / back             set away state
//! gate <db>               capture gate threshold in dBFS (e.g. -50 = always open)
//! whisper <clid>...       whisper to clients (whisperchan for channels)
//! whisperoff              disable whisper (normal channel voice)
//! quit                    disconnect and exit
//! help                    list commands
//! ```

use std::ffi::CString;
use std::ptr;

use tomospeak_core::{TsEvent, TsEventKind};

/// Print a single event to stdout, in a stable, greppable format.
fn print_event(event: &TsEvent) {
    let text = |ptr: *const std::ffi::c_char| -> &'static str { event_text(ptr) };
    match event.kind {
        TsEventKind::Connected => println!("== Connected: {}", text(event.text)),
        TsEventKind::ConnectFailed => println!("== ConnectFailed: {}", text(event.text)),
        TsEventKind::Disconnected => println!("== Disconnected: {}", text(event.text)),
        TsEventKind::ServerUpdated => println!("== ServerUpdated: {}", text(event.text)),
        TsEventKind::ChannelListUpdated => {
            println!("== ChannelListUpdated ({} channels)", event.channel_count);
            for i in 0..event.channel_count as usize {
                let ch = unsafe { *event.channels.add(i) };
                println!(
                    "   channel id={} parent={} order={} users={} pwd={} name={}",
                    ch.id,
                    ch.parent_id,
                    ch.order,
                    ch.user_count,
                    ch.has_password,
                    text(ch.name),
                );
            }
        }
        TsEventKind::UserListUpdated => {
            println!("== UserListUpdated ({} users)", event.user_count);
            for i in 0..event.user_count as usize {
                let u = unsafe { *event.users.add(i) };
                println!(
                    "   user id={} channel={} nick={} in_muted={} out_muted={} away={} talking={} whispering={}",
                    u.id,
                    u.channel_id,
                    text(u.nickname),
                    u.input_muted,
                    u.output_muted,
                    u.away,
                    u.talking,
                    u.whispering,
                );
            }
        }
        TsEventKind::UserUpdated => {
            if event.user_count > 0 {
                let u = unsafe { *event.users };
                println!(
                    "== UserUpdated id={}: channel={} nick={} in_muted={} out_muted={} away={} \
                     talking={} whispering={}",
                    event.target_id,
                    u.channel_id,
                    text(u.nickname),
                    u.input_muted,
                    u.output_muted,
                    u.away,
                    u.talking,
                    u.whispering,
                );
            } else {
                println!("== UserUpdated id={}", event.target_id);
            }
        }
        TsEventKind::UserLeft => println!("== UserLeft id={}", event.target_id),
        TsEventKind::MessageReceived => {
            println!(
                "== MessageReceived from {}: {}",
                event.target_id,
                text(event.text)
            )
        }
        TsEventKind::PokeReceived => {
            println!(
                "== PokeReceived from {}: {}",
                event.target_id,
                text(event.text)
            )
        }
        TsEventKind::MicLevel => println!("== MicLevel: {}", event.level),
        TsEventKind::Error => println!("== Error: {}", text(event.text)),
        TsEventKind::UserGroups => {
            println!("== UserGroups id={}:", event.target_id);
            for line in text(event.text).lines() {
                println!("   {line}");
            }
        }
        TsEventKind::UserPermissions => {
            println!("== UserPermissions id={}:", event.target_id);
            for line in text(event.text).lines() {
                println!("   {line}");
            }
        }
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

/// Read a `const char*` from an event into a Rust string.
fn event_text<'a>(ptr: *const std::ffi::c_char) -> &'a str {
    if ptr.is_null() {
        ""
    } else {
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_str()
            .unwrap_or("<invalid utf8>")
    }
}

/// Copy a `const char*` returned by the core into an owned string.
fn c_string(ptr: *const std::ffi::c_char) -> String {
    if ptr.is_null() {
        "<null>".to_owned()
    } else {
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn help() {
    println!("commands: poke <id> | msg <text> | pm <id> <text> | nick <name> | enter <id> [password] | create <name> | delete <id> | desc <clid> <text> | mute | unmute | away | back | volume <id> <db> | muteuser <id> | kick <id> [reason] | groups | usergroups <clid> | setsg <clid> <sgid> <add|del> | setcg <clid> <cgid> | perms <clid> | dsp <noise|transient|echo> <on|off> | duck <db> | gate <db> | whisper <clid>... | whisperchan <chanid>... | whisperoff | notify <event> | notifyvol <0..1> | identities | mkidentity <name> | delidentity <name> | selidentity <name> | uid <name> | quit | help");
}

struct Args {
    addr: String,
    nick: String,
    password: Option<String>,
    log_commands: bool,
    /// Open the core, print the audio device lists and MicLevel events for a
    /// while, then exit — no connection needed.
    audio_probe: bool,
    /// Override the identity storage directory (temp dirs for tests).
    identity_dir: Option<String>,
    /// TeamSpeak soundpack folder for `notify <event>`.
    notify_dir: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let env_nonempty = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
    let mut args = Args {
        addr: env_nonempty("TOMOSPEAK_TEST_ADDR").unwrap_or_default(),
        nick: env_nonempty("TOMOSPEAK_TEST_NICK").unwrap_or_else(|| "tscli".to_owned()),
        password: env_nonempty("TOMOSPEAK_TEST_PASSWORD"),
        log_commands: false,
        audio_probe: false,
        identity_dir: None,
        notify_dir: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--addr" => {
                args.addr = it.next().ok_or("--addr needs a value")?;
            }
            "--nick" => {
                args.nick = it.next().ok_or("--nick needs a value")?;
            }
            "--password" => {
                args.password = Some(it.next().ok_or("--password needs a value")?);
            }
            "--log-commands" => {
                args.log_commands = true;
            }
            "--audio-probe" => {
                args.audio_probe = true;
            }
            "--identity-dir" => {
                args.identity_dir = Some(it.next().ok_or("--identity-dir needs a value")?);
            }
            "--notify-dir" => {
                args.notify_dir = Some(it.next().ok_or("--notify-dir needs a value")?);
            }
            "--help" | "-h" => return Err(String::new()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(args)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!(
                "usage: tscli --addr host[:port] [--nick xxx] [--password xxx] \
                 [--identity-dir dir] [--notify-dir dir] [--log-commands] [--audio-probe]"
            );
            std::process::exit(if e.is_empty() { 0 } else { 1 });
        }
    };

    // Log setup is the binary's job, the library only uses tracing macros.
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_owned());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .init();

    if args.audio_probe {
        audio_probe();
        return;
    }

    // Keep the default identity store away from the real user config when a
    // test directory is requested (ts_core_create loads the default first).
    if let Some(dir) = &args.identity_dir {
        std::env::set_var("XDG_CONFIG_HOME", dir);
    }
    let core = unsafe { tomospeak_core::ts_core_create(print_event_wrapper, ptr::null_mut()) };
    if core.is_null() {
        eprintln!("failed to create core");
        std::process::exit(1);
    }
    if let Some(dir) = &args.identity_dir {
        let dir = cstr(dir);
        unsafe {
            tomospeak_core::ts_identity_set_dir(core, dir.as_ptr());
        }
    }
    if let Some(dir) = &args.notify_dir {
        let dir = cstr(dir);
        unsafe {
            tomospeak_core::ts_set_notification_dir(core, dir.as_ptr());
        }
    }

    if !args.addr.is_empty() {
        // `--log-commands` is forwarded to the core via the env knob it reads.
        if args.log_commands {
            std::env::set_var("TS_TOMOSPEAK_LOG_COMMANDS", "1");
        }
        let addr = cstr(&args.addr);
        let nick = cstr(&args.nick);
        let password = args.password.as_deref().map(cstr);
        let res = unsafe {
            tomospeak_core::ts_connect(
                core,
                addr.as_ptr(),
                nick.as_ptr(),
                password.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            )
        };
        if res != 0 {
            let err = unsafe { tomospeak_core::ts_last_error(core) };
            let msg = if err.is_null() {
                "(no message)".to_owned()
            } else {
                unsafe { std::ffi::CStr::from_ptr(err) }
                    .to_string_lossy()
                    .into_owned()
            };
            eprintln!("connect failed: {msg}");
            unsafe { tomospeak_core::ts_core_destroy(core) };
            std::process::exit(1);
        }
        help();
        println!("waiting for events… (type `help` for commands)");
    } else {
        help();
        println!("offline mode (no --addr): identity commands available");
    }

    // Read stdin commands on a tokio runtime of our own (the core has its
    // internal runtime for the connection).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(read_commands(core));

    println!("shutting down…");
    std::thread::sleep(std::time::Duration::from_millis(300));
    unsafe { tomospeak_core::ts_core_destroy(core) };
}

// ---------------------------------------------------------------------------
// --audio-probe: device enumeration + mic meter without any connection
// ---------------------------------------------------------------------------

/// State tracked by the probe callback (lives on the stack of `audio_probe`).
#[derive(Default)]
struct ProbeState {
    mic_events: u64,
    max_level: f32,
}

/// The probe callback: print MicLevel events compactly, track the max.
unsafe extern "C" fn probe_cb(event: *const TsEvent, userdata: *mut std::ffi::c_void) {
    let Some(ev) = event.as_ref() else { return };
    let state = userdata as *mut ProbeState;
    match ev.kind {
        TsEventKind::MicLevel => {
            if let Some(state) = state.as_mut() {
                state.mic_events += 1;
                state.max_level = state.max_level.max(ev.level);
                println!("== MicLevel: {:.3}", ev.level);
            }
        }
        TsEventKind::Error => println!("== Error: {}", event_text(ev.text)),
        other => println!("== {other:?} (unexpected during probe)"),
    }
}

fn audio_probe() {
    let mut state = ProbeState::default();
    let core = unsafe {
        tomospeak_core::ts_core_create(
            probe_cb,
            &mut state as *mut ProbeState as *mut std::ffi::c_void,
        )
    };
    if core.is_null() {
        eprintln!("failed to create core");
        std::process::exit(1);
    }

    let list = |ptr: *const std::ffi::c_char| -> String {
        if ptr.is_null() {
            "<null>".to_owned()
        } else {
            unsafe { std::ffi::CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    };

    let inputs = list(unsafe { tomospeak_core::ts_audio_input_devices(core) });
    let outputs = list(unsafe { tomospeak_core::ts_audio_output_devices(core) });
    println!("input devices (default first):");
    if inputs.is_empty() {
        println!("  <none>");
    } else {
        for d in inputs.lines() {
            println!("  {d}");
        }
    }
    println!("output devices (default first):");
    if outputs.is_empty() {
        println!("  <none>");
    } else {
        for d in outputs.lines() {
            println!("  {d}");
        }
    }

    println!("listening to the mic meter for ~2 s (levels may be silence)…");
    std::thread::sleep(std::time::Duration::from_millis(2000));

    unsafe { tomospeak_core::ts_core_destroy(core) };
    println!(
        "probe done: {} MicLevel events, max level {:.3}",
        state.mic_events, state.max_level
    );
}

/// The C callback, forwarded to the pretty printer.
unsafe extern "C" fn print_event_wrapper(event: *const TsEvent, _userdata: *mut std::ffi::c_void) {
    if let Some(ev) = event.as_ref() {
        print_event(ev);
    }
}

async fn read_commands(core: *mut tomospeak_core::TsCore) {
    use tokio::io::AsyncBufReadExt;

    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                let line = line.trim().to_owned();
                if line.is_empty() {
                    continue;
                }
                if !handle_line(core, &line) {
                    break;
                }
            }
            Ok(None) => {
                // stdin closed (e.g. Ctrl-D): disconnect and leave
                unsafe { tomospeak_core::ts_disconnect(core) };
                break;
            }
            Err(e) => {
                eprintln!("stdin read error: {e}");
                break;
            }
        }
    }
}

/// Handle one user command. Returns false when the program should exit.
fn handle_line(core: *mut tomospeak_core::TsCore, line: &str) -> bool {
    let mut parts = line.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    match cmd {
        "quit" | "exit" => {
            unsafe { tomospeak_core::ts_disconnect(core) };
            false
        }
        "help" => {
            help();
            true
        }
        "poke" => match rest.parse::<u64>() {
            Ok(id) => {
                check(core, unsafe { tomospeak_core::ts_poke(core, id) }, "poke");
                true
            }
            Err(_) => {
                eprintln!("usage: poke <client_id>");
                true
            }
        },
        "msg" => {
            if rest.is_empty() {
                eprintln!("usage: msg <text>");
            } else {
                let text = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_send_channel_message(core, text.as_ptr()) },
                    "msg",
                );
            }
            true
        }
        "pm" => {
            let mut it = rest.splitn(2, char::is_whitespace);
            let id = it.next().and_then(|s| s.parse::<u64>().ok());
            let text = it.next().unwrap_or("");
            match (id, text.is_empty()) {
                (Some(id), false) => {
                    let text = cstr(text);
                    check(
                        core,
                        unsafe { tomospeak_core::ts_send_private_message(core, id, text.as_ptr()) },
                        "pm",
                    );
                }
                _ => eprintln!("usage: pm <client_id> <text>"),
            }
            true
        }
        "nick" => {
            if rest.is_empty() {
                eprintln!("usage: nick <name>");
            } else {
                let nick = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_set_nickname(core, nick.as_ptr()) },
                    "nick",
                );
            }
            true
        }
        "enter" => {
            let mut it = rest.splitn(2, char::is_whitespace);
            let id = it.next().and_then(|s| s.parse::<u64>().ok());
            let password = it.next().map(str::trim).filter(|p| !p.is_empty());
            match id {
                Some(id) => {
                    let pw = password.map(cstr);
                    check(
                        core,
                        unsafe {
                            tomospeak_core::ts_enter_channel(
                                core,
                                id,
                                pw.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
                            )
                        },
                        "enter",
                    );
                }
                None => eprintln!("usage: enter <channel_id> [password]"),
            }
            true
        }
        "create" => {
            if rest.is_empty() {
                eprintln!("usage: create <name>");
            } else {
                let name = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_create_channel(core, name.as_ptr(), 0) },
                    "create",
                );
            }
            true
        }
        "delete" => match rest.parse::<u64>() {
            Ok(id) => {
                check(
                    core,
                    unsafe { tomospeak_core::ts_delete_channel(core, id) },
                    "delete",
                );
                true
            }
            Err(_) => {
                eprintln!("usage: delete <channel_id>");
                true
            }
        },
        "mute" => {
            unsafe { tomospeak_core::ts_set_input_mute(core, true) };
            true
        }
        "unmute" => {
            unsafe { tomospeak_core::ts_set_input_mute(core, false) };
            true
        }
        "away" => {
            unsafe { tomospeak_core::ts_set_away(core, true) };
            true
        }
        "back" => {
            unsafe { tomospeak_core::ts_set_away(core, false) };
            true
        }
        "volume" => {
            let mut it = rest.splitn(2, char::is_whitespace);
            let id = it.next().and_then(|s| s.parse::<u64>().ok());
            let db = it.next().and_then(|s| s.parse::<f32>().ok());
            match (id, db) {
                (Some(id), Some(db)) => {
                    check(
                        core,
                        unsafe { tomospeak_core::ts_set_user_volume(core, id, db) },
                        "volume",
                    );
                }
                _ => eprintln!("usage: volume <client_id> <db>"),
            }
            true
        }
        "muteuser" => {
            let id = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok());
            match id {
                Some(id) => {
                    check(
                        core,
                        unsafe { tomospeak_core::ts_mute_user(core, id, true) },
                        "muteuser",
                    );
                }
                None => eprintln!("usage: muteuser <client_id>"),
            }
            true
        }
        "kick" => {
            let mut it = rest.splitn(2, char::is_whitespace);
            let id = it.next().and_then(|s| s.parse::<u64>().ok());
            let reason = it.next().unwrap_or("kicked by tscli");
            match id {
                Some(id) => {
                    let reason = cstr(reason);
                    check(
                        core,
                        unsafe { tomospeak_core::ts_kick_user(core, id, reason.as_ptr()) },
                        "kick",
                    );
                }
                None => eprintln!("usage: kick <client_id> [reason]"),
            }
            true
        }
        "groups" => {
            let sg = c_string(unsafe { tomospeak_core::ts_server_groups(core) });
            let cg = c_string(unsafe { tomospeak_core::ts_channel_groups(core) });
            println!("server groups:");
            for line in sg.lines() {
                println!("  {line}");
            }
            println!("channel groups:");
            for line in cg.lines() {
                println!("  {line}");
            }
            true
        }
        "usergroups" => match rest.parse::<u64>() {
            Ok(id) => {
                let sg = c_string(unsafe { tomospeak_core::ts_user_server_groups(core, id) });
                let cg = c_string(unsafe { tomospeak_core::ts_user_channel_group(core, id) });
                println!("server groups of {id}:");
                for line in sg.lines() {
                    println!("  {line}");
                }
                println!("channel group of {id}: {cg}");
                true
            }
            Err(_) => {
                eprintln!("usage: usergroups <client_id>");
                true
            }
        },
        "setsg" => {
            let mut it = rest.split_whitespace();
            let clid = it.next().and_then(|s| s.parse::<u64>().ok());
            let sgid = it.next().and_then(|s| s.parse::<u64>().ok());
            let mode = it.next();
            let add = match mode {
                Some("add") => Some(true),
                Some("del") => Some(false),
                _ => None,
            };
            match (clid, sgid, add, it.next()) {
                (Some(clid), Some(sgid), Some(add), None) => {
                    check(
                        core,
                        unsafe { tomospeak_core::ts_set_user_server_group(core, clid, sgid, add) },
                        "setsg",
                    );
                }
                _ => eprintln!("usage: setsg <client_id> <server_group_id> <add|del>"),
            }
            true
        }
        "setcg" => {
            let mut it = rest.split_whitespace();
            let clid = it.next().and_then(|s| s.parse::<u64>().ok());
            let cgid = it.next().and_then(|s| s.parse::<u64>().ok());
            match (clid, cgid, it.next()) {
                (Some(clid), Some(cgid), None) => {
                    check(
                        core,
                        unsafe { tomospeak_core::ts_set_user_channel_group(core, clid, cgid) },
                        "setcg",
                    );
                }
                _ => eprintln!("usage: setcg <client_id> <channel_group_id>"),
            }
            true
        }
        "perms" => match rest.parse::<u64>() {
            Ok(id) => {
                check(
                    core,
                    unsafe { tomospeak_core::ts_request_user_permissions(core, id) },
                    "perms",
                );
                true
            }
            Err(_) => {
                eprintln!("usage: perms <client_id>");
                true
            }
        },
        "desc" => {
            let mut it = rest.splitn(2, char::is_whitespace);
            let clid = it.next().and_then(|s| s.parse::<u64>().ok());
            match clid {
                Some(clid) => {
                    let text = it.next().unwrap_or("").trim_start();
                    let text = cstr(text);
                    check(
                        core,
                        unsafe {
                            tomospeak_core::ts_set_client_description(core, clid, text.as_ptr())
                        },
                        "desc",
                    );
                }
                None => eprintln!("usage: desc <client_id> <text>"),
            }
            true
        }
        "dsp" => {
            let mut it = rest.split_whitespace();
            let kind = it.next();
            let mode = it.next();
            let enabled = match mode {
                Some("on") => Some(true),
                Some("off") => Some(false),
                _ => None,
            };
            match (kind, enabled, it.next()) {
                (Some("noise"), Some(on), None) => {
                    unsafe { tomospeak_core::ts_set_noise_reduction(core, on) };
                }
                (Some("transient"), Some(on), None) => {
                    unsafe { tomospeak_core::ts_set_transient_suppression(core, on) };
                }
                (Some("echo"), Some(on), None) => {
                    unsafe { tomospeak_core::ts_set_echo_cancellation(core, on) };
                }
                _ => eprintln!("usage: dsp <noise|transient|echo> <on|off>"),
            }
            true
        }
        "gate" => {
            match rest.parse::<f32>() {
                Ok(db) => unsafe { tomospeak_core::ts_set_gate_threshold_db(core, db) },
                _ => eprintln!("usage: gate <db>"),
            }
            true
        }
        "whisper" | "whisperchan" => {
            let ids: Option<Vec<u64>> = rest
                .split_whitespace()
                .map(|s| s.parse::<u64>().ok())
                .collect();
            match ids {
                Some(ids) if !ids.is_empty() => {
                    let (clients, ccount, channels, chcount) = if cmd == "whisper" {
                        (ids.as_ptr(), ids.len() as u32, ptr::null(), 0)
                    } else {
                        (ptr::null(), 0, ids.as_ptr(), ids.len() as u32)
                    };
                    check(
                        core,
                        unsafe {
                            tomospeak_core::ts_set_whisper_targets(
                                core, clients, ccount, channels, chcount,
                            )
                        },
                        "whisper",
                    );
                }
                _ => eprintln!("usage: {cmd} <id> [id ...]"),
            }
            true
        }
        "whisperoff" => {
            check(
                core,
                unsafe {
                    tomospeak_core::ts_set_whisper_targets(core, ptr::null(), 0, ptr::null(), 0)
                },
                "whisperoff",
            );
            true
        }
        "duck" => {
            match rest.parse::<f32>() {
                Ok(db) if (0.0..=40.0).contains(&db) => {
                    unsafe { tomospeak_core::ts_set_playback_duck_db(core, db) };
                }
                _ => eprintln!("usage: duck <db>  (0..40, 0 = off)"),
            }
            true
        }
        "notify" => {
            if rest.is_empty() {
                eprintln!("usage: notify <event>  (event without .wav extension)");
            } else {
                let event = cstr(rest);
                unsafe { tomospeak_core::ts_play_notification(core, event.as_ptr()) };
            }
            true
        }
        "notifyvol" => {
            match rest.parse::<f32>() {
                Ok(volume) if (0.0..=1.0).contains(&volume) => {
                    unsafe { tomospeak_core::ts_set_notification_volume(core, volume) };
                }
                _ => eprintln!("usage: notifyvol <0..1>"),
            }
            true
        }
        "identities" => {
            let active = c_string(unsafe { tomospeak_core::ts_identity_active(core) });
            let ids = c_string(unsafe { tomospeak_core::ts_identities(core) });
            println!("identities (active: {active}):");
            for line in ids.lines() {
                println!("  {line}");
            }
            true
        }
        "mkidentity" => {
            if rest.is_empty() {
                eprintln!("usage: mkidentity <name>");
            } else {
                let name = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_identity_create(core, name.as_ptr()) },
                    "mkidentity",
                );
            }
            true
        }
        "delidentity" => {
            if rest.is_empty() {
                eprintln!("usage: delidentity <name>");
            } else {
                let name = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_identity_delete(core, name.as_ptr()) },
                    "delidentity",
                );
            }
            true
        }
        "selidentity" => {
            if rest.is_empty() {
                eprintln!("usage: selidentity <name>");
            } else {
                let name = cstr(rest);
                check(
                    core,
                    unsafe { tomospeak_core::ts_identity_select(core, name.as_ptr()) },
                    "selidentity",
                );
            }
            true
        }
        "uid" => {
            if rest.is_empty() {
                eprintln!("usage: uid <name>");
            } else {
                let name = cstr(rest);
                let uid = c_string(unsafe { tomospeak_core::ts_identity_uid(core, name.as_ptr()) });
                println!("{rest}: {uid}");
            }
            true
        }
        other => {
            eprintln!("unknown command {other:?}");
            help();
            true
        }
    }
}

/// Report a failing command via `ts_last_error`.
fn check(core: *mut tomospeak_core::TsCore, res: i32, what: &str) {
    if res != 0 {
        let err = unsafe { tomospeak_core::ts_last_error(core) };
        let msg = if err.is_null() {
            "(no message)".to_owned()
        } else {
            unsafe { std::ffi::CStr::from_ptr(err) }
                .to_string_lossy()
                .into_owned()
        };
        eprintln!("{what} failed (code {res}): {msg}");
    }
}
