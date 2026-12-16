//! Video frame decoding behind a trait.
//!
//! H.264 in progressive MP4 is decoded by OpenH264 behind [`open`] where the `h264` feature is on
//! (desktop targets). Everywhere else [`open`] returns an [`DecodeError::Unsupported`] that names
//! the missing piece, so a `<video>` element still plays its audio track and reports why there are
//! no pictures. The trait and the frame format are fixed here so a decoder drops in without
//! touching the element, the paint path or the pipeline: frames are RGBA8, decoded in presentation
//! order, and the pipeline keeps them ahead of the playback clock.
//!
//! [`generated`] is the deterministic stand-in the tests use — it exercises the whole decode →
//! texture → paint path with frames that carry a known colour per index, so a test can prove that
//! what reached the GPU is the frame the clock asked for. [`sample_clip`] goes through the real
//! decoder instead: it encodes a few solid frames into an MP4 at test time.

use crate::decode::DecodeError;

#[cfg(feature = "h264")]
pub use crate::video_h264::H264Mp4Decoder;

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

/// How a container says its picture should be turned for display.
///
/// The names describe the picture's orientation, matching the MP4 track matrix: a phone clip
/// shot in portrait is usually stored landscape with a 90° turn that makes the picture upright.
/// [`to_display`] applies it, so a [`VideoFrame`] handed to the paint path is already upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// No transformation.
    None,
    /// The picture is turned 90° anticlockwise for display: a stored top-left pixel lands at
    /// the bottom-left of the displayed picture.
    Ccw90,
    /// Upside down.
    Deg180,
    /// The picture is turned 90° clockwise for display: a stored top-left pixel lands at the
    /// top-right of the displayed picture.
    Cw90,
}

/// Resample a decoded RGBA picture into its display geometry: square pixels (`dst_w`/`dst_h`
/// already account for a non-square sample aspect ratio) and the container's rotation.
///
/// Bilinear horizontally and vertically; the source is clamped at the edges. With `dst_w`/`dst_h`
/// equal to the coded size and [`Rotation::None`] this is a straight copy, so the ordinary path
/// pays nothing.
pub fn to_display(rgba: &[u8], width: u32, height: u32, dst_w: u32, dst_h: u32, rotation: Rotation) -> Vec<u8> {
    let (sw, sh) = (width as usize, height as usize);
    let (dw, dh) = (dst_w as usize, dst_h as usize);
    if sw == dw && sh == dh && rotation == Rotation::None {
        return rgba.to_vec();
    }
    // Dimensions before the rotation is applied (the SAR-corrected picture).
    let (pw, ph) = match rotation {
        Rotation::None | Rotation::Deg180 => (dw, dh),
        Rotation::Ccw90 | Rotation::Cw90 => (dh, dw),
    };
    let mut out = vec![0u8; dw * dh * 4];
    for dy in 0..dh {
        for dx in 0..dw {
            // Undo the rotation: (px, py) is the pixel in the unrotated picture.
            let (px, py) = match rotation {
                Rotation::None => (dx, dy),
                Rotation::Ccw90 => (pw - 1 - dy, dx),
                Rotation::Deg180 => (pw - 1 - dx, ph - 1 - dy),
                Rotation::Cw90 => (dy, ph - 1 - dx),
            };
            let o = (dy * dw + dx) * 4;
            if sw == pw && sh == ph {
                let i = (py * sw + px) * 4;
                out[o..o + 4].copy_from_slice(&rgba[i..i + 4]);
                continue;
            }
            // Bilinear sample at the pixel centre.
            let sx = ((px as f32 + 0.5) * sw as f32 / pw as f32 - 0.5).max(0.0);
            let sy = ((py as f32 + 0.5) * sh as f32 / ph as f32 - 0.5).max(0.0);
            let (x0, y0) = (sx.floor() as usize, sy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            for c in 0..4 {
                let p00 = rgba[(y0 * sw + x0) * 4 + c] as f32;
                let p10 = rgba[(y0 * sw + x1) * 4 + c] as f32;
                let p01 = rgba[(y1 * sw + x0) * 4 + c] as f32;
                let p11 = rgba[(y1 * sw + x1) * 4 + c] as f32;
                let top = p00 + (p10 - p00) * fx;
                let bottom = p01 + (p11 - p01) * fx;
                out[o + c] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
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
/// With the `h264` feature this decodes H.264 in a progressive MP4 (see [`H264Mp4Decoder`] for the
/// exact scope: no fragments, no VP9/AV1/WebM). Without it the error string is what a `<video>`
/// element surfaces, so it names the gap rather than pretending to fail on the file.
pub fn open(bytes: Vec<u8>) -> Result<Box<dyn VideoDecoder>, DecodeError> {
    #[cfg(feature = "h264")]
    {
        return crate::video_h264::open(bytes);
    }
    #[cfg(not(feature = "h264"))]
    {
        let _ = bytes;
        Err(DecodeError::Unsupported(
            "no video decoder is compiled into this build for this target: <video> plays its audio track only".into(),
        ))
    }
}

/// An MP4 holding `colours` as consecutive frames at `fps`, encoded by OpenH264 when the test asks
/// for it. Tests use it to run a real file through [`open`] without committing a binary fixture.
#[cfg(feature = "h264")]
pub fn sample_clip(width: u32, height: u32, fps: u32, colours: &[[u8; 3]]) -> Vec<u8> {
    crate::mp4_fixture::solid_clip(width, height, fps, colours)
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

    /// Builds without the `h264` feature have no decoder at all, and say so.
    #[cfg(not(feature = "h264"))]
    #[test]
    fn there_is_no_video_decoder_in_this_build_yet() {
        let err = match open(vec![0, 0, 0, 0]) {
            Ok(_) => panic!("a decoder appeared without a decision on the dependency"),
            Err(e) => e,
        };
        assert!(matches!(err, DecodeError::Unsupported(_)), "{err:?}");
    }
}
