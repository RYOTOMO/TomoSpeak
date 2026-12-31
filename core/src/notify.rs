//! Notification sounds (M4): minimal 16-bit PCM WAV decoder, a background
//! decode/cache worker and a small queue mixed into the playback stream.
//!
//! The core stays dumb about *which* event should play what — the UI calls
//! `ts_play_notification` with a filename stem (e.g. `connected`).
//! `ts_play_notification` only queues work; file I/O and decoding happen on
//! the dedicated `tomospeak-notify` thread so the UI thread never blocks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use crate::audio::{RateConverter, TS_SAMPLE_RATE};

/// At most this many notifications are queued/playing at once.
pub(crate) const MAX_PENDING_NOTIFICATIONS: usize = 2;
/// Converted clips kept in the LRU cache.
const CACHE_CAPACITY: usize = 16;

/// A decoded 16-bit PCM WAV file (interleaved f32 in -1..1).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecodedWav {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

/// Validate a notification event name (a filename stem without extension).
/// Rejects empty names, path separators and `.`/`..` style components.
pub(crate) fn sanitize_event(event: &str) -> Option<&str> {
    if event.is_empty() {
        return None;
    }
    if event.contains('/') || event.contains('\\') || event.contains('.') {
        return None;
    }
    Some(event)
}

/// Parse a RIFF/WAVE file: only 16-bit PCM (format 1), mono/stereo, 8..96 kHz.
/// Returns `None` for anything else (including truncated files).
pub(crate) fn parse_wav(bytes: &[u8]) -> Option<DecodedWav> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut fmt: Option<(u16, u32)> = None; // (channels, sample_rate)
    let mut data: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos.checked_add(size)?;
        if end > bytes.len() {
            // Truncated chunk (e.g. cut in the middle of `data`).
            return None;
        }
        let body = &bytes[pos..end];
        if id == b"fmt " {
            if body.len() < 16 {
                return None;
            }
            let format = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let block_align = u16::from_le_bytes([body[12], body[13]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if format != 1 || bits != 16 || !(channels == 1 || channels == 2) {
                return None;
            }
            if !(8000..=96000).contains(&sample_rate) {
                return None;
            }
            if block_align != 0 && block_align != channels * 2 {
                return None;
            }
            fmt = Some((channels, sample_rate));
        } else if id == b"data" && data.is_none() {
            data = Some(body);
        }
        pos = end;
        if size % 2 == 1 && pos < bytes.len() {
            pos += 1;
        }
    }
    let (channels, sample_rate) = fmt?;
    let data = data?;
    let frame_bytes = usize::from(channels) * 2;
    if data.len() < frame_bytes || data.len() % frame_bytes != 0 {
        return None;
    }
    let mut samples = Vec::with_capacity(data.len() / 2);
    for pair in data.chunks_exact(2) {
        let v = i16::from_le_bytes([pair[0], pair[1]]);
        samples.push(f32::from(v) / 32768.0);
    }
    Some(DecodedWav {
        sample_rate,
        channels,
        samples,
    })
}

/// Convert decoded WAV samples to the engine's 48 kHz stereo f32 format.
pub(crate) fn convert_to_stereo_48k(wav: DecodedWav) -> Vec<f32> {
    let channels = usize::from(wav.channels).max(1);
    let mut input = wav.samples;
    // Give the linear resampler a right neighbour for the final output frame.
    if input.len() >= channels {
        let last = input[input.len() - channels..].to_vec();
        input.extend_from_slice(&last);
    }
    let mut converter = RateConverter::new(wav.sample_rate, TS_SAMPLE_RATE, channels);
    let mut resampled = Vec::new();
    converter.process(&input, &mut resampled);
    let mut stereo = Vec::with_capacity((resampled.len() / channels) * 2);
    if channels == 1 {
        for s in resampled {
            stereo.push(s);
            stereo.push(s);
        }
    } else {
        for frame in resampled.chunks(2) {
            if frame.len() == 2 {
                stereo.push(frame[0]);
                stereo.push(frame[1]);
            } else if let Some(&s) = frame.first() {
                stereo.push(s);
                stereo.push(s);
            }
        }
    }
    stereo
}

/// One queued notification: converted stereo 48 kHz samples and play cursor.
pub(crate) struct NotificationItem {
    pub event: String,
    pub samples: Arc<Vec<f32>>,
    pub pos: usize,
}

/// Pending/active notification sounds (bounded, replaced per event).
pub(crate) struct NotificationQueue {
    items: VecDeque<NotificationItem>,
}

impl NotificationQueue {
    pub(crate) fn new() -> Self {
        Self {
            items: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// Queue a notification; restarts/replaces the same event, drops the
    /// oldest entry when more than [`MAX_PENDING_NOTIFICATIONS`] are active.
    pub(crate) fn push(&mut self, event: String, samples: Arc<Vec<f32>>) {
        if samples.is_empty() {
            return;
        }
        if let Some(idx) = self.items.iter().position(|i| i.event == event) {
            self.items.remove(idx);
        }
        while self.items.len() >= MAX_PENDING_NOTIFICATIONS {
            self.items.pop_front();
        }
        self.items.push_back(NotificationItem {
            event,
            samples,
            pos: 0,
        });
    }

    /// Mix queued notification samples additively into a stereo 48 kHz
    /// buffer scaled by `gain` (0..1) and clamp the result to -1..1.
    pub(crate) fn mix_into(&mut self, buf: &mut [f32], gain: f32) {
        if self.items.is_empty() || buf.is_empty() {
            return;
        }
        let gain = if gain.is_nan() {
            0.0
        } else {
            gain.clamp(0.0, 1.0)
        };
        for item in self.items.iter_mut() {
            let remaining = item.samples.len().saturating_sub(item.pos);
            let take = remaining.min(buf.len());
            for (i, dst) in buf.iter_mut().take(take).enumerate() {
                *dst += item.samples[item.pos + i] * gain;
            }
            item.pos += take;
        }
        for s in buf.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        self.items.retain(|item| item.pos < item.samples.len());
    }

    #[cfg(test)]
    pub(crate) fn events(&self) -> Vec<String> {
        self.items.iter().map(|i| i.event.clone()).collect()
    }
}

impl Default for NotificationQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// Requests to the background notification worker.
pub(crate) enum NotifyMsg {
    Play { dir: PathBuf, event: String },
    Stop,
}

struct DecodeCache {
    capacity: usize,
    entries: HashMap<PathBuf, Arc<Vec<f32>>>,
    order: VecDeque<PathBuf>,
}

impl DecodeCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, path: &Path) -> Option<Arc<Vec<f32>>> {
        let value = self.entries.get(path).cloned()?;
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            self.order.remove(pos);
        }
        self.order.push_back(path.to_path_buf());
        Some(value)
    }

    fn insert(&mut self, path: PathBuf, samples: Arc<Vec<f32>>) {
        if self.entries.contains_key(&path) {
            if let Some(pos) = self.order.iter().position(|p| p == &path) {
                self.order.remove(pos);
            }
        } else if self.entries.len() >= self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
        self.order.push_back(path.clone());
        self.entries.insert(path, samples);
    }
}

fn load_wav(path: &Path) -> Result<Arc<Vec<f32>>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let wav = parse_wav(&bytes).ok_or_else(|| "not a supported 16-bit PCM wav".to_owned())?;
    let stereo = convert_to_stereo_48k(wav);
    if stereo.is_empty() {
        return Err("empty audio".to_owned());
    }
    Ok(Arc::new(stereo))
}

/// Background worker: resolve paths, decode/cache, push to the queue.
pub(crate) fn notify_loop(queue: Arc<Mutex<NotificationQueue>>, rx: Receiver<NotifyMsg>) {
    let mut cache = DecodeCache::new(CACHE_CAPACITY);
    let mut failed_logged: HashSet<PathBuf> = HashSet::new();
    while let Ok(msg) = rx.recv() {
        match msg {
            NotifyMsg::Stop => break,
            NotifyMsg::Play { dir, event } => {
                let path = dir.join(format!("{event}.wav"));
                let samples = match cache.get(&path) {
                    Some(samples) => Some(samples),
                    None => match load_wav(&path) {
                        Ok(samples) => {
                            cache.insert(path.clone(), samples.clone());
                            Some(samples)
                        }
                        Err(e) => {
                            if failed_logged.insert(path.clone()) {
                                tracing::debug!(
                                    "Notification sound unavailable ({}): {e}",
                                    path.display()
                                );
                            }
                            if failed_logged.len() > 128 {
                                failed_logged.clear();
                            }
                            None
                        }
                    },
                };
                if let Some(samples) = samples {
                    tracing::debug!(event, "Queued notification sound");
                    if let Ok(mut queue) = queue.lock() {
                        queue.push(event, samples);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Handcrafted 16-bit PCM WAV bytes: mono 44.1 kHz with `count` samples.
    fn make_wav(sample_rate: u32, channels: u16, bits: u16, data: &[i16]) -> Vec<u8> {
        let frame_bytes = u32::from(channels) * u32::from(bits / 8);
        let data_len = (data.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * frame_bytes).to_le_bytes());
        out.extend_from_slice(&(frame_bytes as u16).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for &s in data {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn wav_parser_accepts_mono_44k_and_stereo_48k() {
        let mono = make_wav(44_100, 1, 16, &[0, 16384, -16384, 32767]);
        let parsed = parse_wav(&mono).unwrap();
        assert_eq!(parsed.sample_rate, 44_100);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.samples.len(), 4);
        assert!((parsed.samples[1] - 0.5).abs() < 1e-4);

        let stereo = make_wav(48_000, 2, 16, &[0, 16384, -16384, 32767]);
        let parsed = parse_wav(&stereo).unwrap();
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.samples.len(), 4);

        // Converted output is 48 kHz stereo and non-empty.
        let converted = convert_to_stereo_48k(parsed);
        assert!(!converted.is_empty());
        assert_eq!(converted.len() % 2, 0);
    }

    #[test]
    fn wav_parser_rejects_wrong_bit_depth_and_truncated_files() {
        let wrong_bits = make_wav(48_000, 1, 8, &[0, 1, 2, 3]);
        assert!(parse_wav(&wrong_bits).is_none());

        let valid = make_wav(48_000, 1, 16, &[0; 100]);
        // Cut inside the data chunk.
        assert!(parse_wav(&valid[..valid.len() - 40]).is_none());
        // Bad magic.
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(parse_wav(&bad_magic).is_none());
    }

    #[test]
    fn event_names_are_sanitized() {
        assert_eq!(sanitize_event("connected"), Some("connected"));
        assert_eq!(
            sanitize_event("chat_message_inbound"),
            Some("chat_message_inbound")
        );
        assert_eq!(sanitize_event(""), None);
        assert_eq!(sanitize_event("."), None);
        assert_eq!(sanitize_event(".."), None);
        assert_eq!(sanitize_event("../connected"), None);
        assert_eq!(sanitize_event("sub/connected"), None);
        assert_eq!(sanitize_event("sub\\connected"), None);
        assert_eq!(sanitize_event("connected.wav"), None);
    }

    #[test]
    fn queue_limits_to_two_and_replaces_same_event() {
        let mut queue = NotificationQueue::new();
        let clip = Arc::new(vec![0.25f32; 16]);
        queue.push("a".into(), clip.clone());
        queue.push("b".into(), clip.clone());
        assert_eq!(queue.events(), vec!["a".to_owned(), "b".to_owned()]);
        // Third event drops the oldest.
        queue.push("c".into(), clip.clone());
        assert_eq!(queue.events(), vec!["b".to_owned(), "c".to_owned()]);
        assert_eq!(queue.len(), MAX_PENDING_NOTIFICATIONS);

        // Re-triggering b replaces it (restarts from position 0).
        let mut buf = vec![0.0f32; 4];
        queue.mix_into(&mut buf, 1.0);
        assert!((buf[0] - 0.5).abs() < 1e-6, "b + c mixed");
        let new_clip = Arc::new(vec![0.5f32; 16]);
        queue.push("b".into(), new_clip);
        assert_eq!(queue.events(), vec!["c".to_owned(), "b".to_owned()]);
        let item = queue.items.iter().find(|i| i.event == "b").unwrap();
        assert_eq!(item.pos, 0, "same-event trigger restarts playback");
    }

    #[test]
    fn queue_mix_is_additive_and_clamped() {
        let mut queue = NotificationQueue::new();
        queue.push("a".into(), Arc::new(vec![0.8f32; 4]));
        queue.push("b".into(), Arc::new(vec![0.8f32; 4]));
        let mut buf = vec![0.0f32; 4];
        queue.mix_into(&mut buf, 1.0);
        assert!(buf.iter().all(|&s| (s - 1.0).abs() < 1e-6));
        assert_eq!(queue.len(), 0, "finished clips are removed");
    }

    #[test]
    fn queue_mix_applies_volume_gain_and_clamps() {
        let mut queue = NotificationQueue::new();
        queue.push("a".into(), Arc::new(vec![0.8f32; 4]));
        let mut buf = vec![0.1f32; 4];
        queue.mix_into(&mut buf, 0.5);
        assert!(buf.iter().all(|&s| (s - 0.5).abs() < 1e-6), "0.1 + 0.8*0.5");
        // Out-of-range and NaN gains are sanitized.
        queue.push("b".into(), Arc::new(vec![0.5f32; 4]));
        let mut buf = vec![0.0f32; 4];
        queue.mix_into(&mut buf, 2.0);
        assert!(
            buf.iter().all(|&s| (s - 0.5).abs() < 1e-6),
            "clamped to 1.0"
        );
        queue.push("c".into(), Arc::new(vec![0.5f32; 4]));
        let mut buf = vec![0.0f32; 4];
        queue.mix_into(&mut buf, f32::NAN);
        assert!(buf.iter().all(|&s| s == 0.0), "NaN treated as silent");
        // Silent volume still consumes the clip so it does not replay later.
        assert_eq!(queue.len(), 0);
    }
}
