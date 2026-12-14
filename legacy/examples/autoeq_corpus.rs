//! Synthetic genre-corpus simulation for Auto EQ voicing.
//!
//! Generates deterministic broadband stereo signals shaped like eight
//! genre archetypes (log-spaced tone clusters following a per-genre
//! spectral profile, genre-typical dynamics envelope and stereo image),
//! settles the real `AutoEqAnalyzer` on each, renders through the real
//! `FxSource` chain with the settled automatic values, and measures
//! before/after: band balance vs the target curve, loudness proxy,
//! RMS, peak, side/mid ratio, soft-clip engagement, and sine-probe THD
//! under each genre's settled settings.
//!
//! Run: cargo run --release --example autoeq_corpus
#![allow(dead_code)] // includes whole modules, uses only parts of them
#[path = "../src/analysis.rs"]
mod analysis;
#[path = "../src/dsp.rs"]
mod dsp;

use std::sync::atomic::Ordering;
use std::sync::Arc;

const RATE: u32 = 44_100;
const SECONDS: usize = 12;
const BAND_CENTERS: [f32; 5] = [60.0, 250.0, 1_000.0, 4_000.0, 12_000.0];
const LOUD_W: [f32; 5] = [0.45, 0.75, 1.0, 1.15, 0.8];

/// Tiny deterministic PRNG (xorshift64*) so the corpus is reproducible.
struct Rng(u64);
impl Rng {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Dynamics {
    /// Steady dense level (loud mastered genres).
    Dense,
    /// Beat-like pumping envelope.
    Beat,
    /// Slow wide swells, quiet average, loud peaks.
    Swell,
    /// Speech-like bursts with pauses.
    Bursts,
    /// Moderate musical dynamics.
    Musical,
}

struct Genre {
    name: &'static str,
    /// Intended band-power profile, dB relative to the 1 kHz band.
    profile_db: [f32; 5],
    /// Side/mid power ratio of the mix, dB (-40 ≈ mono).
    side_mid_db: f32,
    dynamics: Dynamics,
    /// Peak the generated signal is normalized to, dBFS.
    peak_dbfs: f32,
    seed: u64,
}

const GENRES: &[Genre] = &[
    Genre {
        name: "bass-heavy",
        profile_db: [12.0, 7.0, 0.0, -3.0, -6.0],
        side_mid_db: -14.0,
        dynamics: Dynamics::Beat,
        peak_dbfs: -1.0,
        seed: 11,
    },
    Genre {
        name: "vocal/pop",
        profile_db: [2.0, 1.0, 6.0, 4.0, -1.0],
        side_mid_db: -12.0,
        dynamics: Dynamics::Musical,
        peak_dbfs: -1.5,
        seed: 22,
    },
    Genre {
        name: "acoustic",
        profile_db: [-2.0, 0.0, 2.0, 1.0, -2.0],
        side_mid_db: -8.0,
        dynamics: Dynamics::Musical,
        peak_dbfs: -3.0,
        seed: 33,
    },
    Genre {
        name: "metal/harsh",
        profile_db: [6.0, 5.0, 0.0, 9.0, 7.0],
        side_mid_db: -6.0,
        dynamics: Dynamics::Dense,
        peak_dbfs: -0.8,
        seed: 44,
    },
    Genre {
        name: "lofi/dull",
        profile_db: [5.0, 6.0, 2.0, -8.0, -14.0],
        side_mid_db: -16.0,
        dynamics: Dynamics::Musical,
        peak_dbfs: -2.0,
        seed: 55,
    },
    Genre {
        name: "classical",
        profile_db: [2.0, 1.0, 0.0, -1.0, -3.0],
        side_mid_db: -7.0,
        dynamics: Dynamics::Swell,
        peak_dbfs: -2.0,
        seed: 66,
    },
    Genre {
        name: "podcast/mono",
        profile_db: [-10.0, 0.0, 6.0, 5.0, -6.0],
        side_mid_db: -40.0,
        dynamics: Dynamics::Bursts,
        peak_dbfs: -3.0,
        seed: 77,
    },
    Genre {
        name: "EDM",
        profile_db: [11.0, 4.0, -2.0, 2.0, 4.0],
        side_mid_db: -5.0,
        dynamics: Dynamics::Beat,
        peak_dbfs: -0.8,
        seed: 88,
    },
];

/// Spectral profile (dB) at frequency `f`, log-interpolated between band
/// centres, rolling off outside the outermost centres.
fn profile_at(profile: &[f32; 5], f: f32) -> f32 {
    let x = f.log2();
    let centers: Vec<f32> = BAND_CENTERS.iter().map(|c| c.log2()).collect();
    if x <= centers[0] {
        return profile[0] - (centers[0] - x) * 4.0;
    }
    if x >= centers[4] {
        return profile[4] - (x - centers[4]) * 6.0;
    }
    for i in 0..4 {
        if x <= centers[i + 1] {
            let t = (x - centers[i]) / (centers[i + 1] - centers[i]);
            return profile[i] + t * (profile[i + 1] - profile[i]);
        }
    }
    profile[4]
}

fn envelope(dynamics: Dynamics, t: f32, rng_state: &mut f32) -> f32 {
    match dynamics {
        Dynamics::Dense => 0.92 + 0.08 * (2.0 * std::f32::consts::PI * 0.7 * t).sin(),
        Dynamics::Beat => {
            // ~2 Hz kick pumping: sharp attack, exponential decay.
            let phase = (t * 2.0).fract();
            0.45 + 0.55 * (-phase * 6.0).exp()
        }
        Dynamics::Swell => {
            let s = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * t / 7.0 - 1.2).sin();
            0.06 + 0.94 * s * s * s
        }
        Dynamics::Bursts => {
            // Syllable-rate amplitude modulation with phrase pauses.
            let phrase = (t % 3.1) < 2.3;
            if !phrase {
                return 0.015;
            }
            let syl = 0.35 + 0.65 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.3 * t).sin());
            let _ = rng_state;
            syl
        }
        Dynamics::Musical => {
            0.55 + 0.45 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * t / 3.7).sin())
        }
    }
}

/// Generate interleaved stereo for one genre.
fn generate(genre: &Genre) -> Vec<f32> {
    let frames = RATE as usize * SECONDS;
    let mut rng = Rng(genre.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    // Tone cluster: 10 tones/octave, 28 Hz..17 kHz, independent mid and
    // side phases so the stereo image is decorrelated like real mixes.
    struct Tone {
        freq: f32,
        amp: f32,
        mid_phase: f32,
        side_phase: f32,
    }
    let mut tones = Vec::new();
    let mut f = 28.0f32;
    while f < 17_000.0 {
        let jitter = 0.97 + 0.06 * rng.next_f32();
        let freq = f * jitter;
        let amp =
            10f32.powf(profile_at(&genre.profile_db, freq) / 20.0) * (0.7 + 0.6 * rng.next_f32());
        tones.push(Tone {
            freq,
            amp,
            mid_phase: rng.next_f32() * 2.0 * std::f32::consts::PI,
            side_phase: rng.next_f32() * 2.0 * std::f32::consts::PI,
        });
        f *= 2f32.powf(1.0 / 10.0);
    }
    let side_gain = 10f32.powf(genre.side_mid_db / 20.0);
    let mut out = vec![0.0f32; frames * 2];
    let mut dummy = 0.0f32;
    for n in 0..frames {
        let t = n as f32 / RATE as f32;
        let env = envelope(genre.dynamics, t, &mut dummy);
        let (mut mid, mut side) = (0.0f32, 0.0f32);
        for tone in &tones {
            let w = 2.0 * std::f32::consts::PI * tone.freq * t;
            mid += tone.amp * (w + tone.mid_phase).sin();
            side += tone.amp * (w + tone.side_phase).sin();
        }
        side *= side_gain;
        out[n * 2] = (mid + side) * env;
        out[n * 2 + 1] = (mid - side) * env;
    }
    // Normalize to the genre's peak.
    let peak = out.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    let scale = 10f32.powf(genre.peak_dbfs / 20.0) / peak.max(1e-9);
    for s in out.iter_mut() {
        *s *= scale;
    }
    out
}

/// Settle the analyzer on the signal exactly as the worker thread sees it
/// (mono mid chunks of 4096, 10/second, with mid/side power).
fn settle(data: &[f32], strength: f32) -> analysis::AutoEqOutput {
    let mut analyzer = analysis::AutoEqAnalyzer::new();
    let mut out = analysis::AutoEqOutput::neutral([0.0; 5]);
    let frames = data.len() / 2;
    let step = (RATE / 10) as usize;
    let mut start = 0usize;
    while start + analysis::FFT_LEN <= frames {
        let mut chunk = vec![0.0f32; analysis::FFT_LEN];
        let (mut mid_sq, mut side_sq) = (0.0f32, 0.0f32);
        for i in 0..analysis::FFT_LEN {
            let l = data[(start + i) * 2];
            let r = data[(start + i) * 2 + 1];
            let mid = (l + r) * 0.5;
            let side = (l - r) * 0.5;
            chunk[i] = mid;
            mid_sq += mid * mid;
            side_sq += side * side;
        }
        out = analyzer.process_stereo(
            &chunk,
            analysis::StereoStats {
                mid_power: mid_sq / analysis::FFT_LEN as f32,
                side_power: side_sq / analysis::FFT_LEN as f32,
            },
            RATE,
            true,
            strength,
            0,
        );
        start += step;
    }
    out
}

/// Render through the real DSP chain. `auto = None` is the flat/manual
/// reference (Auto EQ off); otherwise the settled values are applied.
fn render(data: &[f32], auto: Option<&analysis::AutoEqOutput>, strength: f32) -> Vec<f32> {
    let params = Arc::new(dsp::Params::default());
    params.set_volume(1.0);
    if let Some(out) = auto {
        params.auto_enabled.store(true, Ordering::Relaxed);
        params.set_auto_strength(strength);
        for (i, gain) in out.gains.iter().enumerate() {
            params.set_auto(i, *gain);
        }
        params.set_auto_bass(out.bass_db);
        params.set_auto_width_factor(out.width_factor);
        params.set_auto_reverb(out.reverb);
        params.set_auto_makeup(out.makeup_db);
    }
    let source = rodio::buffer::SamplesBuffer::new(2, RATE, data.to_vec());
    let fx = dsp::FxSource::with_recycle(source, params, None, None);
    fx.collect()
}

struct Metrics {
    /// Mean band levels (dB), power-averaged over chunks.
    bands_db: [f32; 5],
    /// Band levels relative to the analyzer's robust reference.
    relative_db: [f32; 5],
    /// RMS deviation of relative bands from TARGET_DB.
    balance_err_db: f32,
    loudness_db: f32,
    rms_dbfs: f32,
    peak_dbfs: f32,
    side_mid_db: f32,
    /// Fraction of samples in the soft-clip region (> 0.97).
    soft_clip_frac: f32,
    /// Peak-to-RMS crest (transient preservation proxy).
    crest_db: f32,
    /// 95th-percentile 10 ms HF(>5 kHz)/broadband power ratio, dB:
    /// sibilance/harshness bursts live here, long-term bands hide them.
    hf_burst_db: f32,
}

fn measure(data: &[f32]) -> Metrics {
    // Skip the first 0.5 s (parameter smoothing / filter settling).
    let skip = (RATE as usize / 2) * 2;
    let data = &data[skip.min(data.len())..];
    let frames = data.len() / 2;
    let (mut sum_sq, mut peak, mut soft) = (0.0f64, 0.0f32, 0usize);
    let (mut mid_sq, mut side_sq) = (0.0f64, 0.0f64);
    for n in 0..frames {
        let (l, r) = (data[n * 2], data[n * 2 + 1]);
        sum_sq += (l * l + r * r) as f64 * 0.5;
        peak = peak.max(l.abs()).max(r.abs());
        if l.abs() > 0.97 {
            soft += 1;
        }
        if r.abs() > 0.97 {
            soft += 1;
        }
        let mid = (l + r) * 0.5;
        let side = (l - r) * 0.5;
        mid_sq += (mid * mid) as f64;
        side_sq += (side * side) as f64;
    }
    // Band levels via a fresh analyzer in bypass (bands still measured),
    // power-averaged across chunks.
    let mut analyzer = analysis::AutoEqAnalyzer::new();
    let mut band_power = [0.0f64; 5];
    let mut chunks = 0usize;
    let step = (RATE / 10) as usize;
    let mut start = 0usize;
    while start + analysis::FFT_LEN <= frames {
        let chunk: Vec<f32> = (0..analysis::FFT_LEN)
            .map(|i| (data[(start + i) * 2] + data[(start + i) * 2 + 1]) * 0.5)
            .collect();
        let out = analyzer.process(&chunk, RATE, false, 0.0);
        for i in 0..5 {
            band_power[i] += 10f64.powf(out.bands[i] as f64 / 10.0);
        }
        chunks += 1;
        start += step;
    }
    let mut bands_db = [0.0f32; 5];
    for i in 0..5 {
        bands_db[i] = (10.0 * (band_power[i] / chunks.max(1) as f64).max(1e-12).log10()) as f32;
    }
    // Same robust reference the analyzer uses.
    let mut sorted = bands_db;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[2];
    let trimmed = (sorted[1] + sorted[2] + sorted[3]) / 3.0;
    let reference = (0.35 * median + 0.35 * trimmed + 0.30 * bands_db[2]).max(sorted[4] - 30.0);
    let mut relative_db = [0.0f32; 5];
    let mut err_sq = 0.0f32;
    for i in 0..5 {
        relative_db[i] = bands_db[i] - reference;
        err_sq += (relative_db[i] - analysis::TARGET_DB[i]).powi(2);
    }
    let loud_power: f64 = band_power
        .iter()
        .zip(LOUD_W.iter())
        .map(|(p, w)| p / chunks.max(1) as f64 * *w as f64)
        .sum();
    // Short-window HF burst ratio (one-pole 5 kHz high-pass on mid).
    let hp_alpha = 1.0 - (-2.0 * std::f32::consts::PI * 5_000.0 / RATE as f32).exp();
    let (mut lp, mut ratios) = (0.0f32, Vec::new());
    let win = (RATE / 100) as usize;
    let (mut hf_sq, mut bb_sq, mut in_win) = (0.0f64, 0.0f64, 0usize);
    for n in 0..frames {
        let mid = (data[n * 2] + data[n * 2 + 1]) * 0.5;
        lp += (mid - lp) * hp_alpha;
        let hf = mid - lp;
        hf_sq += (hf * hf) as f64;
        bb_sq += (mid * mid) as f64;
        in_win += 1;
        if in_win >= win {
            if bb_sq / win as f64 > 1e-4 {
                ratios.push((10.0 * (hf_sq / bb_sq.max(1e-12)).log10()) as f32);
            }
            hf_sq = 0.0;
            bb_sq = 0.0;
            in_win = 0;
        }
    }
    ratios.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let hf_burst_db = if ratios.is_empty() {
        -60.0
    } else {
        ratios[((ratios.len() as f32 * 0.95) as usize).min(ratios.len() - 1)]
    };
    let rms_dbfs = (10.0 * (sum_sq / frames.max(1) as f64).max(1e-12).log10()) as f32;
    let peak_dbfs = 20.0 * peak.max(1e-6).log10();
    Metrics {
        crest_db: peak_dbfs - rms_dbfs,
        hf_burst_db,
        bands_db,
        relative_db,
        balance_err_db: (err_sq / 5.0).sqrt(),
        loudness_db: (10.0 * loud_power.max(1e-12).log10()) as f32,
        rms_dbfs,
        peak_dbfs,
        side_mid_db: (10.0 * (side_sq / mid_sq.max(1e-12)).max(1e-6).log10()) as f32,
        soft_clip_frac: soft as f32 / (frames.max(1) * 2) as f32,
    }
}

/// Sine-probe THD (harmonics 2..=5, Goertzel) through the chain with the
/// genre's settled settings — exposes limiter/soft-clip distortion that
/// a broadband signal would mask.
fn thd_probe(auto: &analysis::AutoEqOutput, strength: f32, freq: f32, amp: f32) -> f32 {
    let frames = RATE as usize * 2;
    let mut data = vec![0.0f32; frames * 2];
    for n in 0..frames {
        let s = amp * (2.0 * std::f32::consts::PI * freq * n as f32 / RATE as f32).sin();
        data[n * 2] = s;
        data[n * 2 + 1] = s;
    }
    let rendered = render(&data, Some(auto), strength);
    let start = RATE as usize; // second half, settled
    let mono: Vec<f32> = (0..frames - start)
        .map(|i| rendered[(start + i) * 2])
        .collect();
    let goertzel = |f: f32| -> f64 {
        let w = 2.0 * std::f64::consts::PI * f as f64 / RATE as f64;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (n, s) in mono.iter().enumerate() {
            re += *s as f64 * (w * n as f64).cos();
            im -= *s as f64 * (w * n as f64).sin();
        }
        (re * re + im * im).sqrt() * 2.0 / mono.len() as f64
    };
    let fundamental = goertzel(freq).max(1e-9);
    let harmonics: f64 = (2..=5)
        .map(|h| goertzel(freq * h as f32).powi(2))
        .sum::<f64>()
        .sqrt();
    (harmonics / fundamental * 100.0) as f32
}

fn fmt_bands(v: &[f32; 5]) -> String {
    format!(
        "[{:5.1} {:5.1} {:5.1} {:5.1} {:5.1}]",
        v[0], v[1], v[2], v[3], v[4]
    )
}

fn run_strength(label: &str, strength: f32, corpus: &[Vec<f32>]) {
    println!("\n=== {label} (strength {strength:.2}) ===");
    println!(
        "{:<13} {:>26} {:>26} {:>26} {:>7} {:>15} {:>13} {:>13} {:>11} {:>9}",
        "genre",
        "rel bands before",
        "auto gains",
        "rel bands after",
        "err b->a",
        "loud b->a (d)",
        "peak b->a",
        "side/mid b->a",
        "bass/wid/rev",
        "makeup"
    );
    for (genre, data) in GENRES.iter().zip(corpus.iter()) {
        let out = settle(data, strength);
        let before = measure(&render(data, None, strength));
        let after = measure(&render(data, Some(&out), strength));
        let thd_lo = thd_probe(&out, strength, 100.0, 0.85);
        let thd_mid = thd_probe(&out, strength, 1_000.0, 0.85);
        println!(
            "{:<13} {:>26} {:>26} {:>26} {:4.1}->{:<4.1} {:6.1}->{:6.1} ({:+.1}) {:5.1}->{:5.1} {:5.1}->{:5.1} {:+.1}/x{:.2}/{:.2} {:+.1}  THD100 {:.3}% THD1k {:.3}% soft {:.4}%",
            genre.name,
            fmt_bands(&before.relative_db),
            fmt_bands(&out.gains),
            fmt_bands(&after.relative_db),
            before.balance_err_db,
            after.balance_err_db,
            before.loudness_db,
            after.loudness_db,
            after.loudness_db - before.loudness_db,
            before.peak_dbfs,
            after.peak_dbfs,
            before.side_mid_db,
            after.side_mid_db,
            out.bass_db,
            out.width_factor,
            out.reverb,
            out.makeup_db,
            thd_lo,
            thd_mid,
            after.soft_clip_frac * 100.0,
        );
        println!(
            "{:<13} RMS {:.1} -> {:.1} dBFS   target {}",
            "",
            before.rms_dbfs,
            after.rms_dbfs,
            fmt_bands(&analysis::TARGET_DB)
        );
    }
}

// --- Stress signals (pass 8A): event-based, not steady tone clusters ---
// Sibilance bursts, drum transients, sub dominance, quiet/loud extremes,
// exact-mono speech, side-heavy EDM and distorted harsh material. These
// expose what long-term band averages hide: burst harshness, limiter
// transient squash, speech-presence cuts and rumble/hiss boosts.

struct Stress {
    name: &'static str,
    peak_dbfs: f32,
    seed: u64,
    kind: u8,
}
const STRESS: &[Stress] = &[
    Stress {
        name: "sibilant-vox",
        peak_dbfs: -2.0,
        seed: 101,
        kind: 0,
    },
    Stress {
        name: "transient-drm",
        peak_dbfs: -0.5,
        seed: 202,
        kind: 1,
    },
    Stress {
        name: "sub-heavy",
        peak_dbfs: -1.0,
        seed: 303,
        kind: 2,
    },
    Stress {
        name: "quiet-acoust",
        peak_dbfs: -14.0,
        seed: 404,
        kind: 3,
    },
    Stress {
        name: "loud-master",
        peak_dbfs: -0.3,
        seed: 505,
        kind: 4,
    },
    Stress {
        name: "mono-podcast",
        peak_dbfs: -2.0,
        seed: 606,
        kind: 5,
    },
    Stress {
        name: "wide-edm",
        peak_dbfs: -0.8,
        seed: 707,
        kind: 6,
    },
    Stress {
        name: "harsh-metal",
        peak_dbfs: -0.8,
        seed: 808,
        kind: 7,
    },
];

fn noise(rng: &mut Rng) -> f32 {
    rng.next_f32() * 2.0 - 1.0
}
/// One-pole low-pass state; high-pass = input - lowpass.
fn lp(state: &mut f32, x: f32, cutoff: f32) -> f32 {
    let a = 1.0 - (-2.0 * std::f32::consts::PI * cutoff / RATE as f32).exp();
    *state += (x - *state) * a;
    *state
}
fn saw(phase: f32) -> f32 {
    2.0 * (phase - phase.floor()) - 1.0
}
/// Voiced harmonic stack with formant-ish weighting.
fn voiced(t: f32, f0: f32) -> f32 {
    let mut s = 0.0;
    for h in 1..=24 {
        let f = f0 * h as f32;
        let formant = (-((f - 800.0) / 700.0).powi(2)).exp()
            + 0.7 * (-((f - 2_500.0) / 900.0).powi(2)).exp()
            + 0.15;
        s += formant / h as f32 * (2.0 * std::f32::consts::PI * f * t).sin();
    }
    s * 0.35
}

fn generate_stress(st: &Stress) -> Vec<f32> {
    let frames = RATE as usize * SECONDS;
    let mut rng = Rng(st.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut out = vec![0.0f32; frames * 2];
    let (mut hp1, mut hp2, mut lp1, mut lp2, mut lp3) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut kick_phase = 0.0f32;
    for n in 0..frames {
        let t = n as f32 / RATE as f32;
        let (l, r);
        match st.kind {
            0 => {
                // sibilant vocal: voiced syllables + loud 6-9k "s" bursts
                let phrase = (t % 2.7) < 2.1;
                let syl = if phrase {
                    0.45 + 0.55 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.4 * t).sin())
                } else {
                    0.02
                };
                let v = voiced(t, 140.0) * syl;
                let sib_env = if (t % 0.9) < 0.13 {
                    ((t % 0.9) / 0.13 * std::f32::consts::PI).sin()
                } else {
                    0.0
                };
                let nz = noise(&mut rng);
                let hf = nz - lp(&mut hp1, nz, 5_500.0);
                let hf = lp(&mut lp2, lp(&mut lp1, hf, 9_000.0), 9_000.0);
                let sib = hf * sib_env * 1.15;
                l = v + sib;
                r = v + sib * 0.92;
            }
            1 => {
                // transient drums, 120 BPM, sparse, high crest
                let beat = (t * 2.0).fract();
                let beat_idx = (t * 2.0) as usize % 4;
                let kf = 45.0 + 105.0 * (-beat * 30.0).exp();
                kick_phase += kf / RATE as f32;
                let kick =
                    (2.0 * std::f32::consts::PI * kick_phase).sin() * (-beat * 9.0).exp() * 0.95;
                let nz = noise(&mut rng);
                let snare = if beat_idx % 2 == 1 {
                    let bp = lp(&mut lp1, nz - lp(&mut hp1, nz, 1_200.0), 7_000.0);
                    bp * (-beat * 22.0).exp() * 0.9
                } else {
                    0.0
                };
                let eighth = (t * 4.0).fract();
                let hat = (nz - lp(&mut hp2, nz, 7_500.0)) * (-eighth * 45.0).exp() * 0.35;
                let bass = (2.0 * std::f32::consts::PI * 55.0 * t).sin() * 0.12;
                l = kick + snare + hat + bass;
                r = kick + snare * 0.95 - hat * 0.6 + bass;
            }
            2 => {
                // sub-heavy: 38/49 Hz dominance, sparse top
                let gate = 0.55 + 0.45 * (2.0 * std::f32::consts::PI * 2.0 * t).sin().max(0.0);
                let sub = ((2.0 * std::f32::consts::PI * 38.0 * t).sin()
                    + 0.7 * (2.0 * std::f32::consts::PI * 49.0 * t).sin())
                    * gate;
                let pluck_t = t % 1.0;
                let pluck =
                    (2.0 * std::f32::consts::PI * 880.0 * t).sin() * (-pluck_t * 6.0).exp() * 0.18;
                let nz = noise(&mut rng);
                let hat = (nz - lp(&mut hp1, nz, 8_000.0)) * 0.05;
                l = sub + pluck + hat;
                r = sub + pluck * 0.8 - hat;
            }
            3 => {
                // quiet acoustic arpeggio (peak normalized to -14 dBFS)
                let notes = [220.0f32, 261.6, 329.6, 392.0, 329.6, 261.6];
                let idx = (t * 2.0) as usize % notes.len();
                let nt = (t * 2.0).fract() / 2.0;
                let f0 = notes[idx];
                let mut s = 0.0;
                for h in 1..=8 {
                    s += (2.0 * std::f32::consts::PI * f0 * h as f32 * t).sin()
                        * (-nt * (3.0 + h as f32)).exp()
                        / h as f32;
                }
                l = s;
                r = s * 0.9;
            }
            4 => {
                // loud mastered: dense driven chords + kick, low crest
                let mut s = 0.0;
                for f in [110.0f32, 164.8, 220.0, 277.2, 329.6] {
                    s += saw(f * t) * 0.22 + saw(f * 1.003 * t) * 0.15;
                }
                let beat = (t * 2.0).fract();
                let kick =
                    (2.0 * std::f32::consts::PI * 55.0 * t).sin() * (-beat * 7.0).exp() * 0.5;
                let nz = noise(&mut rng);
                let cym = (nz - lp(&mut hp1, nz, 6_000.0)) * 0.22;
                let driven = ((s + kick + cym) * 1.9).tanh();
                l = driven;
                r = ((s * 0.94 + kick - cym) * 1.9).tanh();
            }
            5 => {
                // mono podcast: speech bursts, pauses, plosives, mild sibilance
                let phrase = (t % 3.4) < 2.5;
                let syl = if phrase {
                    0.3 + 0.7 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.1 * t).sin())
                } else {
                    0.01
                };
                let mut v = voiced(t, 112.0) * syl;
                if (t % 1.7) < 0.05 {
                    v += (2.0 * std::f32::consts::PI * 70.0 * t).sin() * 0.35;
                } // plosive
                let sib_env = if (t % 1.13) < 0.09 { 1.0 } else { 0.0 };
                let nz = noise(&mut rng);
                let hf = lp(
                    &mut lp2,
                    lp(&mut lp1, nz - lp(&mut hp1, nz, 5_500.0), 9_000.0),
                    9_000.0,
                );
                v += hf * sib_env * 0.4;
                l = v;
                r = v; // exact mono
            }
            6 => {
                // wide EDM: centre kick/sub, side-heavy supersaw
                let beat = (t * 2.13).fract();
                let kick =
                    (2.0 * std::f32::consts::PI * 50.0 * t).sin() * (-beat * 8.0).exp() * 0.8;
                let mut sl = 0.0;
                let mut sr = 0.0;
                for (i, det) in [-0.006f32, -0.003, 0.0, 0.003, 0.006].iter().enumerate() {
                    sl += saw(220.0 * (1.0 + det) * t + i as f32 * 0.13) * 0.14;
                    sr += saw(220.0 * (1.0 - det) * t + i as f32 * 0.29) * 0.14;
                }
                let nz = noise(&mut rng);
                let hat = (nz - lp(&mut hp1, nz, 8_000.0)) * 0.18;
                l = kick + sl + hat;
                r = kick + sr - hat;
            }
            _ => {
                // harsh metal: distorted chords + continuous cymbals
                let mut s = 0.0;
                for f in [82.4f32, 123.5, 164.8, 246.9] {
                    s += saw(f * t) * 0.3;
                }
                let gtr = (s * 2.6).tanh() * 0.75;
                let nz = noise(&mut rng);
                let cym = lp(&mut lp2, nz - lp(&mut hp1, nz, 5_000.0), 13_000.0) * 0.85;
                let beat = (t * 4.4).fract();
                let kick =
                    (2.0 * std::f32::consts::PI * 58.0 * t).sin() * (-beat * 14.0).exp() * 0.55;
                let _ = lp(&mut lp3, 0.0, 1_000.0);
                l = gtr + cym + kick;
                r = gtr * 0.92 - cym * 0.8 + kick;
            }
        }
        out[n * 2] = l;
        out[n * 2 + 1] = r;
    }
    let peak = out.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    let scale = 10f32.powf(st.peak_dbfs / 20.0) / peak.max(1e-9);
    for s in out.iter_mut() {
        *s *= scale;
    }
    out
}

fn run_stress(label: &str, strength: f32) {
    println!("\n=== stress {label} (strength {strength:.2}) ===");
    for st in STRESS {
        let data = generate_stress(st);
        let out = settle(&data, strength);
        let before = measure(&render(&data, None, strength));
        let after = measure(&render(&data, Some(&out), strength));
        // De-esser/spatial isolation probe: neutral auto values at
        // Balanced strength vs flat (only dynamic stages differ).
        let mut de = dsp::DeEsser::new(RATE);
        let mut max_gain = 0.0f32;
        let mut gains = Vec::new();
        let de_out: Vec<f32> = data
            .chunks_exact(2) // legacy: Rust 1.77 has no as_chunks
            .flat_map(|pair| {
                let (l, r) = de.process(pair[0], pair[1], analysis::STRENGTH_BALANCED);
                max_gain = max_gain.max(de.gain());
                gains.push(de.gain());
                [l, r]
            })
            .collect();
        let de_measure = measure(&de_out);
        let raw_measure = measure(&data);
        println!(
            "{:<13} deesser-only max-gain {:.3} mean-gain {:.3} hfburst {:.1}->{:.1} rms {:+.1}",
            st.name,
            max_gain,
            gains.iter().sum::<f32>() / gains.len().max(1) as f32,
            raw_measure.hf_burst_db,
            de_measure.hf_burst_db,
            de_measure.rms_dbfs - raw_measure.rms_dbfs
        );
        let neutral = analysis::AutoEqOutput::neutral(out.bands);
        let probe = measure(&render(&data, Some(&neutral), analysis::STRENGTH_BALANCED));
        println!(
            "{:<13} bands {} dyn-probe loud {:+.1} rms {:+.1} hfburst {:.1}->{:.1} side {:.1}->{:.1}",
            st.name,
            fmt_bands(&out.bands),
            probe.loudness_db - before.loudness_db,
            probe.rms_dbfs - before.rms_dbfs,
            before.hf_burst_db,
            probe.hf_burst_db,
            before.side_mid_db,
            probe.side_mid_db,
        );
        println!(
            "{:<13} rel {} gains {} rel-after {} err {:.1}->{:.1} loud {:+.1} rms {:+.1} peak {:.1}->{:.1} crest {:.1}->{:.1} hfburst {:.1}->{:.1} side {:.1}->{:.1} bass {:+.1} wid x{:.2} rev {:.2} makeup {:+.1} soft {:.4}%",
            st.name, fmt_bands(&before.relative_db), fmt_bands(&out.gains),
            fmt_bands(&after.relative_db), before.balance_err_db, after.balance_err_db,
            after.loudness_db - before.loudness_db, after.rms_dbfs - before.rms_dbfs,
            before.peak_dbfs, after.peak_dbfs,
            before.crest_db, after.crest_db, before.hf_burst_db, after.hf_burst_db,
            before.side_mid_db, after.side_mid_db, out.bass_db, out.width_factor,
            out.reverb, out.makeup_db, after.soft_clip_frac * 100.0,
        );
    }
}

fn main() {
    println!("Samava Auto EQ synthetic genre corpus ({SECONDS}s each, {RATE} Hz)");
    // SAMAVA_CORPUS_STRESS_ONLY=1 skips the genre corpus for iteration.
    if std::env::var_os("SAMAVA_CORPUS_STRESS_ONLY").is_none() {
        let corpus: Vec<Vec<f32>> = GENRES.iter().map(generate).collect();
        run_strength("Balanced", analysis::STRENGTH_BALANCED, &corpus);
        run_strength("Strong", analysis::STRENGTH_STRONG, &corpus);
        run_strength("Gentle", analysis::STRENGTH_GENTLE, &corpus);
    }
    run_stress("Balanced", analysis::STRENGTH_BALANCED);
    run_stress("Strong", analysis::STRENGTH_STRONG);
}
