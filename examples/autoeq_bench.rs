//! Benchmarks: (1) one Auto EQ analysis update (4096 FFT + band
//! aggregation + all automatic controls) and its CPU load at 10
//! updates/second; (2) the real-time DSP chain cost per frame in
//! flat/bypass, full Auto EQ, and Auto EQ + manual reverb configs.
//! Run: cargo run --release --example autoeq_bench
#![allow(dead_code)] // includes whole modules, uses only parts of them
#[path = "../src/analysis.rs"]
mod analysis;
#[path = "../src/dsp.rs"]
mod dsp;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

fn bench_analysis() {
    let rate = 44_100u32;
    let samples: Vec<f32> = (0..analysis::FFT_LEN)
        .map(|n| {
            let t = n as f32 / rate as f32;
            0.5 * (2.0 * std::f32::consts::PI * 60.0 * t).sin()
                + 0.3 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
                + 0.1 * (2.0 * std::f32::consts::PI * 8000.0 * t).sin()
        })
        .collect();
    let stats = analysis::StereoStats {
        mid_power: 0.09,
        side_power: 0.004,
    };
    let mut analyzer = analysis::AutoEqAnalyzer::new();
    for _ in 0..100 {
        analyzer.process_stereo(&samples, stats, rate, true, analysis::STRENGTH_BALANCED, 0);
    }
    let iterations = 5_000;
    let start = Instant::now();
    let mut out = analysis::AutoEqOutput::neutral([0.0; 5]);
    for _ in 0..iterations {
        out = analyzer.process_stereo(&samples, stats, rate, true, analysis::STRENGTH_BALANCED, 0);
    }
    let elapsed = start.elapsed();
    let per_update_us = elapsed.as_secs_f64() * 1e6 / iterations as f64;
    println!(
        "analysis gains: {:.2?} bass {:.2} dB width x{:.3} reverb {:.3} makeup {:.2} dB",
        out.gains, out.bass_db, out.width_factor, out.reverb, out.makeup_db
    );
    println!("analysis per update: {per_update_us:.1} us");
    println!(
        "analysis at 10 updates/s: {:.3} ms CPU per second ({:.4}% of one core)",
        per_update_us * 10.0 / 1000.0,
        per_update_us * 10.0 / 10_000.0
    );
    // Silent chunks skip the FFT entirely (floor spectrum only).
    let silence = vec![0.0f32; analysis::FFT_LEN];
    let start = Instant::now();
    for _ in 0..iterations {
        out = analyzer.process_stereo(&silence, stats, rate, true, analysis::STRENGTH_BALANCED, 0);
    }
    let silence_us = start.elapsed().as_secs_f64() * 1e6 / iterations as f64;
    println!(
        "analysis silence per update: {silence_us:.2} us (bands {:.0?})",
        out.bands
    );
}

fn bench_chain(label: &str, configure: &dyn Fn(&dsp::Params)) {
    let rate = 44_100u32;
    let seconds = 20usize;
    let frames = rate as usize * seconds;
    let mut data = Vec::with_capacity(frames * 2);
    for n in 0..frames {
        let t = n as f32 / rate as f32;
        let l = 0.5 * (2.0 * std::f32::consts::PI * 60.0 * t).sin()
            + 0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
            + 0.1 * (2.0 * std::f32::consts::PI * 6_000.0 * t).sin();
        let r = 0.5 * (2.0 * std::f32::consts::PI * 60.0 * t).sin()
            + 0.25 * (2.0 * std::f32::consts::PI * 554.0 * t).sin()
            + 0.1 * (2.0 * std::f32::consts::PI * 7_500.0 * t).sin();
        data.push(l);
        data.push(r);
    }
    let params = Arc::new(dsp::Params::default());
    params.set_volume(0.9);
    configure(&params);
    let source = rodio::buffer::SamplesBuffer::new(2, rate, data);
    let fx = dsp::FxSource::with_recycle(source, params, None, None);
    let start = Instant::now();
    let mut sum = 0.0f32;
    let mut count = 0usize;
    for sample in fx {
        sum += sample;
        count += 1;
    }
    let elapsed = start.elapsed().as_secs_f64();
    let rendered_frames = count / 2;
    let ns_per_frame = elapsed * 1e9 / rendered_frames as f64;
    println!(
        "chain {label}: {ns_per_frame:.1} ns/frame, {:.3}% of one core at 44.1 kHz (checksum {sum:.2})",
        ns_per_frame * 44_100.0 / 1e7
    );
}

fn main() {
    bench_analysis();
    bench_chain("flat (EQ bypassed)", &|_| {});
    bench_chain("full Auto EQ + Spatial", &|params: &dsp::Params| {
        params.auto_enabled.store(true, Ordering::Relaxed);
        params.set_auto_strength(analysis::STRENGTH_BALANCED);
        for (i, gain) in [-3.0, -1.5, 0.5, 1.0, 2.0].iter().enumerate() {
            params.set_auto(i, *gain);
        }
        params.set_auto_bass(-1.2);
        params.set_auto_width_factor(1.18);
        params.set_auto_reverb(0.12);
        params.set_auto_makeup(1.5);
    });
    bench_chain("Auto EQ + manual reverb 0.3", &|params: &dsp::Params| {
        params.auto_enabled.store(true, Ordering::Relaxed);
        params.set_auto_strength(analysis::STRENGTH_STRONG);
        for (i, gain) in [-4.0, -2.0, 1.0, 1.5, 3.0].iter().enumerate() {
            params.set_auto(i, *gain);
        }
        params.set_auto_bass(-2.0);
        params.set_auto_width_factor(1.25);
        params.set_auto_reverb(0.15);
        params.set_reverb(0.3);
        params.set_auto_makeup(2.0);
    });
}
