# tomospeak core — Rust feature layer

This crate implements the Rust feature layer of the tomospeak TeamSpeak
client. It exports the C ABI declared in `../include/tomospeak.h` as a static
library (`libtomospeak_core.a`) which the Qt Widgets UI (`src/`) links
against. It builds on top of [`tsclientlib`](https://github.com/ReSpeak/tsclientlib)
(git master).

```
UI (Qt, any thread)                core (Rust)                         tsclientlib
──────────────────                 ─────────────────────               ───────────────
ts_poke(core, id) ──────────────►  Command::Poke ─┐
ts_send_channel_message(...) ───►  Command::…     │ tokio mpsc (unbounded)
ts_set_nickname(...) ───────────►  Command::… ────┘
                                                      │
                                       ┌──────────────▼───────────────┐
                                       │ connection task (tokio)      │
                                       │ owns SyncConnection          │
                                       │ select! { commands, events } │
                                       └──────────────┬───────────────┘
                                                      │ TsEvent (+arena)
ts_cb(&event, userdata) ◄─────────────────────────────┘  (catch_unwind)
```

## Threading model

* **One tokio multi-thread runtime per `TsCore`**, created in
  `ts_core_create` and shut down in `ts_core_destroy`.
* **`ts_connect` spawns a *connection task*** which owns the
  `tsclientlib::sync::SyncConnection` (an owned `Stream` of events, so it can
  be polled from a single task). All tsclientlib interaction — sending
  commands *and* polling events — happens on this task, because tsclientlib
  only makes progress while its event stream is polled.
* **FFI command functions never touch the connection.** They wrap their
  arguments (strings are copied into owned `String`s) into a `Command` value
  and push it into an unbounded tokio mpsc channel. This never blocks the
  caller for longer than a mutex lock. The connection task `select!`s over
  the command channel and the event stream, so commands are executed while
  the connection keeps making progress.
* **Events are delivered on a runtime worker thread.** The UI must queue them
  and marshal to the GUI thread before touching widgets (as the header says).
  Pointers inside `TsEvent` (text, channel/user arrays) are only valid for
  the duration of the callback; the core builds them into a temporary arena
  and drops everything after the callback returns.
* **Panics are contained**: every callback invocation is wrapped in
  `catch_unwind`; a panicking UI callback cannot cross the FFI boundary.
* **Shutdown**: `ts_core_destroy` sets a shutdown flag (events stop being
  delivered), closes the command channel (the connection task exits its
  loop), then calls `runtime.shutdown_timeout(2s)`. Do not call it
  concurrently with a running callback.
* **State**: `connected` is an atomic; the command channel sender lives in a
  mutex (taken out when a connection ends so FFI calls fail fast with
  "not connected"); `ts_last_error` is a mutex-guarded `CString`.

## Error handling semantics (important for the UI)

Functions returning `int` return 0 when the request was **accepted for
execution**, non-zero when it was rejected synchronously (no connection,
NULL arguments, core shutting down, already connecting). Server-side
rejections (missing permissions, bad ids, …) are asynchronous: they arrive as
`TsEvent_Error` events and are also stored for `ts_last_error`. So:

* `ts_last_error()` describes the *most recent* failure, whenever it happened.
* To correlate a failed action with UI feedback, use the `TsEvent_Error`
  events (there is no request id in the ABI contract).

## Event mapping

| tsclientlib | tomospeak |
| --- | --- |
| `BookEvents[PropertyAdded(Server)]` | `Connected` (text = server name) + send `channellist -topic -flags -voice -limits -icon -secondsempty` + `channelsubscribeall` |
| `StreamItem::Err` before connect | `ConnectFailed` |
| stream ends | `Disconnected` (text = reason) |
| `DisconnectedTemporarily` | `Error` (auto-reconnect happens internally) |
| channel added/changed/removed | `ChannelListUpdated` (full list, siblings ordered via the server's `order` linked list, `user_count` counted from visible clients) |
| client added / removed | `UserListUpdated` (full list) / `UserLeft` |
| client property changed | `UserUpdated` (single entry, target_id = user id) |
| server property changed | `ServerUpdated` (text = server name) |
| `Event::Message` with target `Poke` | `PokeReceived` (text = message, target_id = poke sender) |
| other `Event::Message` | `MessageReceived` (text = message, target_id = sender id) |

List events are emitted once per event batch (the initial
channellist/clientslist burst produces one `ChannelListUpdated` and one
`UserListUpdated`, not one per entry).

Not mapped yet (needs the audio phase, see gaps below): `MicLevel`,
`talking` (always `false` for now).

## tsclientlib API gaps / follow-ups

tsclientlib master (0.2, unreleased) is used as a git dependency; its API can
still change. Things this crate deliberately does not implement yet:

1. **`ts_set_user_volume`** — per-user playback volume has no protocol
   support at all; it is a purely local (client side) audio concern.
   tsclientlib offers nothing here; it must be applied in the audio output
   stage (`tsclientlib::audio`/`AudioHandler`, voice decoding) that is
   planned for a later phase. Currently returns an error
   ("not implemented yet").
2. **`ts_mute_user`** — the TS3 protocol has a client-side `clientmute`
   command, but it is **not implemented in tsclientlib** (not in the c2s
   message declarations, `utils/tsproto-structs/declarations/Messages.toml`).
   Until then the mute list has to be maintained locally and applied by the
   audio stage. Currently returns an error ("not implemented yet").
3. **`MicLevel` / `talking`** — voice activity and input level need the audio
   stage (`StreamItem::Audio`, `AudioHandler`, cpal input). The enum values
   exist and are reserved; no events are emitted yet.
4. **Identity persistence** — a fresh identity is generated per connection.
   Saving/loading identities (so the server recognises the user) is planned
   for a later phase (`ConnectOptions::identity`).
5. **File transfer, server groups, permissions, ban lists, whispers** —
   outside the current ABI contract.
6. **Upstream quirks observed while integrating** (for reference, not bugs on
   our side):
   * tsclientlib does **not** request the channel/client lists itself after
     connecting; the client has to send `channellist` (+ `clientlist` if
     needed) — done in `initialize_server_state`.
   * Large lists produce "Out of order command packet" warnings from the
     tsproto resender while packets are being reordered; harmless.
   * `InChannelList` (the `channellist` notify form) is what the server's
     answer parses into; modern servers answer with `cpid` and full
     attributes when asked with flags (verified against real server data in
     the `channellist_and_clients_reach_the_ts_events` test).

## ABI notes after M1 integration

* `ts_self_id(core)` was added to the header after the initial contract: it
  returns our own client id (0 while unknown), cached from the connection
  task. The UI needs it to find itself in `UserListUpdated` and derive the
  current channel (there is no `self` flag in `TsUser`).
* `channelsubscribeall` is sent right after connecting. On servers where the
  guest role lacks that permission the server answers
  `PermissionsClientInsufficient`; until the first user command is executed
  such background-init permission errors are logged but not surfaced as
  `TsEvent_Error` (avoids a spurious toast on every connect). The current
  channel subscription still works, so users in the current channel are
  visible.

## ABI contract observations (header not modified originally)

* `TsChannel.order` is `int32` while upstream ids are `u64`; real channel ids
  fit easily, larger values saturate to `i32::MAX`.
* `TsUser.id`/client id parameters are `uint64` while upstream `ClientId` is
  `u16`; conversions are lossless for real ids.
* `ts_poke` has no message parameter; a fixed `"poke"` message is sent.
* A `TsEvent` without text carries `text == NULL` (not an empty string).
* `TsChannel.parent_id` `0 = root level` matches upstream (`parent == 0`).

## Building & linking

```sh
cargo build            # produces target/debug/libtomospeak_core.a (+ tscli)
cargo build --release  # target/release/libtomospeak_core.a
cargo test             # unit + protocol tests (offline, no server needed)
tests/cabi/run.sh      # compiles & runs the C ABI smoke test against the header
```

The C++ side links against `libtomospeak_core.a` plus the native libraries
the Rust deps pull in — at least:

```sh
-ltomospeak_core -lopus -lpthread -ldl -lm
```

(And `openssl`/system TLS libraries, depending on the reqwest TLS backend
enabled in tsclientlib; run `cargo build` once and check
`cargo:rustc-link-lib` notes if the linker complains.)

Debug knob: set `TS_TOMOSPEAK_LOG_COMMANDS=1` before connecting to dump all
protocol commands through the tracing logger.

## tscli usage

`tscli` is a no-UI command line client to verify the protocol layer:

```sh
cargo build --bin tscli
./target/debug/tscli --addr host[:port] [--nick xxx] [--password xxx]
```

Every event is printed to stdout, e.g.

```
== Connected: 🌐 Official TeamSpeak Community Server 🌐
== ChannelListUpdated (12 channels)
   channel id=1 parent=0 order=0 users=2 pwd=false name=Lobby
   ...
== UserListUpdated (7 users)
   user id=5 channel=1 nick=Tester in_muted=false out_muted=false away=false talking=false
== MessageReceived from 5: hello
```

Commands on stdin:

```text
poke <client_id>        poke a user
msg <text>              send a message to the current channel
pm <client_id> <text>   send a private message
nick <new nickname>     change your nickname
enter <channel_id>      move into a channel
create <name>           create a channel in the root
delete <channel_id>     delete a channel
mute / unmute           toggle your own input mute
away / back             set/clear away
kick <id> [reason]      kick a user from the server
quit                    disconnect and exit
help                    list commands
```

Logging is set up by tscli (`tracing_subscriber`), honouring `RUST_LOG`
(default `info`; e.g. `RUST_LOG=debug` for protocol internals). The library
itself only uses `tracing` macros.

## Tests

* `cargo test` — offline tests: channel sort order (server `order` linked
  list incl. cycle handling), `PropertyId` classification/id extraction, a
  full pipeline test which feeds real `initserver` + `channellist` +
  `cliententerview` wire packets through tsclientlib's book and checks the
  produced `TsChannel`/`TsUser` data, and the `channellist` flag
  serialization.
* `tests/cabi/run.sh` — compiles a C program against the real header and the
  built static library: layout static asserts, symbol availability, error
  paths without a connection, NULL-safety.
* Live smoke test (needs a server, was run successfully against
  `voice.teamspeak.com:9987` — the official public test server):
  `./target/debug/tscli --addr voice.teamspeak.com:9987 --nick tscli-test`.
