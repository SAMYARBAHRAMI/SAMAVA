//! Real-time DSP chain:
//! analyser tap -> 18 Hz DC/subsonic high-pass -> 5-band EQ -> bass shelf
//! -> dynamic de-esser (Auto EQ only) -> stereo width -> Samava Spatial
//! (Auto EQ only) -> reverb -> volume +
//! Auto EQ makeup -> lookahead limiter -> soft-clip safety.
//!
//! Manual vs automatic precedence (see `docs/AUTO_EQ.md`): the manual
//! EQ/Bass/Width/Reverb values are the user's base/trim and the only ones
//! persisted. While Auto EQ is on, the analysis adds its per-song values
//! on top (EQ/Bass additive dB, Width multiplicative so manual mono stays
//! mono, Reverb additive under the manual amount, plus Spatial and
//! loudness makeup). With Auto EQ off the automatic values are ignored
//! entirely: full bypass, manual settings heard exactly as set.
//! `Params::effective_*` exposes the combined values for display.
//!
//!
//! The sample path does no allocation, locking or blocking: parameters are
//! shared through atomics and smoothed to avoid clicks, and the Auto EQ
//! analysis tap hands chunks to a worker thread with `try_send`
//! (dropping a chunk is always preferable to stalling audio).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::Arc;
use std::time::Duration;

use rodio::source::SeekError;
use rodio::Source;

pub const EQ_FREQUENCIES: [f32; 5] = [60.0, 250.0, 1000.0, 4000.0, 12000.0];
pub const EQ_LABELS: [&str; 5] = ["60", "250", "1k", "4k", "12k"];
pub const BASS_FREQUENCY: f32 = 115.0;

/// Safety bound for the float chain before the limiter (+30 dBFS).
/// This is *not* a gain stage: manual + automatic boosts can
/// legitimately put a loud signal 20+ dB over full scale between
/// the EQ and the limiter (e.g. +12 dB manual 60 Hz shelf plus
/// +12 dB Bass on a full-scale bass tone), and the old +/-4.0
/// clamps hard-clipped that waveform in the de-esser/width stages
/// before the limiter could scale it down cleanly. 32.0 keeps
/// every realistic boost combination linear while still bounding
/// corrupt/huge input so no state can run away.
const INTERNAL_LIMIT: f32 = 32.0;
/// Limiter input bound (+24 dBFS). Chosen with the attack law
/// below: after one lookahead window the gain is within
/// exp(-6) of target, so even a sudden full-bound step emerges
/// at <= ~0.98, inside the soft-clip safety, never hard-clipped
/// at the old +/-4.0 (+12 dBFS) on merely loud boosted material.
const LIMITER_INPUT_LIMIT: f32 = 16.0;

fn atomic_f32(value: f32) -> AtomicU32 {
    AtomicU32::new(value.to_bits())
}
fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}
fn store(a: &AtomicU32, value: f32) {
    a.store(value.to_bits(), Ordering::Relaxed);
}

/// Parameters shared between the UI thread, the audio thread and the
/// Auto EQ analysis thread.
pub struct Params {
    pub eq_db: [AtomicU32; 5],
    pub auto_db: [AtomicU32; 5],
    pub auto_enabled: AtomicBool,
    /// Auto EQ strength factor 0.0..=1.0 (Gentle/Balanced/Strong).
    pub auto_strength: AtomicU32,
    pub bass_db: AtomicU32,
    /// 0.0 (mono) .. 2.0 (extra wide), 1.0 = unchanged.
    pub width: AtomicU32,
    /// 0.0 .. 0.6
    pub reverb: AtomicU32,
    /// Automatic Bass shelf offset in dB (Auto EQ on only, added to the
    /// manual Bass). Per-song, transient, never persisted.
    pub auto_bass_db: AtomicU32,
    /// Automatic Width factor (Auto EQ on only, multiplies the manual
    /// Width; 1.0 = neutral). Per-song, transient, never persisted.
    pub auto_width_factor: AtomicU32,
    /// Automatic Reverb amount (Auto EQ on only, added under the manual
    /// Reverb). Per-song, transient, never persisted.
    pub auto_reverb: AtomicU32,
    /// Automatic loudness/headroom makeup gain in dB (Auto EQ on only).
    pub auto_makeup_db: AtomicU32,
    /// 0.0 .. 1.0 master volume.
    pub volume: AtomicU32,
    /// Latest per-band spectrum level in dB (for the visualizer).
    pub spectrum_db: [AtomicU32; 5],
    /// Frames rendered for the current track (position = frames / rate).
    pub position_frames: AtomicU64,
    pub sample_rate: AtomicU32,
    /// Monotonic track/segment counter (ported from the main build).
    /// Every new `FxSource` (track start, repeat, skip, auto-advance)
    /// and every seek takes the next value and stamps its analysis
    /// chunks with it, so the Auto EQ analyzer can tell "new song"
    /// apart from "same song" even with no silence gap between tracks.
    pub track_generation: AtomicU64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            eq_db: std::array::from_fn(|_| atomic_f32(0.0)),
            auto_db: std::array::from_fn(|_| atomic_f32(0.0)),
            auto_enabled: AtomicBool::new(false),
            auto_strength: atomic_f32(0.6),
            bass_db: atomic_f32(0.0),
            width: atomic_f32(1.0),
            reverb: atomic_f32(0.0),
            auto_bass_db: atomic_f32(0.0),
            auto_width_factor: atomic_f32(1.0),
            auto_reverb: atomic_f32(0.0),
            auto_makeup_db: atomic_f32(0.0),
            volume: atomic_f32(0.8),
            spectrum_db: std::array::from_fn(|_| atomic_f32(-90.0)),
            position_frames: AtomicU64::new(0),
            sample_rate: AtomicU32::new(44_100),
            track_generation: AtomicU64::new(0),
        }
    }
}

fn clamp_finite(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

impl Params {
    // Band indices are guarded: an out-of-range index (corrupt state,
    // future band-count mismatch) reads as neutral and writes are
    // ignored instead of panicking the UI/audio thread.
    pub fn eq(&self, i: usize) -> f32 {
        self.eq_db
            .get(i)
            .map(|band| clamp_finite(load(band), -12.0, 12.0, 0.0))
            .unwrap_or(0.0)
    }
    pub fn set_eq(&self, i: usize, db: f32) {
        if let Some(band) = self.eq_db.get(i) {
            store(band, clamp_finite(db, -12.0, 12.0, 0.0));
        }
    }
    pub fn auto(&self, i: usize) -> f32 {
        self.auto_db
            .get(i)
            .map(|band| clamp_finite(load(band), -8.0, 8.0, 0.0))
            .unwrap_or(0.0)
    }
    pub fn set_auto(&self, i: usize, db: f32) {
        if let Some(band) = self.auto_db.get(i) {
            store(band, clamp_finite(db, -8.0, 8.0, 0.0));
        }
    }
    pub fn auto_strength(&self) -> f32 {
        clamp_finite(load(&self.auto_strength), 0.0, 1.0, 0.5)
    }
    pub fn set_auto_strength(&self, strength: f32) {
        store(&self.auto_strength, clamp_finite(strength, 0.0, 1.0, 0.5));
    }
    pub fn bass(&self) -> f32 {
        clamp_finite(load(&self.bass_db), -12.0, 12.0, 0.0)
    }
    pub fn set_bass(&self, db: f32) {
        store(&self.bass_db, clamp_finite(db, -12.0, 12.0, 0.0));
    }
    pub fn width(&self) -> f32 {
        clamp_finite(load(&self.width), 0.0, 2.0, 1.0)
    }
    pub fn set_width(&self, w: f32) {
        store(&self.width, clamp_finite(w, 0.0, 2.0, 1.0));
    }
    pub fn reverb(&self) -> f32 {
        clamp_finite(load(&self.reverb), 0.0, 0.6, 0.0)
    }
    pub fn set_reverb(&self, amount: f32) {
        store(&self.reverb, clamp_finite(amount, 0.0, 0.6, 0.0));
    }
    pub fn auto_bass(&self) -> f32 {
        clamp_finite(load(&self.auto_bass_db), -3.5, 3.5, 0.0)
    }
    pub fn set_auto_bass(&self, db: f32) {
        store(&self.auto_bass_db, clamp_finite(db, -3.5, 3.5, 0.0));
    }
    pub fn auto_width_factor(&self) -> f32 {
        clamp_finite(load(&self.auto_width_factor), 0.78, 1.32, 1.0)
    }
    pub fn set_auto_width_factor(&self, factor: f32) {
        store(
            &self.auto_width_factor,
            clamp_finite(factor, 0.78, 1.32, 1.0),
        );
    }
    pub fn auto_reverb(&self) -> f32 {
        clamp_finite(load(&self.auto_reverb), 0.0, 0.22, 0.0)
    }
    pub fn set_auto_reverb(&self, amount: f32) {
        store(&self.auto_reverb, clamp_finite(amount, 0.0, 0.22, 0.0));
    }
    pub fn auto_makeup(&self) -> f32 {
        clamp_finite(load(&self.auto_makeup_db), -6.0, 5.0, 0.0)
    }
    pub fn set_auto_makeup(&self, db: f32) {
        store(&self.auto_makeup_db, clamp_finite(db, -6.0, 5.0, 0.0));
    }
    pub fn auto_on(&self) -> bool {
        self.auto_enabled.load(Ordering::Relaxed)
    }
    /// Effective (manual + automatic) values actually applied to the
    /// audio, for display in Sound Studio. With Auto EQ off these are
    /// exactly the manual values (full bypass).
    pub fn effective_eq(&self, i: usize) -> f32 {
        let auto = if self.auto_on() { self.auto(i) } else { 0.0 };
        (self.eq(i) + auto).clamp(-14.0, 14.0)
    }
    pub fn effective_bass(&self) -> f32 {
        let auto = if self.auto_on() {
            self.auto_bass()
        } else {
            0.0
        };
        (self.bass() + auto).clamp(-14.0, 14.0)
    }
    pub fn effective_width(&self) -> f32 {
        let factor = if self.auto_on() {
            self.auto_width_factor()
        } else {
            1.0
        };
        (self.width() * factor).clamp(0.0, 2.0)
    }
    pub fn effective_reverb(&self) -> f32 {
        let manual = self.reverb();
        if !self.auto_on() {
            return manual;
        }
        // Automatic room is added under the manual amount: the more the
        // user already dialled in, the less Auto EQ adds on top.
        (manual + self.auto_reverb() * (1.0 - manual / 0.6)).clamp(0.0, 0.6)
    }
    pub fn volume(&self) -> f32 {
        clamp_finite(load(&self.volume), 0.0, 1.0, 0.8)
    }
    pub fn set_volume(&self, v: f32) {
        store(&self.volume, clamp_finite(v, 0.0, 1.0, 0.8));
    }
    pub fn spectrum(&self, i: usize) -> f32 {
        self.spectrum_db
            .get(i)
            .map(|band| clamp_finite(load(band), -90.0, 0.0, -90.0))
            .unwrap_or(-90.0)
    }
    pub fn set_spectrum(&self, i: usize, db: f32) {
        if let Some(band) = self.spectrum_db.get(i) {
            store(band, clamp_finite(db, -90.0, 0.0, -90.0));
        }
    }
    pub fn position_seconds(&self) -> f64 {
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        self.position_frames.load(Ordering::Relaxed) as f64 / rate
    }
    /// Take the next track/segment generation (see `track_generation`).
    pub fn next_track_generation(&self) -> u64 {
        self.track_generation
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
    }
}

/// One mono analysis chunk (pre-EQ tap) plus the stereo image measured
/// over the same span (mean-square mid/side power), for automatic Width.
pub struct AnalysisChunk {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub mid_power: f32,
    pub side_power: f32,
    /// Track/segment generation of the source that produced this
    /// chunk (see `Params::track_generation`). Carried on every
    /// chunk so a dropped chunk cannot lose the track-change signal.
    pub generation: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum BiquadKind {
    LowShelf,
    Peaking,
    HighShelf,
    HighPass,
    /// Constant 0 dB peak gain band-pass (de-esser extraction/detector).
    BandPass,
}

/// Coefficients and state are f64 even though samples are f32:
/// at hi-res rates the low-frequency filters (18 Hz high-pass,
/// 60 Hz shelf, 115 Hz Bass) have coefficients within a few f32
/// ulps of 1.0/-2.0, and f32 rounding measurably re-tunes them
/// (pass 10 probe: 18 Hz HP at 384 kHz was -1.09 dB at 30 Hz
/// instead of -0.53 dB, i.e. audible bass loss; at 768 kHz
/// -2.36 dB). f64 design+state keeps the response rate-invariant;
/// 14 biquads/frame in f64 is still negligible next to decode.
#[derive(Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    pub fn passthrough() -> Self {
        Biquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    /// RBJ Audio EQ Cookbook coefficients. Peaking Q = 1 (as in the
    /// original); shelves use Q = 0.8, which removes the ~0.8 dB plateau
    /// overshoot and the dip between the 60 Hz shelf and the 250 Hz band
    /// that Q = 1 shelves produce, at the same nominal gain.
    pub fn design(kind: BiquadKind, freq: f32, gain_db: f32, sample_rate: f32) -> Self {
        let sample_rate = clamp_finite(sample_rate, 8_000.0, 768_000.0, 44_100.0) as f64;
        let gain_db = clamp_finite(gain_db, -24.0, 24.0, 0.0) as f64;
        let freq = clamp_finite(freq, 10.0, (sample_rate * 0.45) as f32, 1_000.0) as f64;
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * std::f64::consts::PI * freq / sample_rate;
        let (sin_w, cos_w) = w.sin_cos();
        let q = match kind {
            BiquadKind::Peaking => 1.0,
            BiquadKind::LowShelf | BiquadKind::HighShelf => 0.8,
            BiquadKind::HighPass => std::f64::consts::FRAC_1_SQRT_2,
            // ~5-10 kHz at the 7 kHz de-esser centre: covers sibilance
            // without reaching down into vocal presence/body.
            BiquadKind::BandPass => 1.4,
        };
        let alpha = sin_w / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadKind::Peaking => (
                1.0 + alpha * a,
                -2.0 * cos_w,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos_w,
                1.0 - alpha / a,
            ),
            BiquadKind::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w),
                    a * ((a + 1.0) - (a - 1.0) * cos_w - s),
                    (a + 1.0) + (a - 1.0) * cos_w + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w),
                    (a + 1.0) + (a - 1.0) * cos_w - s,
                )
            }
            BiquadKind::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w),
                    a * ((a + 1.0) + (a - 1.0) * cos_w - s),
                    (a + 1.0) - (a - 1.0) * cos_w + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w),
                    (a + 1.0) - (a - 1.0) * cos_w - s,
                )
            }
            BiquadKind::HighPass => (
                (1.0 + cos_w) / 2.0,
                -(1.0 + cos_w),
                (1.0 + cos_w) / 2.0,
                1.0 + alpha,
                -2.0 * cos_w,
                1.0 - alpha,
            ),
            BiquadKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos_w, 1.0 - alpha),
        };
        Biquad {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // A non-finite/huge sample must not poison the delay line forever.
        let x = if x.is_finite() {
            x.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT) as f64
        } else {
            0.0
        };
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        if !y.is_finite() {
            self.reset();
            return 0.0;
        }
        // Flush denormals: a decaying low-frequency tail must not fall
        // into subnormal arithmetic (slow on some CPUs, esp. legacy).
        let y = if y.abs() < 1e-18 { 0.0 } else { y };
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y as f32
    }

    /// Replace coefficients but keep the delay-line state (click-free).
    pub fn set_coeffs(&mut self, other: Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

fn eq_kind(i: usize) -> BiquadKind {
    match i {
        0 => BiquadKind::LowShelf,
        4 => BiquadKind::HighShelf,
        _ => BiquadKind::Peaking,
    }
}

/// Stereo width matrix from the original:
/// normal = (1+w)/2, cross = (1-w)/2. w=0 -> mono, w=1 -> unchanged.
#[inline]
pub fn apply_width(l: f32, r: f32, width: f32) -> (f32, f32) {
    let width = clamp_finite(width, 0.0, 2.0, 1.0);
    // Clamp like every other stage: a huge-but-finite sample must
    // not overflow to infinity in the width matrix.
    let l = if l.is_finite() {
        l.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
    } else {
        0.0
    };
    let r = if r.is_finite() {
        r.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
    } else {
        0.0
    };
    let normal = (1.0 + width) / 2.0;
    let cross = (1.0 - width) / 2.0;
    (l * normal + r * cross, l * cross + r * normal)
}

/// Stereo downmix gains (left, right) for one input channel index.
///
/// Rodio exposes only the channel count, not the layout mask, so the
/// WAVEFORMATEXTENSIBLE order Symphonia's channel bits follow is
/// assumed: FL, FR, FC, LFE, RL, RR, FLC, FRC, RC, SL, SR, … — the
/// order 5.1 FLAC/WAV/MKV music actually uses. Coefficients are the
/// usual Lo/Ro downmix (centre and surrounds at -3 dB to their side,
/// LFE at -6 dB to both so headphone listeners keep the bass the
/// front channels may not carry; the 18 Hz high-pass and limiter
/// guard the sum). Previously every channel past the centre was
/// dropped, so 5.1 tracks lost their surrounds and LFE entirely.
/// Unknown extra channels fold gently to both sides rather than
/// vanishing. Mono (channel 0 only) is duplicated by the caller.
pub fn downmix_gains(channel: u16) -> (f32, f32) {
    const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2; // -3 dB
    match channel {
        0 => (1.0, 0.0),   // front left
        1 => (0.0, 1.0),   // front right
        2 => (SIDE, SIDE), // front centre
        3 => (0.5, 0.5),   // LFE
        4 => (SIDE, 0.0),  // rear left
        5 => (0.0, SIDE),  // rear right
        6 => (SIDE, 0.25), // front left-of-centre
        7 => (0.25, SIDE), // front right-of-centre
        8 => (0.5, 0.5),   // rear centre
        9 => (SIDE, 0.0),  // side left
        10 => (0.0, SIDE), // side right
        _ => (0.35, 0.35), // height/unknown: keep, don't drop
    }
}

/// Final safety only: transparent below 0.97, gently saturating above so
/// nothing can hard-clip the output. Normal peak control is the
/// lookahead limiter's job (a memoryless waveshaper on loud bass would
/// add harmonic distortion; the limiter does not).
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    if x.is_nan() {
        return 0.0;
    }
    let a = x.abs();
    if a <= 0.97 {
        x
    } else {
        x.signum() * (0.97 + 0.03 * ((a - 0.97) / 0.03).tanh())
    }
}

/// Linked-stereo lookahead peak limiter, ceiling -0.54 dBFS (0.94).
///
/// The signal is delayed ~5 ms (inaudible for music playback) while a
/// peak envelope watches the undelayed input, so gain reduction is
/// already in place when a peak arrives: no overshoot, no waveshaping
/// distortion, and the stereo image never shifts (one gain for both
/// channels). Release ~60 ms avoids pumping while not holding gain reduction
/// long after dense peaks pass (pass 9B: 120 ms cost ~0.1-0.4 dB
/// loudness on dense/loud-mastered material). Always in the chain, so
/// manual boosts, Auto EQ makeup and reverb tails are all protected the
/// same way; below the ceiling it is transparent apart from the delay.
pub struct Limiter {
    /// Interleaved stereo delay line, heap-allocated once in
    /// `new` (never in the sample path) so the lookahead can be
    /// a true 5 ms at every rate: the old fixed 512-frame array
    /// shrank it to 2.7 ms at 192 kHz, 1.3 ms at 384 kHz and
    /// 0.67 ms at 768 kHz, forcing a proportionally faster,
    /// more distorting attack on hi-res files.
    delay: Vec<[f32; 2]>,
    delay_len: usize,
    idx: usize,
    env: f32,
    /// Samples the peak envelope is held before decaying. The hold
    /// spans the lookahead window: without it the envelope decays
    /// while a transient is still in the delay line and the gain has
    /// started releasing when it emerges, overshooting the ceiling
    /// by ~0.5 dB into the soft clipper (stress corpus, pass 8A).
    env_hold: usize,
    gain: f32,
    attack_alpha: f32,
    release_alpha: f32,
    env_decay: f32,
}

pub const LIMITER_CEILING: f32 = 0.94;

impl Limiter {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.clamp(8_000, 768_000) as f32;
        // 5 ms at the clamped maximum rate is 3840 frames.
        let delay_len = ((rate * 0.005) as usize).clamp(32, 4096);
        Limiter {
            delay: vec![[0.0; 2]; delay_len],
            delay_len,
            idx: 0,
            env: 0.0,
            env_hold: 0,
            gain: 1.0,
            // Reach the required gain well within the lookahead window.
            attack_alpha: 1.0 - (-6.0 / delay_len as f32).exp(),
            release_alpha: 1.0 - (-1.0 / (rate * 0.06)).exp(),
            env_decay: (-1.0 / (rate * 0.03)).exp(),
        }
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = if l.is_finite() {
            l.clamp(-LIMITER_INPUT_LIMIT, LIMITER_INPUT_LIMIT)
        } else {
            0.0
        };
        let r = if r.is_finite() {
            r.clamp(-LIMITER_INPUT_LIMIT, LIMITER_INPUT_LIMIT)
        } else {
            0.0
        };
        let peak = l.abs().max(r.abs());
        if peak >= self.env {
            self.env = peak;
            self.env_hold = self.delay_len;
        } else if self.env_hold > 0 {
            self.env_hold -= 1;
        } else {
            self.env *= self.env_decay;
        }
        let target = if self.env > LIMITER_CEILING {
            LIMITER_CEILING / self.env
        } else {
            1.0
        };
        let alpha = if target < self.gain {
            self.attack_alpha
        } else {
            self.release_alpha
        };
        self.gain += (target - self.gain) * alpha;
        let out = self.delay[self.idx];
        self.delay[self.idx] = [l, r];
        let (out_l, out_r) = (out[0], out[1]);
        self.idx += 1;
        if self.idx >= self.delay_len {
            self.idx = 0;
        }
        (out_l * self.gain, out_r * self.gain)
    }

    pub fn clear(&mut self) {
        self.delay.iter_mut().for_each(|frame| *frame = [0.0; 2]);
        self.idx = 0;
        self.env = 0.0;
        self.env_hold = 0;
        self.gain = 1.0;
    }

    #[cfg(test)]
    pub fn gain(&self) -> f32 {
        self.gain
    }
}

/// Dynamic de-esser / harshness tamer (Auto EQ only).
///
/// The long-term Auto EQ cannot see sibilance: a vocal whose average
/// presence/air is dull gets those bands boosted, and the short "s"
/// bursts (which the average hides) get boosted with them — the
/// stress corpus showed the HF burst ratio getting *worse* on
/// sibilant vocal and harsh metal. This stage watches the 5-10 kHz
/// band level relative to the broadband level and, only while that
/// ratio is unusually high (a burst, not normal brightness), pulls
/// the band down by subtracting a gain-scaled band-passed copy
/// (zero phase at the 7 kHz centre, so no comb filtering). Linked
/// stereo (one gain), attack ~1.5 ms, release ~90 ms, maximum cut
/// scales with Auto EQ strength (~-3.1/-6.2/-9.1 dB at the centre
/// for Gentle/Balanced/Strong). With Auto EQ off the gain is exactly
/// zero and the stage is transparent; manual settings are untouched.
pub struct DeEsser {
    bp: [Biquad; 2],
    /// Smoothed band / broadband mean-square (mid) for the ratio.
    band_power: f32,
    mid_power: f32,
    /// Current subtraction gain 0.0..=~0.65.
    gain: f32,
    /// Cached gain target, recomputed every 32 frames (the two
    /// log10 calls would otherwise dominate the stage's CPU).
    target: f32,
    counter: u32,
    band_alpha: f32,
    mid_alpha: f32,
    attack_alpha: f32,
    release_alpha: f32,
    enabled_rate: bool,
    /// Slow programme-brightness baseline: EMA of the band/broadband
    /// ratio in dB (pass 9B). Steady bright material (dense metal,
    /// loud masters, constant cymbals) sits *at* its baseline and is
    /// programme brightness for the long-term EQ to voice, not a
    /// burst; only a ratio clearly above the baseline is sibilance.
    /// Without this the absolute gate alone engaged continuously at
    /// low level on bright dense material (corpus mean gain 0.15 on
    /// loud-master, air band tamed on vocal/acoustic/classical).
    slow_ratio_db: f32,
    slow_primed: bool,
    /// Per-32-frame baseline alphas: rises slowly (a burst must not
    /// raise its own threshold), falls faster (a genuinely duller
    /// section re-arms the burst detector).
    slow_up_alpha: f32,
    slow_down_alpha: f32,
    /// Audible frames seen since clear; baseline priming waits
    /// ~0.4 s so the slow broadband denominator (300 ms) has
    /// settled -- priming on the first frames reads a spuriously
    /// huge ratio and blinds the burst gate for seconds.
    audible_frames: u32,
    prime_after_frames: u32,
}

impl DeEsser {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.clamp(8_000, 768_000) as f32;
        let coeffs = Biquad::design(BiquadKind::BandPass, 7_000.0, 0.0, rate);
        let alpha = |tau_s: f32| 1.0 - (-1.0 / (rate * tau_s)).exp();
        DeEsser {
            bp: [coeffs, coeffs],
            band_power: 0.0,
            mid_power: 0.0,
            gain: 0.0,
            target: 0.0,
            counter: 0,
            band_alpha: alpha(0.004),
            // Broadband reference is slow (programme level, ~300 ms):
            // a fast denominator rises with the burst itself and
            // hides it (stress-corpus probe: full gain only in
            // pauses, almost none on in-phrase sibilance).
            mid_alpha: alpha(0.300),
            attack_alpha: alpha(0.0015),
            release_alpha: alpha(0.090),
            // Below ~22 kHz the 7 kHz band is not representable; stay out.
            enabled_rate: sample_rate >= 22_050,
            slow_ratio_db: 0.0,
            slow_primed: false,
            slow_up_alpha: 1.0 - (-32.0 / (rate * 2.5)).exp(),
            slow_down_alpha: 1.0 - (-32.0 / (rate * 0.7)).exp(),
            audible_frames: 0,
            prime_after_frames: (rate * 0.4) as u32,
        }
    }

    /// `strength` is the Auto EQ strength, or 0.0 when Auto EQ is off
    /// (gain then decays to exactly zero: full bypass).
    #[inline]
    pub fn process(&mut self, l: f32, r: f32, strength: f32) -> (f32, f32) {
        let l = if l.is_finite() {
            l.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
        } else {
            0.0
        };
        let r = if r.is_finite() {
            r.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
        } else {
            0.0
        };
        if !self.enabled_rate {
            // Below ~22 kHz the 7 kHz band is not representable and
            // the target is always zero: skip the band-pass pair and
            // power tracking entirely instead of paying for them on
            // every frame of a low-rate file. Gain is exactly zero,
            // so this is the same transparent output as before.
            self.gain = 0.0;
            self.target = 0.0;
            return (l, r);
        }
        let band_l = self.bp[0].process(l);
        let band_r = self.bp[1].process(r);
        let band_mid = (band_l + band_r) * 0.5;
        let mid = (l + r) * 0.5;
        self.band_power += (band_mid * band_mid - self.band_power) * self.band_alpha;
        self.mid_power += (mid * mid - self.mid_power) * self.mid_alpha;
        if !self.band_power.is_finite() || !self.mid_power.is_finite() {
            self.band_power = 0.0;
            self.mid_power = 0.0;
        }
        let strength = clamp_finite(strength, 0.0, 1.0, 0.0);
        self.counter = self.counter.wrapping_add(1);
        if strength <= 0.0 {
            // Bypass: decay to exactly zero (below) without paying
            // the ratio log10 on every frame — the baseline only
            // updates on the 32-frame cadence either way.
            self.target = 0.0;
        }
        // legacy: Rust 1.77, no is_multiple_of
        if self.counter % 32 != 0 {
            if self.mid_power > 1e-6 {
                self.audible_frames = self.audible_frames.saturating_add(1);
            }
            let alpha = if self.target > self.gain {
                self.attack_alpha
            } else {
                self.release_alpha
            };
            self.gain += (self.target - self.gain) * alpha;
            if self.target == 0.0 && self.gain < 0.0005 {
                self.gain = 0.0;
            }
            return (l - band_l * self.gain, r - band_r * self.gain);
        }
        // Programme-brightness baseline, tracked even while bypassed
        // (output stays exactly transparent; the baseline is primed
        // when Auto EQ is switched on). Only on audible programme:
        // silence/pauses must not drag it to the noise floor ratio.
        let ratio_db = 10.0 * (self.band_power / self.mid_power.max(1e-12)).log10();
        if self.mid_power > 1e-6 {
            self.audible_frames = self.audible_frames.saturating_add(1);
        }
        if self.counter % 32 == 0 // legacy: Rust 1.77
            && self.mid_power > 1e-6
            && self.audible_frames > self.prime_after_frames
            && ratio_db.is_finite()
        {
            let ratio_db = ratio_db.clamp(-60.0, 10.0);
            if !self.slow_primed {
                self.slow_ratio_db = ratio_db;
                self.slow_primed = true;
            } else {
                let alpha = if ratio_db > self.slow_ratio_db {
                    self.slow_up_alpha
                } else {
                    self.slow_down_alpha
                };
                self.slow_ratio_db += (ratio_db - self.slow_ratio_db) * alpha;
            }
        }
        let target = if strength <= 0.0 || !self.enabled_rate {
            0.0
        } else {
            // Absolute ratio gate: normal bright music sits at roughly
            // -18..-12 dB band/broadband; sibilance bursts reach
            // -14..-8 dB (the broadband denominator includes the
            // burst itself and the vocal body, so real bursts read
            // far lower than a pure tone; the stress-corpus probe
            // showed a -14 dB start barely engaging). Start at
            // -19 dB, full at -8 dB. The absolute floor keeps quiet
            // hiss/air from being chased.
            let over = ((ratio_db + 19.0) / 11.0).clamp(0.0, 1.0);
            // Relative (burst) gate, pass 9B: the ratio must also
            // stand out from the programme's own recent brightness.
            // Steady cymbals / dense bright masters fluctuate only
            // ~1-2 dB around their baseline and now pass almost
            // untouched; an "s" burst jumps 5+ dB above it and is
            // still tamed. Start +2 dB above baseline, full at +7.
            // The baseline is capped at -14.5 dB: programme brighter
            // than that is harshness the long-term EQ has not fully
            // voiced away (steady metal genre), so some continuous
            // taming remains there, while normal brightness below
            // the cap passes untouched.
            let burst = ((ratio_db - self.slow_ratio_db.min(-14.5) - 2.0) / 5.0).clamp(0.0, 1.0);
            let audible =
                ((10.0 * self.band_power.max(1e-12).log10() + 38.0) / 10.0).clamp(0.0, 1.0);
            over * burst * audible * (0.85 * strength).min(0.65)
        };
        self.target = target;
        let alpha = if target > self.gain {
            self.attack_alpha
        } else {
            self.release_alpha
        };
        self.gain += (target - self.gain) * alpha;
        if target == 0.0 && self.gain < 0.0005 {
            self.gain = 0.0;
        }
        (l - band_l * self.gain, r - band_r * self.gain)
    }

    pub fn clear(&mut self) {
        self.bp[0].reset();
        self.bp[1].reset();
        self.band_power = 0.0;
        self.mid_power = 0.0;
        self.gain = 0.0;
        self.target = 0.0;
        self.counter = 0;
        self.slow_ratio_db = 0.0;
        self.slow_primed = false;
        self.audible_frames = 0;
    }

    /// Current de-esser gain (corpus probe / tests).
    #[allow(dead_code)]
    pub fn gain(&self) -> f32 {
        self.gain
    }
}

// --- Small Freeverb-style reverb (preallocated, allocation-free) ---

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Comb {
            buf: vec![0.0; len.max(1)],
            idx: 0,
            store: 0.0,
        }
    }
    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let input = if input.is_finite() {
            input.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
        } else {
            0.0
        };
        let out = self.buf[self.idx];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = input + self.store * feedback;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
        self.store = 0.0;
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Allpass {
            buf: vec![0.0; len.max(1)],
            idx: 0,
        }
    }
    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let input = if input.is_finite() {
            input.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
        } else {
            0.0
        };
        let buffered = self.buf[self.idx];
        let out = buffered - input;
        self.buf[self.idx] = input + buffered * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
    }
}

pub struct Reverb {
    combs: [[Comb; 4]; 2],
    allpasses: [[Allpass; 2]; 2],
}

impl Reverb {
    pub fn new(sample_rate: u32) -> Self {
        // Cap the scale so a corrupt header claiming a gigahertz sample
        // rate cannot force a huge allocation. The cap is the
        // chain's 768 kHz maximum, not 384 kHz: capping lower made
        // the comb lengths (and so the reverb time) halve on
        // 768 kHz files instead of staying rate-invariant.
        let scale = sample_rate.clamp(8_000, 768_000) as f32 / 44_100.0;
        let comb_lens = [1116usize, 1188, 1277, 1356];
        let ap_lens = [556usize, 441];
        let spread = (23.0 * scale) as usize;
        let make_combs = |offset: usize| {
            std::array::from_fn(|i| Comb::new(((comb_lens[i] as f32 * scale) as usize) + offset))
        };
        let make_aps = |offset: usize| {
            std::array::from_fn(|i| Allpass::new(((ap_lens[i] as f32 * scale) as usize) + offset))
        };
        Reverb {
            combs: [make_combs(0), make_combs(spread)],
            allpasses: [make_aps(0), make_aps(spread)],
        }
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let input = [l, r];
        let mut out = [0.0f32; 2];
        for ch in 0..2 {
            // Feed both channels into each side slightly for a stereo wash.
            let feed = (input[ch] * 0.8 + input[1 - ch] * 0.2) * 0.25;
            let mut sum = 0.0;
            for comb in self.combs[ch].iter_mut() {
                sum += comb.process(feed, 0.84, 0.2);
            }
            let mut y = sum * 0.25;
            for ap in self.allpasses[ch].iter_mut() {
                y = ap.process(y);
            }
            out[ch] = y;
        }
        (out[0], out[1])
    }

    pub fn clear(&mut self) {
        for ch in 0..2 {
            self.combs[ch].iter_mut().for_each(|c| c.clear());
            self.allpasses[ch].iter_mut().for_each(|a| a.clear());
        }
    }
}

// --- rodio Source wrapper applying the whole chain ---

/// Analysis tap length for a sample rate (see
/// `analysis::fft_len_for_rate`): ~93 ms of audio at every rate,
/// so the FFT resolution and the analyzer's per-chunk time
/// constants do not change on hi-res or low-rate files.
fn tap_len_for_rate(sample_rate: u32) -> usize {
    crate::analysis::fft_len_for_rate(sample_rate)
}

/// Spatial delay-line length per channel. 16384 frames covers
/// the 19 ms reflection tap up to the chain's 768 kHz maximum
/// (19 ms = 14592 frames); the old 8192 clamped the 13/19 ms
/// taps onto the same ~10.7 ms delay on hi-res files. Boxed
/// flat (2 x LEN) so the 128 KiB never sits on a stack frame.
const SPATIAL_DELAY_LEN: usize = 16_384;
const _: () = assert!(SPATIAL_DELAY_LEN >= 768_000 * 19 / 1000);

pub struct FxSource<S> {
    inner: S,
    in_channels: u16,
    sample_rate: u32,
    params: Arc<Params>,
    analysis_tx: Option<SyncSender<AnalysisChunk>>,
    recycle_rx: Option<Arc<std::sync::Mutex<Receiver<Vec<f32>>>>>,
    eq: [[Biquad; 2]; 5],
    bass: [Biquad; 2],
    /// 18 Hz DC/subsonic high-pass (headroom + bass control).
    hp: [Biquad; 2],
    limiter: Limiter,
    deesser: DeEsser,
    reverb: Reverb,
    // Smoothed parameter values actually applied to the audio.
    cur_eq_db: [f32; 5],
    cur_bass_db: f32,
    cur_width: f32,
    cur_reverb: f32,
    cur_volume: f32,
    frames: u64,
    frames_since_coeffs: u32,
    tap: Vec<f32>,
    tap_len: usize,
    tap_collecting: bool,
    tap_mid_sq: f32,
    tap_side_sq: f32,
    frames_since_tap: u64,
    pending_right: Option<f32>,
    /// This source's track/segment generation (analysis chunks).
    generation: u64,
    /// Reverb state holds a tail (cleared once when amount hits 0,
    /// so re-enabling minutes later cannot resurrect a stale tail).
    reverb_active: bool,
    /// Spatial delay lines hold audio (cleared once on full bypass).
    spatial_dirty: bool,
    // Precomputed smoothing coefficients + EQ bypass (optimization).
    smooth_fast: f32,
    smooth_slow: f32,
    eq_bypassed: bool,
    /// Smoothed headroom compensation (linear) for Auto EQ boosts.
    cur_makeup: f32,
    makeup_target: f32,
    // Spatial Sound state (preallocated delay lines, no realtime alloc).
    cur_spatial: f32,
    spatial_delay: Box<[f32]>, // 2 x SPATIAL_DELAY_LEN, see const
    spatial_idx: usize,
    crossfeed_lp: [f32; 2],
    refl_lp: [f32; 2],
    side_lp: f32,
    /// Smoothed mid/side energies (stereo-image estimate). Energy-domain
    /// smoothing over ~150 ms: instantaneous |mid|/|side| ratios wobble
    /// at audio rate and would amplitude-modulate the widening.
    mid_energy: f32,
    side_energy: f32,
    // Precomputed one-pole coefficients (no exp() in the sample path).
    side_lp_alpha: f32,
    cross_alpha: f32,
    refl_alpha: f32,
    energy_alpha: f32,
}

impl<S> FxSource<S>
where
    S: Source<Item = f32>,
{
    #[cfg(test)]
    pub fn new(
        inner: S,
        params: Arc<Params>,
        analysis_tx: Option<SyncSender<AnalysisChunk>>,
    ) -> Self {
        Self::with_recycle(inner, params, analysis_tx, None)
    }

    pub fn with_recycle(
        inner: S,
        params: Arc<Params>,
        analysis_tx: Option<SyncSender<AnalysisChunk>>,
        recycle_rx: Option<Arc<std::sync::Mutex<Receiver<Vec<f32>>>>>,
    ) -> Self {
        let sample_rate = inner.sample_rate().clamp(8_000, 768_000);
        let in_channels = inner.channels().max(1);
        // Take the generation FIRST: from this instant the previous
        // source is stale and its position publishes are suppressed
        // (see next_frame), so resetting the position below cannot
        // be overwritten by the old track's in-flight audio buffer.
        let generation = params.next_track_generation();
        params.sample_rate.store(sample_rate, Ordering::Relaxed);
        params.position_frames.store(0, Ordering::Relaxed);
        let mut cur_eq_db = [0.0f32; 5];
        let mut eq = [[Biquad::passthrough(); 2]; 5];
        for i in 0..5 {
            cur_eq_db[i] = params.effective_eq(i);
            let coeffs = Biquad::design(
                eq_kind(i),
                EQ_FREQUENCIES[i],
                cur_eq_db[i],
                sample_rate as f32,
            );
            eq[i] = [coeffs, coeffs];
        }
        let cur_bass_db = params.effective_bass();
        let bass_coeffs = Biquad::design(
            BiquadKind::LowShelf,
            BASS_FREQUENCY,
            cur_bass_db,
            sample_rate as f32,
        );
        let hp_coeffs = Biquad::design(BiquadKind::HighPass, 18.0, 0.0, sample_rate as f32);
        let rate = sample_rate as f32;
        let makeup = if params.auto_on() {
            10f32.powf(params.auto_makeup() / 20.0)
        } else {
            1.0
        };
        let lp_alpha = |cutoff: f32| 1.0 - (-2.0 * std::f32::consts::PI * cutoff / rate).exp();
        FxSource {
            inner,
            in_channels,
            sample_rate,
            cur_width: params.effective_width(),
            cur_reverb: params.effective_reverb(),
            cur_volume: params.volume(),
            params,
            analysis_tx,
            recycle_rx,
            eq,
            bass: [bass_coeffs, bass_coeffs],
            hp: [hp_coeffs, hp_coeffs],
            limiter: Limiter::new(sample_rate),
            deesser: DeEsser::new(sample_rate),
            reverb: Reverb::new(sample_rate),
            cur_eq_db,
            cur_bass_db,
            frames: 0,
            frames_since_coeffs: 0,
            tap: Vec::with_capacity(tap_len_for_rate(sample_rate)),
            tap_len: tap_len_for_rate(sample_rate),
            tap_collecting: false,
            tap_mid_sq: 0.0,
            tap_side_sq: 0.0,
            frames_since_tap: u64::MAX / 2,
            pending_right: None,
            generation,
            reverb_active: false,
            spatial_dirty: false,
            smooth_fast: 1.0 - (-1.0f32 / (sample_rate as f32 * 0.025)).exp(),
            smooth_slow: 1.0 - (-1.0f32 / (sample_rate as f32 * 0.08)).exp(),
            eq_bypassed: false,
            cur_makeup: makeup,
            makeup_target: makeup,
            cur_spatial: 0.0,
            spatial_delay: vec![0.0; 2 * SPATIAL_DELAY_LEN].into_boxed_slice(),
            spatial_idx: 0,
            crossfeed_lp: [0.0; 2],
            refl_lp: [0.0; 2],
            side_lp: 0.0,
            mid_energy: 0.0,
            side_energy: 0.0,
            side_lp_alpha: lp_alpha(800.0),
            cross_alpha: lp_alpha(2_500.0),
            refl_alpha: lp_alpha(1_600.0),
            energy_alpha: 1.0 - (-1.0 / (rate * 0.15)).exp(),
        }
    }

    fn refresh_coeffs(&mut self) {
        let rate = self.sample_rate as f32;
        // Loudness/headroom makeup from the analysis (energy-weighted EQ
        // compensation + quiet-track lift). Manual EQ is the user's call
        // and is not compensated; the limiter guards all peaks.
        self.makeup_target = if self.params.auto_on() {
            10f32.powf(self.params.auto_makeup() / 20.0)
        } else {
            1.0
        };
        let bass_target = self.params.effective_bass();
        let mut targets = [0.0f32; 5];
        let mut settled = (bass_target - self.cur_bass_db).abs() < 0.002;
        for i in 0..5 {
            targets[i] = self.params.effective_eq(i);
            settled &= (targets[i] - self.cur_eq_db[i]).abs() < 0.002;
        }
        if settled {
            return; // nothing moving: skip coefficient redesign (CPU)
        }
        // ~0.14 s time constant, like setTargetAtTime(..., 0.14) in the original.
        let step = 1.0 - (-(256.0f32) / (rate * 0.14)).exp();
        for i in 0..5 {
            self.cur_eq_db[i] += (targets[i] - self.cur_eq_db[i]) * step;
            let coeffs = Biquad::design(eq_kind(i), EQ_FREQUENCIES[i], self.cur_eq_db[i], rate);
            self.eq[i][0].set_coeffs(coeffs);
            self.eq[i][1].set_coeffs(coeffs);
        }
        let bass_step = 1.0 - (-(256.0f32) / (rate * 0.08)).exp();
        self.cur_bass_db += (bass_target - self.cur_bass_db) * bass_step;
        let coeffs = Biquad::design(BiquadKind::LowShelf, BASS_FREQUENCY, self.cur_bass_db, rate);
        self.bass[0].set_coeffs(coeffs);
        self.bass[1].set_coeffs(coeffs);
    }

    /// Samava Spatial Sound: HRTF-inspired headphone spatializer.
    ///
    /// * Frequency-dependent mid/side width: the high-frequency side signal
    ///   is widened more than the low-frequency side, so bass stays solid
    ///   and centred (important on bass-forward earbuds) while detail/ambience opens up.
    /// * Crossfeed: a small interaural delay (~0.3 ms) + low-pass + level
    ///   from the opposite channel, like sound wrapping around the head.
    /// * Subtle early reflections from the opposite side at 7/13/19 ms.
    /// * Centre/vocal stability: the mid signal is never touched.
    /// * Mono compatibility: processing is scaled by a smoothed
    ///   stereo-ness factor, so mono content passes essentially unchanged
    ///   (no comb filtering from crossfeed).
    /// * Gating: only active while Auto EQ is on; otherwise fully bypassed
    ///   (zero CPU beyond one atomic load) regardless of selected mode.
    ///   Strength is smoothed, so enabling/disabling never clicks.
    fn apply_spatial(&mut self, l: f32, r: f32) -> (f32, f32) {
        // Fully automatic: amount follows the Auto EQ strength setting.
        let target = if self.params.auto_enabled.load(Ordering::Relaxed) {
            self.params.auto_strength()
        } else {
            0.0
        };
        self.cur_spatial += (target - self.cur_spatial) * self.smooth_slow;
        if self.cur_spatial < 0.001 {
            self.cur_spatial = if target == 0.0 { 0.0 } else { self.cur_spatial };
            if self.cur_spatial == 0.0 {
                if self.spatial_dirty {
                    // Fully bypassed: drop the delay-line contents
                    // once, so re-enabling Auto EQ later cannot
                    // replay a stale crossfeed/reflection fragment.
                    self.spatial_dirty = false;
                    self.spatial_delay.fill(0.0);
                    self.crossfeed_lp = [0.0; 2];
                    self.refl_lp = [0.0; 2];
                    self.side_lp = 0.0;
                    self.mid_energy = 0.0;
                    self.side_energy = 0.0;
                }
                return (l, r); // fully bypassed
            }
        }
        let strength = self.cur_spatial;
        let rate = self.sample_rate as f32;

        // Stereo-ness from smoothed mid/side *energies* (~150 ms), not
        // instantaneous amplitudes: the widening amount must not wobble
        // at audio rate. Mono/centre-only content gates the whole effect
        // off; narrow mixes are widened most, already-wide mixes are
        // left mostly alone. `mid` itself is never modified, so centre
        // vocals stay stable and centred.
        let mid = (l + r) * 0.5;
        let side = (l - r) * 0.5;
        self.mid_energy += (mid * mid - self.mid_energy) * self.energy_alpha;
        self.side_energy += (side * side - self.side_energy) * self.energy_alpha;
        let ratio = self.side_energy / (self.mid_energy + self.side_energy + 1e-12);
        // ratio 0 = mono, ~0.5 = uncorrelated wide stereo.
        let stereo = (ratio * 2.0).sqrt().clamp(0.0, 1.0);
        // Mono gate, then widen *need*: narrow mixes get the most,
        // already-wide mixes almost none. The old curve peaked near
        // side/mid -7 dB, so wide material was widened most (stress
        // corpus: harsh metal side/mid -7.1 -> -0.2 dB, phasey and
        // mid-loudness-losing). Also back off when the Width control
        // (manual and/or automatic) is already far from unity, so
        // width + spatial do not double-count the same widening.
        let gate = ((stereo - 0.08) / 0.18).clamp(0.0, 1.0);
        let need = ((0.62 - stereo) / 0.45).clamp(0.15, 1.0);
        let width_dev = (1.0 - 0.6 * (self.cur_width - 1.0).abs()).clamp(0.45, 1.0);
        let adapt = need * gate * width_dev;

        // Frequency-dependent side widening (high side widened most, so
        // bass stays solid and centred on bass-forward earbuds).
        self.side_lp += (side - self.side_lp) * self.side_lp_alpha;
        let side_high = side - self.side_lp;
        let widen = 1.0 + strength * adapt * 0.75;
        let side_out = self.side_lp + side_high * widen;
        let mut out_l = mid + side_out;
        let mut out_r = mid - side_out;

        // Delay lines for crossfeed + early reflections.
        self.spatial_dirty = true;
        self.spatial_delay[self.spatial_idx] = l;
        self.spatial_delay[SPATIAL_DELAY_LEN + self.spatial_idx] = r;
        let tap = |delay: &[f32], ch: usize, idx: usize, samples: usize| -> f32 {
            delay[ch * SPATIAL_DELAY_LEN
                + (idx + SPATIAL_DELAY_LEN - samples.min(SPATIAL_DELAY_LEN - 1))
                    % SPATIAL_DELAY_LEN]
        };
        let itd = ((rate * 0.0003) as usize).max(1); // ~0.3 ms interaural delay
        for ch in 0..2 {
            let delayed = tap(&self.spatial_delay, 1 - ch, self.spatial_idx, itd);
            self.crossfeed_lp[ch] += (delayed - self.crossfeed_lp[ch]) * self.cross_alpha;
        }
        let cross_gain = strength * adapt * 0.16;
        out_l += self.crossfeed_lp[0] * cross_gain;
        out_r += self.crossfeed_lp[1] * cross_gain;

        // Early reflections (opposite side, low-passed like real room
        // reflections so they add space without comb-filter harshness).
        let refl_gain = strength * adapt * 0.07;
        if refl_gain > 0.001 {
            let mut refl = [0.0f32; 2];
            for (ms, g) in [(7.0f32, 0.5f32), (13.0, 0.35), (19.0, 0.25)] {
                let samples = (rate * ms / 1000.0) as usize;
                refl[0] += tap(&self.spatial_delay, 1, self.spatial_idx, samples) * g;
                refl[1] += tap(&self.spatial_delay, 0, self.spatial_idx, samples) * g;
            }
            for ch in 0..2 {
                self.refl_lp[ch] += (refl[ch] - self.refl_lp[ch]) * self.refl_alpha;
            }
            out_l += self.refl_lp[0] * refl_gain;
            out_r += self.refl_lp[1] * refl_gain;
        }
        self.spatial_idx = (self.spatial_idx + 1) % SPATIAL_DELAY_LEN;

        // Loudness compensation for the added energy.
        let comp = 1.0 - strength * adapt * 0.08;
        (out_l * comp, out_r * comp)
    }

    /// Pull one input frame, convert to stereo, run the FX chain.
    fn next_frame(&mut self) -> Option<(f32, f32)> {
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        let mut got_any = false;
        for ch in 0..self.in_channels {
            match self.inner.next() {
                Some(sample) => {
                    got_any = true;
                    let s = if sample.is_finite() {
                        sample.clamp(-INTERNAL_LIMIT, INTERNAL_LIMIT)
                    } else {
                        0.0
                    };
                    let (gain_l, gain_r) = downmix_gains(ch);
                    l += s * gain_l;
                    r += s * gain_r;
                }
                None => break,
            }
        }
        if !got_any {
            return None;
        }
        if self.in_channels == 1 {
            r = l;
        }

        // Analyser tap (pre-EQ). ~10 chunks/second while Auto EQ is on,
        // ~2/second otherwise (just enough for the spectrum visualizer);
        // nothing runs while paused because the sink stops pulling samples.
        if self.analysis_tx.is_some() {
            self.frames_since_tap = self.frames_since_tap.saturating_add(1);
            let interval = if self.params.auto_enabled.load(Ordering::Relaxed) {
                (self.sample_rate / 10) as u64
            } else {
                (self.sample_rate / 2) as u64
            }
            .saturating_sub(self.tap_len as u64);
            if !self.tap_collecting && self.frames_since_tap >= interval {
                self.tap_collecting = true;
                self.tap.clear();
                self.tap_mid_sq = 0.0;
                self.tap_side_sq = 0.0;
            }
            if self.tap_collecting {
                let mid = (l + r) * 0.5;
                let side = (l - r) * 0.5;
                self.tap_mid_sq += mid * mid;
                self.tap_side_sq += side * side;
                self.tap.push(mid);
                if self.tap.len() >= self.tap_len {
                    self.tap_collecting = false;
                    self.frames_since_tap = 0;
                    if let Some(tx) = &self.analysis_tx {
                        // Reuse a recycled buffer when available so the
                        // audio path does not allocate in steady state.
                        let replacement = self
                            .recycle_rx
                            .as_ref()
                            .and_then(|rx| rx.try_lock().ok())
                            .and_then(|rx| rx.try_recv().ok())
                            .unwrap_or_else(|| Vec::with_capacity(self.tap_len));
                        let chunk = AnalysisChunk {
                            samples: std::mem::replace(&mut self.tap, replacement),
                            sample_rate: self.sample_rate,
                            mid_power: self.tap_mid_sq / self.tap_len as f32,
                            side_power: self.tap_side_sq / self.tap_len as f32,
                            generation: self.generation,
                        };
                        let _ = tx.try_send(chunk); // drop rather than stall audio
                    }
                }
            }
        }

        // Smooth scalar parameters per frame (cheap, click-free).
        self.cur_volume += (self.params.volume() - self.cur_volume) * self.smooth_fast;
        self.cur_makeup += (self.makeup_target - self.cur_makeup) * self.smooth_slow;
        self.cur_width += (self.params.effective_width() - self.cur_width) * self.smooth_slow;
        self.cur_reverb += (self.params.effective_reverb() - self.cur_reverb) * self.smooth_slow;

        self.frames_since_coeffs += 1;
        if self.frames_since_coeffs >= 256 {
            self.frames_since_coeffs = 0;
            self.refresh_coeffs();
        }

        // DC/subsonic removal first: inaudible, but it returns headroom
        // and stops rumble/DC from eating limiter gain and earbud excursion.
        let mut out = [self.hp[0].process(l), self.hp[1].process(r)];
        // Bypass the whole EQ/bass chain when every gain is (near) flat.
        let flat = self.cur_bass_db.abs() < 0.01 && self.cur_eq_db.iter().all(|g| g.abs() < 0.01);
        if flat {
            self.eq_bypassed = true;
        } else {
            if self.eq_bypassed {
                self.eq_bypassed = false;
                for band in self.eq.iter_mut() {
                    band[0].reset();
                    band[1].reset();
                }
                self.bass[0].reset();
                self.bass[1].reset();
            }
            for band in self.eq.iter_mut() {
                out[0] = band[0].process(out[0]);
                out[1] = band[1].process(out[1]);
            }
            out[0] = self.bass[0].process(out[0]);
            out[1] = self.bass[1].process(out[1]);
        }

        // Dynamic de-esser after EQ/bass (it also tames sibilance the
        // Auto EQ air/presence boost would otherwise lift), before
        // width/spatial so the burst is not re-widened. Strength 0
        // when Auto EQ is off: exact bypass.
        let deess_strength = if self.params.auto_enabled.load(Ordering::Relaxed) {
            self.params.auto_strength()
        } else {
            0.0
        };
        let (dl, dr) = self.deesser.process(out[0], out[1], deess_strength);
        let (wl, wr) = apply_width(dl, dr, self.cur_width);
        let (wl, wr) = self.apply_spatial(wl, wr);

        let amount = self.cur_reverb;
        let (wet_l, wet_r) = if amount > 0.0005 {
            self.reverb_active = true;
            self.reverb.process(wl, wr)
        } else {
            if self.reverb_active {
                // Amount reached zero: discard the tail once instead
                // of letting it ring silently in the comb buffers
                // and resurrect when reverb is turned back up.
                self.reverb_active = false;
                self.reverb.clear();
            }
            (0.0, 0.0)
        };
        // Same dry/wet law as the original convolver setup.
        let dry = if amount > 0.0 {
            1.0 - amount * 0.45
        } else {
            1.0
        };
        let wet = amount * 0.7;
        let gain = self.cur_volume * self.cur_makeup;
        let (ll, lr) = self.limiter.process(
            (wl * dry + wet_l * wet) * gain,
            (wr * dry + wet_r * wet) * gain,
        );
        let fl = soft_clip(ll);
        let fr = soft_clip(lr);

        self.frames += 1;
        // legacy: Rust 1.77, no is_multiple_of
        if self.frames % 1024 == 0
            && self.generation == self.params.track_generation.load(Ordering::Relaxed)
        {
            // Only the current source publishes position: a stale
            // source still draining its last buffer after a skip
            // must not overwrite the new track's position (seek bar
            // jump, and a wrong position in the periodic sidecar
            // save if the timing aligned).
            self.params
                .position_frames
                .store(self.frames, Ordering::Relaxed);
        }
        Some((fl, fr))
    }
}

impl<S> Iterator for FxSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if let Some(r) = self.pending_right.take() {
            return Some(r);
        }
        let (l, r) = self.next_frame()?;
        self.pending_right = Some(r);
        Some(l)
    }
}

impl<S> Source for FxSource<S>
where
    S: Source<Item = f32>,
{
    // legacy: rodio 0.20 spelling (main: current_span_len).
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        2
    }
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(pos)?;
        // A seek lands in a different part of the song: Auto EQ
        // re-converges from there (new generation) instead of
        // trusting the previous segment's long-term state.
        self.generation = self.params.next_track_generation();
        for band in self.eq.iter_mut() {
            band[0].reset();
            band[1].reset();
        }
        self.bass[0].reset();
        self.bass[1].reset();
        self.hp[0].reset();
        self.hp[1].reset();
        self.limiter.clear();
        self.deesser.clear();
        self.reverb.clear();
        self.reverb_active = false;
        self.spatial_dirty = false;
        self.tap.clear();
        self.tap_collecting = false;
        self.tap_mid_sq = 0.0;
        self.tap_side_sq = 0.0;
        self.frames_since_tap = 0;
        self.pending_right = None;
        // Spatial delay lines must not leak pre-seek audio after the jump.
        self.spatial_delay.fill(0.0);
        self.spatial_idx = 0;
        self.crossfeed_lp = [0.0; 2];
        self.refl_lp = [0.0; 2];
        self.side_lp = 0.0;
        self.mid_energy = 0.0;
        self.side_energy = 0.0;
        self.frames = (pos.as_secs_f64() * self.sample_rate as f64) as u64;
        self.params
            .position_frames
            .store(self.frames, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biquads_are_finite_and_stable() {
        for kind in [
            BiquadKind::LowShelf,
            BiquadKind::Peaking,
            BiquadKind::HighShelf,
        ] {
            for gain in [-12.0f32, 12.0] {
                let mut f = Biquad::design(kind, 1000.0, gain, 44_100.0);
                let mut peak = 0.0f32;
                for n in 0..44_100 {
                    let x = (n as f32 * 0.05).sin() * 0.5;
                    let y = f.process(x);
                    assert!(y.is_finite());
                    peak = peak.max(y.abs());
                }
                assert!(peak < 20.0, "peak {peak}");
                // Impulse response must decay.
                let mut f = Biquad::design(kind, 60.0, gain, 44_100.0);
                let mut last = 0.0f32;
                for n in 0..44_100 {
                    last = f.process(if n == 0 { 1.0 } else { 0.0 });
                }
                assert!(last.abs() < 0.01, "tail {last}");
            }
        }
    }

    #[test]
    fn width_zero_is_mono_and_one_is_unchanged() {
        let (l, r) = apply_width(0.8, -0.2, 0.0);
        assert!((l - r).abs() < 1e-6);
        assert!((l - 0.3).abs() < 1e-6);
        let (l, r) = apply_width(0.8, -0.2, 1.0);
        assert!((l - 0.8).abs() < 1e-6 && (r + 0.2).abs() < 1e-6);
    }

    #[test]
    fn reverb_is_finite_and_decays() {
        let mut verb = Reverb::new(44_100);
        let mut peak = 0.0f32;
        let mut tail = 0.0f32;
        for n in 0..44_100 * 3 {
            let (l, r) = verb.process(if n == 0 { 1.0 } else { 0.0 }, 0.0);
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs());
            if n > 44_100 * 2 {
                tail = tail.max(l.abs());
            }
        }
        assert!(peak > 0.001);
        assert!(tail < peak, "tail {tail} peak {peak}");
    }

    #[test]
    fn hires_reverb_and_spatial_delay_scale_to_768k() {
        // Reverb comb lengths stay rate-invariant at 768 kHz
        // (they used to cap at the 384 kHz scale, halving the
        // reverb time), and the spatial delay line holds the
        // full 19 ms reflection tap at that rate.
        let at_384 = Reverb::new(384_000).combs[0][0].buf.len();
        let at_768 = Reverb::new(768_000).combs[0][0].buf.len();
        assert!(at_768 > at_384 * 3 / 2, "{at_768} vs {at_384}");
    }

    fn wav_bytes(seconds: f32, rate: u32) -> Vec<u8> {
        let frames = (seconds * rate as f32) as usize;
        let data_len = (frames * 2 * 2) as u32; // stereo i16
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&2u16.to_le_bytes()); // channels
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for n in 0..frames {
            let v = ((n as f32 * 0.05).sin() * 16000.0) as i16;
            out.extend_from_slice(&v.to_le_bytes());
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    #[test]
    fn fx_source_streams_decodes_and_seeks() {
        use std::io::Cursor;
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params.set_reverb(0.3);
        params.set_eq(0, 6.0);
        let decoder =
            rodio::Decoder::new(Cursor::new(wav_bytes(2.0, 44_100))).expect("wav should decode");
        assert_eq!(decoder.channels(), 2);
        let mut source = FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params.clone(),
            None,
        );
        assert_eq!(source.channels(), 2);
        assert_eq!(source.sample_rate(), 44_100);
        let total = source.total_duration().expect("duration");
        // legacy: rodio 0.20 WAV total_duration is bogus (sentinel);
        // app takes duration from Symphonia probe. Only require >0.
        assert!(total.as_secs_f64() > 0.0, "total={total:?}");
        let mut count = 0usize;
        for sample in source.by_ref().take(44_100) {
            assert!(sample.is_finite());
            count += 1;
        }
        assert_eq!(count, 44_100); // 0.5 s of stereo
        source
            .try_seek(Duration::from_secs_f64(1.5))
            .expect("seek should work");
        assert!((params.position_seconds() - 1.5).abs() < 0.01);
        let rest: Vec<f32> = source.collect();
        assert!(rest.len() > 20_000 && rest.len() < 60_000, "{}", rest.len());
        assert!(rest.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn soft_clip_is_transparent_then_bounded() {
        assert_eq!(soft_clip(0.5), 0.5);
        assert!(soft_clip(4.0) <= 1.0 && soft_clip(4.0) > 0.99);
        assert!(soft_clip(-4.0) >= -1.0);
    }
    #[test]
    fn fx_extremes_stay_finite_and_bounded_at_many_rates() {
        use std::io::Cursor;
        for rate in [8_000u32, 22_050, 44_100, 48_000, 96_000, 192_000] {
            let params = Arc::new(Params::default());
            params.set_volume(1.0);
            params.set_reverb(0.6);
            params.set_width(2.0);
            params.set_bass(12.0);
            for i in 0..5 {
                params.set_eq(i, 12.0);
            }
            let decoder =
                rodio::Decoder::new(Cursor::new(wav_bytes(0.5, rate))).expect("wav should decode");
            let source = FxSource::new(
                decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
                params,
                None,
            );
            let mut peak = 0.0f32;
            for sample in source {
                assert!(sample.is_finite(), "rate {rate}");
                peak = peak.max(sample.abs());
            }
            assert!(peak <= 1.0, "rate {rate} peak {peak}");
            assert!(peak > 0.01, "rate {rate} should not be silent");
        }
    }

    #[test]
    fn fx_silence_and_rapid_param_changes() {
        use std::io::Cursor;
        // Silent WAV (all zeros) with extreme settings must stay silent-ish.
        let mut bytes = wav_bytes(0.25, 44_100);
        for b in bytes.iter_mut().skip(44) {
            *b = 0;
        }
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params.set_reverb(0.6);
        params.set_bass(12.0);
        let decoder = rodio::Decoder::new(Cursor::new(bytes)).expect("decode");
        let mut source = FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params.clone(),
            None,
        );
        let mut n = 0;
        for sample in source.by_ref() {
            assert!(sample.is_finite() && sample.abs() < 1e-4);
            n += 1;
            if n % 100 == 0 {
                // Rapid parameter swings must not produce NaN/blowups.
                params.set_eq(n / 100 % 5, if n % 200 == 0 { 12.0 } else { -12.0 });
                params.set_width(if n % 200 == 0 { 0.0 } else { 2.0 });
                params.set_volume(if n % 200 == 0 { 0.0 } else { 1.0 });
            }
        }
        assert!(n > 10_000);
    }
    #[test]
    fn auto_eq_gains_reach_the_dsp_and_change_output() {
        use std::io::Cursor;
        // Analyze a bass-heavy signal, publish the resulting auto gains to
        // Params exactly like the worker thread does, then render a 60 Hz
        // tone through FxSource with Auto EQ on vs off: the bass cut must
        // audibly reduce the output level.
        let rate = 44_100u32;
        let mut analyzer = crate::analysis::AutoEqAnalyzer::new();
        let mut gains = [0.0f32; 5];
        for step in 0..40usize {
            let samples: Vec<f32> = (0..crate::analysis::FFT_LEN)
                .map(|n| {
                    let t = (n + step * 4_410) as f32 / rate as f32;
                    0.9 * (2.0 * std::f32::consts::PI * 60.0 * t).sin()
                        + 0.4 * (2.0 * std::f32::consts::PI * 250.0 * t).sin()
                        + 0.15 * (2.0 * std::f32::consts::PI * 1_000.0 * t).sin()
                        + 0.05 * (2.0 * std::f32::consts::PI * 4_000.0 * t).sin()
                        + 0.02 * (2.0 * std::f32::consts::PI * 12_000.0 * t).sin()
                })
                .collect();
            gains = analyzer
                .process(&samples, rate, true, crate::analysis::STRENGTH_BALANCED)
                .gains;
        }
        assert!(gains[0] < -3.0, "expected a strong bass cut, got {gains:?}");

        let render_rms = |auto_on: bool| -> f32 {
            let params = Arc::new(Params::default());
            params.set_volume(1.0);
            params
                .auto_enabled
                .store(auto_on, std::sync::atomic::Ordering::Relaxed);
            for (i, gain) in gains.iter().enumerate() {
                params.set_auto(i, *gain);
            }
            // 1 s of 60 Hz stereo WAV at moderate level.
            let frames = rate as usize;
            let mut bytes = wav_bytes(1.0, rate);
            for n in 0..frames {
                let v = ((2.0 * std::f32::consts::PI * 60.0 * n as f32 / rate as f32).sin()
                    * 12_000.0) as i16;
                let offset = 44 + n * 4;
                bytes[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
                bytes[offset + 2..offset + 4].copy_from_slice(&v.to_le_bytes());
            }
            let decoder = rodio::Decoder::new(Cursor::new(bytes)).expect("decode");
            let source = FxSource::new(
                decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
                params,
                None,
            );
            // Skip the first 0.25 s (parameter smoothing) then measure RMS.
            let tail: Vec<f32> = source.skip(rate as usize / 2).collect();
            assert!(!tail.is_empty());
            (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt()
        };
        let off = render_rms(false);
        let on = render_rms(true);
        assert!(off > 0.1, "reference render too quiet: {off}");
        assert!(
            on < off * 0.75,
            "Auto EQ bass cut must reduce output: on={on} off={off}"
        );
    }

    #[test]
    fn auto_eq_boosts_on_loud_signal_stay_bounded() {
        use std::io::Cursor;
        // Full-scale-ish signal + maximum auto boosts everywhere: makeup
        // compensation + soft limiting must keep output <= 1.0, no NaN.
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params
            .auto_enabled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for i in 0..5 {
            params.set_auto(i, 8.0);
        }
        let decoder = rodio::Decoder::new(Cursor::new(wav_bytes(1.0, 44_100))).expect("decode");
        let source = FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params,
            None,
        );
        let mut peak = 0.0f32;
        for sample in source {
            assert!(sample.is_finite());
            peak = peak.max(sample.abs());
        }
        assert!(peak <= 1.0, "peak {peak}");
        assert!(peak > 0.2, "should still be loud: {peak}");
    }
    fn render_spatial(stereo: bool, spatial: f32, auto_on: bool) -> Vec<f32> {
        use std::io::Cursor;
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params.set_auto_strength(spatial);
        params
            .auto_enabled
            .store(auto_on, std::sync::atomic::Ordering::Relaxed);
        // 1 s narrow-stereo WAV: shared 440 Hz centre plus a quieter
        // 880 Hz in R (or mono 440/440). Automatic spatial widens narrow
        // mixes like this more than already-wide uncorrelated mixes.
        let rate = 44_100usize;
        let mut bytes = wav_bytes(1.0, rate as u32);
        for n in 0..rate {
            let t = n as f32 / rate as f32;
            let l = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12_000.0) as i16;
            let r = if stereo {
                (((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 9_000.0)
                    + ((2.0 * std::f32::consts::PI * 880.0 * t).sin() * 4_000.0))
                    as i16
            } else {
                l
            };
            let offset = 44 + n * 4;
            bytes[offset..offset + 2].copy_from_slice(&l.to_le_bytes());
            bytes[offset + 2..offset + 4].copy_from_slice(&r.to_le_bytes());
        }
        let decoder = rodio::Decoder::new(Cursor::new(bytes)).expect("decode");
        FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params,
            None,
        )
        .collect()
    }

    fn side_rms(samples: &[f32]) -> f32 {
        let tail = &samples[samples.len() / 2..];
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for pair in tail.chunks_exact(2) {
            // legacy: Rust 1.77 has no as_chunks
            let side = (pair[0] - pair[1]) * 0.5;
            sum += side * side;
            count += 1;
        }
        (sum / count.max(1) as f32).sqrt()
    }

    #[test]
    fn spatial_widens_stereo_and_bypass_is_transparent() {
        let off = render_spatial(true, 0.0, true);
        let wide = render_spatial(true, 1.0, true);
        assert!(
            side_rms(&wide) > side_rms(&off) * 1.15,
            "side RMS off={} wide={}",
            side_rms(&off),
            side_rms(&wide)
        );
        assert!(wide.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }

    #[test]
    fn spatial_gated_by_auto_eq() {
        // Spatial selected but Auto EQ off: output must equal bypass.
        let bypass = render_spatial(true, 0.0, false);
        let gated = render_spatial(true, 1.0, false);
        assert_eq!(bypass.len(), gated.len());
        let max_diff = bypass
            .iter()
            .zip(&gated)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 1e-6,
            "gated spatial must be transparent: {max_diff}"
        );
        // And with Auto EQ on it must actually change the sound.
        let active = render_spatial(true, 1.0, true);
        let max_diff = bypass
            .iter()
            .zip(&active)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff > 0.01, "active spatial must change output");
    }

    #[test]
    fn spatial_mono_and_center_stay_stable() {
        let off = render_spatial(false, 0.0, true);
        let on = render_spatial(false, 1.0, true);
        // Mono/centre content: channels stay (nearly) identical and level
        // is preserved (no comb-filter collapse).
        let tail = &on[on.len() / 2..];
        let max_channel_diff = tail
            .chunks_exact(2) // legacy: Rust 1.77 has no as_chunks
            .map(|p| (p[0] - p[1]).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_channel_diff < 0.02,
            "mono channels diverged: {max_channel_diff}"
        );
        let rms = |v: &[f32]| {
            let t = &v[v.len() / 2..];
            (t.iter().map(|s| s * s).sum::<f32>() / t.len() as f32).sqrt()
        };
        assert!(
            (rms(&on) / rms(&off) - 1.0).abs() < 0.15,
            "mono level changed too much: off={} on={}",
            rms(&off),
            rms(&on)
        );
        assert!(on.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }

    #[test]
    fn nan_and_huge_inputs_never_poison_the_chain() {
        assert_eq!(soft_clip(f32::NAN), 0.0);
        assert!(soft_clip(f32::INFINITY) <= 1.0);
        let (l, r) = apply_width(f32::NAN, 0.5, f32::NAN);
        assert!(l.is_finite() && r.is_finite());
        // Biquad recovers after garbage instead of outputting NaN forever.
        let mut filter = Biquad::design(BiquadKind::Peaking, f32::NAN, f32::INFINITY, 0.0);
        for x in [f32::NAN, f32::INFINITY, 1e38, -1e38] {
            assert!(filter.process(x).is_finite());
        }
        let mut recovered;
        for n in 0..4_410 {
            recovered = filter.process((n as f32 * 0.05).sin() * 0.5);
            assert!(recovered.is_finite());
        }
        // Params setters/getters clamp every non-finite value.
        let params = Params::default();
        params.set_eq(0, f32::NAN);
        params.set_auto(0, f32::INFINITY);
        params.set_volume(f32::NAN);
        params.set_width(f32::INFINITY);
        params.set_auto_strength(f32::NAN);
        assert_eq!(params.eq(0), 0.0);
        assert_eq!(params.auto(0), 0.0); // non-finite -> safe fallback
        assert!(params.volume().is_finite());
        assert_eq!(params.width(), 1.0);
        assert!(params.auto_strength().is_finite());
        // Reverb with an absurd claimed rate stays allocation-bounded.
        let mut verb = Reverb::new(u32::MAX);
        let (l, r) = verb.process(f32::NAN, 1e30);
        assert!(l.is_finite() && r.is_finite());
        // Automatic-value setters clamp non-finite input to neutral.
        params.set_auto_bass(f32::NAN);
        params.set_auto_width_factor(f32::INFINITY);
        params.set_auto_reverb(f32::NAN);
        params.set_auto_makeup(f32::INFINITY);
        assert_eq!(params.auto_bass(), 0.0);
        assert_eq!(params.auto_width_factor(), 1.0);
        assert_eq!(params.auto_reverb(), 0.0);
        assert_eq!(params.auto_makeup(), 0.0);
    }

    fn render_wav<F: FnMut(usize) -> (f32, f32)>(
        params: Arc<Params>,
        seconds: f32,
        mut sample: F,
    ) -> Vec<f32> {
        use std::io::Cursor;
        let rate = 44_100u32;
        let frames = (seconds * rate as f32) as usize;
        let mut bytes = wav_bytes(seconds, rate);
        for n in 0..frames {
            let (l, r) = sample(n);
            let offset = 44 + n * 4;
            bytes[offset..offset + 2]
                .copy_from_slice(&((l.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
            bytes[offset + 2..offset + 4]
                .copy_from_slice(&((r.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
        }
        let decoder = rodio::Decoder::new(Cursor::new(bytes)).expect("decode");
        FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params,
            None,
        )
        .collect()
    }

    fn rms_tail(samples: &[f32]) -> f32 {
        let tail = &samples[samples.len() / 2..];
        (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt()
    }

    #[test]
    fn limiter_bounds_peaks_without_waveshape_distortion() {
        // Steady loud 60 Hz sine at +6 dB over ceiling: the limiter must
        // hold the peak at the ceiling with (near) constant gain, i.e.
        // the output is still a clean sine. A memoryless soft clipper
        // at the same level audibly flattens the waveform; measure the
        // residual after fitting the ideal scaled sine.
        let rate = 44_100f32;
        let mut limiter = Limiter::new(44_100);
        let mut out = Vec::new();
        for n in 0..44_100 {
            let x = 1.88 * (2.0 * std::f32::consts::PI * 60.0 * n as f32 / rate).sin();
            out.push(limiter.process(x, x).0);
        }
        let tail = &out[out.len() / 2..];
        let peak = tail.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(
            peak <= LIMITER_CEILING + 0.01 && peak > 0.85,
            "limiter peak {peak}"
        );
        // Fit amplitude of the fundamental by correlation, then residual.
        let (mut sin_sum, mut cos_sum) = (0.0f32, 0.0f32);
        for (i, &y) in tail.iter().enumerate() {
            let phase = 2.0 * std::f32::consts::PI * 60.0 * (i + out.len() / 2) as f32 / rate;
            sin_sum += y * phase.sin();
            cos_sum += y * phase.cos();
        }
        let n = tail.len() as f32;
        let (a, b) = (2.0 * sin_sum / n, 2.0 * cos_sum / n);
        let mut residual = 0.0f32;
        for (i, &y) in tail.iter().enumerate() {
            let phase = 2.0 * std::f32::consts::PI * 60.0 * (i + out.len() / 2) as f32 / rate;
            let ideal = a * phase.sin() + b * phase.cos();
            residual += (y - ideal) * (y - ideal);
        }
        let thd = (residual / n).sqrt() / (a * a + b * b).sqrt();
        assert!(thd < 0.02, "limiter distortion too high: {thd}");
        assert!(limiter.gain() < 0.6, "gain reduction engaged");
        // Transient: silence then a full-scale burst must not overshoot.
        let mut limiter = Limiter::new(44_100);
        let mut peak = 0.0f32;
        for n in 0..44_100 {
            let x = if n > 22_050 {
                2.0 * (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / rate).sin()
            } else {
                0.0
            };
            let (l, r) = limiter.process(x, -x);
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert!(peak <= 0.98, "transient overshoot {peak}");
        // Below ceiling: transparent (apart from the fixed delay).
        let mut limiter = Limiter::new(44_100);
        let mut last = 0.0;
        for _ in 0..4_410 {
            last = limiter.process(0.5, -0.5).0;
        }
        assert!((last - 0.5).abs() < 1e-6, "transparent below ceiling");
    }

    #[test]
    fn highpass_removes_dc_and_passes_bass() {
        let mut hp = Biquad::design(BiquadKind::HighPass, 18.0, 0.0, 44_100.0);
        let mut last = 0.0;
        for _ in 0..44_100 {
            last = hp.process(0.5); // DC
        }
        assert!(last.abs() < 0.001, "DC must be removed: {last}");
        let mut hp = Biquad::design(BiquadKind::HighPass, 18.0, 0.0, 44_100.0);
        let mut peak = 0.0f32;
        for n in 0..44_100 {
            let x = 0.5 * (2.0 * std::f32::consts::PI * 60.0 * n as f32 / 44_100.0).sin();
            let y = hp.process(x);
            if n > 22_050 {
                peak = peak.max(y.abs());
            }
        }
        assert!(peak > 0.47, "60 Hz must pass: {peak}");
    }

    #[test]
    fn effective_values_precedence_and_bypass() {
        let params = Params::default();
        params.set_bass(2.0);
        params.set_width(1.2);
        params.set_reverb(0.3);
        params.set_eq(0, 1.0);
        params.set_auto(0, -3.0);
        params.set_auto_bass(-1.5);
        params.set_auto_width_factor(1.25);
        params.set_auto_reverb(0.2);
        // Auto EQ off: effective == manual exactly (full bypass).
        assert_eq!(params.effective_bass(), 2.0);
        assert_eq!(params.effective_width(), 1.2);
        assert_eq!(params.effective_reverb(), 0.3);
        assert_eq!(params.effective_eq(0), 1.0);
        // Auto EQ on: bass additive, width multiplicative, reverb added
        // under the manual amount.
        params
            .auto_enabled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(params.effective_bass(), 0.5);
        assert!((params.effective_width() - 1.5).abs() < 1e-6);
        assert!((params.effective_reverb() - 0.4).abs() < 1e-6);
        assert_eq!(params.effective_eq(0), -2.0);
        // Manual mono stays mono even when Auto EQ wants to widen.
        params.set_width(0.0);
        assert_eq!(params.effective_width(), 0.0);
        // Bounds hold at extremes.
        params.set_bass(12.0);
        params.set_auto_bass(3.5);
        assert!(params.effective_bass() <= 14.0);
        params.set_width(2.0);
        assert!(params.effective_width() <= 2.0);
        params.set_reverb(0.6);
        assert!(params.effective_reverb() <= 0.6);
    }

    #[test]
    fn auto_bass_width_reverb_makeup_reach_the_dsp() {
        let tone = |n: usize| {
            let t = n as f32 / 44_100.0;
            let v = 0.35 * (2.0 * std::f32::consts::PI * 80.0 * t).sin();
            (v, v)
        };
        let render = |configure: &dyn Fn(&Params)| -> Vec<f32> {
            let params = Arc::new(Params::default());
            params.set_volume(1.0);
            params
                .auto_enabled
                .store(true, std::sync::atomic::Ordering::Relaxed);
            configure(&params);
            render_wav(params, 1.0, tone)
        };
        let base = rms_tail(&render(&|_| {}));
        // Auto bass +3 dB audibly lifts an 80 Hz tone.
        let bass = rms_tail(&render(&|p: &Params| p.set_auto_bass(3.0)));
        assert!(bass > base * 1.2, "auto bass: base {base} bass {bass}");
        // Makeup +4 dB lifts overall level by ~1.58x.
        let makeup = rms_tail(&render(&|p: &Params| p.set_auto_makeup(4.0)));
        assert!(makeup > base * 1.35, "makeup: base {base} makeup {makeup}");
        // With Auto EQ off the same automatic values are bypassed.
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params.set_auto_bass(3.0);
        params.set_auto_makeup(4.0);
        params.set_auto_reverb(0.22);
        let bypassed = rms_tail(&render_wav(params, 1.0, tone));
        assert!(
            (bypassed / base - 1.0).abs() < 0.05,
            "bypass: base {base} bypassed {bypassed}"
        );
        // Auto width factor widens a narrow stereo signal.
        let narrow = |n: usize| {
            let t = n as f32 / 44_100.0;
            let centre = 0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
            let side = 0.06 * (2.0 * std::f32::consts::PI * 880.0 * t).sin();
            (centre + side, centre - side)
        };
        let side_of = |factor: f32| -> f32 {
            let params = Arc::new(Params::default());
            params.set_volume(1.0);
            params
                .auto_enabled
                .store(true, std::sync::atomic::Ordering::Relaxed);
            params.set_auto_strength(0.0); // spatial off: isolate width
            params.set_auto_width_factor(factor);
            side_rms(&render_wav(params, 1.0, narrow))
        };
        assert!(
            side_of(1.32) > side_of(1.0) * 1.2,
            "auto width must widen: {} vs {}",
            side_of(1.32),
            side_of(1.0)
        );
        // Auto reverb leaves an audible tail after an impulse.
        let impulse = |n: usize| if n == 4_410 { (0.8, 0.8) } else { (0.0, 0.0) };
        let tail_energy = |auto_reverb: f32| -> f32 {
            let params = Arc::new(Params::default());
            params.set_volume(1.0);
            params
                .auto_enabled
                .store(true, std::sync::atomic::Ordering::Relaxed);
            params.set_auto_strength(0.0);
            params.set_auto_reverb(auto_reverb);
            let out = render_wav(params, 1.0, impulse);
            out[22_050..].iter().map(|s| s * s).sum()
        };
        assert!(
            tail_energy(0.22) > tail_energy(0.0) * 4.0 + 1e-6,
            "auto reverb tail: {} vs {}",
            tail_energy(0.22),
            tail_energy(0.0)
        );
    }

    #[test]
    fn max_auto_everything_stays_bounded() {
        // Loud signal + every automatic control at its maximum + manual
        // boosts: limiter + soft clip keep output <= 1.0, finite, loud.
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params
            .auto_enabled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        params.set_auto_strength(1.0);
        for i in 0..5 {
            params.set_auto(i, 8.0);
            params.set_eq(i, 6.0);
        }
        params.set_auto_bass(3.5);
        params.set_bass(6.0);
        params.set_auto_width_factor(1.32);
        params.set_width(2.0);
        params.set_auto_reverb(0.22);
        params.set_reverb(0.3);
        params.set_auto_makeup(5.0);
        let out = render_wav(params, 1.0, |n| {
            let t = n as f32 / 44_100.0;
            (
                0.9 * (2.0 * std::f32::consts::PI * 55.0 * t).sin()
                    + 0.3 * (2.0 * std::f32::consts::PI * 3_000.0 * t).sin(),
                0.9 * (2.0 * std::f32::consts::PI * 55.0 * t).cos()
                    + 0.3 * (2.0 * std::f32::consts::PI * 5_000.0 * t).sin(),
            )
        });
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(rms_tail(&out) > 0.2, "still loud: {}", rms_tail(&out));
    }

    struct Fuzz(u64);
    impl Fuzz {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        fn f32_bits(&mut self) -> f32 {
            f32::from_bits(self.next() as u32)
        }
    }

    #[test]
    fn fuzz_params_bounds_and_index_safety() {
        let mut rng = Fuzz(0x5eed_0020);
        let params = Params::default();
        for _ in 0..2_000 {
            // Out-of-range band indices must not panic the audio/UI
            // threads: reads fall back, writes are ignored.
            let i = [0, 4, 5, 100, usize::MAX][rng.below(5)];
            params.set_eq(i, rng.f32_bits());
            params.set_auto(i, rng.f32_bits());
            params.set_spectrum(i, rng.f32_bits());
            assert!((-12.0..=12.0).contains(&params.eq(i)));
            assert!((-8.0..=8.0).contains(&params.auto(i)));
            assert!((-90.0..=0.0).contains(&params.spectrum(i)));
            assert!((-14.0..=14.0).contains(&params.effective_eq(i)));

            params.set_auto_strength(rng.f32_bits());
            params.set_bass(rng.f32_bits());
            params.set_width(rng.f32_bits());
            params.set_reverb(rng.f32_bits());
            params.set_auto_bass(rng.f32_bits());
            params.set_auto_width_factor(rng.f32_bits());
            params.set_auto_reverb(rng.f32_bits());
            params.set_auto_makeup(rng.f32_bits());
            params.set_volume(rng.f32_bits());
            params
                .auto_enabled
                .store(rng.below(2) == 0, Ordering::Relaxed);
            for value in [
                params.auto_strength(),
                params.bass(),
                params.width(),
                params.reverb(),
                params.auto_bass(),
                params.auto_width_factor(),
                params.auto_reverb(),
                params.auto_makeup(),
                params.volume(),
                params.effective_bass(),
                params.effective_width(),
                params.effective_reverb(),
            ] {
                assert!(value.is_finite(), "non-finite param {value}");
            }
            assert!((0.0..=1.0).contains(&params.auto_strength()));
            assert!((0.0..=2.0).contains(&params.effective_width()));
            assert!((0.0..=0.6).contains(&params.effective_reverb()));
            assert!((-14.0..=14.0).contains(&params.effective_bass()));
            assert!((0.0..=1.0).contains(&params.volume()));
            // Corrupt position/rate atomics cannot divide by zero.
            params
                .sample_rate
                .store(rng.next() as u32, Ordering::Relaxed);
            params.position_frames.store(rng.next(), Ordering::Relaxed);
            assert!(params.position_seconds().is_finite());
            assert!(params.position_seconds() >= 0.0);
        }
    }

    #[test]
    fn fuzz_dsp_primitives_stay_finite_and_bounded() {
        let mut rng = Fuzz(0x5eed_0021);
        let kinds = [
            BiquadKind::LowShelf,
            BiquadKind::Peaking,
            BiquadKind::HighShelf,
            BiquadKind::HighPass,
        ];
        for _ in 0..300 {
            let mut filter = Biquad::design(
                kinds[rng.below(kinds.len())],
                rng.f32_bits(),
                rng.f32_bits(),
                rng.f32_bits(),
            );
            for _ in 0..256 {
                let y = filter.process(rng.f32_bits());
                // Input bound is INTERNAL_LIMIT (32) and design gain
                // is clamped to 24 dB, so a few hundred is the
                // honest worst case, not the old +/-4.0 bound.
                assert!(y.is_finite() && y.abs() < 10_000.0, "biquad y={y}");
            }
            // State stays finite after the barrage.
            assert!(filter.process(0.0).is_finite());

            // Width / soft-clip on raw bit patterns.
            let (l, r) = apply_width(rng.f32_bits(), rng.f32_bits(), rng.f32_bits());
            assert!(l.is_finite() && r.is_finite(), "width {l} {r}");
            let x = rng.f32_bits();
            let clipped = soft_clip(x);
            assert!(clipped.is_finite() && clipped.abs() <= 1.0);
            if x.is_finite() && x.abs() <= 0.97 {
                assert_eq!(clipped, x);
            }

            // Limiter + reverb at corrupt sample rates.
            let rate = [0, 1, 8_000, 44_100, 192_000, u32::MAX][rng.below(6)];
            let mut limiter = Limiter::new(rate);
            let mut reverb = Reverb::new(rate);
            for _ in 0..512 {
                let (l, r) = limiter.process(rng.f32_bits(), rng.f32_bits());
                assert!(l.is_finite() && r.is_finite());
                assert!(l.abs() <= 1.0 && r.abs() <= 1.0, "limiter {l} {r}");
                let (wl, wr) = reverb.process(rng.f32_bits(), rng.f32_bits());
                assert!(wl.is_finite() && wr.is_finite());
                assert!(wl.abs() < 100.0 && wr.abs() < 100.0, "reverb {wl} {wr}");
            }
            limiter.clear();
            reverb.clear();
            assert_eq!(limiter.gain(), 1.0);
            let (l, r) = limiter.process(0.0, 0.0);
            assert_eq!((l, r), (0.0, 0.0));
        }
        // Impulse tails decay to silence at real-world rates/freqs
        // even at maximum gain (stable coefficients).
        for kind in kinds {
            for freq in [20.0f32, 60.0, 250.0, 1_000.0, 4_000.0, 12_000.0] {
                for gain in [-24.0f32, 24.0] {
                    for rate in [8_000.0f32, 44_100.0, 192_000.0] {
                        let mut filter = Biquad::design(kind, freq, gain, rate);
                        let mut tail = 0.0f32;
                        for n in 0..(rate as usize * 2) {
                            tail = filter.process(if n == 0 { 1.0 } else { 0.0 });
                        }
                        assert!(tail.abs() < 0.01, "tail {tail} f={freq} g={gain} r={rate}");
                    }
                }
            }
        }
        // Width 0 is exactly mono, width 1 identity, for in-range input.
        for _ in 0..1_000 {
            let l = (rng.f32_bits()).clamp(-1.0, 1.0);
            let r = (rng.f32_bits()).clamp(-1.0, 1.0);
            if !l.is_finite() || !r.is_finite() {
                continue;
            }
            let (ml, mr) = apply_width(l, r, 0.0);
            assert_eq!(ml, mr);
            let (il, ir) = apply_width(l, r, 1.0);
            assert!((il - l).abs() < 1e-6 && (ir - r).abs() < 1e-6);
        }
    }

    #[test]
    fn fuzz_fx_source_random_param_flips_stay_bounded() {
        use std::io::Cursor;
        let mut rng = Fuzz(0x5eed_0022);
        let params = Arc::new(Params::default());
        params.auto_enabled.store(true, Ordering::Relaxed);
        let decoder = rodio::Decoder::new(Cursor::new(wav_bytes(1.0, 44_100))).expect("decode");
        let mut source = FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params.clone(),
            None,
        );
        let mut count = 0usize;
        for sample in source.by_ref() {
            assert!(sample.is_finite() && sample.abs() <= 1.0, "sample {sample}");
            count += 1;
            if count % 37 == 0 {
                // legacy: Rust 1.77
                // Hostile parameter flips mid-stream, NaN/inf included.
                params.set_eq(rng.below(7), rng.f32_bits());
                params.set_auto(rng.below(7), rng.f32_bits());
                params.set_bass(rng.f32_bits());
                params.set_width(rng.f32_bits());
                params.set_reverb(rng.f32_bits());
                params.set_volume(rng.f32_bits());
                params.set_auto_bass(rng.f32_bits());
                params.set_auto_width_factor(rng.f32_bits());
                params.set_auto_reverb(rng.f32_bits());
                params.set_auto_makeup(rng.f32_bits());
                params.set_auto_strength(rng.f32_bits());
            }
        }
        assert!(count > 80_000, "rendered {count}");
    }

    #[test]
    fn deesser_tames_sibilance_bursts_only() {
        // Vocal-like 300 Hz body + loud 7 kHz bursts (sibilance):
        // the burst band must come down clearly with Auto EQ strength,
        // while a steady 1 kHz tone and quiet HF pass untouched, and
        // strength 0 (Auto EQ off) is exactly transparent.
        let rate = 44_100f32;
        let render = |strength: f32, kind: u8| -> Vec<f32> {
            let mut de = DeEsser::new(44_100);
            let mut out = Vec::new();
            for n in 0..44_100 {
                let t = n as f32 / rate;
                let x = match kind {
                    // Body always; sibilance burst in the second half.
                    0 => {
                        let body = 0.35 * (2.0 * std::f32::consts::PI * 300.0 * t).sin();
                        let sib = if n > 22_050 {
                            0.55 * (2.0 * std::f32::consts::PI * 7_000.0 * t).sin()
                        } else {
                            0.0
                        };
                        body + sib
                    }
                    1 => 0.5 * (2.0 * std::f32::consts::PI * 1_000.0 * t).sin(),
                    // Quiet HF only (hiss/air at -46 dBFS): no chasing.
                    _ => 0.005 * (2.0 * std::f32::consts::PI * 7_000.0 * t).sin(),
                };
                out.push(de.process(x, x, strength).0);
            }
            out
        };
        let rms = |v: &[f32]| (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt();
        let burst = |v: &[f32]| rms(&v[33_075..]);
        let off = render(0.0, 0);
        let balanced = render(0.6, 0);
        let strong = render(0.9, 0);
        assert!(
            burst(&balanced) < burst(&off) * 0.82,
            "sibilance burst must be tamed: off={} balanced={}",
            burst(&off),
            burst(&balanced)
        );
        assert!(
            burst(&strong) < burst(&balanced),
            "strong tames more: {} vs {}",
            burst(&strong),
            burst(&balanced)
        );
        // Body before the burst is untouched (no dullness between "s").
        assert!(
            (rms(&balanced[11_025..22_050]) / rms(&off[11_025..22_050]) - 1.0).abs() < 0.03,
            "vocal body must pass"
        );
        // Steady mid tone and quiet HF: transparent.
        for kind in [1u8, 2] {
            let a = render(0.0, kind);
            let b = render(0.9, kind);
            assert!(
                (rms(&b[22_050..]) / rms(&a[22_050..]) - 1.0).abs() < 0.02,
                "kind {kind} must pass: {} vs {}",
                rms(&b[22_050..]),
                rms(&a[22_050..])
            );
        }
        // Steady programme brightness (constant moderate 7 kHz over
        // a body, ratio ~-15 dB) is not a burst: after the baseline
        // settles it must pass essentially untouched (pass 9B;
        // the absolute gate alone tamed this continuously).
        let mut de = DeEsser::new(44_100);
        let mut steady = Vec::new();
        for n in 0..44_100 * 3 {
            let t = n as f32 / rate;
            let x = 0.5 * (2.0 * std::f32::consts::PI * 300.0 * t).sin()
                + 0.09 * (2.0 * std::f32::consts::PI * 7_000.0 * t).sin();
            steady.push(de.process(x, x, 0.6).0);
        }
        let tail = &steady[44_100 * 2..];
        let expected = (0.5f32.powi(2) / 2.0 + 0.09f32.powi(2) / 2.0).sqrt();
        assert!(
            (rms(tail) / expected - 1.0).abs() < 0.02,
            "steady brightness must pass: {} vs {expected}",
            rms(tail)
        );
        assert!(de.gain() < 0.05, "steady gain {}", de.gain());
        // Exact bypass at strength 0.
        let a = render(0.0, 0);
        assert!(a.iter().all(|s| s.is_finite()));
        let mut de = DeEsser::new(44_100);
        for n in 0..1_000 {
            let x = (n as f32 * 0.3).sin() * 0.7;
            assert_eq!(de.process(x, -x, 0.0), (x, -x));
        }
        assert_eq!(de.gain(), 0.0);
        // Garbage in, finite out; low sample rates stay out of the way.
        let mut de = DeEsser::new(8_000);
        for x in [f32::NAN, f32::INFINITY, 1e30, -1e30] {
            let (l, r) = de.process(x, x, 0.9);
            assert!(l.is_finite() && r.is_finite());
        }
        de.clear();
        assert_eq!(de.gain(), 0.0);
        // Switching Auto EQ off mid-burst decays to exactly zero
        // and full transparency (bypass path, pass 10A).
        let mut de = DeEsser::new(44_100);
        for n in 0..44_100 {
            let t = n as f32 / rate;
            let x = 0.35 * (2.0 * std::f32::consts::PI * 300.0 * t).sin()
                + if n > 22_050 {
                    0.55 * (2.0 * std::f32::consts::PI * 7_000.0 * t).sin()
                } else {
                    0.0
                };
            de.process(x, x, 0.9);
        }
        assert!(de.gain() > 0.05, "burst engaged: {}", de.gain());
        let mut last = (0.0, 0.0);
        let mut last_in = 0.0;
        for n in 0..44_100 {
            let x = 0.5 * (2.0 * std::f32::consts::PI * 7_000.0 * n as f32 / rate).sin();
            last = de.process(x, x, 0.0);
            last_in = x;
        }
        assert_eq!(de.gain(), 0.0);
        assert_eq!(last, (last_in, last_in));
        // Garbage in, finite out; low sample rates stay out of the way.
        let mut de = DeEsser::new(8_000);
        for x in [f32::NAN, f32::INFINITY, 1e30, -1e30] {
            let (l, r) = de.process(x, x, 0.9);
            assert!(l.is_finite() && r.is_finite());
        }
        de.clear();
        assert_eq!(de.gain(), 0.0);
    }

    #[test]
    fn limiter_lookahead_is_5ms_at_hires_rates() {
        // The delay must stay 5 ms of audio at every rate (the old
        // 512-frame cap shrank it above ~102 kHz), and a sudden
        // transient must still land at the ceiling, not overshoot.
        for rate in [44_100u32, 96_000, 192_000, 384_000, 768_000] {
            let mut limiter = Limiter::new(rate);
            let expected = (rate as f32 * 0.005) as usize;
            assert!(
                limiter.delay_len.abs_diff(expected) <= 1,
                "rate {rate} delay {} vs {expected}",
                limiter.delay_len
            );
            // Impulse emerges exactly delay_len frames later.
            let mut emerged = None;
            for n in 0..limiter.delay_len + 10 {
                let (l, _) = limiter.process(if n == 0 { 0.5 } else { 0.0 }, 0.0);
                if l != 0.0 && emerged.is_none() {
                    emerged = Some(n);
                }
            }
            assert_eq!(emerged, Some(limiter.delay_len), "rate {rate}");
            // Full-scale-plus burst after silence: ceiling holds.
            let mut limiter = Limiter::new(rate);
            let mut peak = 0.0f32;
            let frames = rate as usize / 2;
            for n in 0..frames {
                let x = if n > frames / 2 {
                    1.6 * (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / rate as f32).sin()
                } else {
                    0.0
                };
                let (l, r) = limiter.process(x, x);
                peak = peak.max(l.abs()).max(r.abs());
            }
            assert!(
                peak <= LIMITER_CEILING + 0.015 && peak > 0.8,
                "rate {rate} transient peak {peak}"
            );
        }
    }

    #[test]
    fn extreme_boost_is_limited_cleanly_not_hard_clipped() {
        // +12 dB manual 60 Hz shelf + +12 dB Bass on a loud 60 Hz
        // tone puts ~+15 dBFS between the EQ and the limiter. The
        // old +/-4.0 stage clamps hard-clipped that waveform
        // before the limiter; now the limiter must scale a clean
        // sine to the ceiling (pass 10 gain-staging audit).
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        params.set_eq(0, 12.0);
        params.set_bass(12.0);
        let out = render_wav(params, 1.0, |n| {
            let v = 0.9 * (2.0 * std::f32::consts::PI * 60.0 * n as f32 / 44_100.0).sin();
            (v, v)
        });
        let tail = &out[out.len() / 2..];
        let peak = tail.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(peak <= 1.0 && peak > 0.85, "peak {peak}");
        // Fit the fundamental (sin+cos absorbs the limiter delay)
        // on the left channel; residual is the distortion.
        let left: Vec<f32> = tail.iter().step_by(2).copied().collect();
        let (mut sin_sum, mut cos_sum) = (0.0f32, 0.0f32);
        for (i, &y) in left.iter().enumerate() {
            let phase = 2.0 * std::f32::consts::PI * 60.0 * i as f32 / 44_100.0;
            sin_sum += y * phase.sin();
            cos_sum += y * phase.cos();
        }
        let n = left.len() as f32;
        let (a, b) = (2.0 * sin_sum / n, 2.0 * cos_sum / n);
        let mut residual = 0.0f32;
        for (i, &y) in left.iter().enumerate() {
            let phase = 2.0 * std::f32::consts::PI * 60.0 * i as f32 / 44_100.0;
            let ideal = a * phase.sin() + b * phase.cos();
            residual += (y - ideal) * (y - ideal);
        }
        let thd = (residual / n).sqrt() / (a * a + b * b).sqrt();
        assert!(thd < 0.02, "boosted bass distortion too high: {thd}");
    }

    #[test]
    fn low_frequency_biquads_keep_response_at_hires_rates() {
        // f32 coefficients re-tuned the 18 Hz high-pass at
        // 384 kHz (-1.09 dB at 30 Hz instead of -0.53 dB: bass
        // loss on hi-res files). f64 design+state must keep the
        // CD-rate response at hi-res rates (pass 10).
        for rate in [44_100u32, 192_000, 384_000] {
            let mut hp = Biquad::design(BiquadKind::HighPass, 18.0, 0.0, rate as f32);
            let mut peak = 0.0f32;
            for n in 0..rate {
                let x = 0.5 * (2.0 * std::f32::consts::PI * 30.0 * n as f32 / rate as f32).sin();
                let y = hp.process(x);
                if n > rate / 2 {
                    peak = peak.max(y.abs());
                }
            }
            // -0.53 dB at 30 Hz: 0.5 -> ~0.471 at every rate.
            assert!(
                (0.455..0.485).contains(&peak),
                "rate {rate} HP 30 Hz peak {peak}"
            );
            let mut shelf = Biquad::design(BiquadKind::LowShelf, 60.0, 6.0, rate as f32);
            let mut peak = 0.0f32;
            for n in 0..rate {
                let x = 0.25 * (2.0 * std::f32::consts::PI * 20.0 * n as f32 / rate as f32).sin();
                let y = shelf.process(x);
                if n > rate / 2 {
                    peak = peak.max(y.abs());
                }
            }
            // +6.07 dB at 20 Hz: 0.25 -> ~0.502 at every rate.
            assert!(
                (0.49..0.515).contains(&peak),
                "rate {rate} shelf 20 Hz peak {peak}"
            );
        }
    }

    #[test]
    fn limiter_holds_ceiling_on_isolated_transient() {
        // One short full-scale-plus burst after silence: the delayed
        // gain must be in place when it arrives (no ceiling overshoot
        // into the soft clipper).
        let mut limiter = Limiter::new(44_100);
        let mut peak = 0.0f32;
        for n in 0..44_100 {
            let x = if (22_050..22_050 + 441).contains(&n) {
                1.6 * (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / 44_100.0).sin()
            } else {
                0.0
            };
            let (l, r) = limiter.process(x, x);
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert!(
            peak <= LIMITER_CEILING + 0.015 && peak > 0.8,
            "isolated transient peak {peak} vs ceiling {LIMITER_CEILING}"
        );
    }

    #[test]
    fn multichannel_downmix_keeps_centre_lfe_and_surrounds() {
        // Gain table: stereo untouched, centre/LFE to both sides,
        // surrounds to their own side, nothing dropped.
        assert_eq!(downmix_gains(0), (1.0, 0.0));
        assert_eq!(downmix_gains(1), (0.0, 1.0));
        assert!(downmix_gains(2).0 > 0.6 && downmix_gains(2).1 > 0.6);
        assert_eq!(downmix_gains(3), (0.5, 0.5));
        assert!(downmix_gains(4).0 > 0.6 && downmix_gains(4).1 == 0.0);
        assert!(downmix_gains(5).1 > 0.6 && downmix_gains(5).0 == 0.0);
        for ch in 0..16u16 {
            let (l, r) = downmix_gains(ch);
            assert!(l > 0.0 || r > 0.0, "channel {ch} dropped");
        }
        // Integration: a 5.1 source whose only content is in the
        // surrounds + LFE must still be clearly audible in stereo
        // (previously those channels were discarded outright).
        let rate = 44_100u32;
        let frames = rate as usize;
        let mut data = Vec::with_capacity(frames * 6);
        for n in 0..frames {
            let t = n as f32 / rate as f32;
            let surround = 0.4 * (2.0 * std::f32::consts::PI * 1_000.0 * t).sin();
            let lfe = 0.4 * (2.0 * std::f32::consts::PI * 60.0 * t).sin();
            data.extend_from_slice(&[0.0, 0.0, 0.0, lfe, surround, surround]);
        }
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        let source = FxSource::new(
            rodio::buffer::SamplesBuffer::new(6, rate, data),
            params,
            None,
        );
        let out: Vec<f32> = source.collect();
        assert_eq!(out.len(), frames * 2);
        let rms = |ch: usize| {
            let tail = &out[out.len() / 2..];
            (tail.iter().skip(ch).step_by(2).map(|s| s * s).sum::<f32>() / (tail.len() / 2) as f32)
                .sqrt()
        };
        assert!(
            rms(0) > 0.1 && rms(1) > 0.1,
            "downmix RMS L{} R{}",
            rms(0),
            rms(1)
        );
    }

    #[test]
    fn stale_source_cannot_overwrite_new_track_position() {
        // Skip race: the old source may still drain its last
        // buffer after the new source reset the shared position.
        // Its publishes must be suppressed by generation, while
        // the current source publishes normally.
        let params = Arc::new(Params::default());
        params.set_volume(1.0);
        let data = vec![0.1f32; 44_100 * 2];
        let mut old = FxSource::new(
            rodio::buffer::SamplesBuffer::new(2, 44_100, data.clone()),
            params.clone(),
            None,
        );
        let mut current = FxSource::new(
            rodio::buffer::SamplesBuffer::new(2, 44_100, data),
            params.clone(),
            None,
        );
        assert_eq!(params.position_frames.load(Ordering::Relaxed), 0);
        // Old source renders well past a publish boundary.
        for _ in old.by_ref().take(8_192) {}
        assert_eq!(
            params.position_frames.load(Ordering::Relaxed),
            0,
            "stale source overwrote the new track's position"
        );
        // Current source publishes at its 1024-frame boundary.
        for _ in current.by_ref().take(4_096) {}
        assert!(params.position_frames.load(Ordering::Relaxed) >= 1024);
    }

    #[test]
    fn analysis_chunks_carry_track_generation_and_seek_bumps_it() {
        use std::io::Cursor;
        use std::sync::mpsc::sync_channel;
        let params = Arc::new(Params::default());
        params.auto_enabled.store(true, Ordering::Relaxed);
        let (tx, rx) = sync_channel::<AnalysisChunk>(4);
        let decoder =
            rodio::Decoder::new(Cursor::new(wav_bytes(2.0, 44_100))).expect("wav should decode");
        let mut source = FxSource::new(
            decoder.convert_samples::<f32>(), // legacy: rodio 0.20 yields i16
            params.clone(),
            Some(tx),
        );
        let first_generation = params.track_generation.load(Ordering::Relaxed);
        assert!(first_generation > 0);
        // Pull enough frames for the first analysis chunk.
        for _ in source.by_ref().take(44_100) {}
        let chunk = rx.try_recv().expect("analysis chunk");
        assert_eq!(chunk.generation, first_generation);
        // A seek is a new segment: generation moves and later chunks
        // carry the new value, so Auto EQ re-converges there.
        source
            .try_seek(Duration::from_secs_f64(1.0))
            .expect("seek should work");
        let seek_generation = params.track_generation.load(Ordering::Relaxed);
        assert!(seek_generation > first_generation);
        while rx.try_recv().is_ok() {}
        for _ in source.by_ref().take(44_100) {}
        let chunk = rx.try_recv().expect("post-seek analysis chunk");
        assert_eq!(chunk.generation, seek_generation);
    }
}
