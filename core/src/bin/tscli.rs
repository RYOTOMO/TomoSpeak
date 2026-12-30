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
//! quit                    disconnect and exit
//! help                    list commands
//! ```

use std::ffi::CString;
use std::ptr;

use tomospeak_core::{TsEvent, TsEventKind};

/// Print a single event to stdout, in a stable, greppable format.
fn print_event(event: &TsEvent) {
    let text = |ptr: *const std::ffi::c_char| -> &'static str {
        if ptr.is_null() {
            ""
        } else {
            unsafe { std::ffi::CStr::from_ptr(ptr) }.to_str().unwrap_or("<invalid utf8>")
        }
    };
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
                    "   user id={} channel={} nick={} in_muted={} out_muted={} away={} talking={}",
                    u.id,
                    u.channel_id,
                    text(u.nickname),
                    u.input_muted,
                    u.output_muted,
                    u.away,
                    u.talking,
                );
            }
        }
        TsEventKind::UserUpdated => {
            if event.user_count > 0 {
                let u = unsafe { *event.users };
                println!(
                    "== UserUpdated id={}: channel={} nick={} in_muted={} out_muted={} away={} \
                     talking={}",
                    event.target_id,
                    u.channel_id,
                    text(u.nickname),
                    u.input_muted,
                    u.output_muted,
                    u.away,
                    u.talking,
                );
            } else {
                println!("== UserUpdated id={}", event.target_id);
            }
        }
        TsEventKind::UserLeft => println!("== UserLeft id={}", event.target_id),
        TsEventKind::MessageReceived => {
            println!("== MessageReceived from {}: {}", event.target_id, text(event.text))
        }
        TsEventKind::PokeReceived => {
            println!("== PokeReceived from {}: {}", event.target_id, text(event.text))
        }
        TsEventKind::MicLevel => println!("== MicLevel: {}", event.level),
        TsEventKind::Error => println!("== Error: {}", text(event.text)),
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn help() {
    println!("commands: poke <id> | msg <text> | pm <id> <text> | nick <name> | enter <id> | create <name> | delete <id> | mute | unmute | away | back | kick <id> [reason] | quit | help");
}

struct Args {
    addr: String,
    nick: String,
    password: Option<String>,
    log_commands: bool,
}

fn parse_args() -> Result<Args, String> {
    let env_nonempty = |key: &str| {
        std::env::var(key)
            .ok()
            .filter(|v| !v.is_empty())
    };
    let mut args = Args {
        addr: env_nonempty("TOMOSPEAK_TEST_ADDR").unwrap_or_default(),
        nick: env_nonempty("TOMOSPEAK_TEST_NICK").unwrap_or_else(|| "tscli".to_owned()),
        password: env_nonempty("TOMOSPEAK_TEST_PASSWORD"),
        log_commands: false,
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
            "--help" | "-h" => return Err(String::new()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if args.addr.is_empty() {
        return Err("missing --addr host[:port] (or TOMOSPEAK_TEST_ADDR)".to_owned());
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
            eprintln!("usage: tscli --addr host[:port] [--nick xxx] [--password xxx]");
            std::process::exit(if e.is_empty() { 0 } else { 1 });
        }
    };

    // Log setup is the binary's job, the library only uses tracing macros.
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_owned());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .init();

    let core = unsafe { tomospeak_core::ts_core_create(print_event_wrapper, ptr::null_mut()) };
    if core.is_null() {
        eprintln!("failed to create core");
        std::process::exit(1);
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
            unsafe { std::ffi::CStr::from_ptr(err) }.to_string_lossy().into_owned()
        };
        eprintln!("connect failed: {msg}");
        unsafe { tomospeak_core::ts_core_destroy(core) };
        std::process::exit(1);
    }

    help();
    println!("waiting for events… (type `help` for commands)");

    // Read stdin commands on a tokio runtime of our own (the core has its
    // internal runtime for the connection).
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(read_commands(core));

    println!("shutting down…");
    std::thread::sleep(std::time::Duration::from_millis(300));
    unsafe { tomospeak_core::ts_core_destroy(core) };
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
                        unsafe {
                            tomospeak_core::ts_send_private_message(core, id, text.as_ptr())
                        },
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
                check(core, unsafe { tomospeak_core::ts_set_nickname(core, nick.as_ptr()) }, "nick");
            }
            true
        }
        "enter" => match rest.parse::<u64>() {
            Ok(id) => {
                check(core, unsafe { tomospeak_core::ts_enter_channel(core, id) }, "enter");
                true
            }
            Err(_) => {
                eprintln!("usage: enter <channel_id>");
                true
            }
        },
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
                check(core, unsafe { tomospeak_core::ts_delete_channel(core, id) }, "delete");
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
            unsafe { std::ffi::CStr::from_ptr(err) }.to_string_lossy().into_owned()
        };
        eprintln!("{what} failed (code {res}): {msg}");
    }
}
