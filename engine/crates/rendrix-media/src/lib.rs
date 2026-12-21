//! Rendrix media stack.
//!
//! Three layers, each swappable:
//! - [`decode`]: a pure-Rust [`AudioDecoder`] over symphonia (WAV, FLAC, Vorbis/Ogg, MP3,
//!   AAC-in-MP4, PCM-in-MKV).
//! - [`sink`]: an [`AudioSink`] with a real device backend (`device` feature, cpal) and an
//!   in-memory backend that needs no hardware at all.
//! - [`player`]: glue whose playback clock is the sink's count of frames the device consumed.
//!
//! Nothing here knows about the DOM. `rendrix-js` owns the element state and the events; a sink
//! is created on `play()` so loading metadata never touches audio hardware.

pub mod decode;
pub mod player;
pub mod silence;
pub mod sink;
pub mod subtitles;
pub mod video;
#[cfg(feature = "h264")]
mod video_h264;
pub mod wav;
pub mod waveform;

#[cfg(feature = "h264")]
mod mp4_fixture;

pub use decode::{AudioDecoder, AudioInfo, DecodeError};
pub use player::{PlaybackError, Player};
pub use silence::SilentAudio;
pub use sink::{AudioSink, MemorySink, SinkError};
pub use subtitles::{active_cues, parse_subtitles, SubtitleCue};
pub use video::{VideoDecoder, VideoFrame, VideoInfo};
pub use waveform::{analyze_waveform, probe_and_waveform, WaveformSummary};

#[cfg(feature = "device")]
pub use sink::open_device;

/// Open `bytes` as a decodable audio stream.
pub fn open(bytes: Vec<u8>) -> Result<Box<dyn AudioDecoder>, DecodeError> {
    decode::open(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const RATE: u32 = 8_000;

    fn decode_all(bytes: Vec<u8>) -> Vec<f32> {
        let mut d = open(bytes).expect("decoder");
        let mut out = Vec::new();
        loop {
            let mut block = Vec::new();
            let frames = d.decode(&mut block).expect("decode");
            if frames == 0 {
                break;
            }
            out.extend_from_slice(&block);
        }
        out
    }

    #[test]
    fn wav_metadata_and_frames_come_out_of_the_decoder() {
        let bytes = wav::sine_wav(RATE, 2, 1.0, 440.0);
        let d = open(bytes).expect("decoder");
        let info = d.info();
        assert_eq!(info.sample_rate, RATE);
        assert_eq!(info.channels, 2);
        assert!((info.duration.expect("duration") - 1.0).abs() < 0.001, "{:?}", info.duration);
    }

    #[test]
    fn seeking_lands_on_the_requested_sample() {
        let bytes = wav::sine_wav(RATE, 1, 1.0, 440.0);
        let all = decode_all(bytes.clone());
        let mut d = open(bytes).expect("decoder");
        d.seek(0.333).expect("seek");
        let mut block = Vec::new();
        let frames = d.decode(&mut block).expect("decode");
        assert!(frames > 0);
        // Compare against the same samples decoded from the start: the seek point must be within
        // a couple of frames of `0.333 s` (a linear PCM stream has no priming to trim).
        let centre = (0.333 * RATE as f64) as usize;
        let mut best = (usize::MAX, f64::MAX);
        for lag in 0..64usize {
            for delta in [-1i64, 1] {
                let idx = (centre as i64 + delta * lag as i64).max(0) as usize;
                if idx + 16 >= all.len() {
                    continue;
                }
                let err: f64 = (0..16).map(|i| (all[idx + i] - block[i]) as f64).map(|v| v * v).sum();
                if err < best.1 {
                    best = (lag as usize, err);
                }
            }
        }
        assert!(best.1 < 1e-3, "seeked audio does not match the source at 0.333 s (best err {})", best.1);
        assert!(best.0 <= 2, "seek landed {} frames off", best.0);
    }

    #[test]
    fn the_clock_is_the_sinks_frame_count_not_a_timer() {
        let bytes = wav::sine_wav(RATE, 1, 1.0, 440.0);
        let sink = Arc::new(MemorySink::manual(RATE, 1));
        let mut player = Player::new(open(bytes).expect("decoder"), Box::new(sink.clone()));
        player.play().expect("play");
        assert_eq!(player.position(), 0.0);

        // Playback only advances when the device consumes frames.
        sink.advance(RATE as u64 / 4);
        player.pump();
        assert!((player.position() - 0.25).abs() < 1e-6, "position {}", player.position());
        sink.advance(RATE as u64 / 4);
        player.pump();
        assert!((player.position() - 0.5).abs() < 1e-6, "position {}", player.position());

        // A seek lands exactly on the target and stays monotonic afterwards.
        player.seek(0.75).expect("seek");
        assert!((player.position() - 0.75).abs() < 1e-6, "position {}", player.position());
        sink.advance(RATE as u64 / 8);
        player.pump();
        assert!((player.position() - 0.875).abs() < 1e-6, "position {}", player.position());

        // Pausing freezes the clock even if the device keeps consuming.
        player.pause();
        let paused_at = player.position();
        sink.advance(RATE as u64);
        player.pump();
        assert_eq!(player.position(), paused_at);
        assert!(player.paused());
    }

    #[test]
    fn reaching_the_end_reports_ended_and_looping_restarts() {
        let bytes = wav::sine_wav(RATE, 1, 0.2, 440.0);
        let sink = Arc::new(MemorySink::manual(RATE, 1));
        let mut player = Player::new(open(bytes).expect("decoder"), Box::new(sink.clone()));
        player.play().expect("play");
        for _ in 0..40 {
            sink.advance(RATE as u64 / 20);
            player.pump();
        }
        assert!(player.ended(), "player should have ended");
        // The web platform leaves `paused` false once playback runs out: only `ended` turns
        // true. This assertion used to pin the opposite behaviour.
        assert!(!player.paused(), "a finished element is still not paused");
        assert!((player.position() - 0.2).abs() < 0.01, "position {} at end", player.position());

        // A seek from the end therefore keeps playing and ends again at the new position's end.
        player.seek(0.1).expect("seek from the end");
        assert!(!player.ended(), "seeking clears ended");
        for _ in 0..40 {
            sink.advance(RATE as u64 / 20);
            player.pump();
        }
        assert!(player.ended(), "playback from a seek ends again");
        assert!((player.position() - 0.2).abs() < 0.01, "position {} after replay", player.position());

        player.set_looping(true);
        player.seek(0.1).expect("seek");
        player.play().expect("replay");
        for _ in 0..40 {
            sink.advance(RATE as u64 / 20);
            player.pump();
        }
        assert!(player.position() < 0.2, "looping playback stopped at the end");

        // Replaying after the end rewinds instead of doing nothing.
        player.set_looping(false);
        for _ in 0..40 {
            sink.advance(RATE as u64 / 20);
            player.pump();
        }
        assert!(player.ended());
        player.play().expect("replay");
        assert!(!player.ended());
        assert!(player.position() < 0.05, "play() after ended should rewind, got {}", player.position());
    }

    #[test]
    fn a_sink_that_never_accepts_audio_does_not_hang_or_panic() {
        struct Stuck;
        impl AudioSink for Stuck {
            fn rate(&self) -> u32 {
                RATE
            }
            fn write(&self, _samples: &[f32]) -> usize {
                0
            }
            fn frames_played(&self) -> u64 {
                0
            }
            fn frames_queued(&self) -> u64 {
                0
            }
            fn flush(&self) {}
            fn set_gain(&self, _gain: f32) {}
            fn error(&self) -> Option<String> {
                None
            }
        }
        let bytes = wav::sine_wav(RATE, 1, 1.0, 440.0);
        let mut player = Player::new(open(bytes).expect("decoder"), Box::new(Stuck));
        player.play().expect("play");
        for _ in 0..10 {
            player.pump();
        }
        assert_eq!(player.position(), 0.0);
    }

    #[test]
    fn garbage_bytes_are_an_unsupported_error_not_a_panic() {
        let err = match open(b"not an audio file at all".to_vec()) {
            Ok(_) => panic!("garbage decoded"),
            Err(e) => e,
        };
        assert!(matches!(err, DecodeError::Unsupported(_)), "{err:?}");
    }
}
