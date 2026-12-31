# tomospeak core — Rust feature layer

This crate implements the Rust feature layer of the tomospeak TeamSpeak
client. It exports the C ABI declared in `include/tomospeak.h` as a static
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
* **Audio thread**: one dedicated `tomospeak-audio` maintenance thread owns
  both cpal streams (cpal streams are `!Send`, so they never leave this
  thread). `ts_core_destroy` signals it to stop, drops the streams and joins
  it *before* the tokio runtime is shut down, so no audio callback can fire
  after destruction. Capture and playback run independently of the
  connection state, so the mic meter works while disconnected.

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

Audio & voice:

| source | tomospeak |
| --- | --- |
| capture frame RMS (every 2nd 20 ms frame = 25 Hz) | `MicLevel` (`level` = 0..1 mapped from -50..0 dBFS), emitted even while disconnected |
| capture gate open (20 ms Opus frame) | `tsclientlib` `C2S` Opus voice packet sent through `Command::SendAudio` (or `C2SWhisper` when whisper targets are set, see M5) |
| capture gate closed after speaking | empty Opus packet (end of speech) |
| `SyncStreamItem::Audio` (S2C / S2CWhisper) | pushed into `AudioHandler<ClientId>`, decoded and mixed |
| playback callback | mixer (48 kHz stereo) → per-user gain/mute → ducking → notifications → resampler → device format/channels |
| remote VAD / own gate state | `TsUser.talking` in `TsEvent_UserUpdated` (drained every 250 ms) and in list rebuilds |
| incoming `S2CWhisper` packets with payload | `TsUser.whispering = true` (`TsEvent_UserUpdated`); a plain `S2C` packet or any end-of-stream marker clears it |

## tsclientlib API gaps / follow-ups

tsclientlib master (0.2, unreleased) is used as a git dependency; its API can
still change. Things this crate deliberately does not implement yet:

1. **`ts_set_user_volume` / `ts_mute_user`** — implemented locally in the
   audio engine (M2): volume is a gain of `10^(db/20)` clamped to
   -60..+30 dB, mute is volume 0. Both work while disconnected, return 0 for
   a valid core, are applied when a talker's queue is created and re-applied
   on every gain change. There is no server-side protocol for this.
2. **`MicLevel` / `talking`** — `MicLevel` is implemented (25 Hz, 0..1 mapped
   from -50..0 dBFS, emitted regardless of connection state). `talking` is
   now real for remote users (playback RMS VAD) and for the own client
   (capture gate/PTT/transmit state), reported via `TsEvent_UserUpdated`.
3. **DSP & notification sounds** — implemented in the core (M4): noise
   reduction, transient suppression, experimental echo cancellation, playback
   ducking, and WAV notification sounds with `ts_set_notification_dir` /
   `ts_play_notification`. Caveat: the echo canceller is a best-effort
   single-channel NLMS (1024 taps, ~21 ms), not broadcast-grade — use
   headphones. Notification *which event plays when* remains UI policy.
4. **Permissions** — only a read-only view of a user's explicit permissions
   (`clientpermlist -permsid`, delivered as `TsEvent_UserPermissions`) is
   implemented; editing permission assignments, channel/group permission
   lists and privilege keys are not part of the ABI yet.
5. **File transfer, ban lists** — outside the current ABI contract.
   **Whisper is implemented as of M5** (see the "Whisper (M5)" section).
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

## Audio (M2)

* **Capture**: the cpal input stream is chosen by `pick_config`: preferred
  format is 48 kHz / `f32` with mono; if the device does not support it the
  nearest 48 kHz rate is tried, otherwise the device's default config is
  used. Supported sample formats are `f32`, `f64`, `i8`, `i16`, `i32`, `i64`,
  `u8`, `u16`, `u32`, `u64`. Channels are downmixed to mono, resampled to
  48 kHz with a linear resampler that carries phase across callbacks, and
  split into 20 ms frames (960 samples). Each frame's RMS is converted to
  dBFS; every second frame emits `TsEvent_MicLevel` (25 Hz, 0..1 mapped from
  -50..0 dBFS). A frame is Opus-encoded and sent only while level >= gate
  threshold, not input-muted, and (if PTT is enabled) PTT is pressed. The
  gate threshold is clamped to -50..+50 dBFS.
* **Playback**: incoming voice packets from the connection task are fed into
  `tsclientlib::audio::AudioHandler<ClientId>` under one mutex. The output
  callback pulls 20 ms stereo 48 kHz blocks from the mixer, applies per-user
  gain/mute (gain is computed as `10^(db/20)`, clamped to -60..+30 dB, mute =
  0), resamples to the device rate with another phase-carrying converter,
  maps to 1/2/N device channels and writes the device sample format. Local
  output mute zeroes the callback output (and is also sent to the server as
  `clientupdate` when connected). On disconnect the mixer is reset.
* **Devices**: `ts_audio_input_devices` / `ts_audio_output_devices` return
  `'\n'`-separated display names (default device first, no duplicates,
  empty string when none). Names are valid until the next call on the same
  core. `ts_set_audio_*_device(NULL/"")` selects the default, a matching
  display name selects that device, and an unknown name returns non-zero with
  `ts_last_error()`. Opening/restarting streams happens on the maintenance
  thread; failures are logged and retried every 500 ms, never panicking.
* **Host selection**: the default cpal host is used when it has devices,
  otherwise the first host from `available_hosts()` with devices (on WSLg
  this picks PulseAudio; note cpal streams are kept on the one audio thread
  because they are `!Send`).
* **Self-mute**: `ts_set_input_mute` / `ts_set_output_mute` always update
  the local audio flags immediately (so they work disconnected) and also send
  the corresponding `clientupdate` command when connected.

## Protocol layer (M3): groups, permissions & identities

* **Groups flow**: after connecting `initialize_server_state` sends
  `servergrouplist` and `channelgrouplist` (in addition to `channellist` and
  `channelsubscribeall`). Both responses are handled by tsclientlib's
  bookkeeping and populate `state.server_groups` / `state.channel_groups`.
  After every `BookEvents` batch the connection task rebuilds two cached
  vectors `(id, name)` from the book state; `notifyclientupdated` group
  changes (`ClientServerGroup`, `ClientChannelGroup`) are also book events,
  so `user_meta` (database id, server group ids, channel group id) is synced
  in the user-building path. When a client's server group set changes,
  `TsEvent_UserGroups` is emitted alongside `TsEvent_UserUpdated`. The
  caches are cleared when the connection ends.
* **ABI queries**: `ts_server_groups` / `ts_channel_groups` return cached
  `"id\tname"` lines; `ts_user_server_groups` / `ts_user_channel_group`
  resolve the cached ids to names (unknown ids fall back to `"id\t(id)"`).
  `ts_set_user_server_group` / `ts_set_user_channel_group` resolve the
  client's `cldbid` (and current channel for the channel group) from the
  book state and send `servergroupaddclient`/`servergroupdelclient` or
  `setclientchannelgroup`. Unknown client ids fail with "unknown client id".
* **Permissions flow**: `ts_request_user_permissions` looks up the client's
  database id, records `cldbid -> clid` in `pending_perms` and sends
  `clientpermlist` with `-permsid` (no return code). The response is not
  book-mapped, so it arrives as `SyncStreamItem::MessageEvent(InMessage::ClientPermList)`.
  `handle_message_event` matches the pending client, formats each part as
  `"name = value"` (using `permsid`, falling back to the numeric permission
  id) with ` (negated)` / ` (skip)` suffixes, and dispatches one
  `TsEvent_UserPermissions` with the user's `target_id`. Extras without a
  pending request are ignored. Errors to commands sent without a return code
  arrive as `InMessage::CommandError` (already surfaced as `TsEvent_Error`,
  or suppressed inside the connect grace window for the auto-fetched group
  lists).
* **Identity store**: `<dir>/identities.json` holds
  `{"active": name, "identities": {name: {key, counter, max_counter}}}` (the
  `Identity` serde representation; `key` is the base64 private key). The
  default dir is `$XDG_CONFIG_HOME/tomospeak` or `~/.config/tomospeak`, and
  `ts_identity_set_dir` reloads from another dir (`NULL` restores the
  default). Saves are atomic (temp file + rename), the file is mode `0600`
  and the directory is created `0700`; missing or corrupt files are logged
  and replaced by a fresh store containing one identity `default`. Key
  material is never logged. `ts_connect` clones the active identity into
  `ConnectOptions::identity`; when a connection ends, the possibly
  bumped counter/level from `con.get_options().get_identity()` is written
  back to the active identity. `ts_identity_create` rejects empty/duplicate
  names and selects the new identity; `ts_identity_delete` rejects the last
  remaining identity and re-selects another when deleting the active one.
* **Changed signatures (M3)**: `ts_enter_channel(core, channel_id, password)`
  sends an optional channel password; `ts_edit_channel(core, channel_id,
  name, topic, password)` treats NULL as unchanged and an empty password as
  clearing the password (`channel_flag_password=0` + empty password);
  `ts_set_client_description(core, client_id, description)` targets the own
  client for `client_id == 0` and the given client otherwise. New event
  kinds: `TsEvent_UserGroups` (12) and `TsEvent_UserPermissions` (13).

## DSP, talking & notification sounds (M4)

### Per-user talking indicator (no new event kinds)

* **Remote users**: the playback callback uses
  `AudioHandler::fill_buffer_with_proc`, which hands the per-client decoded
  slice to our processor before per-user volume is applied. Its RMS is
  converted to dBFS; a small state machine marks a client talking above
  `-45 dBFS` and clears it after a `600 ms` hangover (30 × 20 ms mixer pulls)
  below the threshold. Only state *changes* are appended to a
  `Mutex<Vec<TalkingChange>>`.
* **Own client**: the capture path derives the transmit decision per 20 ms
  frame (gate open, not input-muted, PTT satisfied) and records transitions
  under the current `inner.own_client` id (skipped while the id is 0). The
  same flag is an `AtomicBool` used by playback ducking.
* **Drain**: the connection task's `select!` has a 250 ms interval branch
  that drains the change queue and dispatches one full `TsEvent_UserUpdated`
  per known client (including the own client) with `talking` set.
  `client_to_user` consults `engine.talking_state(id)`, so list rebuilds keep
  the flag consistent.
* **Disconnect cleanup**: before dispatching `Disconnected`, every client
  still marked talking gets a `TsEvent_UserUpdated` with `talking = false`;
  then the engine's VAD state and mixer queues are reset.

### Capture DSP chain

Processing runs on the mono 48 kHz frame **after** downmix/resampling and
**before** the meter and gate, so `MicLevel` and the gate reflect what the
server would hear. Order: **echo cancellation → noise reduction → transient
suppression**. Defaults: noise reduction ON, transient suppression ON, echo
cancellation OFF, ducking 0 dB.

* **Noise reduction** (`dsp::NoiseReducer`): soft expander with a slowly
  adapting noise floor (fast downward, slow upward tracking; initialized from
  the first frame). Frames within ~4 dB of the floor get up to `-14 dB`,
  frames ≥12 dB above pass unchanged, with a fast opening (attack) on speech
  and slow closing (release) to avoid pumping; gain is interpolated across
  the frame.
* **Transient suppression** (`dsp::TransientSuppressor`, "抑制键盘声"): detects
  broadband clicks via first-difference (high-frequency) energy ratio plus
  crest factor / level jump, then applies an immediate `-10 dB` dip to the
  frame and releases over ~120 ms.
* **Echo cancellation** (`dsp::EchoCanceller`, experimental): single-channel
  NLMS at 48 kHz, 1024 taps (~21 ms), `mu = 0.05`, small leakage, reference
  ring fed from the post-duck mono 48 kHz playback mix (stereo playback
  downmixed). Divergence guard resets the coefficients after 8 consecutive
  frames where residual energy exceeds input energy. Best-effort only, not
  broadcast-grade: it cannot remove the acoustic path perfectly; recommend
  headphones (with headphones the mic cannot pick up playback anyway).
* **Playback ducking** (`dsp::Duck`): while the capture path is transmitting
  (`transmitting` atomic exposed from the capture gate/PTT state), the
  output mix is attenuated by `duck_db` (clamped 0..40 dB, 0 = off) with a
  per-sample smoother that settles in ~100 ms.

### Notification sounds

* `ts_set_notification_dir(core, dir)` stores a folder path (`NULL`/empty
  disables). Not scanned or validated on set; a missing folder or file is
  silently ignored (first failure per path logged once at debug).
* `ts_play_notification(core, event)` takes an event **stem** (e.g.
  `connected`); sanitization rejects empty names, path separators and `.`/`..`
  / extensions. It never blocks the caller: a dedicated `tomospeak-notify`
  worker resolves `<dir>/<event>.wav`, decodes it, converts to stereo 48 kHz
  f32 once and caches it in a 16-entry LRU keyed by full path, then pushes it
  to a bounded queue (at most 2 pending/playing; triggering the same event
  while it is still active restarts/replaces it, otherwise the oldest entry
  is dropped).
* **Decoder**: minimal RIFF/WAVE parser; 16-bit PCM (format code 1),
  mono/stereo, sample rates 8000..96000 Hz. Anything else (8/24-bit, float,
  other codecs, truncated/malformed chunks) is silently skipped. Conversion
  reuses the phase-carrying linear resampler (`RateConverter`) and maps mono
  to dual-mono stereo.
* **Mixing**: notification samples are mixed additively into the 48 kHz
  stereo playback mix after voice/ducking and before device rate/channel
  conversion, clamped to -1..1. Output mute still zeroes the whole output
  callback (no special case). Works while disconnected; the core stays dumb
  about which UI event maps to which sound name.
* `ts_set_notification_volume(core, volume)` scales notification playback
  gain in `0..1` (default `1.0`, clamped; NaN ignored). Applied at mix time,
  so changing it also affects an already playing clip immediately.
* **New FFI (M4)**: `ts_set_noise_reduction`,
  `ts_set_transient_suppression`, `ts_set_echo_cancellation`,
  `ts_set_playback_duck_db`, `ts_set_notification_dir`,
  `ts_play_notification`, `ts_set_notification_volume` — all NULL-safe;
  header and static library now have 51 matching exported functions.

## Whisper (M5)

Targeted voice ("whisper"): the microphone stream is sent only to the chosen
clients / channels instead of the whole current channel.

* **Target API**: `ts_set_whisper_targets(core, clients, client_count,
  channels, channel_count)` validates synchronously: `NULL` list + non-zero
  count, more than 255 entries per list, client id `0` / `> u16::MAX` and
  channel id `0` are rejected (non-zero return + `ts_last_error`); passing
  `NULL`/0 for both lists clears the targets (back to normal channel voice).
  Lists are copied, sorted and de-duplicated, so callers may pass unsorted
  input. Calling with a NULL core returns `-1`. Targets are stored
  connection-independently and **cleared automatically on disconnect**.
* **Packet building**: while targets are active, every capture frame is
  serialized as `AudioData::C2SWhisper { id, codec, channels, clients, data }`
  (id + codec u8 + channel/client counts + `u64`/`u16` big-endian id lists +
  Opus payload) and sent as `PacketType::VoiceWhisper`. The end-of-stream
  packet (gate closed / PTT released) is also a whisper packet, matching the
  upstream requirement that the stream end marker uses the same packet type.
  A snapshot of the targets is taken per frame under the audio lock.
* **Incoming state**: `SyncStreamItem::Audio` inspects each packet before
  playback — `S2CWhisper` with payload (>1 byte) marks the sender
  `whispering = true`; a plain `S2C` packet or a 0/1-byte end marker clears
  it. The flag rides on the existing `TsEvent_UserUpdated` drain (250 ms) and
  on every list rebuild, so the UI shows it like `talking`.
* **UI-side flags**: `TsUser` grew a `whispering` bool (struct size stays
  32 bytes; offset 28, covered by the cabi static asserts). Disconnect
  resets emit `whispering = false` for everyone still marked, before the
  `Disconnected` event reaches the UI.
* **New FFI (M5)**: `ts_set_whisper_targets` — header and static library now
  have 52 matching exported functions. `tscli` gained `whisper <clid>...`,
  `whisperchan <chanid>...` and `whisperoff` commands; user prints now
  include `whispering=`.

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
-ltomospeak_core -lopus -lpulse -lasound -lpthread -ldl -lm
```

(And `openssl`/system TLS libraries, depending on the reqwest TLS backend
enabled in tsclientlib; run `cargo build` once and check
`cargo:rustc-link-lib` notes if the linker complains. On systems without
PulseAudio/ALSA dev packages the cpal backend needs the corresponding system
audio library; `tests/cabi/run.sh` uses `pkg-config --libs libpulse alsa`.)

Debug knob: set `TS_TOMOSPEAK_LOG_COMMANDS=1` before connecting to dump all
protocol commands through the tracing logger.

## tscli usage

`tscli` is a no-UI command line client to verify the protocol layer:

```sh
cargo build --bin tscli
./target/debug/tscli --addr host[:port] [--nick xxx] [--password xxx] [--identity-dir dir] [--notify-dir dir] [--log-commands]
./target/debug/tscli --audio-probe   # no connection: lists devices, prints MicLevel for ~2 s
./target/debug/tscli --identity-dir /tmp/tsid   # no --addr = offline: identity/group commands
./target/debug/tscli --notify-dir "/path/to/TeamSpeak 3 Client/sound/default"  # test soundpacks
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
enter <channel_id> [password]  move into a channel
create <name>           create a channel in the root
delete <channel_id>     delete a channel
desc <clid> <text>      set a client description (0 = own client)
mute / unmute           toggle your own input mute
away / back             set/clear away
volume <id> <db>        local playback volume of one user (-60..+30 dB)
muteuser <id>           locally mute one user (volume 0)
kick <id> [reason]      kick a user from the server
groups                  print server/channel group lists
usergroups <id>         print a user's server/channel groups
setsg <clid> <sgid> <add|del>  add/remove a user's server group
setcg <clid> <cgid>     set a user's channel group
perms <clid>            request a user's explicit permissions
dsp <noise|transient|echo> <on|off>  toggle capture DSP / echo cancellation
duck <db>               playback ducking while transmitting (0..40 dB)
notify <event>          play "<event>.wav" from the --notify-dir soundpack
notifyvol <0..1>        set notification playback gain (0 = silent, 1 = full)
identities              list identities (works offline)
mkidentity <name>       create + select an identity (works offline)
delidentity <name>      delete an identity (works offline)
selidentity <name>      select the active identity (works offline)
uid <name>              print an identity's TeamSpeak unique id (works offline)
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
  produced `TsChannel`/`TsUser` data, the `channellist` flag serialization,
  dBFS/level mapping, gate/PTT/mute logic, per-user gain clamps, sample
  format conversions (f32/i16/u16/i32/u32), the phase-preserving linear
  resampler (split callbacks == one callback, down/up-sampling), and an
  offline Opus encode → wire packet → `AudioHandler` decode loopback that
  must be non-silent (no audio hardware needed). M4 adds 12 offline tests:
  noise reduction (noise floor attenuated, speech passes), transient click
  attenuation, NLMS convergence on a delayed/scaled reference plus the
  divergence-guard reset, ducking gain math and smoothing, talking VAD
  transitions/hangover/change-only drain/reset, WAV parsing (mono 44.1k,
  stereo 48k, wrong bit depth, truncated), event-name sanitization, and
  notification queue limit/replacement/additive clamping.
* `tests/cabi/run.sh` — compiles a C program against the real header and the
  built static library: layout static asserts, symbol availability, error
  paths without a connection, local volume/mute return values, device list
  lifetime/empty-list contract, unknown-device errors, gate/PTT setters, M4
  DSP setters, and notification sounds (valid handcrafted 16-bit PCM WAV,
  missing/rejected events, disabled dir) plus NULL-safety.
* Live smoke test (needs a server, was run successfully against
  `voice.teamspeak.com:9987` — the official public test server):
  `./target/debug/tscli --addr voice.teamspeak.com:9987 --nick tscli-test`.
