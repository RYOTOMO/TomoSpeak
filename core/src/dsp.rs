//! Offline-testable DSP blocks (M4): noise reduction, transient suppression,
//! single-channel NLMS echo cancellation and playback ducking.
//!
//! All blocks operate on 48 kHz mono frames (except the ducking gain, which is
//! applied to the interleaved playback mix) and keep their state across calls.

/// Noise reduction: attenuation applied to the noise floor (soft expander).
const NR_MIN_GAIN_DB: f32 = -14.0;
/// Below this many dB above the noise floor the minimum gain is applied.
const NR_LOW_DB: f32 = 4.0;
/// Above this many dB above the floor the signal passes unchanged.
const NR_HIGH_DB: f32 = 12.0;
/// Per-frame (20 ms) smoothing: fast opening on speech, slow closing.
const NR_ATTACK_COEF: f32 = 0.95;
const NR_RELEASE_COEF: f32 = 0.12;
/// Noise floor tracking: fast downward, slow upward (per 20 ms frame).
const NR_FLOOR_DOWN_COEF: f32 = 0.25;
const NR_FLOOR_UP_COEF: f32 = 0.0025;

/// Transient suppression: gain dip applied to a detected transient.
const TS_MIN_GAIN_DB: f32 = -10.0;
/// Per-frame (20 ms) release after a transient (tau ≈ 120 ms).
const TS_RELEASE_COEF: f32 = 0.15;
/// Short-time high-frequency (first-difference) energy ratio threshold.
const TS_HF_RATIO_THRESHOLD: f32 = 0.8;
/// Crest factor (peak / RMS) threshold for a click-like transient.
const TS_CREST_THRESHOLD: f32 = 4.0;
/// Level jump from the previous frame considered transient-like (dB).
const TS_LEVEL_JUMP_DB: f32 = 10.0;

/// Echo canceller: filter length (1024 taps ≈ 21 ms at 48 kHz).
pub(crate) const ECHO_TAPS: usize = 1024;
/// Reference ring capacity: one 20 ms frame plus the filter history.
const ECHO_REF_CAP: usize = 4096;
/// Conservative NLMS step size.
const ECHO_MU: f32 = 0.05;
/// Weight leakage keeps the filter from drifting (small relative to the NLMS
/// step so it does not bias the converged weights).
const ECHO_LEAK: f32 = 1e-6;
/// Consecutive frames with residual > input before the filter is reset.
const ECHO_DIVERGENCE_FRAMES: u32 = 8;
const ECHO_EPS: f32 = 1e-6;

/// Playback ducking: maximum attenuation in dB.
pub(crate) const DUCK_DB_MAX: f32 = 40.0;
/// Gain smoothing time constant (about 100 ms to settle).
const DUCK_TAU_SECS: f32 = 0.015;
const DUCK_SAMPLE_RATE: f32 = 48_000.0;

fn rms_db(buf: &[f32]) -> f32 {
    if buf.is_empty() {
        return -120.0;
    }
    let sum_sq: f32 = buf.iter().map(|s| s * s).sum();
    let rms = (sum_sq / buf.len() as f32).sqrt();
    if rms <= f32::EPSILON {
        -120.0
    } else {
        20.0 * rms.log10()
    }
}

fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Soft-expander noise reducer with a slowly adapting noise floor.
pub(crate) struct NoiseReducer {
    initialized: bool,
    floor_db: f32,
    gain: f32,
}

impl NoiseReducer {
    pub(crate) fn new() -> Self {
        Self {
            initialized: false,
            floor_db: -120.0,
            gain: 1.0,
        }
    }

    pub(crate) fn process(&mut self, frame: &mut [f32]) {
        if frame.is_empty() {
            return;
        }
        let db = rms_db(frame);
        if !self.initialized {
            self.initialized = true;
            self.floor_db = db;
        } else if db < self.floor_db {
            self.floor_db += (db - self.floor_db) * NR_FLOOR_DOWN_COEF;
        } else {
            self.floor_db += (db - self.floor_db) * NR_FLOOR_UP_COEF;
        }

        let above = db - self.floor_db;
        let t = ((above - NR_LOW_DB) / (NR_HIGH_DB - NR_LOW_DB)).clamp(0.0, 1.0);
        let target = db_to_gain(NR_MIN_GAIN_DB * (1.0 - t));
        let coef = if target > self.gain {
            NR_ATTACK_COEF
        } else {
            NR_RELEASE_COEF
        };
        let new_gain = self.gain + (target - self.gain) * coef;

        // Interpolate across the frame to avoid zipper noise.
        let g0 = self.gain;
        let n = frame.len() as f32;
        for (i, s) in frame.iter_mut().enumerate() {
            let g = g0 + (new_gain - g0) * ((i + 1) as f32 / n);
            *s *= g;
        }
        self.gain = new_gain;
    }
}

impl Default for NoiseReducer {
    fn default() -> Self {
        Self::new()
    }
}

/// Broadband transient (keyboard click, pop) suppressor: detects sudden
/// high-frequency energy / level jumps and applies a short gain dip that
/// releases over ~120 ms.
pub(crate) struct TransientSuppressor {
    prev_db: Option<f32>,
    prev_sample: f32,
    gain: f32,
}

impl TransientSuppressor {
    pub(crate) fn new() -> Self {
        Self {
            prev_db: None,
            prev_sample: 0.0,
            gain: 1.0,
        }
    }

    pub(crate) fn process(&mut self, frame: &mut [f32]) {
        if frame.is_empty() {
            return;
        }
        let db = rms_db(frame);
        let energy: f32 = frame.iter().map(|s| s * s).sum();
        let mut diff_energy = 0.0f32;
        let mut prev = self.prev_sample;
        let mut peak = 0.0f32;
        for &s in frame.iter() {
            let d = s - prev;
            diff_energy += d * d;
            peak = peak.max(s.abs());
            prev = s;
        }
        self.prev_sample = *frame.last().unwrap_or(&0.0);

        let rms = (energy / frame.len() as f32).sqrt();
        let crest = peak / (rms + 1e-9);
        let hf_ratio = diff_energy / (energy + 1e-12);
        let level_jump = self
            .prev_db
            .is_some_and(|prev_db| db - prev_db > TS_LEVEL_JUMP_DB);
        let transient = (hf_ratio > TS_HF_RATIO_THRESHOLD
            && (crest > TS_CREST_THRESHOLD || level_jump))
            || (level_jump && crest > TS_CREST_THRESHOLD);
        self.prev_db = Some(db);

        let min_gain = db_to_gain(TS_MIN_GAIN_DB);
        if transient {
            // Fast attack: attenuate the whole frame including the click.
            self.gain = min_gain;
            for s in frame.iter_mut() {
                *s *= self.gain;
            }
        } else {
            let new_gain = self.gain + (1.0 - self.gain) * TS_RELEASE_COEF;
            let g0 = self.gain;
            let n = frame.len() as f32;
            for (i, s) in frame.iter_mut().enumerate() {
                let g = g0 + (new_gain - g0) * ((i + 1) as f32 / n);
                *s *= g;
            }
            self.gain = new_gain;
        }
    }
}

impl Default for TransientSuppressor {
    fn default() -> Self {
        Self::new()
    }
}

/// Reference history shared between the playback and capture paths, plus the
/// NLMS filter coefficients. Single-channel, 48 kHz, 1024 taps.
pub(crate) struct EchoCanceller {
    coeffs: Vec<f32>,
    ref_ring: Vec<f32>,
    write_pos: u64,
    filled: usize,
    diverge_count: u32,
    reset_count: u32,
}

impl EchoCanceller {
    pub(crate) fn new() -> Self {
        Self {
            coeffs: vec![0.0; ECHO_TAPS],
            ref_ring: vec![0.0; ECHO_REF_CAP],
            write_pos: 0,
            filled: 0,
            diverge_count: 0,
            reset_count: 0,
        }
    }

    /// Feed recently played mono 48 kHz samples into the reference ring.
    #[cfg(test)]
    pub(crate) fn push_reference(&mut self, samples: &[f32]) {
        for &s in samples {
            let idx = (self.write_pos as usize) % ECHO_REF_CAP;
            self.ref_ring[idx] = s;
            self.write_pos = self.write_pos.wrapping_add(1);
        }
        self.filled = (self.filled + samples.len()).min(ECHO_REF_CAP);
    }

    /// Feed the stereo 48 kHz playback mix downmixed to mono.
    pub(crate) fn push_reference_stereo(&mut self, stereo: &[f32]) {
        for frame in stereo.chunks(2) {
            let mono = if frame.len() == 2 {
                (frame[0] + frame[1]) * 0.5
            } else {
                frame[0]
            };
            let idx = (self.write_pos as usize) % ECHO_REF_CAP;
            self.ref_ring[idx] = mono;
            self.write_pos = self.write_pos.wrapping_add(1);
            self.filled = (self.filled + 1).min(ECHO_REF_CAP);
        }
    }

    /// Reference sample `age` samples before the newest pushed sample.
    fn reference(&self, age: usize) -> f32 {
        if age >= self.filled {
            return 0.0;
        }
        let idx = self.write_pos.wrapping_sub(1 + age as u64) as usize % ECHO_REF_CAP;
        self.ref_ring[idx]
    }

    /// Number of divergence-guard resets so far (diagnostics/tests).
    #[cfg(test)]
    pub(crate) fn reset_count(&self) -> u32 {
        self.reset_count
    }

    /// Cancel echo from one mono 48 kHz capture frame in place.
    pub(crate) fn process_frame(&mut self, mic: &mut [f32]) {
        let n = mic.len();
        if n == 0 {
            return;
        }
        let mut input_energy = 0.0f32;
        let mut residual_energy = 0.0f32;
        let leak = 1.0 - ECHO_LEAK;
        for (i, sample) in mic.iter_mut().enumerate() {
            let d = *sample;
            input_energy += d * d;
            let base_age = n - 1 - i;
            let mut y = 0.0f32;
            let mut x_energy = 0.0f32;
            for k in 0..ECHO_TAPS {
                let x = self.reference(base_age + k);
                y += self.coeffs[k] * x;
                x_energy += x * x;
            }
            let e = d - y;
            let step = ECHO_MU * e / (ECHO_EPS + x_energy);
            for k in 0..ECHO_TAPS {
                let x = self.reference(base_age + k);
                self.coeffs[k] = self.coeffs[k] * leak + step * x;
            }
            *sample = e;
            residual_energy += e * e;
        }

        // Divergence guard: if the residual is consistently louder than the
        // microphone input, reset the filter instead of amplifying echo.
        if residual_energy > input_energy + 1e-12 {
            self.diverge_count += 1;
            if self.diverge_count >= ECHO_DIVERGENCE_FRAMES {
                self.coeffs.fill(0.0);
                self.diverge_count = 0;
                self.reset_count += 1;
            }
        } else {
            self.diverge_count = 0;
        }
    }
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

/// Linear ducking gain for a dB setting and transmit flag.
pub(crate) fn duck_target_gain(duck_db: f32, transmitting: bool) -> f32 {
    if !transmitting || duck_db <= 0.0 {
        1.0
    } else {
        let db = duck_db.clamp(0.0, DUCK_DB_MAX);
        10.0f32.powf(-db / 20.0)
    }
}

/// Playback ducking gain smoother (per 48 kHz sample, tau ≈ 20 ms → settles
/// within ~100 ms).
pub(crate) struct Duck {
    gain: f32,
}

impl Duck {
    pub(crate) fn new() -> Self {
        Self { gain: 1.0 }
    }

    #[cfg(test)]
    pub(crate) fn gain(&self) -> f32 {
        self.gain
    }

    /// Apply the smoothed gain to an interleaved 48 kHz buffer.
    pub(crate) fn process(&mut self, buf: &mut [f32], channels: usize, target: f32) {
        let channels = channels.max(1);
        let alpha = 1.0 - (-1.0f32 / (DUCK_TAU_SECS * DUCK_SAMPLE_RATE)).exp();
        for frame in buf.chunks_mut(channels) {
            self.gain += (target - self.gain) * alpha;
            for s in frame {
                *s *= self.gain;
            }
        }
    }
}

impl Default for Duck {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin() * amp)
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn noise_reduction_suppresses_noise_and_preserves_speech() {
        let frame = crate::audio::FRAME_SAMPLES;
        // 1 s of 100 Hz-ish low noise (0.01 amplitude), then 0.5 s speech-level
        // tone (0.3 amplitude), all in 20 ms frames.
        let noise = sine(100.0, 0.01, frame * 50);
        let speech = sine(600.0, 0.3, frame * 25);
        let mut nr = NoiseReducer::new();

        let mut noise_out = Vec::with_capacity(noise.len());
        for chunk in noise.chunks(frame) {
            let mut buf = chunk.to_vec();
            nr.process(&mut buf);
            noise_out.extend_from_slice(&buf);
        }
        // Compare the tail of the noise (after floor adaptation).
        let tail = frame * 10;
        let in_rms = rms(&noise[noise.len() - tail..]);
        let out_rms = rms(&noise_out[noise_out.len() - tail..]);
        assert!(
            out_rms < in_rms * 0.5,
            "noise floor should be attenuated: in {in_rms}, out {out_rms}"
        );

        let mut speech_out = Vec::with_capacity(speech.len());
        for chunk in speech.chunks(frame) {
            let mut buf = chunk.to_vec();
            nr.process(&mut buf);
            speech_out.extend_from_slice(&buf);
        }
        // Ignore the first 60 ms (opening), speech must pass nearly unchanged.
        let skip = frame * 3;
        let in_speech = rms(&speech[skip..]);
        let out_speech = rms(&speech_out[skip..]);
        assert!(
            out_speech > in_speech * 0.8,
            "speech should pass: in {in_speech}, out {out_speech}"
        );
    }

    #[test]
    fn transient_suppression_attenuates_a_click() {
        let frame = crate::audio::FRAME_SAMPLES;
        let mut signal = sine(300.0, 0.05, frame * 6);
        // Inject a sharp broadband click in the middle frame.
        let click_pos = frame * 3 + 400;
        signal[click_pos] = 0.9;
        signal[click_pos + 1] = -0.7;
        signal[click_pos + 2] = 0.5;

        let mut ts = TransientSuppressor::new();
        let mut processed = signal.clone();
        for chunk in processed.chunks_mut(frame) {
            ts.process(chunk);
        }

        let in_peak = signal.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let out_peak = processed.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(
            out_peak < in_peak * 0.5,
            "click should be attenuated: in peak {in_peak}, out peak {out_peak}"
        );
        // Speech-ish frames away from the click pass essentially unchanged.
        let far_in = rms(&signal[..frame * 2]);
        let far_out = rms(&processed[..frame * 2]);
        assert!(
            far_out > far_in * 0.9,
            "quiet signal passes: {far_in} vs {far_out}"
        );
    }

    fn pseudo_noise(seed: u32, frames: usize, amp: f32) -> Vec<f32> {
        let mut x = seed;
        (0..frames)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let v = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
                v * amp
            })
            .collect()
    }

    #[test]
    fn nlms_cancels_delayed_scaled_reference() {
        let frame = crate::audio::FRAME_SAMPLES;
        let total = frame * 100; // 2 s
        let reference = pseudo_noise(0x1234_5678, total, 0.3);
        let delay = 120usize;
        let mut mic = vec![0.0f32; total];
        for i in delay..total {
            mic[i] = reference[i - delay] * 0.5;
        }

        let mut ec = EchoCanceller::new();
        let mut input_energy = 0.0f32;
        let mut residual_energy = 0.0f32;
        for start in (0..total).step_by(frame) {
            let end = (start + frame).min(total);
            ec.push_reference(&reference[start..end]);
            let mut out = mic[start..end].to_vec();
            ec.process_frame(&mut out);
            // Measure after 1 s of adaptation.
            if start >= frame * 50 {
                input_energy += mic[start..end].iter().map(|s| s * s).sum::<f32>();
                residual_energy += out.iter().map(|s| s * s).sum::<f32>();
            }
        }
        assert!(input_energy > 0.0);
        assert!(
            residual_energy < input_energy * 0.1,
            "residual {residual_energy} should be much smaller than input {input_energy}"
        );
        assert_eq!(ec.reset_count(), 0);
    }

    #[test]
    fn nlms_divergence_guard_resets_the_filter() {
        let frame = crate::audio::FRAME_SAMPLES;
        let mut ec = EchoCanceller::new();
        // Force a diverging filter: nonzero reference, silent mic → residual
        // energy is always larger than the (zero) input energy.
        ec.coeffs = vec![100.0; ECHO_TAPS];
        ec.push_reference(&vec![0.5f32; frame]);
        for _ in 0..ECHO_DIVERGENCE_FRAMES {
            let mut mic = vec![0.0f32; frame];
            ec.process_frame(&mut mic);
        }
        assert!(
            ec.reset_count() >= 1,
            "divergence guard must reset the filter"
        );
        assert!(ec.coeffs.iter().all(|&c| c == 0.0));
    }

    #[test]
    fn duck_gain_math_and_smoothing_reach_target() {
        assert_eq!(duck_target_gain(12.0, false), 1.0);
        assert_eq!(duck_target_gain(0.0, true), 1.0);
        let expected = 10.0f32.powf(-12.0 / 20.0);
        assert!((duck_target_gain(12.0, true) - expected).abs() < 1e-5);
        // Clamped to 0..40 dB.
        assert!((duck_target_gain(999.0, true) - 0.01).abs() < 1e-5);
        assert_eq!(duck_target_gain(-5.0, true), 1.0);

        let mut duck = Duck::new();
        let target = duck_target_gain(20.0, true); // 0.1
        let mut buf = vec![1.0f32; crate::audio::FRAME_SAMPLES * 2];
        // After 100 ms (5 × 20 ms frames) the gain should have settled.
        for _ in 0..5 {
            for s in buf.iter_mut() {
                *s = 1.0;
            }
            duck.process(&mut buf, 2, target);
        }
        assert!(
            (duck.gain() - target).abs() < target.abs() * 0.02,
            "gain {} should reach {target}",
            duck.gain()
        );
        // Returns to unity when not transmitting.
        for _ in 0..5 {
            duck.process(&mut buf, 2, 1.0);
        }
        assert!(
            (duck.gain() - 1.0).abs() < 0.02,
            "gain returns to 1: {}",
            duck.gain()
        );
    }
}
