//! Dev tool: verify that Samava's decoder stack can stream a file.
//! Usage: cargo run --example decode_check -- <audio-file>...
use std::fs::File;
use std::io::BufReader;

use rodio::{Decoder, Source};

fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        let result = File::open(&path).map_err(|e| e.to_string()).and_then(|f| {
            let byte_len = f.metadata().map(|m| m.len()).unwrap_or(0);
            let ext = std::path::Path::new(&path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            Decoder::builder()
                .with_data(BufReader::new(f))
                .with_byte_len(byte_len)
                .with_hint(&ext)
                .build()
                .map_err(|e| e.to_string())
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
