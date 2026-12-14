//! Dev tool: verify that Samava's decoder stack can stream a file.
//! Usage: cargo run --example decode_check -- <audio-file>...
//!
//! Legacy (Windows 7/8) copy of the main build's decode_check. It
//! exercises the exact decoder the legacy app ships
//! (`src/symphonia_source.rs`, included by path) rather than rodio
//! 0.20's `Decoder`, which cannot play MP4/M4A/MKV/CAF.
#[path = "../src/symphonia_source.rs"]
mod symphonia_source;

use std::fs::File;

use rodio::Source;
use symphonia_source::SymphoniaSource;

fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        let result = File::open(&path).map_err(|e| e.to_string()).and_then(|f| {
            let ext = std::path::Path::new(&path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            SymphoniaSource::new(f, &ext)
        });
        match result {
            Ok(decoder) => {
                let channels = decoder.channels();
                let rate = decoder.sample_rate();
                let duration = decoder.total_duration();
                let samples = decoder.count();
                println!(
                    "{path}: channels={channels} rate={rate} duration={duration:?} samples={samples}"
                );
            }
            Err(e) => {
                failed = true;
                println!("{path}: FAILED {e}");
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}
