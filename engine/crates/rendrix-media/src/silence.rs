//! A silent audio track.
//!
//! A `<video>` file is allowed to have no audio track, but the playback clock comes from the
//! number of frames the sink consumed (see [`crate::player`]), so an element with pictures and no
//! sound still needs a stream to count. [`SilentAudio`] is that stream: zeros for the length of the
//! file, decoded on demand rather than materialized, so a long clip costs nothing to open.

use crate::decode::{AudioDecoder, AudioInfo, DecodeError};

/// Frames handed out per [`AudioDecoder::decode`] call: the same order as an audio packet.
const BATCH: usize = 1024;

pub struct SilentAudio {
    info: AudioInfo,
    /// Frames left from the current position.
    remaining: u64,
    /// Frames per second, so a seek can recompute `remaining`.
    rate: u64,
}

impl SilentAudio {
    /// A silent track of `seconds` (or open-ended when the container states no duration) at
    /// `sample_rate` and `channels`.
    pub fn new(sample_rate: u32, channels: u16, seconds: Option<f64>) -> Self {
        let rate = sample_rate.max(1) as u64;
        let remaining = seconds.map(|s| (s.max(0.0) * rate as f64).round() as u64).unwrap_or(u64::MAX);
        Self {
            info: AudioInfo { sample_rate: rate as u32, channels: channels.max(1), duration: seconds, codec: "silence".into() },
            remaining,
            rate,
        }
    }
}

impl AudioDecoder for SilentAudio {
    fn info(&self) -> AudioInfo {
        self.info.clone()
    }

    fn decode(&mut self, out: &mut Vec<f32>) -> Result<usize, DecodeError> {
        if self.remaining == 0 {
            return Ok(0);
        }
        let frames = self.remaining.min(BATCH as u64) as usize;
        out.resize(frames * self.info.channels as usize, 0.0);
        self.remaining -= frames as u64;
        Ok(frames)
    }

    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError> {
        let Some(duration) = self.info.duration else {
            // Open-ended: keep playing from wherever the seek landed.
            self.remaining = u64::MAX;
            return Ok(());
        };
        let at = seconds.clamp(0.0, duration);
        self.remaining = ((duration - at) * self.rate as f64).round() as u64;
        Ok(())
    }

    fn set_duration(&mut self, seconds: f64) {
        if self.info.duration.is_none() {
            self.info.duration = Some(seconds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_track_covers_its_duration_and_stops() {
        let mut track = SilentAudio::new(8_000, 2, Some(0.25));
        let mut total = 0usize;
        let mut out = Vec::new();
        loop {
            let frames = track.decode(&mut out).expect("decode");
            if frames == 0 {
                break;
            }
            assert!(out.iter().all(|s| *s == 0.0), "silence is zeros");
            assert_eq!(out.len(), frames * 2);
            total += frames;
        }
        assert_eq!(total, 2_000);
        assert_eq!(track.info().duration, Some(0.25));
    }

    #[test]
    fn seeking_a_silent_track_leaves_the_rest_of_its_duration() {
        let mut track = SilentAudio::new(8_000, 1, Some(1.0));
        track.seek(0.75).expect("seek");
        let mut out = Vec::new();
        let mut frames = 0;
        loop {
            let decoded = track.decode(&mut out).expect("decode");
            if decoded == 0 {
                break;
            }
            frames += decoded;
        }
        assert_eq!(frames, 2_000, "a seek to 0.75 s leaves the last 2000 frames");
    }
}
