//! Video frame decoding behind a trait.
//!
//! No video decoder is compiled into this build yet: [`open`] returns an
//! [`DecodeError::Unsupported`] that names the missing piece, so a `<video>` element still plays
//! its audio track and reports why there are no pictures. The trait and the frame format are
//! fixed here so a decoder drops in without touching the element, the paint path or the pipeline:
//! frames are RGBA8, decoded in presentation order, and the pipeline keeps them ahead of the
//! playback clock.
//!
//! [`generated`] is the deterministic stand-in the tests use — it exercises the whole decode →
//! texture → paint path with frames that carry a known colour per index, so a test can prove that
//! what reached the GPU is the frame the clock asked for.

use crate::decode::DecodeError;

/// What the element needs to know about a video track before the first frame.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    /// Media duration in seconds, when the container states it.
    pub duration: Option<f64>,
    /// Nominal frames per second (used to pace the pipeline, not to drive the clock).
    pub frame_rate: f64,
}

/// One decoded picture, straight RGBA8, with its presentation time.
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    /// Interleaved RGBA8, `width * height * 4` bytes, unpremultiplied.
    pub rgba: Vec<u8>,
    /// Presentation time in seconds from the start of the stream.
    pub pts: f64,
}

/// A sequential video decoder: frames come out in presentation order, one call each.
pub trait VideoDecoder: Send {
    fn info(&self) -> VideoInfo;

    /// Decode the next frame, or `None` at end of stream.
    fn next_frame(&mut self) -> Result<Option<VideoFrame>, DecodeError>;

    /// Restart presentation order at `seconds`. The next `next_frame` returns the frame playing
    /// at (or the first frame after) that time.
    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError>;
}

/// Open `bytes` as a video stream.
///
/// Nothing in this build can decode video yet, which is a decision waiting on the project (see
/// `docs/ROADMAP.md` R6.3): a pure-Rust H.264 path versus a native FFmpeg build. The error string
/// is what a `<video>` element surfaces, so it names the gap rather than pretending to fail on the
/// file.
pub fn open(_bytes: Vec<u8>) -> Result<Box<dyn VideoDecoder>, DecodeError> {
    Err(DecodeError::Unsupported(
        "no video decoder is compiled into this build: <video> plays its audio track only (see ROADMAP R6.3)".into(),
    ))
}

/// A deterministic frame source: `frames` solid-colour pictures at `fps`, cycling a palette.
/// Tests and examples use it to drive the paint path without a video file or a codec.
pub struct GeneratedVideo {
    info: VideoInfo,
    frames: u32,
    index: u32,
    next_pts: f64,
}

/// The palette a [`GeneratedVideo`] cycles through, so a test can tell frame `n` from frame `n+1`.
pub const GENERATED_PALETTE: [[u8; 4]; 4] = [
    [255, 0, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255],
    [255, 255, 0, 255],
];

pub fn generated(width: u32, height: u32, frames: u32, fps: f64) -> Box<dyn VideoDecoder> {
    Box::new(GeneratedVideo {
        info: VideoInfo { width: width.max(1), height: height.max(1), duration: Some(frames as f64 / fps.max(1.0)), frame_rate: fps.max(1.0) },
        frames,
        index: 0,
        next_pts: 0.0,
    })
}

impl VideoDecoder for GeneratedVideo {
    fn info(&self) -> VideoInfo {
        self.info.clone()
    }

    fn next_frame(&mut self) -> Result<Option<VideoFrame>, DecodeError> {
        if self.index >= self.frames {
            return Ok(None);
        }
        let colour = GENERATED_PALETTE[self.index as usize % GENERATED_PALETTE.len()];
        let (w, h) = (self.info.width, self.info.height);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&colour);
        }
        let pts = self.next_pts;
        self.next_pts += 1.0 / self.info.frame_rate;
        self.index += 1;
        Ok(Some(VideoFrame { width: w, height: h, rgba, pts }))
    }

    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError> {
        self.index = ((seconds * self.info.frame_rate).floor() as i64).clamp(0, self.frames as i64) as u32;
        self.next_pts = self.index as f64 / self.info.frame_rate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_source_is_a_usable_video_track() {
        let mut d = generated(4, 2, 3, 10.0);
        assert_eq!(d.info().width, 4);
        assert_eq!(d.info().duration, Some(0.3));
        let first = d.next_frame().expect("frame").expect("some");
        assert_eq!((first.width, first.height), (4, 2));
        assert_eq!(first.rgba.len(), 4 * 2 * 4);
        assert_eq!(&first.rgba[..4], &GENERATED_PALETTE[0]);
        assert_eq!(first.pts, 0.0);
        let second = d.next_frame().expect("frame").expect("some");
        assert_eq!(&second.rgba[..4], &GENERATED_PALETTE[1]);
        assert!((second.pts - 0.1).abs() < 1e-9);
        d.seek(0.2).expect("seek");
        let third = d.next_frame().expect("frame").expect("some");
        assert!((third.pts - 0.2).abs() < 1e-9, "pts {}", third.pts);
        assert_eq!(&third.rgba[..4], &GENERATED_PALETTE[2]);
        assert!(d.next_frame().expect("end").is_none());
    }

    #[test]
    fn there_is_no_video_decoder_in_this_build_yet() {
        let err = match open(vec![0, 0, 0, 0]) {
            Ok(_) => panic!("a decoder appeared without a decision on the dependency"),
            Err(e) => e,
        };
        assert!(matches!(err, DecodeError::Unsupported(_)), "{err:?}");
    }
}
