//! Auto EQ analysis worker (v3).
//!
//! Auto EQ is a per-song automatic mastering pass, not just five EQ gains.
//! While it is on, the analysis drives, smoothly and with hard bounds:
//! * the five EQ bands (correction toward a musical target curve),
//! * an automatic Bass shelf offset (dB, added to the manual Bass),
//! * an automatic stereo Width factor (multiplies the manual Width, so a
//!   manual mono setting stays mono),
//! * a subtle automatic Reverb amount (added under the manual Reverb),
//! * Samava Spatial Sound (in `dsp`, gated by the same switch), and
//! * loudness/headroom makeup gain (compensates EQ loudness change and
//!   gently lifts quiet tracks, limited by measured peak headroom).
//!
//! With Auto EQ off every automatic value decays back to neutral and the
//! manual settings are heard exactly as set (full bypass). Manual slider
//! values are the user's base/trim and are the only values persisted;
//! automatic values are per-song and transient. See `docs/AUTO_EQ.md`.
//!
//! Algorithm:
//! * Pre-EQ tap, 4096-point Blackman FFT, ~10 updates/second. The tap also
//!   reports mid/side power so width can be optimized from the real stereo
//!   image instead of the mono mix.
//! * Contiguous log-frequency bands matching the EQ filter footprints
//!   (25-122-500-2k-6.9k-18k Hz), so vocal presence (2-4 kHz), mud
//!   (300-500 Hz) and sibilance (6-9 kHz) are measured, not skipped.
//!   Total band power: a pink-noise-like spectrum reads flat.
//! * Robust reference level (median/trimmed-mean blend) anchored on the
//!   midrange, so one absent band (no sub-bass, no treble) cannot drag
//!   every other band into a wrong correction.
//! * Asymmetric correction: mud (250 Hz) and harshness (4 kHz) excess is
//!   cut harder than it is boosted, vocal mids are protected from cuts,
//!   boosts into near-absent bands are limited (boosting silence only
//!   raises hiss/rumble), and large errors saturate softly (tanh) instead
//!   of slamming into the clamp. Shelf bands are scaled for their real
//!   in-band response. Per-band boost caps + ±8 dB absolute clamp.
//! * Long-term attack/release smoothing, silence gating (gains freeze
//!   between tracks), track-change detection (a silence gap resets the
//!   long-term state and re-converges quickly on the new song), and
//!   per-update rate limiting everywhere: no pumping, no oscillation.
//! * Gains are linked stereo (one value per band for both channels), so
//!   the stereo image and centre/vocal position are preserved. The
//!   lookahead limiter and headroom handling live in `dsp::FxSource`.
//!
//! Efficiency: planner/buffers/window allocated once, band bin ranges
//! precomputed per sample rate, single-pass magnitude-squared aggregation,
//! five logarithms per update, chunk buffers recycled to the audio thread.
//! Steady state allocates nothing. The same analysis feeds the visualizer.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use crate::dsp::{AnalysisChunk, Params};

pub const FFT_LEN: usize = 4096;

/// FFT/tap length for a sample rate: the power of two closest to
/// ~93 ms of audio (4096 at 44.1/48 kHz), clamped to
/// 1024..=32768. A fixed 4096-point window is only 21 ms at
/// 192 kHz and 11 ms at 384 kHz: bin width grows to 47/94 Hz,
/// the 60 Hz band collapses to 1-3 bins and at >=352.8 kHz the
/// low bands overlap each other, so Auto EQ voiced hi-res files
/// from a materially different (worse) measurement than CD-rate
/// ones. Scaling the window keeps bin width ~11 Hz and every
/// per-chunk time constant (smoothing, peak decay, makeup rate,
/// silence-gap and fast-convergence counts) rate-invariant.
/// Low rates shrink symmetrically (1024 at 8 kHz instead of a
/// 512 ms window updating twice a second).
pub fn fft_len_for_rate(sample_rate: u32) -> usize {
    let rate = sample_rate.clamp(8_000, 768_000) as f32;
    // 4096 frames at 44.1 kHz is the tuned reference window.
    let ideal = rate * (FFT_LEN as f32 / 44_100.0);
    let mut len = 1024usize;
    while len < 32_768 && (len as f32) * std::f32::consts::SQRT_2 < ideal {
        len *= 2;
    }
    len
}

/// Musical target curve: desired band levels in dB relative to the robust
/// midrange-anchored reference. Gentle bass weight, flat vocal mids,
/// slightly soft presence/treble (headphone/earbud friendly, anti-harsh).
/// Band-power targets, not centre-frequency SPL: real long-term spectra
/// put the 12 kHz band well below the mids, so a -2.5 dB air target made
/// Auto EQ boost treble on almost everything (corpus simulation,
/// examples/autoeq_corpus.rs); -3.0 keeps dull recordings lifted without
/// chasing hiss on well-recorded ones.
pub const TARGET_DB: [f32; 5] = [3.0, 1.5, 0.0, -0.5, -3.0];

/// Contiguous analysis band edges (Hz), matching filter footprints.
const BAND_EDGES: [f32; 6] = [25.0, 122.0, 500.0, 2_000.0, 6_928.0, 18_000.0];

/// Maximum auto contribution per band (absolute clamp, either direction).
pub const MAX_AUTO_DB: f32 = 8.0;
/// Per-band boost caps: boosting is riskier than cutting (headroom,
/// distortion, harshness), so boosts cap lower than cuts. The 60 Hz cap
/// is the lowest: corpus simulation showed absent sub-bass (podcast,
/// thin acoustic) being boosted to the old +6.5 dB cap plus the auto
/// Bass shelf, which mostly amplifies rumble/plosives; real bass weight
/// is added more safely by the 115 Hz Bass shelf.
const BOOST_CAP_DB: [f32; 5] = [4.5, 5.0, 6.0, 5.0, 6.0];
/// Asymmetric correction factors. Excess mud/harshness is cut firmly
/// (presence/treble cuts raised after the corpus showed harsh material
/// staying bright); dull presence is now lifted almost as willingly as
/// harsh presence is cut, since the old 0.80 left lofi material dull;
/// vocal mids are protected from cuts. The 60 Hz boost factor is lower
/// because SHELF_SCALE now does more of that work (see below).
const BOOST_FACTOR: [f32; 5] = [0.75, 0.85, 1.05, 0.90, 0.95];
const CUT_FACTOR: [f32; 5] = [0.85, 1.15, 0.90, 1.35, 1.15];
/// Shelf filters reach only half their nominal dB at the band centre and
/// their in-band average is well below nominal: in the corpus simulation
/// a +5.8 dB air gain moved the measured 12 kHz band only +2.5 dB, and
/// -4.0 dB at 60 Hz (plus -2.0 dB Bass shelf) moved the 60 Hz band only
/// -2.8 dB. Scale shelf corrections by ~1.6 so the measured band
/// actually moves by roughly the intended amount.
const SHELF_SCALE: [f32; 5] = [1.55, 1.0, 1.0, 1.0, 1.6];
/// Boosting a near-absent band only raises hiss/rumble, so the boost cap
/// shrinks as the band falls below its threshold (relative dB). Strict
/// for sub-bass (absent = intentional, e.g. speech), lenient for air
/// (absent = dull recording that wants clarity back). The cap never
/// shrinks below half, so genuinely thin material still gets warmth.
const ABSENT_THRESHOLD_DB: [f32; 5] = [-5.0, -8.0, -10.0, -9.0, -14.0];
const ABSENT_DEPTH: [f32; 5] = [0.9, 0.8, 0.8, 0.8, 0.65];

/// Bounds for the automatic Bass/Width/Reverb/makeup values.
pub const MAX_AUTO_BASS_DB: f32 = 3.5;
pub const AUTO_WIDTH_MIN: f32 = 0.78;
pub const AUTO_WIDTH_MAX: f32 = 1.32;
pub const MAX_AUTO_REVERB: f32 = 0.22;
pub const MAX_MAKEUP_DB: f32 = 5.0;
pub const MIN_MAKEUP_DB: f32 = -6.0;

/// Strength factors for Gentle / Balanced / Strong.
pub const STRENGTH_GENTLE: f32 = 0.35;
pub const STRENGTH_BALANCED: f32 = 0.6;
pub const STRENGTH_STRONG: f32 = 0.9;

const DEAD_ZONE_DB: f32 = 0.3;
/// Max EQ gain change per 100 ms update (rate limiting, anti-pumping).
const MAX_STEP_DB: f32 = 0.25;
/// Faster step while re-converging on a new track.
const MAX_STEP_FAST_DB: f32 = 0.6;
/// Below this chunk RMS (dBFS) the signal is treated as silence.
const SILENCE_GATE_DBFS: f32 = -50.0;
/// Silence chunks (~0.8 s) that mark a track change / long pause.
const GAP_CHUNKS: u32 = 8;
/// Updates of fast convergence after a track change (~2.5 s).
const FAST_CHUNKS: u32 = 25;
/// Desired side/mid power ratio (dB) for the automatic width factor.
const TARGET_SIDE_MID_DB: f32 = -9.0;
/// Loudness (band-power proxy, dBFS) below which quiet tracks are lifted.
const LOUDNESS_TARGET_DB: f32 = -16.5;
/// Approximate K-weighting per band for the loudness proxy.
const LOUDNESS_WEIGHT: [f32; 5] = [0.45, 0.75, 1.0, 1.15, 0.8];

/// Stereo image of one analysis chunk: mean-square mid and side power.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StereoStats {
    pub mid_power: f32,
    pub side_power: f32,
}

/// Everything Auto EQ drives, published to `Params` by the worker thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoEqOutput {
    /// Per-band EQ gains in dB (linked stereo).
    pub gains: [f32; 5],
    /// Measured band levels in dB (visualizer).
    pub bands: [f32; 5],
    /// Automatic Bass shelf offset in dB (added to manual Bass).
    pub bass_db: f32,
    /// Automatic Width factor (multiplies manual Width; 1.0 = neutral).
    pub width_factor: f32,
    /// Automatic Reverb amount 0.0..=MAX_AUTO_REVERB (under manual).
    pub reverb: f32,
    /// Loudness/headroom makeup gain in dB.
    pub makeup_db: f32,
}

impl AutoEqOutput {
    #[allow(dead_code)] // used by tests/bench; the worker always has live values
    pub fn neutral(bands: [f32; 5]) -> Self {
        AutoEqOutput {
            gains: [0.0; 5],
            bands,
            bass_db: 0.0,
            width_factor: 1.0,
            reverb: 0.0,
            makeup_db: 0.0,
        }
    }
}

/// Stateful Auto EQ analyzer. Split out from the worker thread so the exact
/// math can be unit-tested and benchmarked with synthetic signals.
pub struct AutoEqAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    buffer: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    window: Vec<f32>,
    window_sum: f32,
    band_bins: [(usize, usize); 5],
    cached_rate: u32,
    /// Current FFT length (see `fft_len_for_rate`); buffers,
    /// window and plan are rebuilt when a chunk of a different
    /// length arrives (track change to another sample rate).
    fft_len: usize,
    cached_fft_len: usize,
    band_db_smooth: [f32; 5],
    band_db: [f32; 5],
    auto_gains: [f32; 5],
    auto_bass_db: f32,
    auto_width_factor: f32,
    auto_reverb: f32,
    makeup_db: f32,
    primed: bool,
    silence_chunks: u32,
    gap_seen: bool,
    fast_chunks: u32,
    /// EMA of loudness-weighted total band power (linear).
    loud_power: Option<f32>,
    /// Recent peak level (dBFS, mono tap) with slow decay.
    peak_env_db: f32,
    /// Smoothed side/mid ratio in dB, when stereo stats are available.
    side_mid_db: Option<f32>,
    /// Last track/segment generation seen (see
    /// `dsp::Params::track_generation`); a change resets the
    /// long-term state below.
    last_generation: Option<u64>,
}

impl Default for AutoEqAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoEqAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_LEN);
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        // Blackman window (alpha = 0.16), as in the Web Audio analyser.
        let (a0, a1, a2) = (0.42f32, 0.5f32, 0.08f32);
        let window: Vec<f32> = (0..FFT_LEN)
            .map(|n| {
                let x = n as f32 / FFT_LEN as f32;
                a0 - a1 * (2.0 * std::f32::consts::PI * x).cos()
                    + a2 * (4.0 * std::f32::consts::PI * x).cos()
            })
            .collect();
        let window_sum = window.iter().sum();
        AutoEqAnalyzer {
            fft,
            buffer: vec![Complex::new(0.0, 0.0); FFT_LEN],
            scratch,
            window,
            window_sum,
            band_bins: [(1, 1); 5],
            cached_rate: 0,
            fft_len: FFT_LEN,
            cached_fft_len: 0,
            band_db_smooth: [-60.0; 5],
            band_db: [-90.0; 5],
            auto_gains: [0.0; 5],
            auto_bass_db: 0.0,
            auto_width_factor: 1.0,
            auto_reverb: 0.0,
            makeup_db: 0.0,
            primed: false,
            silence_chunks: 0,
            gap_seen: false,
            fast_chunks: FAST_CHUNKS,
            loud_power: None,
            peak_env_db: -60.0,
            side_mid_db: None,
            last_generation: None,
        }
    }

    /// Rebuild plan/window/buffers for a new FFT length. Runs on
    /// the analysis worker thread, only when the chunk length
    /// changes (i.e. the track's sample rate changed).
    fn ensure_fft_len(&mut self, len: usize) {
        if self.fft_len == len {
            return;
        }
        let mut planner = FftPlanner::<f32>::new();
        self.fft = planner.plan_fft_forward(len);
        self.scratch = vec![Complex::new(0.0, 0.0); self.fft.get_inplace_scratch_len()];
        let (a0, a1, a2) = (0.42f32, 0.5f32, 0.08f32);
        self.window = (0..len)
            .map(|n| {
                let x = n as f32 / len as f32;
                a0 - a1 * (2.0 * std::f32::consts::PI * x).cos()
                    + a2 * (4.0 * std::f32::consts::PI * x).cos()
            })
            .collect();
        self.window_sum = self.window.iter().sum();
        self.buffer = vec![Complex::new(0.0, 0.0); len];
        self.fft_len = len;
    }

    fn ensure_band_bins(&mut self, rate: u32, fft_len: usize) {
        if self.cached_rate == rate && self.cached_fft_len == fft_len {
            return;
        }
        self.cached_rate = rate;
        self.cached_fft_len = fft_len;
        let nyquist = rate as f32 * 0.5;
        for i in 0..5 {
            let lower = BAND_EDGES[i].min(nyquist * 0.9);
            let upper = BAND_EDGES[i + 1].min(nyquist * 0.96);
            let first =
                ((lower * fft_len as f32 / rate as f32).floor() as usize).clamp(1, fft_len / 2 - 2);
            let last =
                ((upper * fft_len as f32 / rate as f32).ceil() as usize).clamp(1, fft_len / 2 - 1);
            self.band_bins[i] = (first, last.max(first));
        }
    }

    fn output(&self) -> AutoEqOutput {
        AutoEqOutput {
            gains: self.auto_gains,
            bands: self.band_db,
            bass_db: self.auto_bass_db,
            width_factor: self.auto_width_factor,
            reverb: self.auto_reverb,
            makeup_db: self.makeup_db,
        }
    }

    /// Forget the previous song's long-term spectrum, loudness, peak
    /// envelope and stereo image, and re-converge quickly on the new
    /// one. The automatic values themselves glide from the old
    /// song's to the new song's under the (faster) rate limits.
    fn reset_long_term(&mut self) {
        self.gap_seen = false;
        self.silence_chunks = 0;
        self.primed = false;
        self.loud_power = None;
        self.peak_env_db = -60.0;
        self.side_mid_db = None;
        self.fast_chunks = FAST_CHUNKS;
    }

    fn decay_to_neutral(&mut self) {
        // Smooth return to the manual settings (the DSP also ignores the
        // automatic values while disabled, so this is for a clean
        // re-enable and for honest effective-value display).
        for gain in self.auto_gains.iter_mut() {
            *gain += (0.0 - *gain) * 0.35;
            if gain.abs() < 0.01 {
                *gain = 0.0;
            }
        }
        self.auto_bass_db += (0.0 - self.auto_bass_db) * 0.35;
        if self.auto_bass_db.abs() < 0.01 {
            self.auto_bass_db = 0.0;
        }
        self.auto_width_factor += (1.0 - self.auto_width_factor) * 0.35;
        if (self.auto_width_factor - 1.0).abs() < 0.002 {
            self.auto_width_factor = 1.0;
        }
        self.auto_reverb += (0.0 - self.auto_reverb) * 0.35;
        if self.auto_reverb < 0.001 {
            self.auto_reverb = 0.0;
        }
        self.makeup_db += (0.0 - self.makeup_db) * 0.35;
        if self.makeup_db.abs() < 0.01 {
            self.makeup_db = 0.0;
        }
    }

    /// Analyze one mono chunk without stereo information (width factor is
    /// left untouched). Prefer `process_stereo` in the real chain.
    #[allow(dead_code)] // test/bench entry point; the worker uses process_stereo
    pub fn process(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        auto_on: bool,
        strength: f32,
    ) -> AutoEqOutput {
        self.process_inner(samples, None, sample_rate, auto_on, strength, 0)
    }

    /// Analyze one mono chunk plus its mid/side power (from the stereo
    /// tap). `generation` identifies the track/segment the chunk came
    /// from; when it changes, the long-term spectrum/loudness/peak/
    /// stereo state resets and re-converges quickly on the new song
    /// (the automatic values themselves glide under the faster rate
    /// limits, so the transition never jumps audibly).
    pub fn process_stereo(
        &mut self,
        samples: &[f32],
        stereo: StereoStats,
        sample_rate: u32,
        auto_on: bool,
        strength: f32,
        generation: u64,
    ) -> AutoEqOutput {
        self.process_inner(
            samples,
            Some(stereo),
            sample_rate,
            auto_on,
            strength,
            generation,
        )
    }

    fn process_inner(
        &mut self,
        samples: &[f32],
        stereo: Option<StereoStats>,
        sample_rate: u32,
        auto_on: bool,
        strength: f32,
        generation: u64,
    ) -> AutoEqOutput {
        // A chunk from an older track/segment than the newest one
        // already analyzed is stale: it was queued before a skip /
        // seek / auto-advance but reached the worker after the new
        // segment's first chunk. Analyzing it would reset the
        // long-term state back to the previous song and publish
        // its corrections over the new song's. Generations only
        // ever increase (see `Params::next_track_generation`), so
        // anything older than the last one seen is dropped whole.
        if matches!(self.last_generation, Some(previous) if generation < previous) {
            return self.output();
        }
        let rate = sample_rate.clamp(8_000, 768_000);
        // Chunk length selects the FFT size (the tap sends
        // `fft_len_for_rate` samples); anything unexpected falls
        // back to the reference length and is truncated/padded.
        let fft_len = if (1024..=32_768).contains(&samples.len()) && samples.len().is_power_of_two()
        {
            samples.len()
        } else {
            FFT_LEN
        };
        self.ensure_fft_len(fft_len);
        self.ensure_band_bins(rate, fft_len);

        // One pass: RMS/peak plus the windowed FFT buffer. A silent
        // chunk (between tracks, quiet intro, muted passage) then
        // skips the 4096-point FFT and band aggregation below --
        // the analysis thread's biggest idle saving -- while loud
        // chunks pay exactly the one pass they always did.
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        // Clamp huge (corrupt float) samples: squaring 1e30 would
        // overflow to inf and poison the smoothed state with NaN.
        let mut tap = |raw: f32, slot: &mut Complex<f32>, window: f32| {
            let s = if raw.is_finite() {
                raw.clamp(-2.0, 2.0)
            } else {
                0.0
            };
            sum_sq += s * s;
            peak = peak.max(s.abs());
            *slot = Complex::new(s * window, 0.0);
        };
        if samples.len() >= fft_len {
            // The real tap always hands over a full chunk: zip
            // iterators, no per-sample bounds check.
            for ((slot, window), raw) in self
                .buffer
                .iter_mut()
                .zip(&self.window)
                .zip(&samples[..fft_len])
            {
                tap(*raw, slot, *window);
            }
        } else {
            for (i, (slot, window)) in self.buffer.iter_mut().zip(&self.window).enumerate() {
                tap(samples.get(i).copied().unwrap_or(0.0), slot, *window);
            }
        }
        let rms_dbfs = 10.0 * (sum_sq / fft_len as f32).max(1e-12).log10();
        let peak_dbfs = 20.0 * peak.max(1e-6).log10();
        let silent = rms_dbfs < SILENCE_GATE_DBFS;

        // Self-heal if state was ever poisoned by earlier garbage input.
        if self.auto_gains.iter().any(|g| !g.is_finite())
            || !self.auto_bass_db.is_finite()
            || !self.auto_width_factor.is_finite()
            || !self.auto_reverb.is_finite()
            || !self.makeup_db.is_finite()
        {
            self.auto_gains = [0.0; 5];
            self.auto_bass_db = 0.0;
            self.auto_width_factor = 1.0;
            self.auto_reverb = 0.0;
            self.makeup_db = 0.0;
        }
        if self.band_db_smooth.iter().any(|l| !l.is_finite()) {
            self.band_db_smooth = [-60.0; 5];
            self.primed = false;
        }

        // Explicit track/segment change (skip, auto-advance, repeat,
        // seek): reset the long-term state immediately, without
        // waiting for a silence gap that a manual skip never
        // produces. Without this the previous song's peak envelope
        // (decaying only 0.3 dB/s) blocked the quiet-track makeup
        // lift for minutes and its spectrum/loudness/stereo image
        // steered the first seconds of the new song. The automatic
        // values themselves are kept and glide to the new targets
        // under the fast rate limits. Runs even with Auto EQ off, so
        // enabling it mid-track never inherits a stale song either.
        if self.last_generation != Some(generation) {
            if self.last_generation.is_some() {
                self.reset_long_term();
            }
            self.last_generation = Some(generation);
        }

        if silent {
            // No FFT: report a floor spectrum derived from the RMS
            // (every band is at or below the total level; -6 dB
            // matches the band normalization below), so the
            // visualizer still falls to dark in silence.
            self.band_db = [(rms_dbfs - 6.0).clamp(-120.0, -56.0); 5];
            if auto_on {
                // Silence / between tracks: freeze everything, don't
                // chase noise. A long enough gap marks the next
                // song as new.
                self.silence_chunks = self.silence_chunks.saturating_add(1);
                if self.silence_chunks >= GAP_CHUNKS {
                    self.gap_seen = true;
                }
            } else {
                self.decay_to_neutral();
            }
            return self.output();
        }

        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);

        // Single pass over bins, magnitude-squared aggregation per band.
        // Normalization: a full-scale sine at a bin centre reads about
        // -6 dB total band power (magnitude / window_sum = amplitude / 2).
        let norm = 1.0 / (self.window_sum * self.window_sum);
        let mut band_power = [0.0f32; 5];
        for (band, &(first, last)) in self.band_bins.iter().enumerate() {
            let power: f32 = self.buffer[first..=last]
                .iter()
                .map(|bin| bin.norm_sqr())
                .sum();
            band_power[band] = power * norm;
        }
        for i in 0..5 {
            let db = 10.0 * band_power[i].max(1e-12).log10();
            self.band_db[i] = if db.is_finite() {
                db.clamp(-120.0, 30.0)
            } else {
                -120.0
            };
        }

        if !auto_on {
            // Spectrum above still feeds the visualizer; the
            // automatic values decay to neutral (full bypass).
            self.decay_to_neutral();
            return self.output();
        }

        if self.gap_seen {
            // Long silence within one generation (e.g. a hidden track
            // after a gap): same reset as an explicit track change.
            self.reset_long_term();
        }
        self.silence_chunks = 0;
        let fast = self.fast_chunks > 0;
        if fast {
            self.fast_chunks -= 1;
        }

        // Long-term band smoothing with per-band attack/release. Bass and
        // presence attack faster: boom and harshness matter most at the
        // loud moments (chorus), not in the quiet verse average.
        const ATTACK: [f32; 5] = [0.35, 0.28, 0.22, 0.35, 0.30];
        if !self.primed {
            self.band_db_smooth = self.band_db;
            self.primed = true;
        } else {
            for i in 0..5 {
                let alpha = if self.band_db[i] > self.band_db_smooth[i] {
                    if fast {
                        ATTACK[i].max(0.5)
                    } else {
                        ATTACK[i]
                    }
                } else if fast {
                    0.25
                } else {
                    0.07 // release ~1.4 s
                };
                self.band_db_smooth[i] += (self.band_db[i] - self.band_db_smooth[i]) * alpha;
            }
        }

        // Robust reference: median/trimmed-mean blend anchored partly on
        // the vocal band, so an absent or dominant band cannot skew the
        // rest and vocals are not cut just for being present. The floor
        // keeps the reference out of the leakage/silence floor when most
        // bands are near-silent (narrowband intro, solo instrument).
        let mut sorted = self.band_db_smooth;
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = sorted[2];
        let trimmed = (sorted[1] + sorted[2] + sorted[3]) / 3.0;
        let reference =
            (0.35 * median + 0.35 * trimmed + 0.30 * self.band_db_smooth[2]).max(sorted[4] - 30.0);
        // Spectral confidence from how many bands carry meaningful
        // energy (within 30 dB of the strongest): a near-pure tone
        // (1 active band) has no "balance" to correct and corrections
        // fade out instead of chasing FFT leakage, but sparse real
        // material (sub-heavy with a sparse top, quiet acoustic:
        // 2-3 active bands) still gets a real correction. The old
        // spread-based confidence floored at 0.15 for sub-heavy
        // material and barely tightened its dominant sub band
        // (stress corpus, pass 8A).
        let active = self
            .band_db_smooth
            .iter()
            .filter(|level| **level > sorted[4] - 30.0)
            .count();
        let active_confidence: f32 = match active {
            0 | 1 => 0.15,
            2 => 0.5,
            3 => 0.85,
            4 => 0.95,
            _ => 1.0,
        };
        // Blend with the old spread confidence: active-count alone
        // overcorrected narrowband material (quiet acoustic guitar:
        // 3 active bands but the rest near-silent, body band cut
        // -4.7 dB and Strong ended up quieter than flat). Spread
        // alone undercorrected sparse-but-real material, so it may
        // only pull confidence down to half the active value.
        let spread = sorted[4] - sorted[1];
        let spread_confidence = (1.0 - (spread - 30.0) / 35.0).clamp(0.15, 1.0);
        let confidence = active_confidence.min(spread_confidence.max(active_confidence * 0.5));
        // Stereo image first: the speech detector below reads
        // `side_mid_db`, and updating it only in the Width section
        // (after the EQ/Bass targets) left it one chunk stale --
        // and absent entirely on a new track's first chunk, so
        // speech protection never engaged there.
        if let Some(stats) = stereo {
            let mid = if stats.mid_power.is_finite() {
                stats.mid_power.max(1e-12)
            } else {
                1e-12
            };
            let side = if stats.side_power.is_finite() {
                stats.side_power.max(0.0)
            } else {
                0.0
            };
            let ratio_db = (10.0 * (side / mid).max(1e-6).log10()).clamp(-40.0, 6.0);
            let alpha = if fast { 0.25 } else { 0.08 };
            self.side_mid_db = Some(match self.side_mid_db {
                Some(prev) => prev + (ratio_db - prev) * alpha,
                None => ratio_db,
            });
        }
        // Speech-like material (mono/narrow, little sub-bass, mids
        // dominant): intelligibility lives in the 1k/4k bands, so
        // protect them from the cuts a music target curve would make,
        // and do not boost rumble/hiss bands. Old mono music with
        // real bass does not trigger this (relative[0] is not low).
        // Low-mids must not dominate and presence must actually be
        // present: a narrow quiet acoustic guitar (no bass, mids
        // dominant, dull top) otherwise looks like speech and its
        // body band got cut -6.5 dB in the stress corpus.
        let speech_like = self.side_mid_db.is_some_and(|ratio| ratio < -24.0)
            && self.band_db_smooth[0] - reference < -4.0
            && self.band_db_smooth[1] - reference < 2.0
            && self.band_db_smooth[2] - reference > 0.5
            && self.band_db_smooth[3] - reference > -1.0;
        let mut relative = [0.0f32; 5];
        for i in 0..5 {
            relative[i] = self.band_db_smooth[i] - reference;
        }

        let strength = if strength.is_finite() {
            strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Strength relative to Balanced, for the auxiliary controls.
        let strength_scale = (strength / STRENGTH_BALANCED).clamp(0.0, 1.5);

        // --- Loudness / peak tracking (makeup + reverb proxies) ---
        let loud_now: f32 = band_power
            .iter()
            .zip(LOUDNESS_WEIGHT.iter())
            .map(|(p, w)| p * w)
            .sum();
        let loud_alpha = if fast { 0.15 } else { 0.04 };
        self.loud_power = Some(match self.loud_power {
            Some(prev) => prev + (loud_now - prev) * loud_alpha,
            None => loud_now,
        });
        let loud_db = 10.0 * self.loud_power.unwrap_or(1e-12).max(1e-12).log10();
        // Recent peak with slow decay (0.3 dB/s), for headroom + crest.
        self.peak_env_db = (self.peak_env_db - 0.03).max(peak_dbfs);
        let crest_db = (self.peak_env_db - loud_db).clamp(0.0, 30.0);
        // Dense/loud-mastered factor (pass 9B): low crest = peak
        // barely above the loudness proxy. Corpus crest proxies:
        // loud-master ~6, harsh-metal ~12.5, everything else 15-20
        // (bass-heavy/dynamic material is untouched by dense gating,
        // which is what makes gentler mastered-material handling
        // safe where a loudness-based factor regressed bass-heavy).
        let dense = ((13.0 - crest_db) / 6.0).clamp(0.0, 1.0);

        // --- EQ band corrections ---
        let gain_alpha = if fast { 0.35 } else { 0.18 };
        let gain_step = if fast { MAX_STEP_FAST_DB } else { MAX_STEP_DB };
        for i in 0..5 {
            let error = TARGET_DB[i] - relative[i].clamp(-20.0, 20.0);
            // Soft saturation: typical errors correct proportionally,
            // extreme errors approach the caps smoothly.
            let mut correction = strength * 16.0 * (error / 16.0).tanh();
            if correction > 0.0 {
                correction *= BOOST_FACTOR[i];
            } else {
                correction *= CUT_FACTOR[i];
            }
            if correction.abs() < DEAD_ZONE_DB {
                correction = 0.0;
            } else {
                correction -= DEAD_ZONE_DB * correction.signum();
            }
            correction *= SHELF_SCALE[i] * confidence;
            // Dynamic boost cap: shrinks for near-absent bands (above).
            let absent_scale = (1.0
                - ABSENT_DEPTH[i]
                    * ((ABSENT_THRESHOLD_DB[i] - relative[i]) / 10.0).clamp(0.0, 1.0))
            .clamp(0.5, 1.0);
            let mut target = correction.clamp(-MAX_AUTO_DB, BOOST_CAP_DB[i] * absent_scale);
            // Already-mastered dense material: re-mastering it at
            // full strength cuts programme body while HF boosts
            // mostly create peaks, crest grows (loud-master
            // 5.9 -> 9.4 dB) and the limiter holds the peak at the
            // ceiling, so loudness falls ~4 dB and makeup cannot
            // restore it (limiter GR eats it 1:1). Temper the
            // correction itself, crest-gated so dynamic/bass-heavy
            // material keeps full correction. Pass 9B.
            target *= if target > 0.0 {
                1.0 - 0.50 * dense
            } else {
                1.0 - 0.25 * dense
            };
            if speech_like {
                target = match i {
                    0 | 4 => target.min(1.8),
                    2 | 3 => target.max(-1.2),
                    _ => target,
                };
            }
            let delta = ((target - self.auto_gains[i]) * gain_alpha).clamp(-gain_step, gain_step);
            self.auto_gains[i] = (self.auto_gains[i] + delta).clamp(-MAX_AUTO_DB, MAX_AUTO_DB);
        }

        // --- Automatic Bass (shelf offset, dB) ---
        // Perceived bass weight from the two low bands vs target. The EQ
        // bands already do part of this work, so the shelf adds a
        // coordinated remainder (warmth/punch or tightening), not a
        // second full correction.
        // Each term clamped before weighting, sub band weighted more:
        // sub-heavy material with an absent 250 Hz band otherwise
        // averaged out to a *positive* error and got bass added
        // (stress corpus: auto Bass +0.3 dB on sub-heavy material).
        let low_error = (0.65 * (TARGET_DB[0] - relative[0]).clamp(-14.0, 14.0)
            + 0.35 * (TARGET_DB[1] - relative[1]).clamp(-14.0, 14.0))
        .clamp(-14.0, 14.0);
        let mut bass_target =
            (low_error * 0.55 * strength * confidence).clamp(-MAX_AUTO_BASS_DB, 2.5);
        if bass_target > 0.0 && relative[0] < -6.0 {
            // Little real sub content (speech, thin acoustic): add a
            // little body, don't amplify rumble/plosives. The corpus
            // showed +2.6 dB of auto Bass on a mono podcast before this
            // threshold was tightened from -12 dB.
            bass_target *= 0.4;
        }
        if speech_like {
            bass_target = bass_target.min(0.8);
        }
        let bass_alpha = if fast { 0.30 } else { 0.12 };
        let bass_delta = ((bass_target - self.auto_bass_db) * bass_alpha).clamp(-0.2, 0.2);
        self.auto_bass_db =
            (self.auto_bass_db + bass_delta).clamp(-MAX_AUTO_BASS_DB, MAX_AUTO_BASS_DB);

        // --- Automatic Width (factor on the manual width) ---
        // (`side_mid_db` was already updated above, before the
        // speech detector and EQ targets that read it.)
        if let Some(ratio_db) = self.side_mid_db {
            let width_target = if ratio_db < -28.0 {
                1.0 // (near-)mono: width cannot create side content
            } else {
                // 0.040/dB: the width matrix moves side power by
                // 20*log10(factor), so the old 0.028 corrected a
                // -14 dB image by only ~1 dB in the corpus simulation.
                // Widening dense mastered material raises per-channel
                // peaks (mid+side) into the limiter without raising
                // mid loudness: temper it there too (pass 9B).
                // Narrowing an over-wide image lowers those peaks,
                // so it keeps full correction even when dense.
                let correction = (TARGET_SIDE_MID_DB - ratio_db) * 0.040 * strength_scale;
                let temper = if correction > 0.0 {
                    1.0 - 0.5 * dense
                } else {
                    1.0
                };
                (1.0 + correction * temper).clamp(AUTO_WIDTH_MIN, AUTO_WIDTH_MAX)
            };
            let alpha = if fast { 0.25 } else { 0.10 };
            let delta = ((width_target - self.auto_width_factor) * alpha).clamp(-0.02, 0.02);
            self.auto_width_factor =
                (self.auto_width_factor + delta).clamp(AUTO_WIDTH_MIN, AUTO_WIDTH_MAX);
        }

        // --- Automatic Reverb (subtle room, only where it helps) ---
        // Dynamic, sparse material (high crest) takes a little room;
        // dense/loud material is already washed or would turn muddy,
        // especially when bass-heavy or already very wide/wet.
        // Crest threshold/slope from the corpus simulation: at the old
        // 10.5 dB threshold even dense metal/EDM/bass-heavy material
        // (crest ~15-18 dB by this proxy) received 0.10-0.12 of room,
        // and classical sat near the cap. Only genuinely dynamic
        // material (crest > ~13 dB) earns room now, and less of it.
        let mut reverb_target =
            ((crest_db - 13.0) / 50.0).clamp(0.0, 0.17) * (0.55 + 0.75 * strength);
        reverb_target *= 1.0 - ((relative[0] - 4.0) / 18.0).clamp(0.0, 0.55);
        if let Some(ratio_db) = self.side_mid_db {
            reverb_target *= 1.0 - ((ratio_db + 7.0) / 16.0).clamp(0.0, 0.45);
            // Mono/narrow material (podcast, speech, old recordings)
            // gets almost no added room: it hurts intelligibility and
            // the stereo reverb decorrelates a mono image (corpus:
            // side/mid -40 -> -28.7 dB on the podcast archetype).
            reverb_target *= ((ratio_db + 20.0) / 10.0).clamp(0.15, 1.0);
        }
        reverb_target = reverb_target.clamp(0.0, MAX_AUTO_REVERB);
        let reverb_alpha = if fast { 0.15 } else { 0.05 };
        let reverb_delta = ((reverb_target - self.auto_reverb) * reverb_alpha).clamp(-0.01, 0.01);
        self.auto_reverb = (self.auto_reverb + reverb_delta).clamp(0.0, MAX_AUTO_REVERB);

        // --- Loudness/headroom makeup ---
        // Compensate most of the EQ's loudness change (energy-weighted,
        // so a boost where the energy is counts more than one where it
        // is not; cuts get their loudness restored instead of sounding
        // thin/quiet), plus a peak-headroom-limited lift for quiet
        // tracks. The lookahead limiter in the DSP is the final guard.
        let max_band = self.band_db_smooth.iter().fold(f32::MIN, |a, &b| a.max(b));
        // Shelf bands move their measured band by only ~0.6x their
        // nominal gain (see SHELF_SCALE), so count them at that
        // effectiveness here; using the nominal gain over-compensated
        // bass cuts and made EDM/lofi ~2.2 dB louder in the corpus.
        const SHELF_EFFECTIVENESS: [f32; 5] = [0.6, 1.0, 1.0, 1.0, 0.6];
        let mut weight_sum = 0.0f32;
        let mut weighted_gain = 0.0f32;
        for i in 0..5 {
            let w = 10f32.powf((self.band_db_smooth[i] - max_band) / 10.0);
            weight_sum += w;
            weighted_gain += w * 10f32.powf(self.auto_gains[i] * SHELF_EFFECTIVENESS[i] / 10.0);
        }
        let eq_loudness_db = if weight_sum > 0.0 {
            10.0 * (weighted_gain / weight_sum).max(1e-6).log10()
        } else {
            0.0
        } + 0.5
            * ((10f32.powf((self.band_db_smooth[0] - max_band) / 10.0)
                + 10f32.powf((self.band_db_smooth[1] - max_band) / 10.0))
                / weight_sum.max(1e-6))
            * self.auto_bass_db;
        // Compensate (almost) all of the EQ loudness change: at 0.85
        // the corpus showed Strong sounding 1.1-1.2 dB quieter than
        // flat on bass-heavy/vocal material, which reads as "worse"
        // in an A/B even when the balance is better. The lift for
        // quiet tracks is smaller and strictly headroom-limited; the
        // allowance above measured headroom exists only for the
        // compensation part, whose EQ cuts have already created peak
        // headroom the pre-EQ peak envelope cannot see. The lookahead
        // limiter is the final guard (corpus THD <= 0.05%).
        // Cuts are compensated more than boosts are pulled back:
        // the energy-weighted estimate understates the real loss
        // when the cut band is where the programme energy lives
        // (filter skirts overlap neighbouring bands; stress corpus
        // loud-master lost ~3 dB more than the estimate).
        // Dense material loses more loudness than the estimate (see
        // the EQ tempering above): extra compensation helps once
        // the crest growth is tempered, though makeup alone is
        // eaten 1:1 by limiter gain reduction while limiting is
        // continuous (corpus: makeup +2.2 dB, loudness unchanged).
        let compensation = if eq_loudness_db < 0.0 {
            -1.25 * eq_loudness_db * (1.0 + 1.8 * dense * strength_scale)
        } else {
            -0.95 * eq_loudness_db
        };
        let lift = (LOUDNESS_TARGET_DB - loud_db)
            .clamp(0.0, 3.5 * strength)
            .min((-1.5 - self.peak_env_db).clamp(0.0, 6.0));
        let headroom = (-1.5 - self.peak_env_db).clamp(0.0, 6.0);
        // The above-headroom allowance scales with strength: unscaled,
        // Gentle received the same +3.3 dB makeup as Balanced on
        // bass-heavy material in the corpus and ended up louder.
        let makeup_target = (compensation + lift)
            .clamp(MIN_MAKEUP_DB, MAX_MAKEUP_DB)
            .min(headroom + (3.0 + 3.0 * dense) * strength_scale);
        // Rise slowly (no loudness pumping), fall faster (safety).
        let makeup_delta = if makeup_target > self.makeup_db {
            ((makeup_target - self.makeup_db) * 0.15).min(0.12)
        } else {
            ((makeup_target - self.makeup_db) * 0.30).max(-0.4)
        };
        self.makeup_db = (self.makeup_db + makeup_delta).clamp(MIN_MAKEUP_DB, MAX_MAKEUP_DB);

        self.output()
    }
}

/// The automatic values the worker may publish for one analyzed
/// chunk. Re-checked at publish time, not only when the chunk was
/// received: if the user switched Auto EQ off while this chunk
/// was being analyzed, the UI has already reset every automatic
/// value to neutral, and publishing the chunk's (pre-toggle)
/// corrections would resurrect them — visible as stale effective
/// values on re-enable while paused, when no new chunk arrives
/// to overwrite them. Spectrum bands always publish (the
/// visualizer runs with Auto EQ off too).
fn published_auto(out: AutoEqOutput, auto_on: bool) -> AutoEqOutput {
    if auto_on {
        out
    } else {
        AutoEqOutput::neutral(out.bands)
    }
}

pub fn spawn(params: Arc<Params>, rx: Receiver<AnalysisChunk>, recycle_tx: Sender<Vec<f32>>) {
    std::thread::Builder::new()
        .name("samava-autoeq".to_string())
        .spawn(move || run(params, rx, recycle_tx))
        .ok();
}

/// Run one analysis step, converting a panic into `None`. Every
/// other background worker already guards its per-job work this
/// way; without it one analyzer panic killed Auto EQ and the
/// spectrum for the rest of the session (and stopped buffer
/// recycling, so the audio tap allocated per chunk forever).
fn guarded<T>(step: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)).ok()
}

fn run(params: Arc<Params>, rx: Receiver<AnalysisChunk>, recycle_tx: Sender<Vec<f32>>) {
    let mut analyzer = AutoEqAnalyzer::new();
    while let Ok(mut chunk) = rx.recv() {
        let auto_on = params.auto_enabled.load(Ordering::Relaxed);
        let strength = params.auto_strength();
        let processed = guarded(|| {
            analyzer.process_stereo(
                &chunk.samples,
                StereoStats {
                    mid_power: chunk.mid_power,
                    side_power: chunk.side_power,
                },
                chunk.sample_rate,
                auto_on,
                strength,
                chunk.generation,
            )
        });
        match processed {
            Some(out) => {
                let out = published_auto(out, params.auto_enabled.load(Ordering::Relaxed));
                for i in 0..5 {
                    params.set_spectrum(i, out.bands[i]);
                    params.set_auto(i, out.gains[i]);
                }
                params.set_auto_bass(out.bass_db);
                params.set_auto_width_factor(out.width_factor);
                params.set_auto_reverb(out.reverb);
                params.set_auto_makeup(out.makeup_db);
            }
            // Analyzer state may be half-updated; start it fresh
            // rather than trusting it for the next chunk. The
            // published values simply hold for one chunk.
            None => analyzer = AutoEqAnalyzer::new(),
        }
        // Recycle the chunk buffer back to the audio thread,
        // panic or not.
        chunk.samples.clear();
        let _ = recycle_tx.send(chunk.samples);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    #[test]
    fn guarded_converts_panic_to_none_and_passes_values_through() {
        // The worker loop relies on this: one panicking chunk
        // resets the analyzer instead of killing the thread (and
        // Auto EQ / spectrum / buffer recycling with it).
        assert_eq!(guarded(|| 41 + 1), Some(42));
        let panicked: Option<i32> = guarded(|| panic!("analyzer blew up"));
        assert_eq!(panicked, None);
    }

    /// One chunk of a sum of sines: (freq Hz, amplitude).
    fn chunk(components: &[(f32, f32)], phase: usize) -> Vec<f32> {
        (0..FFT_LEN)
            .map(|n| {
                let t = (n + phase) as f32 / RATE as f32;
                components
                    .iter()
                    .map(|(f, a)| a * (2.0 * std::f32::consts::PI * f * t).sin())
                    .sum()
            })
            .collect()
    }

    /// Feed ~6 seconds of chunks at 10/second and return settled output.
    fn settle(components: &[(f32, f32)], strength: f32) -> AutoEqOutput {
        settle_stereo(components, strength, None)
    }

    fn settle_stereo(
        components: &[(f32, f32)],
        strength: f32,
        side_mid_db: Option<f32>,
    ) -> AutoEqOutput {
        let mut analyzer = AutoEqAnalyzer::new();
        let mut out = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..60 {
            let samples = chunk(components, step * 4_410);
            out = match side_mid_db {
                Some(ratio_db) => {
                    let mid_power =
                        samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
                    analyzer.process_stereo(
                        &samples,
                        StereoStats {
                            mid_power,
                            side_power: mid_power * 10f32.powf(ratio_db / 10.0),
                        },
                        RATE,
                        true,
                        strength,
                        0,
                    )
                }
                None => analyzer.process(&samples, RATE, true, strength),
            };
        }
        out
    }

    #[test]
    fn fft_len_scales_with_sample_rate() {
        // ~93 ms window at every rate (pass 10 hi-res audit).
        assert_eq!(fft_len_for_rate(8_000), 1024);
        assert_eq!(fft_len_for_rate(16_000), 2048);
        assert_eq!(fft_len_for_rate(22_050), 2048);
        assert_eq!(fft_len_for_rate(44_100), 4096);
        assert_eq!(fft_len_for_rate(48_000), 4096);
        assert_eq!(fft_len_for_rate(88_200), 8192);
        assert_eq!(fft_len_for_rate(96_000), 8192);
        assert_eq!(fft_len_for_rate(192_000), 16_384);
        assert_eq!(fft_len_for_rate(384_000), 32_768);
        assert_eq!(fft_len_for_rate(768_000), 32_768);
        assert_eq!(fft_len_for_rate(0), 1024);
        assert_eq!(fft_len_for_rate(u32::MAX), 32_768);
    }

    #[test]
    fn hires_chunk_gives_same_correction_as_cd_rate() {
        // The same programme at 192 kHz (16384-sample tap) must
        // settle to essentially the CD-rate correction, makeup
        // included: before the rate-scaled window the 21 ms FFT
        // measured the low bands with 1-3 bins (pass 10).
        let components = [
            (60.0, 0.55),
            (250.0, 0.35),
            (1000.0, 0.22),
            (4000.0, 0.12),
            (12000.0, 0.06),
        ];
        let cd = settle(&components, STRENGTH_BALANCED);
        for rate in [96_000u32, 192_000, 384_000] {
            let len = fft_len_for_rate(rate);
            let mut analyzer = AutoEqAnalyzer::new();
            let mut out = AutoEqOutput::neutral([0.0; 5]);
            for step in 0..60 {
                let samples: Vec<f32> = (0..len)
                    .map(|n| {
                        let t = (n + step * (rate as usize / 10)) as f32 / rate as f32;
                        components
                            .iter()
                            .map(|(f, a)| a * (2.0 * std::f32::consts::PI * f * t).sin())
                            .sum()
                    })
                    .collect();
                out = analyzer.process(&samples, rate, true, STRENGTH_BALANCED);
            }
            for i in 0..5 {
                assert!(
                    (out.gains[i] - cd.gains[i]).abs() < 1.0,
                    "rate {rate} band {i}: {:?} vs CD {:?}",
                    out.gains,
                    cd.gains
                );
            }
            assert!(
                (out.makeup_db - cd.makeup_db).abs() < 1.0,
                "rate {rate} makeup {} vs CD {}",
                out.makeup_db,
                cd.makeup_db
            );
            assert!(
                (out.bass_db - cd.bass_db).abs() < 1.0,
                "rate {rate} bass {} vs CD {}",
                out.bass_db,
                cd.bass_db
            );
        }
        // Switching chunk lengths mid-stream (rate change between
        // tracks) rebuilds cleanly and stays finite.
        let mut analyzer = AutoEqAnalyzer::new();
        for (len, rate) in [(4096usize, 44_100u32), (16_384, 192_000), (4096, 44_100)] {
            let samples = vec![0.25f32; len];
            let out = analyzer.process(&samples, rate, true, STRENGTH_BALANCED);
            assert!(out.gains.iter().all(|g| g.is_finite()));
            assert!(out.makeup_db.is_finite());
        }
    }

    #[test]
    fn bass_heavy_signal_gets_strong_bass_cut_and_treble_boost() {
        let out = settle(
            &[
                (60.0, 0.9),
                (250.0, 0.25),
                (1000.0, 0.06),
                (4000.0, 0.02),
                (12000.0, 0.01),
            ],
            STRENGTH_BALANCED,
        );
        assert!(
            out.gains[0] < -3.0,
            "bass cut must be clearly audible: {:?}",
            out.gains
        );
        assert!(out.gains[4] > 2.0, "treble boost: {:?}", out.gains);
        assert!(
            out.gains[0] < out.gains[2] && out.gains[2] < out.gains[4],
            "monotonic correction: {:?}",
            out.gains
        );
        assert!(
            out.bass_db < -0.8,
            "auto bass must tighten bass-heavy songs: {}",
            out.bass_db
        );
    }

    #[test]
    fn treble_heavy_signal_gets_treble_cut_and_bass_boost() {
        let out = settle(
            &[
                (60.0, 0.01),
                (250.0, 0.03),
                (1000.0, 0.08),
                (4000.0, 0.35),
                (12000.0, 0.9),
            ],
            STRENGTH_BALANCED,
        );
        assert!(out.gains[4] < -3.0, "treble cut: {:?}", out.gains);
        // Steady full-level tones read as dense/loud-mastered
        // (low crest), so boosts are tempered (pass 9B): direction
        // and a clear boost remain, full boost does not.
        assert!(out.gains[0] > 1.0, "bass boost: {:?}", out.gains);
        assert!(out.bass_db > 0.5, "auto bass warmth: {}", out.bass_db);
    }

    #[test]
    fn mid_heavy_signal_cuts_mids() {
        let out = settle(
            &[
                (60.0, 0.05),
                (250.0, 0.1),
                (1000.0, 0.9),
                (4000.0, 0.1),
                (12000.0, 0.03),
            ],
            STRENGTH_BALANCED,
        );
        assert!(out.gains[2] < -2.0, "mid cut: {:?}", out.gains);
        assert!(
            out.gains[0] > out.gains[2] && out.gains[4] > out.gains[2],
            "{:?}",
            out.gains
        );
    }

    #[test]
    fn balanced_signal_gets_only_gentle_musical_curve() {
        let out = settle(
            &[
                (60.0, 0.3),
                (250.0, 0.3),
                (1000.0, 0.3),
                (4000.0, 0.3),
                (12000.0, 0.3),
            ],
            STRENGTH_BALANCED,
        );
        for i in 0..5 {
            // Shelf bands (0/4) carry a larger nominal gain for the
            // same in-band move (SHELF_SCALE), so their bound is higher.
            let bound = if i == 0 || i == 4 { 3.0 } else { 2.6 };
            assert!(
                out.gains[i].abs() < bound,
                "band {i} too strong: {:?}",
                out.gains
            );
        }
        assert!(
            out.gains[0] > 0.5 && out.gains[4] < -0.5,
            "musical curve: {:?}",
            out.gains
        );
    }

    #[test]
    fn absent_bass_does_not_drag_everything_else() {
        // Thin acoustic recording: essentially no sub-bass, healthy mids.
        // The old mean-reference boosted bass by the full +8 dB and cut
        // the mids/treble hard; the robust reference + absent-band limit
        // must keep every correction moderate.
        let out = settle(
            &[
                (250.0, 0.12),
                (1000.0, 0.35),
                (4000.0, 0.30),
                (12000.0, 0.18),
            ],
            STRENGTH_BALANCED,
        );
        assert!(
            out.gains[0] < 4.5,
            "absent bass must not be boosted to the cap: {:?}",
            out.gains
        );
        assert!(
            out.gains[2] > -2.5 && out.gains[3] > -3.5,
            "vocals/presence must not be cut hard: {:?}",
            out.gains
        );
        assert!(out.bass_db <= 2.0, "auto bass bounded: {}", out.bass_db);
    }

    #[test]
    fn pure_tone_does_not_boost_silent_bands_to_cap() {
        // Narrowband content has no balance to correct: every correction
        // must stay small instead of chasing leakage in silent bands.
        let out = settle(&[(1000.0, 0.8)], STRENGTH_STRONG);
        for i in 0..5 {
            assert!(
                out.gains[i].abs() < 3.0,
                "band {i} must stay near neutral: {:?}",
                out.gains
            );
        }
        assert!(out.bass_db.abs() < 1.0, "auto bass: {}", out.bass_db);
    }

    #[test]
    fn muddy_signal_cuts_mud_and_lifts_presence() {
        // Excess 250 Hz masking vocals, dull presence/air.
        let out = settle(
            &[
                (60.0, 0.30),
                (250.0, 0.85),
                (1000.0, 0.30),
                (4000.0, 0.10),
                (12000.0, 0.05),
            ],
            STRENGTH_BALANCED,
        );
        assert!(out.gains[1] < -2.5, "mud cut: {:?}", out.gains);
        assert!(out.gains[3] > 0.8, "presence lift: {:?}", out.gains);
        assert!(out.gains[2] > -1.5, "vocal mids protected: {:?}", out.gains);
    }

    #[test]
    fn harsh_signal_cuts_presence_harder_than_it_boosts() {
        let harsh = settle(
            &[
                (60.0, 0.08),
                (250.0, 0.12),
                (1000.0, 0.25),
                (4000.0, 0.85),
                (12000.0, 0.6),
            ],
            STRENGTH_BALANCED,
        );
        assert!(harsh.gains[3] < -3.0, "harshness cut: {:?}", harsh.gains);
        assert!(harsh.gains[4] < -2.5, "treble cut: {:?}", harsh.gains);
        // Mirror image (dull): presence boost must be gentler than the
        // harshness cut was.
        let dull = settle(
            &[
                (60.0, 0.5),
                (250.0, 0.4),
                (1000.0, 0.3),
                (4000.0, 0.05),
                (12000.0, 0.02),
            ],
            STRENGTH_BALANCED,
        );
        assert!(dull.gains[3] > 0.5, "dull presence lift: {:?}", dull.gains);
        assert!(
            dull.gains[3] < -harsh.gains[3],
            "asymmetry: dull {:?} vs harsh {:?}",
            dull.gains,
            harsh.gains
        );
    }

    #[test]
    fn strength_scales_correction() {
        let signal = [
            (60.0, 0.55),
            (250.0, 0.35),
            (1000.0, 0.22),
            (4000.0, 0.12),
            (12000.0, 0.06),
        ];
        let gentle = settle(&signal, STRENGTH_GENTLE);
        let balanced = settle(&signal, STRENGTH_BALANCED);
        let strong = settle(&signal, STRENGTH_STRONG);
        assert!(
            gentle.gains[0].abs() < balanced.gains[0].abs(),
            "{:?} vs {:?}",
            gentle.gains,
            balanced.gains
        );
        assert!(
            balanced.gains[0].abs() <= strong.gains[0].abs(),
            "{:?} vs {:?}",
            balanced.gains,
            strong.gains
        );
        assert!(
            strong.gains[0] <= -2.5,
            "strong must be big: {:?}",
            strong.gains
        );
        assert!(
            gentle.bass_db.abs() <= balanced.bass_db.abs()
                && balanced.bass_db.abs() <= strong.bass_db.abs() + 0.01,
            "auto bass scales with strength: {} {} {}",
            gentle.bass_db,
            balanced.bass_db,
            strong.bass_db
        );
    }

    #[test]
    fn auto_width_widens_narrow_and_tames_wide() {
        let signal = [(60.0, 0.4), (1000.0, 0.3), (4000.0, 0.15)];
        let narrow = settle_stereo(&signal, STRENGTH_BALANCED, Some(-18.0));
        assert!(
            narrow.width_factor > 1.12,
            "narrow mix widened: {}",
            narrow.width_factor
        );
        let wide = settle_stereo(&signal, STRENGTH_BALANCED, Some(-3.0));
        // Full narrowing correction even though this steady signal
        // reads dense: dense tempering only applies to widening
        // (pass 10A; tempered narrowing stopped at ~0.88).
        assert!(
            wide.width_factor < 0.85,
            "very wide mix tamed: {}",
            wide.width_factor
        );
        let mono = settle_stereo(&signal, STRENGTH_BALANCED, Some(-40.0));
        assert!(
            (mono.width_factor - 1.0).abs() < 0.03,
            "mono left alone: {}",
            mono.width_factor
        );
        let typical = settle_stereo(&signal, STRENGTH_BALANCED, Some(-9.0));
        assert!(
            (typical.width_factor - 1.0).abs() < 0.03,
            "target image unchanged: {}",
            typical.width_factor
        );
    }

    #[test]
    fn auto_reverb_helps_dynamic_and_spares_dense() {
        // Dynamic/sparse: quiet average, occasional peaks -> crest high.
        // Emulate with alternating quiet/loud chunks.
        let mut analyzer = AutoEqAnalyzer::new();
        let mut out = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..80 {
            let amp = if step % 8 == 0 { 0.85 } else { 0.07 };
            let samples = chunk(&[(440.0, amp), (1000.0, amp * 0.6)], step * 4_410);
            out = analyzer.process(&samples, RATE, true, STRENGTH_BALANCED);
        }
        let dynamic_reverb = out.reverb;
        assert!(
            dynamic_reverb > 0.03,
            "dynamic material gets a little room: {dynamic_reverb}"
        );
        // Dense/loud: constant full level, low crest -> (almost) none.
        let dense = settle(
            &[(60.0, 0.7), (250.0, 0.5), (1000.0, 0.4), (4000.0, 0.3)],
            STRENGTH_BALANCED,
        );
        assert!(
            dense.reverb < dynamic_reverb,
            "dense {} vs dynamic {}",
            dense.reverb,
            dynamic_reverb
        );
        assert!(dense.reverb <= MAX_AUTO_REVERB && dynamic_reverb <= MAX_AUTO_REVERB);
    }

    #[test]
    fn makeup_lifts_quiet_and_compensates_cuts() {
        // Quiet, well-balanced track: makeup lift, bounded by headroom.
        let quiet = settle(
            &[(250.0, 0.03), (1000.0, 0.03), (4000.0, 0.02)],
            STRENGTH_BALANCED,
        );
        assert!(
            quiet.makeup_db > 0.8,
            "quiet track lifted: {}",
            quiet.makeup_db
        );
        assert!(quiet.makeup_db <= MAX_MAKEUP_DB);
        // Loud bass-heavy track: EQ cuts bass; makeup restores loudness
        // instead of leaving the song thin and quiet, but stays modest
        // because there is no peak headroom.
        let loud = settle(
            &[(60.0, 0.95), (250.0, 0.4), (1000.0, 0.15), (4000.0, 0.05)],
            STRENGTH_BALANCED,
        );
        assert!(loud.gains[0] < -3.0, "{:?}", loud.gains);
        // This steady full-level sum is dense/loud-mastered-like
        // (low crest): compensation and its above-headroom
        // allowance are deliberately larger there (pass 9B),
        // still bounded by MAX_MAKEUP_DB.
        assert!(
            loud.makeup_db > 0.3 && loud.makeup_db <= MAX_MAKEUP_DB,
            "cut compensation with no headroom: {}",
            loud.makeup_db
        );
    }

    #[test]
    fn dense_mastered_material_is_tempered_dynamic_is_not() {
        // Same dull spectrum, two crest factors: constant full
        // level (loud-mastered, low crest) vs mostly-quiet with
        // loud peaks (dynamic, high crest). The dense version must
        // get gentler boosts (full correction there mostly creates
        // limiter peaks and loses loudness, pass 9B), the dynamic
        // version full correction.
        let spectrum = [
            (60.0, 0.35),
            (250.0, 0.4),
            (1000.0, 0.25),
            (4000.0, 0.05),
            (12000.0, 0.015),
        ];
        let dense = settle(&spectrum, STRENGTH_BALANCED);
        let mut analyzer = AutoEqAnalyzer::new();
        let mut dynamic = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..120 {
            let scale = if step % 4 == 0 { 1.0 } else { 0.1 };
            let samples: Vec<f32> = chunk(&spectrum, step * 4_410)
                .iter()
                .map(|s| s * scale)
                .collect();
            dynamic = analyzer.process(&samples, RATE, true, STRENGTH_BALANCED);
        }
        assert!(
            dynamic.gains[4] > dense.gains[4] + 0.5,
            "dynamic air boost {} vs dense {}",
            dynamic.gains[4],
            dense.gains[4]
        );
        assert!(dense.gains[4] > 1.0, "dense still corrected: {dense:?}");
    }

    #[test]
    fn silence_freezes_and_track_change_reconverges_fast() {
        let mut analyzer = AutoEqAnalyzer::new();
        let mut out = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..40 {
            out = analyzer.process(
                &chunk(
                    &[
                        (60.0, 0.9),
                        (250.0, 0.4),
                        (1000.0, 0.15),
                        (4000.0, 0.05),
                        (12000.0, 0.02),
                    ],
                    step * 4_410,
                ),
                RATE,
                true,
                STRENGTH_BALANCED,
            );
        }
        assert!(out.gains[0] < -2.0);
        let frozen = out;
        for _ in 0..30 {
            let o = analyzer.process(&vec![0.0; FFT_LEN], RATE, true, STRENGTH_BALANCED);
            assert_eq!(o.gains, frozen.gains, "gains freeze in silence");
            assert_eq!(o.bass_db, frozen.bass_db);
            assert_eq!(o.makeup_db, frozen.makeup_db);
            assert!(o.bands.iter().all(|b| b.is_finite()));
            // Silent chunks skip the FFT and report a floor
            // spectrum, so the visualizer falls dark instead of
            // holding the last song's bands.
            assert!(
                o.bands.iter().all(|b| *b <= -56.0),
                "silence floor bands {:?}",
                o.bands
            );
        }
        // New song after the gap (treble-heavy): bass gain must flip sign
        // quickly thanks to state reset + fast convergence.
        let mut flipped_at = None;
        for step in 0..30 {
            let o = analyzer.process(
                &chunk(
                    &[
                        (60.0, 0.03),
                        (250.0, 0.08),
                        (1000.0, 0.2),
                        (4000.0, 0.5),
                        (12000.0, 0.85),
                    ],
                    step * 4_410,
                ),
                RATE,
                true,
                STRENGTH_BALANCED,
            );
            if o.gains[0] > 0.0 && flipped_at.is_none() {
                flipped_at = Some(step);
            }
        }
        let flipped = flipped_at.expect("bass gain must flip for the new song");
        assert!(
            flipped < 20,
            "reconverged in {flipped} updates (~{}s)",
            flipped as f32 / 10.0
        );
        let (o, _) = (
            analyzer.process(&[f32::NAN, f32::INFINITY, 100.0], 8_000, true, 0.6),
            (),
        );
        assert!(o
            .gains
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_AUTO_DB));
    }

    #[test]
    fn outputs_bounded_stable_no_oscillation() {
        let mut analyzer = AutoEqAnalyzer::new();
        let components = [
            (60.0, 0.9),
            (250.0, 0.5),
            (1000.0, 0.3),
            (4000.0, 0.15),
            (12000.0, 0.05),
        ];
        let mut previous = AutoEqOutput::neutral([0.0; 5]);
        let mut last_delta = [f32::MAX; 5];
        for step in 0..100 {
            let samples = chunk(&components, step * 4_410);
            let mid_power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            let out = analyzer.process_stereo(
                &samples,
                StereoStats {
                    mid_power,
                    side_power: mid_power * 0.02,
                },
                RATE,
                true,
                STRENGTH_STRONG,
                0,
            );
            for i in 0..5 {
                assert!(out.gains[i].is_finite() && out.bands[i].is_finite());
                assert!(
                    out.gains[i].abs() <= MAX_AUTO_DB,
                    "gain {i} = {}",
                    out.gains[i]
                );
                let delta = (out.gains[i] - previous.gains[i]).abs();
                assert!(
                    delta <= MAX_STEP_FAST_DB + 1e-6,
                    "rate limit band {i}: {delta}"
                );
                if step > 60 {
                    assert!(delta <= last_delta[i] + 0.02, "oscillating band {i}");
                }
                last_delta[i] = delta;
            }
            assert!(out.bass_db.abs() <= MAX_AUTO_BASS_DB);
            assert!((AUTO_WIDTH_MIN..=AUTO_WIDTH_MAX).contains(&out.width_factor));
            assert!((0.0..=MAX_AUTO_REVERB).contains(&out.reverb));
            assert!((MIN_MAKEUP_DB..=MAX_MAKEUP_DB).contains(&out.makeup_db));
            previous = out;
        }
        assert!(
            last_delta.iter().all(|d| *d < 0.02),
            "settled: {last_delta:?}"
        );
    }

    #[test]
    fn disabling_decays_everything_to_neutral() {
        let mut analyzer = AutoEqAnalyzer::new();
        for step in 0..40 {
            let samples = chunk(&[(60.0, 0.01), (1000.0, 0.05)], step * 4_410);
            let mid_power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            analyzer.process_stereo(
                &samples,
                StereoStats {
                    mid_power,
                    side_power: mid_power * 0.005,
                },
                RATE,
                true,
                STRENGTH_STRONG,
                0,
            );
        }
        let mut out = AutoEqOutput::neutral([0.0; 5]);
        for _ in 0..40 {
            out = analyzer.process(&chunk(&[(60.0, 0.9)], 0), RATE, false, STRENGTH_STRONG);
        }
        assert_eq!(out.gains, [0.0; 5]);
        assert_eq!(out.bass_db, 0.0);
        assert_eq!(out.width_factor, 1.0);
        assert_eq!(out.reverb, 0.0);
        assert_eq!(out.makeup_db, 0.0);
    }

    /// Genre archetypes from the synthetic corpus simulation
    /// (examples/autoeq_corpus.rs), reduced to analyzer-level checks:
    /// auto Bass/Width/Reverb must be sensible per genre, and absent
    /// bands must not be boosted like present ones.
    #[test]
    fn genre_archetypes_get_sensible_auto_controls() {
        // Bass-heavy, narrow-ish: tighten bass, widen a little, no wash.
        let bass = settle_stereo(
            &[
                (60.0, 0.9),
                (250.0, 0.45),
                (1000.0, 0.15),
                (4000.0, 0.08),
                (12000.0, 0.04),
            ],
            STRENGTH_BALANCED,
            Some(-14.0),
        );
        assert!(bass.gains[0] < -3.5 && bass.bass_db < -1.0, "{bass:?}");
        assert!(bass.width_factor > 1.08, "width {}", bass.width_factor);
        assert!(bass.reverb < 0.06, "reverb {}", bass.reverb);

        // EDM, very wide: tame width, tighten bass.
        let edm = settle_stereo(
            &[
                (60.0, 0.85),
                (250.0, 0.35),
                (1000.0, 0.12),
                (4000.0, 0.2),
                (12000.0, 0.25),
            ],
            STRENGTH_BALANCED,
            Some(-5.0),
        );
        assert!(edm.width_factor < 0.92, "width {}", edm.width_factor);
        assert!(edm.bass_db < 0.0, "bass {}", edm.bass_db);
        assert!(edm.reverb < 0.08, "reverb {}", edm.reverb);

        // Metal/harsh, wide: presence and air cut firmly.
        let metal = settle_stereo(
            &[
                (60.0, 0.35),
                (250.0, 0.3),
                (1000.0, 0.15),
                (4000.0, 0.5),
                (12000.0, 0.4),
            ],
            STRENGTH_BALANCED,
            Some(-6.0),
        );
        assert!(metal.gains[3] < -2.0 && metal.gains[4] < -2.0, "{metal:?}");
        assert!(metal.reverb < 0.08, "reverb {}", metal.reverb);

        // Lofi/dull, narrow: presence/air lifted, widened, mud trimmed.
        let lofi = settle_stereo(
            &[
                (60.0, 0.35),
                (250.0, 0.4),
                (1000.0, 0.25),
                (4000.0, 0.05),
                (12000.0, 0.015),
            ],
            STRENGTH_BALANCED,
            Some(-16.0),
        );
        // Air boost tempered by dense gating on this steady,
        // full-level tone sum (pass 9B); corpus lofi (dynamic
        // envelope) keeps the full +5.4 dB.
        assert!(lofi.gains[3] > 1.5 && lofi.gains[4] > 2.0, "{lofi:?}");
        assert!(lofi.width_factor > 1.12, "width {}", lofi.width_factor);

        // Classical, near target: only gentle touches.
        let classical = settle_stereo(
            &[
                (60.0, 0.3),
                (250.0, 0.27),
                (1000.0, 0.24),
                (4000.0, 0.2),
                (12000.0, 0.15),
            ],
            STRENGTH_BALANCED,
            Some(-7.0),
        );
        for i in 0..5 {
            assert!(classical.gains[i].abs() < 2.4, "band {i}: {classical:?}");
        }

        // Podcast/mono, speech bursts: no big sub-bass boost, no width
        // change, almost no reverb (intelligibility + mono image).
        let mut analyzer = AutoEqAnalyzer::new();
        let mut podcast = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..80 {
            let amp = if step % 8 == 0 { 0.8 } else { 0.08 };
            let samples = chunk(
                &[(250.0, amp * 0.5), (1000.0, amp), (4000.0, amp * 0.8)],
                step * 4_410,
            );
            let mid_power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            podcast = analyzer.process_stereo(
                &samples,
                StereoStats {
                    mid_power,
                    side_power: mid_power * 1e-4,
                },
                RATE,
                true,
                STRENGTH_BALANCED,
                0,
            );
        }
        assert!(podcast.gains[0] <= 3.0, "sub boost {:?}", podcast.gains);
        assert!(podcast.bass_db <= 1.5, "auto bass {}", podcast.bass_db);
        assert!(
            (podcast.width_factor - 1.0).abs() < 0.03,
            "width {}",
            podcast.width_factor
        );
        assert!(podcast.reverb <= 0.03, "reverb {}", podcast.reverb);
    }

    #[test]
    fn band_levels_follow_the_signal() {
        let mut analyzer = AutoEqAnalyzer::new();
        let mut bands = [0.0; 5];
        for step in 0..10 {
            bands = analyzer
                .process(
                    &chunk(&[(1000.0, 0.8)], step * 4_410),
                    RATE,
                    true,
                    STRENGTH_BALANCED,
                )
                .bands;
        }
        assert!(bands[2] > bands[0] + 15.0, "bands {bands:?}");
        assert!(bands[2] > bands[4] + 15.0, "bands {bands:?}");
    }

    #[test]
    fn huge_and_nan_inputs_do_not_poison_state() {
        let mut analyzer = AutoEqAnalyzer::new();
        for _ in 0..20 {
            let out = analyzer.process(&vec![1e30; FFT_LEN], RATE, true, f32::NAN);
            assert!(out
                .gains
                .iter()
                .all(|g| g.is_finite() && g.abs() <= MAX_AUTO_DB));
            assert!(out.bands.iter().all(|b| b.is_finite()));
            assert!(out.bass_db.is_finite() && out.width_factor.is_finite());
            assert!(out.reverb.is_finite() && out.makeup_db.is_finite());
        }
        // And normal analysis still works afterwards.
        let mut out = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..60 {
            out = analyzer.process(
                &chunk(
                    &[
                        (60.0, 0.9),
                        (250.0, 0.4),
                        (1000.0, 0.15),
                        (4000.0, 0.05),
                        (12000.0, 0.02),
                    ],
                    step * 4_410,
                ),
                RATE,
                true,
                STRENGTH_BALANCED,
            );
        }
        assert!(out.gains[0] < -2.0, "recovered gains: {:?}", out.gains);
        // Absurd sample rates are bounded, not panicking.
        let out = analyzer.process(&vec![0.5; FFT_LEN], u32::MAX, true, 0.6);
        assert!(out.gains.iter().all(|g| g.is_finite()));
    }

    #[test]
    fn sub_heavy_sparse_material_gets_real_tightening() {
        // Dominant sub, sparse top (2 active bands): the old
        // spread-based confidence floored at 0.15, barely cut the
        // sub, and auto Bass even went the wrong way (+0.3 dB in the
        // stress corpus). Now: a real 60 Hz cut and bass tightening.
        let out = settle_stereo(
            &[(40.0, 0.95), (880.0, 0.10), (8_000.0, 0.02)],
            STRENGTH_BALANCED,
            Some(-20.0),
        );
        assert!(out.gains[0] < -1.8, "sub cut: {:?}", out.gains);
        assert!(out.bass_db < -0.3, "bass must tighten: {}", out.bass_db);
    }

    #[test]
    fn speech_like_mono_protects_presence_and_limits_rumble_hiss() {
        // Genre-podcast shape: mono, no sub, mids/presence dominant,
        // dull air. Music-target correction cut presence -2.2 dB and
        // boosted sub/air ~+3 dB; speech protection caps both.
        let out = settle_stereo(
            &[
                (250.0, 0.30),
                (1000.0, 0.55),
                (4000.0, 0.45),
                (12000.0, 0.05),
            ],
            STRENGTH_STRONG,
            Some(-40.0),
        );
        assert!(
            out.gains[2] >= -1.3,
            "vocal mids protected: {:?}",
            out.gains
        );
        assert!(out.gains[3] >= -1.3, "presence protected: {:?}", out.gains);
        assert!(out.gains[0] <= 1.9, "no rumble boost: {:?}", out.gains);
        assert!(out.gains[4] <= 1.9, "no hiss boost: {:?}", out.gains);
        assert!(out.bass_db <= 0.85, "auto bass capped: {}", out.bass_db);
        // Same spectrum in stereo (music) is NOT speech-capped.
        let music = settle_stereo(
            &[
                (250.0, 0.30),
                (1000.0, 0.55),
                (4000.0, 0.45),
                (12000.0, 0.05),
            ],
            STRENGTH_STRONG,
            Some(-9.0),
        );
        assert!(
            music.gains[3] < out.gains[3] - 0.3 || music.gains[4] > out.gains[4] + 0.3,
            "stereo music must not be speech-capped: music {:?} speech {:?}",
            music.gains,
            out.gains
        );
    }

    #[test]
    fn generation_change_resets_long_term_state_without_silence() {
        // Song 1: loud, bass-heavy, wide. Song 2 (immediately after,
        // no silence gap — a manual skip): quiet and narrow. With the
        // generation signal the analyzer must forget song 1's peak
        // envelope/loudness/stereo image at once: the quiet-track
        // makeup lift engages within a second and the width factor
        // follows the new narrow image. The same sequence without a
        // generation change (the old silence-only detection) keeps
        // the loud song's peak envelope and blocks the lift.
        let loud = [(60.0, 0.85), (250.0, 0.4), (1000.0, 0.2), (4000.0, 0.1)];
        let quiet = [(60.0, 0.02), (250.0, 0.03), (1000.0, 0.05), (4000.0, 0.03)];
        let run = |new_generation: bool| {
            let mut analyzer = AutoEqAnalyzer::new();
            let mut out = AutoEqOutput::neutral([0.0; 5]);
            for step in 0..60 {
                let samples = chunk(&loud, step * 4_410);
                let mid_power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
                out = analyzer.process_stereo(
                    &samples,
                    StereoStats {
                        mid_power,
                        side_power: mid_power * 0.5,
                    },
                    RATE,
                    true,
                    STRENGTH_BALANCED,
                    1,
                );
            }
            for step in 0..10 {
                let samples = chunk(&quiet, step * 4_410);
                let mid_power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
                out = analyzer.process_stereo(
                    &samples,
                    StereoStats {
                        mid_power,
                        side_power: mid_power * 0.01,
                    },
                    RATE,
                    true,
                    STRENGTH_BALANCED,
                    if new_generation { 2 } else { 1 },
                );
            }
            out
        };
        let with_signal = run(true);
        let without_signal = run(false);
        assert!(
            with_signal.makeup_db > without_signal.makeup_db + 0.5,
            "makeup lift after skip: signal {} vs no-signal {}",
            with_signal.makeup_db,
            without_signal.makeup_db
        );
        assert!(
            with_signal.width_factor > without_signal.width_factor + 0.03,
            "width follows new image: signal {} vs no-signal {}",
            with_signal.width_factor,
            without_signal.width_factor
        );
    }
    #[test]
    fn stale_generation_chunks_do_not_rewind_the_analyzer() {
        let mut analyzer = AutoEqAnalyzer::new();
        let bass = [(60.0, 0.5), (250.0, 0.3), (1_000.0, 0.2), (4_000.0, 0.1)];
        let mut settled = AutoEqOutput::neutral([0.0; 5]);
        for step in 0..30 {
            settled = analyzer.process_stereo(
                &chunk(&bass, step * 4_410),
                StereoStats {
                    mid_power: 0.1,
                    side_power: 0.01,
                },
                RATE,
                true,
                STRENGTH_BALANCED,
                2,
            );
        }
        // A queued chunk from the previous track (generation 1)
        // arriving late must not move anything: same output, and
        // the next generation-2 chunk continues from the same
        // state instead of re-converging from a reset.
        let stale = analyzer.process_stereo(
            &chunk(&[(12_000.0, 0.5)], 0),
            StereoStats {
                mid_power: 0.1,
                side_power: 0.01,
            },
            RATE,
            true,
            STRENGTH_BALANCED,
            1,
        );
        assert_eq!(stale, settled);
        // A genuinely newer segment still resets and re-converges.
        let next = analyzer.process_stereo(
            &chunk(&[(12_000.0, 0.5)], 0),
            StereoStats {
                mid_power: 0.1,
                side_power: 0.01,
            },
            RATE,
            true,
            STRENGTH_BALANCED,
            3,
        );
        assert_ne!(next.bands, settled.bands);
    }

    #[test]
    fn publishing_after_toggle_off_stays_neutral() {
        let out = AutoEqOutput {
            gains: [3.0, -2.0, 1.0, -1.0, 2.0],
            bands: [-10.0, -12.0, -14.0, -16.0, -20.0],
            bass_db: 2.0,
            width_factor: 1.2,
            reverb: 0.1,
            makeup_db: 3.0,
        };
        // Still on at publish time: values pass through untouched.
        assert_eq!(published_auto(out, true), out);
        // Toggled off mid-analysis: every automatic value is
        // neutral, but the spectrum still publishes.
        let off = published_auto(out, false);
        assert_eq!(off.gains, [0.0; 5]);
        assert_eq!(off.bass_db, 0.0);
        assert_eq!(off.width_factor, 1.0);
        assert_eq!(off.reverb, 0.0);
        assert_eq!(off.makeup_db, 0.0);
        assert_eq!(off.bands, out.bands);
    }
}
