//! The audio engine (M2): microphone capture → gate → Opus → server, and
//! server → mixer (`AudioHandler`) → playback.
//!
//! Everything runs without a connection so the mic meter (`TsEvent_MicLevel`)
//! works offline. A single maintenance thread owns the cpal streams; the
//! cpal callbacks (which run on PulseAudio's own threads) only touch shared
//! state (atomics + mutexes) and never block on the connection.
//!
//! Devices are used with whatever format/rate/channels they natively support
//! (preferring 48 kHz f32); conversion (sample format, channels, sample rate)
//! happens in the callbacks with carried phase so it works for arbitrary
//! devices and callback buffer sizes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use audiopus::coder::Encoder;
use audiopus::{Application, Channels as OpusChannels, SampleRate as OpusSampleRate};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig, SupportedBufferSize};
use tsclientlib::audio::AudioHandler;
use tsclientlib::ClientId;
use tsproto_packets::packets::{AudioData, CodecType, OutAudio};

use crate::commands::Command;
use crate::dsp::{
    duck_target_gain, Duck, EchoCanceller, NoiseReducer, TransientSuppressor, DUCK_DB_MAX,
};
use crate::events::PreparedEvent;
use crate::notify::{notify_loop, sanitize_event, NotificationQueue, NotifyMsg};
use crate::Inner;

/// Opus/protocol sample rate.
pub(crate) const TS_SAMPLE_RATE: u32 = 48_000;
/// 20 ms frame of mono samples at 48 kHz.
pub(crate) const FRAME_SAMPLES: usize = TS_SAMPLE_RATE as usize / 50;
/// Maximum size of an opus frame (RFC 6716).
const MAX_OPUS_FRAME_SIZE: usize = 1275;
/// Emit `TsEvent_MicLevel` every Nth 20 ms frame (50 Hz / 2 = 25 Hz).
const MIC_LEVEL_EVERY_FRAMES: u64 = 2;
/// How often the maintenance thread retries failed devices.
const RETRY_INTERVAL: Duration = Duration::from_millis(500);
/// cpal stream open timeout.
const OPEN_TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

/// The gate threshold is clamped to this range (dBFS), per the header.
pub(crate) const GATE_DB_MIN: f32 = -50.0;
pub(crate) const GATE_DB_MAX: f32 = 50.0;
/// Per user volume clamping (dB), per the M2 spec.
pub(crate) const USER_VOLUME_DB_MIN: f32 = -60.0;
pub(crate) const USER_VOLUME_DB_MAX: f32 = 30.0;
/// `TsEvent_MicLevel` 0 corresponds to this dBFS value.
const LEVEL_DB_FLOOR: f32 = -50.0;
/// Remote talking detection threshold (dBFS) and hangover (~600 ms).
const VAD_THRESHOLD_DB: f32 = -45.0;
const VAD_HANGOVER_FRAMES: u32 = 30; // 30 × 20 ms mixer pulls
/// Playback ducking range (dB), per the header.
pub(crate) const DUCK_DB_MIN: f32 = 0.0;

// ---------------------------------------------------------------------------
// Pure helpers — unit tested without any audio hardware.
// ---------------------------------------------------------------------------

/// Map a dBFS value to the `TsEvent_MicLevel` 0..1 range (-50..0 dBFS).
pub(crate) fn db_to_level(db: f32) -> f32 {
    ((db - LEVEL_DB_FLOOR) / -LEVEL_DB_FLOOR).clamp(0.0, 1.0)
}

/// RMS amplitude (0..1) → dBFS. Silence is clamped to -120 dBFS.
pub(crate) fn rms_to_dbfs(rms: f32) -> f32 {
    if rms <= f32::EPSILON {
        -120.0
    } else {
        20.0 * rms.log10()
    }
}

/// Playback gain (linear) for a per-user volume setting, `pow(10, db/20)`.
pub(crate) fn user_volume_gain(db: f32, muted: bool) -> f32 {
    if muted {
        0.0
    } else {
        let db = db.clamp(USER_VOLUME_DB_MIN, USER_VOLUME_DB_MAX);
        10.0f32.powf(db / 20.0)
    }
}

/// The transmit (gate) decision: voice is sent only while the input level is
/// at least the threshold, the input is not muted and (if PTT is enabled)
/// PTT is pressed.
pub(crate) fn should_transmit(
    level_db: f32,
    threshold_db: f32,
    input_muted: bool,
    ptt_enabled: bool,
    ptt_pressed: bool,
) -> bool {
    !input_muted && (!ptt_enabled || ptt_pressed) && level_db >= threshold_db
}

/// Normalizes one device sample into f32 (-1..1).
pub(crate) trait ToF32: Copy {
    fn to_f32(self) -> f32;
}
impl ToF32 for f32 {
    fn to_f32(self) -> f32 {
        self
    }
}
impl ToF32 for f64 {
    fn to_f32(self) -> f32 {
        self as f32
    }
}
impl ToF32 for i8 {
    fn to_f32(self) -> f32 {
        f32::from(self) / 128.0
    }
}
impl ToF32 for i16 {
    fn to_f32(self) -> f32 {
        f32::from(self) / 32768.0
    }
}
impl ToF32 for i32 {
    fn to_f32(self) -> f32 {
        self as f32 / 2147483648.0
    }
}
impl ToF32 for i64 {
    fn to_f32(self) -> f32 {
        (self as f64 / 9223372036854775808.0) as f32
    }
}
impl ToF32 for u8 {
    fn to_f32(self) -> f32 {
        (f32::from(self) - 128.0) / 128.0
    }
}
impl ToF32 for u16 {
    fn to_f32(self) -> f32 {
        (f32::from(self) - 32768.0) / 32768.0
    }
}
impl ToF32 for u32 {
    fn to_f32(self) -> f32 {
        ((self as f64 - 2147483648.0) / 2147483648.0) as f32
    }
}
impl ToF32 for u64 {
    fn to_f32(self) -> f32 {
        (((self as f64) - 9223372036854775808.0) / 9223372036854775808.0) as f32
    }
}

/// Converts a normalized f32 sample (-1..1) into a device sample.
pub(crate) trait FromF32: Copy {
    fn from_f32(v: f32) -> Self;
}
impl FromF32 for f32 {
    fn from_f32(v: f32) -> Self {
        v
    }
}
impl FromF32 for f64 {
    fn from_f32(v: f32) -> Self {
        f64::from(v)
    }
}
impl FromF32 for i8 {
    fn from_f32(v: f32) -> Self {
        (v.clamp(-1.0, 1.0) * f32::from(i8::MAX)).round() as i8
    }
}
impl FromF32 for i16 {
    fn from_f32(v: f32) -> Self {
        (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
    }
}
impl FromF32 for i32 {
    fn from_f32(v: f32) -> Self {
        (v.clamp(-1.0, 1.0) * i32::MAX as f32) as i32
    }
}
impl FromF32 for i64 {
    fn from_f32(v: f32) -> Self {
        (f64::from(v.clamp(-1.0, 1.0)) * i64::MAX as f64) as i64
    }
}
impl FromF32 for u8 {
    fn from_f32(v: f32) -> Self {
        ((v.clamp(-1.0, 1.0) * 127.0).round() + 128.0).clamp(0.0, 255.0) as u8
    }
}
impl FromF32 for u16 {
    fn from_f32(v: f32) -> Self {
        ((v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() + f32::from(u16::MAX) / 2.0 + 0.5)
            as u16
    }
}
impl FromF32 for u32 {
    fn from_f32(v: f32) -> Self {
        ((f64::from(v.clamp(-1.0, 1.0)) * i32::MAX as f64).round()
            + f64::from(u32::MAX) / 2.0
            + 0.5) as u32
    }
}
impl FromF32 for u64 {
    fn from_f32(v: f32) -> Self {
        ((f64::from(v.clamp(-1.0, 1.0)) * i64::MAX as f64) + i64::MAX as f64 + 1.0) as u64
    }
}

/// Linear resampler with phase carried across callbacks so the output is
/// seamless for arbitrary callback buffer sizes.
///
/// `step = from_rate / to_rate` is the input-frame advance per output frame;
/// above 1 down samples, below 1 up samples. With `step == 1.0` the input is
/// passed through sample-exact.
///
/// Output positions are tracked in *absolute* input-stream coordinates: an
/// output that would need the first frame of the *next* callback as its right
/// interpolation neighbour is deferred until that callback arrives. This makes
/// split callbacks produce bit-exact the same output as one big callback.
pub(crate) struct RateConverter {
    step: f64,
    /// Absolute fractional frame index of the next output sample.
    pos: f64,
    /// Absolute index of the first frame of the current input.
    base: u64,
    /// Final frame of the previous input (left neighbour for deferred
    /// outputs).
    last: Vec<f32>,
}

impl RateConverter {
    pub(crate) fn new(from_rate: u32, to_rate: u32, channels: usize) -> Self {
        debug_assert!(channels > 0);
        Self {
            step: f64::from(from_rate) / f64::from(to_rate),
            pos: 0.0,
            base: 0,
            last: vec![0.0; channels],
        }
    }

    /// Resample `input` (interleaved frames) into `out` (interleaved frames).
    ///
    /// Consumes whole frames of `input`; every output that does not have both
    /// interpolation neighbours inside `input` is deferred to the next call.
    pub(crate) fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let ch = self.last.len();
        let frames = input.len() / ch;
        if frames == 0 {
            return;
        }
        let frame =
            |i: u64| &input[(i - self.base) as usize * ch..(i - self.base + 1) as usize * ch];
        let usable_end = self.base + frames as u64 - 1; // last frame with a right neighbour inside input

        let mut pos = self.pos;
        while pos < usable_end as f64 {
            let i0 = pos.floor() as u64; // in [base-1, usable_end-1]
            let frac = (pos - i0 as f64) as f32;
            // Left neighbour can be the last frame of the previous call.
            let a: &[f32] = if i0 < self.base {
                &self.last
            } else {
                frame(i0)
            };
            let b: &[f32] = frame(i0 + 1);
            for c in 0..ch {
                out.push(a[c] + (b[c] - a[c]) * frac);
            }
            pos += self.step;
        }
        self.pos = pos;
        self.base += frames as u64;
        self.last
            .copy_from_slice(&input[(frames - 1) * ch..frames * ch]);
    }
}

/// Average a frame of arbitrary channel count down to mono.
pub(crate) fn frame_to_mono(frame: &[f32]) -> f32 {
    frame.iter().sum::<f32>() / frame.len() as f32
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct UserSetting {
    volume_db: f32,
    muted: bool,
}

/// Whisper (targeted voice) recipients, shared between the FFI layer and the
/// capture thread. Empty lists mean normal channel voice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WhisperTargets {
    pub(crate) clients: Vec<u16>,
    pub(crate) channels: Vec<u64>,
}

impl WhisperTargets {
    pub(crate) fn is_active(&self) -> bool {
        !self.clients.is_empty() || !self.channels.is_empty()
    }
}

/// Build an outgoing voice packet: whisper when targets are configured,
/// normal channel voice otherwise (also used for the end-of-speech packet).
pub(crate) fn build_voice_packet(
    targets: &WhisperTargets,
    data: &[u8],
) -> tsproto_packets::packets::OutPacket {
    if targets.is_active() {
        OutAudio::new(&AudioData::C2SWhisper {
            id: 0,
            codec: CodecType::OpusVoice,
            channels: targets.channels.clone(),
            clients: targets.clients.clone(),
            data,
        })
    } else {
        OutAudio::new(&AudioData::C2S {
            id: 0,
            codec: CodecType::OpusVoice,
            data,
        })
    }
}

/// Messages to the maintenance thread.
enum EngineMsg {
    /// Replace the device of a side and restart its stream.
    SetDevice {
        input: bool,
        device: Box<Device>,
    },
    Stop,
}

/// A user's talking state transition, drained on the connection task and
/// reported as `TsEvent_UserUpdated`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TalkingChange {
    pub(crate) client_id: u64,
    pub(crate) talking: bool,
    pub(crate) whispering: bool,
}

/// Per-user remote VAD state (threshold + hangover).
struct RemoteVad {
    talking: bool,
    below_frames: u32,
}

/// Tracks the talking flag for all users (remote VAD + own transmit state) and
/// records only state changes.
struct TalkingTracker {
    states: HashMap<u64, bool>,
    whispering: HashMap<u64, bool>,
    remote: HashMap<u64, RemoteVad>,
    changes: Vec<TalkingChange>,
}

impl TalkingTracker {
    fn new() -> Self {
        Self {
            states: HashMap::new(),
            whispering: HashMap::new(),
            remote: HashMap::new(),
            changes: Vec::new(),
        }
    }

    fn update(&mut self, client_id: u64, talking: bool, whispering: bool) {
        let prev_talking = self.states.get(&client_id).copied().unwrap_or(false);
        let prev_whispering = self.whispering.get(&client_id).copied().unwrap_or(false);
        if prev_talking != talking || prev_whispering != whispering {
            self.states.insert(client_id, talking);
            self.whispering.insert(client_id, whispering);
            self.changes.push(TalkingChange {
                client_id,
                talking,
                whispering,
            });
        }
    }

    /// Set the talking flag (own transmit); whispering is only kept while
    /// talking and is cleared when talking stops.
    fn set(&mut self, client_id: u64, talking: bool) {
        let whispering = talking && self.whispering_state(client_id);
        self.update(client_id, talking, whispering);
    }

    /// Feed one incoming audio packet's whisper metadata.
    fn note_whisper_packet(&mut self, client_id: u64, is_whisper: bool, has_payload: bool) {
        let whispering = has_payload && is_whisper;
        let talking = self.state(client_id);
        self.update(client_id, talking, whispering);
    }

    /// Feed one mixer pull (~20 ms) of a remote client's decoded audio.
    fn remote_audio(&mut self, client_id: u64, db: f32) {
        let vad = self.remote.entry(client_id).or_insert(RemoteVad {
            talking: false,
            below_frames: 0,
        });
        if db > VAD_THRESHOLD_DB {
            vad.below_frames = 0;
            if !vad.talking {
                vad.talking = true;
                self.set(client_id, true);
            }
        } else if vad.talking {
            vad.below_frames += 1;
            if vad.below_frames >= VAD_HANGOVER_FRAMES {
                vad.talking = false;
                vad.below_frames = 0;
                self.update(client_id, false, false);
            }
        }
    }

    fn state(&self, client_id: u64) -> bool {
        self.states.get(&client_id).copied().unwrap_or(false)
    }

    fn whispering_state(&self, client_id: u64) -> bool {
        self.whispering.get(&client_id).copied().unwrap_or(false)
    }

    fn take_changes(&mut self) -> Vec<TalkingChange> {
        std::mem::take(&mut self.changes)
    }

    /// Clear all VAD/whisper state and return the ids that were talking or
    /// whispering.
    fn reset(&mut self) -> Vec<u64> {
        self.changes.clear();
        self.remote.clear();
        let active: Vec<u64> = self
            .states
            .iter()
            .filter_map(|(&id, &talking)| (talking || self.whispering_state(id)).then_some(id))
            .collect();
        self.states.clear();
        self.whispering.clear();
        active
    }
}

/// State shared between the FFI layer, the cpal callbacks and the
/// maintenance thread. Everything here is cheap to lock or atomic.
pub(crate) struct AudioEngineShared {
    /// Weak to the core handle: for event dispatch (MicLevel) and for
    /// reaching the command channel of the current connection. Weak so the
    /// engine does not keep the core alive.
    core: Weak<Inner>,
    /// Gate threshold in dBFS (f32 bits), clamped to `GATE_DB_MIN..GATE_DB_MAX`.
    gate_threshold_bits: AtomicU32,
    ptt_enabled: AtomicBool,
    ptt_pressed: AtomicBool,
    /// Local microphone mute (gates transmission).
    input_muted: AtomicBool,
    /// Local output mute (zeroes playback).
    output_muted: AtomicBool,
    /// Capture gate is open and passes PTT/mute (drives playback ducking and
    /// own-client talking).
    transmitting: AtomicBool,
    /// DSP settings (M4). Defaults: noise reduction / transient suppression
    /// on, echo cancellation off, ducking off.
    noise_reduction: AtomicBool,
    transient_suppression: AtomicBool,
    echo_cancellation: AtomicBool,
    /// Ducking attenuation in dB (f32 bits), clamped to 0..40.
    duck_db_bits: AtomicU32,
    /// Echo canceller: playback reference ring + capture filter state.
    echo: Mutex<EchoCanceller>,
    /// Per-user talking state (remote VAD + own transmit) and change queue.
    talking: Mutex<TalkingTracker>,
    /// Notification sound folder (None = disabled) and queued sounds mixed
    /// into the playback stream.
    notification_dir: Mutex<Option<PathBuf>>,
    notifications: Arc<Mutex<NotificationQueue>>,
    /// Notification playback gain in 0..1 (f32 bits).
    notification_volume_bits: AtomicU32,
    /// Per user playback volume/mute, applied to new and existing queues.
    user_settings: Mutex<HashMap<u64, UserSetting>>,
    /// Outgoing whisper targets (empty = normal channel voice).
    whisper_targets: Mutex<WhisperTargets>,
    /// Incoming audio mixer, filled by the connection task, drained by the
    /// playback callback.
    pub(crate) handler: Arc<Mutex<AudioHandler<ClientId>>>,
    /// The cpal host used for all devices (PulseAudio when available).
    host: cpal::Host,
    /// Control channel to the maintenance thread.
    ctrl: Mutex<Option<Sender<EngineMsg>>>,
}

impl AudioEngineShared {
    fn gate_threshold_db(&self) -> f32 {
        f32::from_bits(self.gate_threshold_bits.load(Ordering::Relaxed))
    }

    fn duck_db(&self) -> f32 {
        f32::from_bits(self.duck_db_bits.load(Ordering::Relaxed))
    }

    fn notification_volume(&self) -> f32 {
        f32::from_bits(self.notification_volume_bits.load(Ordering::Relaxed))
    }

    /// Own client id (0 when unknown/disconnected).
    fn own_client_id(&self) -> u64 {
        self.core
            .upgrade()
            .map(|c| c.own_client.load(Ordering::Acquire))
            .unwrap_or(0)
    }

    /// Record one remote client's per-pull audio level for talking detection.
    fn note_remote_audio(&self, client_id: u64, db: f32) {
        if let Ok(mut talking) = self.talking.lock() {
            talking.remote_audio(client_id, db);
        }
    }

    /// Snapshot of the outgoing whisper targets (cloned, cheap).
    fn whisper_targets_snapshot(&self) -> WhisperTargets {
        match self.whisper_targets.lock() {
            Ok(targets) => targets.clone(),
            Err(_) => WhisperTargets::default(),
        }
    }

    /// Record the own client's transmit state (skipped while the id is 0).
    fn note_own_talking(&self, transmitting: bool) {
        let id = self.own_client_id();
        if id == 0 {
            return;
        }
        if let Ok(mut talking) = self.talking.lock() {
            talking.set(id, transmitting);
        }
    }

    /// Playback gain for one user (from the settings map; 1.0 by default).
    pub(crate) fn gain_for(&self, client_id: u64) -> f32 {
        match self.user_settings.lock().unwrap().get(&client_id) {
            Some(s) => user_volume_gain(s.volume_db, s.muted),
            None => 1.0,
        }
    }

    /// Set (and clamp) the per user volume. Returns the stored value.
    pub(crate) fn set_user_volume(&self, client_id: u64, db: f32) -> f32 {
        let db = db.clamp(USER_VOLUME_DB_MIN, USER_VOLUME_DB_MAX);
        let gain = {
            let mut settings = self.user_settings.lock().unwrap();
            let s = settings.entry(client_id).or_insert(UserSetting {
                volume_db: 0.0,
                muted: false,
            });
            s.volume_db = db;
            user_volume_gain(db, s.muted)
        };
        self.apply_gain(client_id, gain);
        db
    }

    /// Set/clear the per user playback mute.
    pub(crate) fn set_user_muted(&self, client_id: u64, muted: bool) {
        let gain = {
            let mut settings = self.user_settings.lock().unwrap();
            let s = settings.entry(client_id).or_insert(UserSetting {
                volume_db: 0.0,
                muted: false,
            });
            s.muted = muted;
            user_volume_gain(s.volume_db, muted)
        };
        self.apply_gain(client_id, gain);
    }

    /// Push a new gain into an existing playback queue (no-op if the user has
    /// no queue right now; new queues get their gain applied on creation).
    fn apply_gain(&self, client_id: u64, gain: f32) {
        // Lock ordering: never hold `user_settings` and `handler` together.
        let mut handler = match self.handler.lock() {
            Ok(h) => h,
            Err(_) => return, // poisoned while panicking; drop the update
        };
        if let Some(queue) = handler
            .get_mut_queues()
            .get_mut(&ClientId(client_id as u16))
        {
            queue.volume = gain;
        }
    }

    /// Forward an encoded opus packet to the connection task. Quietly dropped
    /// when there is no connection — the mic meter works offline and the
    /// capture keeps running, packets simply have nowhere to go.
    fn send_audio(&self, packet: tsproto_packets::packets::OutPacket) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let tx = core.cmd_tx.lock().unwrap().clone();
        if let Some(tx) = tx {
            let _ = tx.send(Command::SendAudio(packet));
        }
    }

    /// Dispatch a `TsEvent_MicLevel` (through the core event callback).
    fn dispatch_mic_level(&self, level: f32) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        core.dispatch(PreparedEvent::mic_level(level));
    }

    /// `'\n'`-separated device names for one direction, default device first.
    pub(crate) fn device_list(&self, input: bool) -> String {
        let mut names: Vec<String> = Vec::new();
        let default = if input {
            self.host.default_input_device()
        } else {
            self.host.default_output_device()
        };
        if let Some(d) = &default {
            names.push(d.to_string());
        }
        let devices = if input {
            self.host.input_devices()
        } else {
            self.host.output_devices()
        };
        if let Ok(devices) = devices {
            for d in devices {
                let name = d.to_string();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names.join("\n")
    }

    /// Find a device by display name (`None` name = system default).
    fn find_device(&self, input: bool, name: Option<&str>) -> Result<Device, String> {
        let direction = dir_name(input);
        match name {
            None | Some("") => {
                let dev = if input {
                    self.host.default_input_device()
                } else {
                    self.host.default_output_device()
                };
                dev.ok_or_else(|| format!("no default {direction} device available"))
            }
            Some(name) => {
                let devices = if input {
                    self.host.input_devices()
                } else {
                    self.host.output_devices()
                };
                match devices {
                    Ok(mut devices) => devices
                        .find(|d| d.to_string() == name)
                        .ok_or_else(|| format!("unknown audio device: {name:?}")),
                    Err(e) => Err(format!("failed to enumerate devices: {e}")),
                }
            }
        }
    }

    /// Ask the maintenance thread to (re)start a side with a new device.
    fn set_device(&self, input: bool, device: Box<Device>) {
        let ctrl = self.ctrl.lock().unwrap();
        if let Some(ctrl) = &*ctrl {
            let _ = ctrl.send(EngineMsg::SetDevice { input, device });
        }
    }
}

fn dir_name(input: bool) -> &'static str {
    if input {
        "input"
    } else {
        "output"
    }
}

// ---------------------------------------------------------------------------
// Stream configuration
// ---------------------------------------------------------------------------

/// Prefer a 48 kHz config (f32 first, preferred channel count first); fall
/// back to whatever the device calls its default configuration.
fn pick_config(
    device: &Device,
    input: bool,
    prefer_channels: u16,
) -> Result<(StreamConfig, SampleFormat), String> {
    let direction = dir_name(input);
    let ranges: Vec<cpal::SupportedStreamConfigRange> = if input {
        device
            .supported_input_configs()
            .map_err(|e| format!("no supported {direction} configs: {e}"))?
            .collect()
    } else {
        device
            .supported_output_configs()
            .map_err(|e| format!("no supported {direction} configs: {e}"))?
            .collect()
    };

    let try_pick = |filter: &dyn Fn(&cpal::SupportedStreamConfigRange) -> bool| {
        ranges
            .iter()
            .filter(|r| filter(r) && r.contains_rate(TS_SAMPLE_RATE))
            .find_map(|r| r.try_with_sample_rate(TS_SAMPLE_RATE))
    };

    let config =
        try_pick(&|r| r.sample_format() == SampleFormat::F32 && r.channels() == prefer_channels)
            .or_else(|| try_pick(&|r| r.sample_format() == SampleFormat::F32))
            .or_else(|| try_pick(&|r| r.channels() == prefer_channels))
            .or_else(|| try_pick(&|_| true))
            .or_else(|| {
                // Last resort: whatever the device calls its default.
                if input {
                    device.default_input_config().ok()
                } else {
                    device.default_output_config().ok()
                }
            })
            .ok_or_else(|| format!("no usable {direction} configuration found"))?;

    let mut sc = config.config();
    sc.buffer_size = pick_buffer_size(config.buffer_size());
    Ok((sc, config.sample_format()))
}

/// 20 ms buffers when the device supports them, default otherwise.
fn pick_buffer_size(supported: &SupportedBufferSize) -> cpal::BufferSize {
    match supported {
        SupportedBufferSize::Range { min, max }
            if (FRAME_SAMPLES as u32) <= *max && (FRAME_SAMPLES as u32) >= *min =>
        {
            cpal::BufferSize::Fixed(FRAME_SAMPLES as u32)
        }
        _ => cpal::BufferSize::Default,
    }
}

// ---------------------------------------------------------------------------
// Capture: device → f32 → mono → 48 kHz → meter/gate → Opus → connection
// ---------------------------------------------------------------------------

/// Per stream state of the capture pipeline.
struct CaptureState {
    engine: Arc<AudioEngineShared>,
    channels: usize,
    /// Device rate → 48 kHz converter (device channel count).
    converter: RateConverter,
    /// Scratch: raw device samples as f32 (interleaved).
    scratch: Vec<f32>,
    /// Scratch: resampled interleaved samples at 48 kHz.
    resampled: Vec<f32>,
    /// Mono 48 kHz samples waiting to complete a 20 ms frame.
    out48: Vec<f32>,
    /// Capture-side DSP state (noise reduction, transient suppression).
    noise: NoiseReducer,
    transient: TransientSuppressor,
    /// `None` if opus could not be created (then nothing is transmitted).
    encoder: Option<Encoder>,
    opus_output: [u8; MAX_OPUS_FRAME_SIZE],
    frames_seen: u64,
    /// Whether the gate was open in the previous frame (for end-of-speech).
    transmitting: bool,
}

impl CaptureState {
    fn new(engine: Arc<AudioEngineShared>, rate: u32, channels: usize) -> Self {
        let encoder = match Encoder::new(
            OpusSampleRate::Hz48000,
            OpusChannels::Mono,
            Application::Voip,
        ) {
            Ok(e) => Some(e),
            // Cannot happen with valid constants; keep the meter running muted.
            Err(e) => {
                tracing::error!("Failed to create opus encoder: {e}");
                None
            }
        };
        Self {
            converter: RateConverter::new(rate, TS_SAMPLE_RATE, channels),
            channels,
            engine,
            scratch: Vec::new(),
            resampled: Vec::new(),
            out48: Vec::new(),
            noise: NoiseReducer::new(),
            transient: TransientSuppressor::new(),
            encoder,
            opus_output: [0; MAX_OPUS_FRAME_SIZE],
            frames_seen: 0,
            transmitting: false,
        }
    }

    /// Process one device callback: convert → fill frames → meter/gate/encode.
    fn process<T: ToF32>(&mut self, data: &[T]) {
        self.scratch.clear();
        for s in data {
            self.scratch.push(s.to_f32());
        }
        self.resampled.clear();
        self.converter.process(&self.scratch, &mut self.resampled);
        for frame in self.resampled.chunks(self.channels) {
            self.out48.push(frame_to_mono(frame));
        }
        while self.out48.len() >= FRAME_SAMPLES {
            let mut frame: Vec<f32> = self.out48.drain(..FRAME_SAMPLES).collect();
            self.handle_frame(&mut frame);
        }
    }

    fn handle_frame(&mut self, frame: &mut [f32]) {
        let engine = &*self.engine;
        // DSP chain on the mono 48 kHz frame, before the meter and gate so
        // both reflect what the server would actually hear:
        // echo cancellation → noise reduction → transient suppression.
        if engine.echo_cancellation.load(Ordering::Relaxed) {
            if let Ok(mut echo) = engine.echo.lock() {
                echo.process_frame(frame);
            }
        }
        if engine.noise_reduction.load(Ordering::Relaxed) {
            self.noise.process(frame);
        }
        if engine.transient_suppression.load(Ordering::Relaxed) {
            self.transient.process(frame);
        }

        let sum_sq: f32 = frame.iter().map(|s| s * s).sum();
        let rms = (sum_sq / frame.len() as f32).sqrt();
        let db = rms_to_dbfs(rms);

        self.frames_seen += 1;
        if self.frames_seen.is_multiple_of(MIC_LEVEL_EVERY_FRAMES) {
            engine.dispatch_mic_level(db_to_level(db));
        }

        let transmit = should_transmit(
            db,
            engine.gate_threshold_db(),
            engine.input_muted.load(Ordering::Relaxed),
            engine.ptt_enabled.load(Ordering::Relaxed),
            engine.ptt_pressed.load(Ordering::Relaxed),
        );
        engine.transmitting.store(transmit, Ordering::Relaxed);
        engine.note_own_talking(transmit);

        // Snapshot per frame so a whisper target change applies immediately.
        let targets = engine.whisper_targets_snapshot();
        if transmit {
            if let Some(encoder) = &mut self.encoder {
                match encoder.encode_float(frame, &mut self.opus_output) {
                    Ok(len) => {
                        let packet = build_voice_packet(&targets, &self.opus_output[..len]);
                        engine.send_audio(packet);
                        self.transmitting = true;
                    }
                    Err(e) => tracing::warn!("Opus encode failed: {e}"),
                }
            }
        } else if self.transmitting {
            // Signal end of speech with an empty packet (see
            // `tsclientlib::audio` which treats packets with <= 1 data byte
            // as end of stream). When whisper is active it must be sent as a
            // whisper packet too so whisper recipients stop playing.
            let packet = build_voice_packet(&targets, &[0]);
            engine.send_audio(packet);
            self.transmitting = false;
        }
    }
}

// ---------------------------------------------------------------------------
// Playback: mixer (48 kHz stereo) → device rate/channels/format
// ---------------------------------------------------------------------------

/// Per stream state of the playback pipeline.
struct PlaybackState {
    engine: Arc<AudioEngineShared>,
    out_channels: usize,
    /// 48 kHz stereo → device rate converter.
    converter: RateConverter,
    /// Scratch: one mixer pull (20 ms, stereo 48 kHz).
    pull: Vec<f32>,
    /// Scratch: resampled stereo samples at the device rate.
    resampled: Vec<f32>,
    /// Device-rate samples (device channels) waiting for the callback.
    outq: Vec<f32>,
    /// Smoothed playback ducking gain while transmitting.
    duck: Duck,
}

impl PlaybackState {
    fn new(engine: Arc<AudioEngineShared>, rate: u32, out_channels: usize) -> Self {
        Self {
            converter: RateConverter::new(TS_SAMPLE_RATE, rate, 2),
            out_channels,
            engine,
            pull: Vec::new(),
            resampled: Vec::new(),
            outq: Vec::new(),
            duck: Duck::new(),
        }
    }

    /// Fill one device callback from the mixer.
    fn fill<T: FromF32>(&mut self, data: &mut [T]) {
        // Local output mute zeroes everything (the server also stops sending
        // audio when the output mute is active).
        if self.engine.output_muted.load(Ordering::Relaxed) {
            for d in data.iter_mut() {
                *d = T::from_f32(0.0);
            }
            return;
        }

        let needed = data.len();
        // Produce device-rate samples until we have enough for this callback.
        // Bounded so a pathological device config can never spin forever.
        for _ in 0..64 {
            if self.outq.len() >= needed {
                break;
            }
            // Pull a 20 ms chunk from the mixer (48 kHz stereo). `fill_buffer`
            // adds into the buffer, so it must be zeroed first.
            self.pull.clear();
            self.pull.resize(FRAME_SAMPLES * 2, 0.0);
            let engine = &self.engine;
            {
                let mut handler = match engine.handler.lock() {
                    Ok(h) => h,
                    Err(_) => break, // poisoned; leave the rest silent
                };
                // Per-user talking detection: the processor runs before the
                // per-user volume is applied and receives each queue's slice.
                handler.fill_buffer_with_proc(&mut self.pull, |id, samples| {
                    let rms = if samples.is_empty() {
                        0.0
                    } else {
                        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
                    };
                    engine.note_remote_audio(id.0 as u64, rms_to_dbfs(rms));
                });
            }
            // Playback ducking while transmitting, after the mix and before
            // device rate/channel conversion. The echo canceller's reference
            // is the (post-duck) mono 48 kHz playback mix.
            let target = duck_target_gain(
                engine.duck_db(),
                engine.transmitting.load(Ordering::Relaxed),
            );
            self.duck.process(&mut self.pull, 2, target);
            // Notification sounds mix additively into the output mix.
            if let Ok(mut notifications) = engine.notifications.lock() {
                notifications.mix_into(&mut self.pull, engine.notification_volume());
            }
            if engine.echo_cancellation.load(Ordering::Relaxed) {
                if let Ok(mut echo) = engine.echo.lock() {
                    echo.push_reference_stereo(&self.pull);
                }
            }
            let before = self.outq.len();
            self.resampled.clear();
            self.converter.process(&self.pull, &mut self.resampled);
            // Channel mapping: mixer stereo → device channels.
            for frame in self.resampled.chunks(2) {
                match self.out_channels {
                    1 => self.outq.push((frame[0] + frame[1]) * 0.5),
                    2 => {
                        self.outq.push(frame[0]);
                        self.outq.push(frame[1]);
                    }
                    n => {
                        for c in 0..n {
                            self.outq.push(frame[c % 2]);
                        }
                    }
                }
            }
            if self.outq.len() == before {
                // The mixer produced nothing usable; stop pulling.
                break;
            }
        }

        // Hand out exactly `needed` samples; anything the loop could not
        // produce stays silent (device without audio, poisoned mixer, …).
        let take = needed.min(self.outq.len());
        for (d, v) in data.iter_mut().zip(self.outq.drain(..take)) {
            *d = T::from_f32(v);
        }
        for d in data.iter_mut().skip(take) {
            *d = T::from_f32(0.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// The engine handle stored in the core. Owns the maintenance thread.
pub(crate) struct AudioEngine {
    shared: Arc<AudioEngineShared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Sender to the notification decode/cache worker (and its handle).
    notify_tx: Mutex<Option<Sender<NotifyMsg>>>,
    notify_thread: Mutex<Option<JoinHandle<()>>>,
}

impl AudioEngine {
    /// Create the engine and start the maintenance thread. Streams open in
    /// the background; a missing/failing device never makes the core
    /// unusable.
    pub(crate) fn new(core: &Arc<Inner>) -> Self {
        let shared = Arc::new(AudioEngineShared {
            core: Arc::downgrade(core),
            gate_threshold_bits: AtomicU32::new(GATE_DB_MIN.to_bits()),
            ptt_enabled: AtomicBool::new(false),
            ptt_pressed: AtomicBool::new(false),
            input_muted: AtomicBool::new(false),
            output_muted: AtomicBool::new(false),
            transmitting: AtomicBool::new(false),
            noise_reduction: AtomicBool::new(true),
            transient_suppression: AtomicBool::new(true),
            echo_cancellation: AtomicBool::new(false),
            duck_db_bits: AtomicU32::new(0.0f32.to_bits()),
            echo: Mutex::new(EchoCanceller::new()),
            talking: Mutex::new(TalkingTracker::new()),
            notification_dir: Mutex::new(None),
            notifications: Arc::new(Mutex::new(NotificationQueue::new())),
            notification_volume_bits: AtomicU32::new(1.0f32.to_bits()),
            user_settings: Mutex::new(HashMap::new()),
            whisper_targets: Mutex::new(WhisperTargets::default()),
            handler: Arc::new(Mutex::new(AudioHandler::new())),
            host: pick_host(),
            ctrl: Mutex::new(None),
        });

        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        *shared.ctrl.lock().unwrap() = Some(ctrl_tx);

        let thread_shared = shared.clone();
        let handle = std::thread::Builder::new()
            .name("tomospeak-audio".into())
            .spawn(move || maintenance_loop(thread_shared, ctrl_rx));
        let thread = match handle {
            Ok(handle) => Some(handle),
            // The core stays usable without audio.
            Err(e) => {
                tracing::error!("Failed to spawn the audio maintenance thread: {e}");
                None
            }
        };

        // Background notification decode/cache worker. Failure is non-fatal:
        // notification triggers are then quietly ignored.
        let (notify_tx, notify_rx) = std::sync::mpsc::channel();
        let notify_queue = shared.notifications.clone();
        let (notify_tx, notify_thread) = match std::thread::Builder::new()
            .name("tomospeak-notify".into())
            .spawn(move || notify_loop(notify_queue, notify_rx))
        {
            Ok(handle) => (Some(notify_tx), Some(handle)),
            Err(e) => {
                tracing::error!("Failed to spawn the notification worker thread: {e}");
                (None, None)
            }
        };

        Self {
            shared,
            thread: Mutex::new(thread),
            notify_tx: Mutex::new(notify_tx),
            notify_thread: Mutex::new(notify_thread),
        }
    }

    /// Clear all playback queues, VAD state and whisper targets (called when a
    /// connection ends so no stale talkers keep playing or stay marked).
    pub(crate) fn reset_mixer(&self) {
        if let Ok(mut handler) = self.shared.handler.lock() {
            handler.reset();
        }
        let _ = self.reset_talking();
        self.clear_whisper_targets();
    }

    /// Drain the talking state change queue.
    pub(crate) fn take_talking_changes(&self) -> Vec<TalkingChange> {
        match self.shared.talking.lock() {
            Ok(mut talking) => talking.take_changes(),
            Err(_) => Vec::new(),
        }
    }

    /// Current talking state for one client (false when unknown).
    pub(crate) fn talking_state(&self, client_id: u64) -> bool {
        match self.shared.talking.lock() {
            Ok(talking) => talking.state(client_id),
            Err(_) => false,
        }
    }

    /// Current whisper state for one client (false when unknown).
    pub(crate) fn whispering_state(&self, client_id: u64) -> bool {
        match self.shared.talking.lock() {
            Ok(talking) => talking.whispering_state(client_id),
            Err(_) => false,
        }
    }

    /// Record whether an incoming audio packet was a whisper packet with
    /// payload (plain audio or an end-of-stream packet clears the flag).
    pub(crate) fn note_incoming_packet(&self, client_id: u64, is_whisper: bool, has_payload: bool) {
        if let Ok(mut talking) = self.shared.talking.lock() {
            talking.note_whisper_packet(client_id, is_whisper, has_payload);
        }
    }

    /// Replace the outgoing whisper targets (empty lists = normal voice).
    pub(crate) fn set_whisper_targets(&self, clients: Vec<u16>, channels: Vec<u64>) {
        if let Ok(mut targets) = self.shared.whisper_targets.lock() {
            *targets = WhisperTargets { clients, channels };
        }
    }

    /// Disable whisper mode (normal channel voice).
    pub(crate) fn clear_whisper_targets(&self) {
        if let Ok(mut targets) = self.shared.whisper_targets.lock() {
            *targets = WhisperTargets::default();
        }
    }

    /// Clear VAD/talking state and return the clients that were talking.
    pub(crate) fn reset_talking(&self) -> Vec<u64> {
        match self.shared.talking.lock() {
            Ok(mut talking) => talking.reset(),
            Err(_) => Vec::new(),
        }
    }

    /// Stop the maintenance thread (drops the streams) and join it. Must be
    /// called before the core is destroyed.
    pub(crate) fn shutdown(&self) {
        if let Some(ctrl) = &*self.shared.ctrl.lock().unwrap() {
            let _ = ctrl.send(EngineMsg::Stop);
        }
        let handle = self.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        // Stop the notification worker (dropping streams first means no
        // playback callback can touch the notification queue afterwards).
        if let Some(tx) = self.notify_tx.lock().unwrap().take() {
            let _ = tx.send(NotifyMsg::Stop);
        }
        let notify_handle = self.notify_thread.lock().unwrap().take();
        if let Some(handle) = notify_handle {
            let _ = handle.join();
        }
    }

    /// Device list for one direction.
    pub(crate) fn device_list(&self, input: bool) -> String {
        self.shared.device_list(input)
    }

    /// Select a device by display name (None = system default) and restart
    /// the corresponding stream.
    pub(crate) fn set_device(&self, input: bool, name: Option<&str>) -> Result<(), String> {
        let device = self.shared.find_device(input, name)?;
        self.shared.set_device(input, Box::new(device));
        Ok(())
    }

    pub(crate) fn set_input_muted(&self, muted: bool) {
        self.shared.input_muted.store(muted, Ordering::Relaxed);
    }

    pub(crate) fn set_output_muted(&self, muted: bool) {
        self.shared.output_muted.store(muted, Ordering::Relaxed);
    }

    pub(crate) fn set_gate_threshold_db(&self, db: f32) {
        let db = db.clamp(GATE_DB_MIN, GATE_DB_MAX);
        self.shared
            .gate_threshold_bits
            .store(db.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn set_ptt_enabled(&self, enabled: bool) {
        self.shared.ptt_enabled.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_ptt_pressed(&self, pressed: bool) {
        self.shared.ptt_pressed.store(pressed, Ordering::Relaxed);
    }

    pub(crate) fn set_noise_reduction(&self, enabled: bool) {
        self.shared
            .noise_reduction
            .store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_transient_suppression(&self, enabled: bool) {
        self.shared
            .transient_suppression
            .store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_echo_cancellation(&self, enabled: bool) {
        self.shared
            .echo_cancellation
            .store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_playback_duck_db(&self, db: f32) {
        let db = db.clamp(DUCK_DB_MIN, DUCK_DB_MAX);
        self.shared
            .duck_db_bits
            .store(db.to_bits(), Ordering::Relaxed);
    }

    /// Set the notification sound folder (None = disabled). Validation is
    /// lazy: the directory is only touched when a sound is triggered.
    pub(crate) fn set_notification_dir(&self, dir: Option<&str>) {
        let path = dir.filter(|d| !d.is_empty()).map(PathBuf::from);
        if let Ok(mut slot) = self.shared.notification_dir.lock() {
            *slot = path;
        }
    }

    /// Set the notification playback gain (0..1, default 1.0). NaN ignored.
    pub(crate) fn set_notification_volume(&self, volume: f32) {
        if volume.is_nan() {
            return;
        }
        let volume = volume.clamp(0.0, 1.0);
        self.shared
            .notification_volume_bits
            .store(volume.to_bits(), Ordering::Relaxed);
    }

    /// Queue `"<dir>/<event>.wav"` for playback. Never blocks: sanitizing and
    /// resolve errors are silent by design.
    pub(crate) fn play_notification(&self, event: &str) {
        let Some(event) = sanitize_event(event) else {
            return;
        };
        let dir = match self.shared.notification_dir.lock() {
            Ok(slot) => slot.clone(),
            Err(_) => None,
        };
        let Some(dir) = dir else { return };
        if let Some(tx) = self.notify_tx.lock().unwrap().as_ref() {
            let _ = tx.send(NotifyMsg::Play {
                dir,
                event: event.to_owned(),
            });
        }
    }

    /// The shared mixer (filled by the connection task, drained by playback).
    pub(crate) fn mixer(&self) -> &Arc<Mutex<AudioHandler<ClientId>>> {
        &self.shared.handler
    }

    /// Playback gain for one user from the stored settings.
    pub(crate) fn gain_for(&self, client_id: u64) -> f32 {
        self.shared.gain_for(client_id)
    }

    /// Set (and clamp) the per user volume, in dB.
    pub(crate) fn set_user_volume(&self, client_id: u64, db: f32) -> f32 {
        self.shared.set_user_volume(client_id, db)
    }

    /// Mute/unmute one user's playback locally.
    pub(crate) fn set_user_muted(&self, client_id: u64, muted: bool) {
        self.shared.set_user_muted(client_id, muted);
    }
}

/// Pick the cpal host: the default host when it has devices, otherwise the
/// first host that does. On WSLg this selects PulseAudio (no ALSA cards),
/// elsewhere it is usually ALSA.
fn pick_host() -> cpal::Host {
    let default = cpal::default_host();
    let has_devices = |host: &cpal::Host| {
        host.input_devices().is_ok_and(|mut d| d.next().is_some())
            || host.output_devices().is_ok_and(|mut d| d.next().is_some())
    };
    if has_devices(&default) {
        return default;
    }
    for id in cpal::available_hosts() {
        if let Ok(host) = cpal::host_from_id(id) {
            if has_devices(&host) {
                tracing::info!(
                    ?id,
                    "Default audio host has no devices, using this one instead"
                );
                return host;
            }
        }
    }
    default
}

/// The maintenance thread: owns both cpal streams, reopens them on failure or
/// device changes, keeps them playing.
fn maintenance_loop(shared: Arc<AudioEngineShared>, rx: Receiver<EngineMsg>) {
    // Start with the system default devices; if none exist yet, the retry
    // pass below opens them as soon as a device appears.
    let mut input: Option<Side> = shared.host.default_input_device().map(Side::new);
    let mut output: Option<Side> = shared.host.default_output_device().map(Side::new);
    if input.is_none() {
        tracing::warn!("No default audio input device available; will retry");
    }
    if output.is_none() {
        tracing::warn!("No default audio output device available; will retry");
    }

    loop {
        // Handle control messages, waking regularly for retries.
        match rx.recv_timeout(RETRY_INTERVAL) {
            Ok(EngineMsg::Stop) => break,
            Ok(EngineMsg::SetDevice {
                input: is_input,
                device,
            }) => {
                let side = if is_input { &mut input } else { &mut output };
                *side = Some(Side::new(*device));
                if let Some(side) = side {
                    side.open(&shared, is_input);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {} // retry pass below
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // Retry dead/unopened streams.
        for (is_input, side) in [(true, &mut input), (false, &mut output)] {
            let Some(side) = side else { continue };
            if side.stream.is_none() || side.dead.load(Ordering::Relaxed) {
                side.dead.store(false, Ordering::Relaxed);
                side.stream = None; // drop a dead stream before reopening
                side.open(&shared, is_input);
            }
            if let Some(stream) = &side.stream {
                if let Err(e) = stream.play() {
                    tracing::warn!("Failed to start {} stream: {e}", dir_name(is_input));
                }
            }
        }
    }
    // Dropping the sides drops the cpal streams and their callbacks.
}

/// One capture/playback side of the engine (device + open stream).
struct Side {
    device: Device,
    stream: Option<Stream>,
    dead: Arc<AtomicBool>,
}

impl Side {
    fn new(device: Device) -> Self {
        Self {
            device,
            stream: None,
            dead: Arc::new(AtomicBool::new(false)),
        }
    }

    fn open(&mut self, shared: &Arc<AudioEngineShared>, input: bool) {
        let res = if input {
            open_input_stream(shared, &self.device, self.dead.clone())
        } else {
            open_output_stream(shared, &self.device, self.dead.clone())
        };
        match res {
            Ok(stream) => {
                tracing::info!("Opened {} audio device: {}", dir_name(input), self.device);
                self.stream = Some(stream);
            }
            Err(e) => {
                tracing::warn!(
                    "Failed to open {} audio device (will retry): {e}",
                    dir_name(input)
                );
            }
        }
    }
}

fn open_input_stream(
    shared: &Arc<AudioEngineShared>,
    device: &Device,
    dead: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let (config, format) = pick_config(device, true, 1)?;
    tracing::info!(
        "Capture config: {} Hz, {} ch, {format:?}",
        config.sample_rate,
        config.channels
    );
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let engine = shared.clone();
    let err_dead = dead.clone();

    macro_rules! build {
        ($t:ty) => {{
            let mut state = CaptureState::new(engine.clone(), rate, channels);
            device
                .build_input_stream(
                    config.clone(),
                    move |data: &[$t], _| state.process::<$t>(data),
                    move |_err| err_dead.store(true, Ordering::Relaxed),
                    OPEN_TIMEOUT,
                )
                .map_err(|e| format!("cpal error: {e}"))
        }};
    }

    match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        other => Err(format!("unsupported capture sample format {other:?}")),
    }
}

fn open_output_stream(
    shared: &Arc<AudioEngineShared>,
    device: &Device,
    dead: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let (config, format) = pick_config(device, false, 2)?;
    tracing::info!(
        "Playback config: {} Hz, {} ch, {format:?}",
        config.sample_rate,
        config.channels
    );
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let engine = shared.clone();
    let err_dead = dead.clone();

    macro_rules! build {
        ($t:ty) => {{
            let mut state = PlaybackState::new(engine.clone(), rate, channels);
            device
                .build_output_stream(
                    config.clone(),
                    move |data: &mut [$t], _| state.fill::<$t>(data),
                    move |_err| err_dead.store(true, Ordering::Relaxed),
                    OPEN_TIMEOUT,
                )
                .map_err(|e| format!("cpal error: {e}"))
        }};
    }

    match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        other => Err(format!("unsupported playback sample format {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_to_level_maps_the_specified_range() {
        assert_eq!(db_to_level(0.0), 1.0);
        assert_eq!(db_to_level(-50.0), 0.0);
        assert!((db_to_level(-25.0) - 0.5).abs() < 1e-6);
        // Below the floor and above 0 dBFS clamps.
        assert_eq!(db_to_level(-120.0), 0.0);
        assert_eq!(db_to_level(10.0), 1.0);
    }

    #[test]
    fn rms_to_dbfs_is_the_standard_formula() {
        // Full scale sine RMS = 1/√2 ≈ -3 dBFS.
        let db = rms_to_dbfs((0.5f32).sqrt());
        assert!((db - (-3.0103)).abs() < 0.01, "{db}");
        assert_eq!(rms_to_dbfs(0.0), -120.0);
        assert_eq!(rms_to_dbfs(1.0), 0.0);
    }

    #[test]
    fn gate_transmits_only_when_allowed() {
        let open = |muted, ptt_on, ptt| should_transmit(-30.0, -50.0, muted, ptt_on, ptt);
        assert!(open(false, false, false));
        assert!(!open(true, false, false), "input muted must gate");
        assert!(
            !open(false, true, false),
            "PTT enabled but not pressed must gate"
        );
        assert!(open(false, true, true), "PTT enabled and pressed transmits");

        // Below the threshold: silent.
        assert!(!should_transmit(-51.0, -50.0, false, false, false));
        // Exactly at the threshold transmits (>=).
        assert!(should_transmit(-50.0, -50.0, false, false, false));
    }

    #[test]
    fn user_volume_gain_is_pow_10_and_clamped() {
        assert!((user_volume_gain(0.0, false) - 1.0).abs() < 1e-6);
        assert!((user_volume_gain(20.0, false) - 10.0).abs() < 1e-5);
        assert!((user_volume_gain(-20.0, false) - 0.1).abs() < 1e-6);
        assert!((user_volume_gain(-60.0, false) - 0.001).abs() < 1e-7);
        // Clamped to -60..+30.
        assert!((user_volume_gain(-100.0, false) - 0.001).abs() < 1e-7);
        assert!((user_volume_gain(40.0, false) - user_volume_gain(30.0, false)).abs() < 1e-5);
        assert_eq!(user_volume_gain(0.0, true), 0.0, "muted users are silent");
    }

    #[test]
    fn rate_converter_is_exact_at_same_rate() {
        let mut conv = RateConverter::new(48_000, 48_000, 1);
        let input: Vec<f32> = (0..1000).map(|i| (i as f32) * 0.001).collect();
        let mut out = Vec::new();
        conv.process(&input, &mut out);
        // One output is deferred (it needs the next callback as right
        // interpolation neighbour), everything else passes through exactly.
        assert_eq!(out.len(), input.len() - 1);
        for (a, b) in out.iter().zip(&input) {
            assert!((a - b).abs() < 1e-6);
        }
        // The deferred sample is emitted first in the next callback, then the
        // new samples pass through exactly again.
        let mut out2 = Vec::new();
        conv.process(&input, &mut out2);
        assert_eq!(out2.len(), input.len());
        assert!((out2[0] - input[input.len() - 1]).abs() < 1e-6);
        for (a, b) in out2[1..].iter().zip(&input) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn rate_converter_produces_the_right_length_and_carries_phase() {
        // One long signal, resampled in one go…
        let rate_from = 44_100u32;
        let rate_to = 48_000u32;
        let total_frames = 44_100; // one second
        let input: Vec<f32> = (0..total_frames)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / rate_from as f32).sin())
            .collect();

        let mut whole = RateConverter::new(rate_from, rate_to, 1);
        let mut whole_out = Vec::new();
        whole.process(&input, &mut whole_out);

        // …and the same signal split into callbacks must give the same result.
        let mut split = RateConverter::new(rate_from, rate_to, 1);
        let mut split_out = Vec::new();
        for chunk in input.chunks(441) {
            split.process(chunk, &mut split_out);
        }
        assert_eq!(split_out.len(), whole_out.len());
        // One output stays deferred per stream; the rest tracks the rate.
        let expected = (total_frames as f64 - 1.0) * f64::from(rate_to) / f64::from(rate_from);
        assert!(
            (whole_out.len() as f64 - expected).abs() < 2.0,
            "{}",
            whole_out.len()
        );
        for (a, b) in whole_out.iter().zip(&split_out) {
            assert!((a - b).abs() < 1e-5, "{a} vs {b}");
        }
    }

    #[test]
    fn rate_converter_downsamples_stereo() {
        let mut conv = RateConverter::new(48_000, 24_000, 2);
        // 100 stereo frames = 200 samples → ~50 stereo frames = 100 samples.
        let input: Vec<f32> = (0..200).map(|i| ((i / 2) as f32) * 0.01).collect();
        let mut out = Vec::new();
        conv.process(&input, &mut out);
        let out_frames = out.len() / 2;
        assert!((out_frames as f32 - 50.0).abs() <= 1.0, "{out_frames}");
    }

    #[test]
    fn sample_format_conversions_round_trip_roughly() {
        // f32 → i16 → f32 round trips with 1/32768 tolerance.
        for v in [-1.0f32, -0.5, 0.0, 0.5, 1.0] {
            let back = i16::from_f32(v).to_f32();
            assert!((back - v).abs() <= 1.0 / 32767.0, "{v} -> {back}");
        }
        assert_eq!(u8::from_f32(0.0), 128);
        assert_eq!(u8::from_f32(-1.0), 1);
        assert_eq!(u8::from_f32(1.0), 255);
        assert_eq!(i16::from_f32(-1.0), i16::MIN + 1); // clamped scaling
    }

    /// Opus encode → wire packet → `AudioHandler` decode loopback: the
    /// decoded audio must be non-silent and contain the sine's energy. No
    /// audio hardware involved.
    #[test]
    fn opus_encode_decode_loopback_is_not_silent() {
        use tsproto_packets::packets::{Direction, InAudioBuf};

        let encoder = Encoder::new(
            OpusSampleRate::Hz48000,
            OpusChannels::Mono,
            Application::Voip,
        )
        .unwrap();
        let mut handler = AudioHandler::<ClientId>::new();
        let sender = ClientId(7);

        // Send 5 packets of a 440 Hz sine (each 20 ms, mono 48 kHz).
        let mut opus_out = [0u8; MAX_OPUS_FRAME_SIZE];
        for id in 0u16..5 {
            let frame: Vec<f32> = (0..FRAME_SAMPLES)
                .map(|i| {
                    (std::f32::consts::TAU * 440.0 * ((id as usize * FRAME_SAMPLES + i) as f32)
                        / TS_SAMPLE_RATE as f32)
                        .sin()
                })
                .collect();
            let len = encoder.encode_float(&frame, &mut opus_out).unwrap();
            assert!(len > 1);
            let packet = OutAudio::new(&AudioData::S2C {
                id,
                codec: CodecType::OpusVoice,
                from: sender.0,
                data: &opus_out[..len],
            });
            let input = InAudioBuf::try_new(Direction::S2C, packet.into_vec()).unwrap();
            // The first packet creates the queue and reports the talker.
            let started = handler.handle_packet(sender, input).unwrap();
            let expected = if id == 0 { Some(sender) } else { None };
            assert_eq!(started, expected, "packet {id}");
        }

        // Pull the decoded audio: 5 packets → up to 5 × 20 ms of stereo.
        let mut got_samples = 0usize;
        let mut energy = 0.0f32;
        for _ in 0..20 {
            let mut buf = vec![0.0f32; FRAME_SAMPLES * 2];
            handler.fill_buffer(&mut buf);
            energy += buf.iter().map(|s| s * s).sum::<f32>();
            got_samples += buf.len();
            if handler.get_queues().is_empty() {
                break;
            }
        }
        assert!(got_samples > 0, "the mixer must have produced samples");
        let rms = (energy / got_samples as f32).sqrt();
        assert!(rms > 0.01, "decoded sine should be loud, rms = {rms}");
    }

    #[test]
    fn talking_vad_reports_only_changes_and_honours_hangover() {
        let mut tracker = TalkingTracker::new();
        assert!(!tracker.state(7));

        // Loud audio: silence → talking, one change recorded.
        tracker.remote_audio(7, -30.0);
        assert!(tracker.state(7));
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: true,
                whispering: false
            }]
        );
        // Continuous loud levels do not produce more changes.
        tracker.remote_audio(7, -20.0);
        assert!(tracker.take_changes().is_empty());

        // Below threshold: stays talking during the 600 ms hangover.
        for _ in 0..(VAD_HANGOVER_FRAMES - 1) {
            tracker.remote_audio(7, -70.0);
            assert!(tracker.state(7), "still in hangover");
        }
        assert!(tracker.take_changes().is_empty());
        // One more silent frame ends the hangover, recording talking = false.
        tracker.remote_audio(7, -70.0);
        assert!(!tracker.state(7));
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: false,
                whispering: false
            }]
        );

        // A brief dip resets the hangover counter while talking resumes.
        tracker.remote_audio(7, -30.0);
        tracker.take_changes();
        for _ in 0..(VAD_HANGOVER_FRAMES - 2) {
            tracker.remote_audio(7, -70.0);
        }
        tracker.remote_audio(7, -30.0); // loud again before hangover expires
        for _ in 0..(VAD_HANGOVER_FRAMES + 2) {
            tracker.remote_audio(7, -70.0);
        }
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: false,
                whispering: false
            }]
        );
    }

    #[test]
    fn talking_tracker_own_transmit_and_reset() {
        let mut tracker = TalkingTracker::new();
        tracker.set(3, true);
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 3,
                talking: true,
                whispering: false
            }]
        );
        tracker.set(3, true); // duplicate: no new change
        tracker.set(9, false); // unknown false: no change
        assert!(tracker.take_changes().is_empty());
        tracker.set(5, true);
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 5,
                talking: true,
                whispering: false
            }]
        );

        // Reset returns everyone currently talking and clears the queue/state.
        tracker.set(3, false); // queued change is discarded by reset
        let mut active = tracker.reset();
        active.sort_unstable();
        assert_eq!(active, vec![5]);
        assert!(!tracker.state(5));
        assert!(tracker.take_changes().is_empty());
    }

    #[test]
    fn whisper_packet_builder_switches_between_c2s_and_c2s_whisper() {
        // Empty targets → normal channel voice.
        let normal = build_voice_packet(&WhisperTargets::default(), &[1, 2, 3]);
        let parsed = normal.packet().into_audio().unwrap();
        assert!(matches!(
            parsed.data(),
            AudioData::C2S { data, .. } if *data == [1, 2, 3]
        ));

        // Configured targets → classic C2SWhisper with the target lists.
        let targets = WhisperTargets {
            clients: vec![5, 9],
            channels: vec![2, 7],
        };
        let whisper = build_voice_packet(&targets, &[4, 5]);
        let parsed = whisper.packet().into_audio().unwrap();
        match parsed.data() {
            AudioData::C2SWhisper {
                id,
                codec,
                channels,
                clients,
                data,
            } => {
                assert_eq!(*id, 0);
                assert_eq!(*codec, CodecType::OpusVoice);
                assert_eq!(channels, &vec![2, 7]);
                assert_eq!(clients, &vec![5, 9]);
                assert_eq!(*data, &[4, 5]);
            }
            other => panic!("expected C2SWhisper, got {other:?}"),
        }

        // The end-of-speech marker must also be a whisper packet.
        let end = build_voice_packet(&targets, &[0]);
        let parsed = end.packet().into_audio().unwrap();
        assert!(matches!(
            parsed.data(),
            AudioData::C2SWhisper { data, .. } if *data == [0]
        ));
    }

    #[test]
    fn whisper_state_tracks_incoming_packets_and_resets() {
        let mut tracker = TalkingTracker::new();
        assert!(!tracker.whispering_state(7));

        // A whisper packet with payload marks the sender as whispering.
        tracker.note_whisper_packet(7, true, true);
        assert!(tracker.whispering_state(7));
        assert!(!tracker.state(7));
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: false,
                whispering: true
            }]
        );

        // VAD then marks them talking while the whisper flag is preserved.
        tracker.remote_audio(7, -20.0);
        assert!(tracker.state(7));
        assert!(tracker.whispering_state(7));
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: true,
                whispering: true
            }]
        );

        // A normal (non-whisper) packet clears the whisper flag but not VAD.
        tracker.note_whisper_packet(7, false, true);
        assert!(tracker.state(7));
        assert!(!tracker.whispering_state(7));
        assert_eq!(
            tracker.take_changes(),
            vec![TalkingChange {
                client_id: 7,
                talking: true,
                whispering: false
            }]
        );

        // A whisper end-of-stream packet clears the flag without payload.
        tracker.note_whisper_packet(7, true, true);
        tracker.take_changes();
        tracker.note_whisper_packet(7, true, false);
        assert!(!tracker.whispering_state(7));

        // Reset also returns clients that were only whispering.
        tracker.note_whisper_packet(8, true, true);
        tracker.take_changes();
        let mut active = tracker.reset();
        active.sort_unstable();
        assert_eq!(active, vec![7, 8]);
        assert!(!tracker.whispering_state(8));
        assert!(tracker.take_changes().is_empty());
    }
}
