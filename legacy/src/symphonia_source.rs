//! Legacy-only streaming decoder: Symphonia directly, as a rodio
//! `Source<Item = i16>`.
//!
//! Why not rodio 0.20's `Decoder` (the main build uses rodio 0.21's
//! `Decoder::builder().with_byte_len(..)`)? rodio 0.20 wraps the
//! reader in a `MediaSource` whose `byte_len()` always returns
//! `None`. The ISOMP4 demuxer (M4A/MP4/AAC/ALAC) and the MKV
//! demuxer (MKV/WebM) require the byte length and return
//! `SeekError(Unseekable)` during initialisation, which rodio 0.20
//! turns into an `unreachable!()` panic — so those formats could
//! never play in the legacy build (the app's `catch_unwind` turned
//! the panic into a "couldn't decode" message). CAF failed the same
//! way with an end-of-stream error.
//!
//! Feeding Symphonia the `File` itself fixes it: Symphonia's
//! `MediaSource for File` reports the real byte length and
//! seekability. This is a small, bounded re-implementation of the
//! packet loop rodio's decoder does (first supported track,
//! gapless trimming, a few decode-error retries, accurate seek),
//! with seek/init errors returned as errors instead of panicking.
//! The direct `symphonia` dependency enables the full codec/format
//! set, so the legacy build now decodes the same formats as the
//! main build: MP1/MP2/MP3, WAV/PCM/ADPCM, FLAC, OGG/Vorbis,
//! AAC/ALAC in MP4/M4A, AIFF/AIFC, CAF, MKV/WebM audio.

use std::fs::File;
use std::time::Duration;

use rodio::source::SeekError;
use rodio::Source;
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// Consecutive decode errors tolerated before giving up on a stream
/// (a corrupt packet must not kill an otherwise playable song).
const MAX_DECODE_RETRIES: usize = 3;

pub struct SymphoniaSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    spec: SignalSpec,
    buffer: SampleBuffer<i16>,
    buffer_offset: usize,
    total_duration: Option<Duration>,
    finished: bool,
}

impl SymphoniaSource {
    /// Probe and start decoding `file`. `extension` is a hint only;
    /// Symphonia probes by content, so a misnamed file still plays.
    pub fn new(file: File, extension: &str) -> Result<Self, String> {
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if !extension.is_empty() {
            hint.with_extension(extension);
        }
        let format_options = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let probed = symphonia::default::get_probe()
            .format(&hint, stream, &format_options, &MetadataOptions::default())
            .map_err(|e| e.to_string())?;
        let format = probed.format;
        // First track with a supported codec (skips e.g. video or
        // cover-art tracks in MKV/MP4 containers).
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "no supported audio track".to_string())?;
        let track_id = track.id;
        let total_duration = track
            .codec_params
            .time_base
            .zip(track.codec_params.n_frames)
            .map(|(base, frames)| {
                let time = base.calc_time(frames);
                Duration::from_secs_f64(time.seconds as f64 + time.frac)
            });
        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| e.to_string())?;
        let mut source = SymphoniaSource {
            format,
            decoder,
            track_id,
            // Replaced by the first decoded packet in refill().
            spec: SignalSpec::new(0, symphonia::core::audio::Channels::FRONT_LEFT),
            buffer: SampleBuffer::new(
                0,
                SignalSpec::new(0, symphonia::core::audio::Channels::FRONT_LEFT),
            ),
            buffer_offset: 0,
            total_duration,
            finished: false,
        };
        // Decode the first packet up front so channels/sample-rate
        // are known before the DSP chain is built, and a file that
        // probes but cannot decode fails here, not mid-song.
        if !source.refill() {
            return Err("no decodable audio packets".to_string());
        }
        Ok(source)
    }

    /// Decode the next packet of our track into `buffer`.
    /// Returns false at end of stream / unrecoverable error.
    fn refill(&mut self) -> bool {
        let mut decode_errors = 0usize;
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                // End of stream (IoError) or a demuxer failure:
                // either way there is nothing more to play.
                Err(_) => {
                    self.finished = true;
                    return false;
                }
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    self.spec = *decoded.spec();
                    let capacity = decoded.capacity() as u64;
                    if (self.buffer.capacity() as u64) < capacity {
                        self.buffer = SampleBuffer::new(capacity, self.spec);
                    }
                    self.buffer.copy_interleaved_ref(decoded);
                    self.buffer_offset = 0;
                    if !self.buffer.samples().is_empty() {
                        return true;
                    }
                    // Vorbis header packets decode to zero samples;
                    // keep going until real audio arrives.
                }
                Err(Error::DecodeError(_)) => {
                    decode_errors += 1;
                    if decode_errors > MAX_DECODE_RETRIES {
                        self.finished = true;
                        return false;
                    }
                }
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                }
                Err(_) => {
                    self.finished = true;
                    return false;
                }
            }
        }
    }
}

impl Iterator for SymphoniaSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        loop {
            if self.buffer_offset < self.buffer.samples().len() {
                let sample = self.buffer.samples()[self.buffer_offset];
                self.buffer_offset += 1;
                return Some(sample);
            }
            if self.finished || !self.refill() {
                return None;
            }
        }
    }
}

impl Source for SymphoniaSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.spec.channels.count() as u16
    }

    fn sample_rate(&self) -> u32 {
        self.spec.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let time = Time::new(pos.as_secs(), pos.subsec_nanos() as f64 / 1e9);
        self.format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| SeekError::Other(Box::new(std::io::Error::other(e.to_string()))))?;
        self.decoder.reset();
        self.finished = false;
        self.buffer_offset = self.buffer.samples().len();
        // Prime the buffer so a seek past the end reports the same
        // end-of-stream the iterator would, and spec stays valid.
        if !self.refill() {
            self.finished = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_fixture(name: &str) -> SymphoniaSource {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        let ext = path.extension().unwrap().to_str().unwrap().to_string();
        SymphoniaSource::new(File::open(&path).expect("fixture"), &ext)
            .unwrap_or_else(|e| panic!("{name} should decode: {e}"))
    }

    #[test]
    fn decodes_m4a_flac_and_mp3_fixtures() {
        // cover.m4a is the regression case: rodio 0.20's Decoder
        // panicked on it (byte_len None -> ISOMP4 seek error).
        for (name, min_samples) in [
            ("cover.m4a", 1_000usize),
            ("cover.flac", 1_000),
            ("tagged.mp3", 10_000),
        ] {
            let source = open_fixture(name);
            assert!(source.channels() >= 1, "{name}");
            assert!(source.sample_rate() > 0, "{name}");
            let samples = source.count();
            assert!(samples >= min_samples, "{name}: {samples} samples");
        }
    }

    #[test]
    fn seek_then_continue_decoding() {
        let mut source = open_fixture("tagged.mp3");
        let _ = source.by_ref().take(1_000).count();
        source
            .try_seek(Duration::from_millis(100))
            .expect("seek within track");
        assert!(source.by_ref().take(1_000).count() > 0);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("samava-symph-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("junk.m4a");
        std::fs::write(&path, b"not audio at all, just junk bytes").expect("junk");
        assert!(SymphoniaSource::new(File::open(&path).unwrap(), "m4a").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
