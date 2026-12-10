//! H.264-in-MP4 video decoding: `mp4parse` reads the container, OpenH264 decodes the stream.
//!
//! Scope is deliberately narrow, because a browser-grade media stack is not what this engine
//! needs: **progressive** MP4 (`moov` before `mdat`, no fragments), a single H.264 video track,
//! and exactly the boxes an indexed, seekable stream needs (`stsd`/`avcC`, `stts`, `ctts`,
//! `stsc`, `stsz`, `stco`/`co64`, `stss`, `tkhd`). No fMP4, no HLS, no VP9/AV1/WebM, no subtitles.
//!
//! Real files do three things a synthetic clip rarely does, and all three are handled here:
//!
//! * **B-frames.** `ctts` composition offsets make presentation order differ from decode order,
//!   so a picture's time comes from the smallest outstanding presentation time fed to the
//!   decoder (which emits pictures in display order), and `duration` comes from the last
//!   presentation time rather than the last byte in the file.
//! * **Rotation.** `tkhd`'s matrix turns phone-style portrait clips; [`Rotation`] picks the
//!   direction and [`to_display`] turns the picture upright, so the frames painted are what a
//!   player shows and the element's `videoWidth`/`videoHeight` are the displayed size.
//! * **Non-square pixels.** `tkhd`'s width/height are the presentation size, so a `pasp`-style
//!   ratio is recovered from `tkhd.width / coded width` and the picture is resampled to square
//!   pixels.
//!
//! OpenH264 is Cisco's decoder, built from its C source by the `cc` toolchain that already
//! compiles QuickJS and `ring` for every packaging target (BSD-2-Clause, so licensing is
//! unchanged). `mp4parse` is Mozilla's parser, the one Firefox ships (MPL-2.0, not GPL).

use crate::decode::DecodeError;
use crate::video::{to_display, Rotation, VideoDecoder, VideoFrame, VideoInfo};
use mp4parse::{CodecType, SampleEntry, TimeOffsetVersion, Track, TrackType};
use openh264::decoder::{DecodedYUV, Decoder as H264Decoder};
use openh264::decoder::{DecoderConfig, Flush};
use openh264::OpenH264API;
use openh264::formats::YUVSource;
use std::collections::VecDeque;

/// One sample (access unit) of the video track, resolved from the sample tables.
struct Sample {
    offset: u64,
    size: u32,
    /// Presentation time in seconds from the start of the track: decode time from `stts` plus
    /// the `ctts` composition offset. With B-frames this is *not* the file order.
    pts: f64,
    /// Display time of this sample (the gap to the next presentation time).
    dur: f64,
    keyframe: bool,
}

pub struct H264Mp4Decoder {
    data: Vec<u8>,
    samples: Vec<Sample>,
    /// Index of the next sample to hand to the decoder.
    next: usize,
    /// `avcC`'s SPS/PPS as Annex B, prepended to every keyframe so a seek can stand alone.
    config: Vec<u8>,
    /// Bytes per length prefix inside a sample (`lengthSizeMinusOne + 1`).
    length_size: usize,
    decoder: H264Decoder,
    info: VideoInfo,
    /// Coded picture size as decoded (the decoder's own geometry wins once a picture appears).
    coded: (u32, u32),
    /// Display scale from the container: `tkhd` states the presentation size, so a non-square
    /// pixel ratio shows up as `tkhd.width / coded width != 1`.
    scale: (f32, f32),
    rotation: Rotation,
    /// Presentation times of the samples handed to the decoder that have not surfaced as a
    /// picture yet, ascending. The decoder emits pictures in display order, so the smallest
    /// outstanding time belongs to the picture it just released.
    fed: Vec<f64>,
    /// Presentation time of the last picture handed out, and its nominal display time.
    last_pts: f64,
    delta: f64,
    /// After a seek: decoded pictures before this time are produced but not returned.
    discard_before: f64,
    /// Reordered pictures the decoder was still holding when the stream ended.
    tail: VecDeque<VideoFrame>,
    drained: bool,
}

/// Open a progressive MP4 holding one H.264 video track.
pub fn open(data: Vec<u8>) -> Result<Box<dyn VideoDecoder>, DecodeError> {
    let file = &mut std::io::Cursor::new(&data);
    let context = mp4parse::read_mp4(file).map_err(|e| DecodeError::Malformed(format!("not a readable MP4: {e}")))?;
    let Some(track) = context.tracks.iter().find(|t| t.track_type == TrackType::Video) else {
        return Err(DecodeError::Unsupported("the MP4 has no video track".into()));
    };
    let (width, height, config, length_size) = sample_description(track)?;
    let timescale = track.timescale.map(|t| t.0).unwrap_or(0);
    if timescale == 0 {
        return Err(DecodeError::Malformed("the video track states no timescale".into()));
    }
    let samples = sample_index(track, timescale)?;
    if samples.is_empty() {
        return Err(DecodeError::Malformed("the video track has no samples".into()));
    }
    let duration = end_of_stream(&samples);
    let frame_rate = estimate_frame_rate(&samples);
    let coded = (width, height);
    let scale = display_scale(track, coded);
    let rotation = rotation_of(track);
    let (display_w, display_h) = display_dims(coded, scale, rotation);
    let delta = if samples.len() > 1 { 1.0 / frame_rate.max(1.0) } else { 1.0 / 30.0 };
    let decoder = new_decoder()?;
    Ok(Box::new(H264Mp4Decoder {
        data,
        samples,
        next: 0,
        config,
        length_size,
        decoder,
        info: VideoInfo { width: display_w, height: display_h, duration, frame_rate },
        coded,
        scale,
        rotation,
        fed: Vec::new(),
        last_pts: 0.0,
        delta,
        discard_before: 0.0,
        tail: VecDeque::new(),
        drained: false,
    }))
}

/// Presentation size of one picture: coded size × the container's sample-aspect scale, then
/// swapped when the track matrix turns the picture on its side.
fn display_dims(coded: (u32, u32), scale: (f32, f32), rotation: Rotation) -> (u32, u32) {
    let w = (coded.0 as f32 * scale.0).round().clamp(1.0, coded.0.max(1) as f32 * 8.0);
    let h = (coded.1 as f32 * scale.1).round().clamp(1.0, coded.1.max(1) as f32 * 8.0);
    match rotation {
        Rotation::Ccw90 | Rotation::Cw90 => (h as u32, w as u32),
        _ => (w as u32, h as u32),
    }
}

/// `tkhd`'s width/height are the presentation size in 16.16 fixed point, so a non-square pixel
/// ratio shows up as a ratio to the coded size. Muxers that leave them zero or store the coded
/// size are treated as square pixels.
fn display_scale(track: &Track, coded: (u32, u32)) -> (f32, f32) {
    let Some(tkhd) = &track.tkhd else { return (1.0, 1.0) };
    let tw = tkhd.width as f32 / 65536.0;
    let th = tkhd.height as f32 / 65536.0;
    let ratio = |stated: f32, coded: u32| -> f32 {
        if coded == 0 || stated < 1.0 {
            return 1.0;
        }
        let r = stated / coded as f32;
        if (r - 1.0).abs() < 0.005 || !(0.05..=8.0).contains(&r) {
            1.0
        } else {
            r
        }
    };
    (ratio(tw, coded.0), ratio(th, coded.1))
}

/// The track matrix's rotation. The linear part is `[a b; c d]` in 16.16 fixed point: identity
/// is `a=1, c=0`, a phone's portrait turn is `a=0, c=1` (the picture reads 90° anticlockwise),
/// and `a=-1, c=0` is upside down. Mirrored matrices are not representable here and are left
/// untransformed.
fn rotation_of(track: &Track) -> Rotation {
    let Some(tkhd) = &track.tkhd else { return Rotation::None };
    let angle = (tkhd.matrix.c as f64).atan2(tkhd.matrix.a as f64).to_degrees();
    if angle.abs() < 1.0 {
        Rotation::None
    } else if (angle - 90.0).abs() < 1.0 {
        Rotation::Ccw90
    } else if angle.abs() > 179.0 {
        Rotation::Deg180
    } else if (angle + 90.0).abs() < 1.0 {
        Rotation::Cw90
    } else {
        Rotation::None
    }
}

/// An H.264 decoder that holds pictures until their display slot is due.
///
/// OpenH264's decoder wraps `DecodeFrameNoDelay`, and the Rust crate's default flush policy
/// force-flushes a held picture after every decode that produced none. That breaks B-frame
/// reordering (and, on x264 streams, eventually errors the decoder out), so flushing is off and
/// pictures are released in display order; [`H264Mp4Decoder::next_frame`] flushes at end of
/// stream. The crate's own docs recommend exactly this when decoder errors appear.
fn new_decoder() -> Result<H264Decoder, DecodeError> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    H264Decoder::with_api_config(OpenH264API::from_source(), config)
        .map_err(|e| DecodeError::Unsupported(format!("the H.264 decoder could not start: {e}")))
}

/// A decoder picture copied out of the decoder's borrow: coded size and RGBA8 pixels.
fn raw_rgba(yuv: DecodedYUV<'_>) -> ((u32, u32), Vec<u8>) {
    let (w, h) = yuv.dimensions();
    let (w, h) = (w as u32, h as u32);
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    yuv.write_rgba8(&mut rgba);
    ((w, h), rgba)
}

/// Apply the container's display geometry to one decoded picture.
fn displayed(coded: (u32, u32), rgba: Vec<u8>, scale: (f32, f32), rotation: Rotation, pts: f64) -> VideoFrame {
    let (dw, dh) = display_dims(coded, scale, rotation);
    let rgba = to_display(&rgba, coded.0, coded.1, dw, dh, rotation);
    VideoFrame { width: dw, height: dh, rgba, pts }
}

/// Last presentation time plus one picture's display time.
fn end_of_stream(samples: &[Sample]) -> Option<f64> {
    let end = samples.iter().map(|s| s.pts + s.dur).fold(f64::NEG_INFINITY, f64::max);
    (end > 0.0 && end.is_finite()).then_some(end)
}

/// Width, height, Annex B SPS/PPS and NAL length size from the track's `avc1`/`avcC` entry.
fn sample_description(track: &Track) -> Result<(u32, u32, Vec<u8>, usize), DecodeError> {
    let stsd = track.stsd.as_ref().ok_or_else(|| DecodeError::Malformed("the video track has no sample description".into()))?;
    for entry in stsd.descriptions.iter() {
        let SampleEntry::Video(v) = entry else { continue };
        if v.codec_type != CodecType::H264 {
            return Err(DecodeError::Unsupported(format!("unsupported video codec {:?}; this build decodes H.264 in MP4 only", v.codec_type)));
        }
        let mp4parse::VideoCodecSpecific::AVCConfig(avcc) = &v.codec_specific else {
            return Err(DecodeError::Unsupported("the H.264 track has no avcC configuration".into()));
        };
        let (config, length_size) = parse_avcc(avcc)?;
        return Ok((v.width as u32, v.height as u32, config, length_size));
    }
    Err(DecodeError::Unsupported("the video track has no usable sample entry".into()))
}

/// `avcC` payload → Annex B SPS/PPS prefix, plus the sample NAL length-prefix size.
fn parse_avcc(avcc: &[u8]) -> Result<(Vec<u8>, usize), DecodeError> {
    if avcc.len() < 7 {
        return Err(DecodeError::Malformed("avcC is too short".into()));
    }
    let length_size = ((avcc[4] & 0x03) as usize) + 1;
    let sps_count = (avcc[5] & 0x1F) as usize;
    let mut pos = 6;
    let mut config = Vec::new();
    let nals = sps_count + 1; // SPS entries, then the PPS count byte and its entries
    for index in 0..nals {
        if pos + 2 > avcc.len() {
            return Err(DecodeError::Malformed("avcC ends before its parameter sets".into()));
        }
        let count = if index < sps_count {
            1
        } else {
            let pps = avcc[pos] as usize;
            pos += 1;
            pps
        };
        for _ in 0..count {
            if pos + 2 > avcc.len() {
                return Err(DecodeError::Malformed("avcC ends inside a parameter set".into()));
            }
            let len = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
            pos += 2;
            if pos + len > avcc.len() {
                return Err(DecodeError::Malformed("avcC parameter set runs past the box".into()));
            }
            config.extend_from_slice(&[0, 0, 0, 1]);
            config.extend_from_slice(&avcc[pos..pos + len]);
            pos += len;
        }
    }
    Ok((config, length_size))
}

/// Resolve every sample's file offset, size, presentation time and keyframe flag.
fn sample_index(track: &Track, timescale: u64) -> Result<Vec<Sample>, DecodeError> {
    let stts = track.stts.as_ref().ok_or_else(|| DecodeError::Unsupported("the video track has no time-to-sample table".into()))?;
    let stsz = track.stsz.as_ref().ok_or_else(|| DecodeError::Unsupported("the video track has no sample sizes".into()))?;
    let stsc = track.stsc.as_ref().ok_or_else(|| DecodeError::Unsupported("the video track has no sample-to-chunk table".into()))?;
    let stco = track.stco.as_ref().ok_or_else(|| DecodeError::Unsupported("the video track has no chunk offsets".into()))?;

    let total: usize = stts.samples.iter().map(|s| s.sample_count as usize).sum();
    if total == 0 {
        return Ok(Vec::new());
    }
    if stsz.sample_size == 0 && stsz.sample_sizes.len() < total {
        return Err(DecodeError::Malformed("the sample size table is shorter than the sample count".into()));
    }

    // Decode times: each entry covers `sample_count` samples of `sample_delta` ticks.
    let mut dts = Vec::with_capacity(total);
    let mut dur = Vec::with_capacity(total);
    let mut ticks: u64 = 0;
    for entry in stts.samples.iter() {
        for _ in 0..entry.sample_count {
            dts.push(ticks as i64);
            dur.push(entry.sample_delta as f64 / timescale as f64);
            ticks = ticks.saturating_add(entry.sample_delta as u64);
        }
    }
    dts.resize(total, 0);
    dur.resize(total, 1.0 / 30.0);
    // Presentation times: `ctts` reorders B-frames away from decode order. Without it the two
    // orders are the same (a stream of P-frames).
    let mut offsets = vec![0i64; total];
    if let Some(ctts) = track.ctts.as_ref() {
        let mut i = 0usize;
        for entry in ctts.samples.iter() {
            let offset = match entry.time_offset {
                TimeOffsetVersion::Version0(v) => v as i64,
                TimeOffsetVersion::Version1(v) => v as i64,
            };
            for _ in 0..entry.sample_count {
                if i >= total {
                    break;
                }
                offsets[i] = offset;
                i += 1;
            }
            if i >= total {
                break;
            }
        }
    }
    // Presentation starts at the edit list's media time, or, without an edit list, at the
    // earliest composition time. ffmpeg writes `elst` whenever a B-frame stream has an initial
    // composition delay; skipping it makes a 1.2 s clip report 1.4 s and its first picture late
    // by the delay.
    let raw: Vec<i64> = dts.iter().zip(&offsets).map(|(d, o)| d + o).collect();
    let start_ticks = match track.media_time {
        Some(t) => t.0 as i64,
        None => raw.iter().copied().min().unwrap_or(0),
    };
    let pts: Vec<f64> = raw.iter().map(|t| (t - start_ticks).max(0) as f64 / timescale as f64).collect();

    // Chunk → first sample and offsets. `stsc` entries are (first_chunk, samples_per_chunk),
    // 1-based on both sides, and apply until the next entry.
    let mut chunk_offsets = Vec::with_capacity(total);
    let mut sizes = Vec::with_capacity(total);
    let mut sample = 0usize;
    let entries = &stsc.samples;
    for (chunk_index, chunk_offset) in stco.offsets.iter().enumerate() {
        let chunk_number = chunk_index as u32 + 1;
        // The last entry whose first_chunk is at or before this chunk governs it.
        let mut pos = None;
        for (i, entry) in entries.iter().enumerate() {
            if entry.first_chunk <= chunk_number {
                pos = Some(i);
            }
        }
        let Some(pos) = pos else { continue };
        let per_chunk = entries[pos].samples_per_chunk as usize;
        let mut offset = *chunk_offset;
        for _ in 0..per_chunk {
            if sample >= total {
                break;
            }
            let size = if stsz.sample_size != 0 { stsz.sample_size } else { stsz.sample_sizes[sample] };
            chunk_offsets.push(offset);
            sizes.push(size);
            offset += size as u64;
            sample += 1;
        }
        if sample >= total {
            break;
        }
    }
    if sample < total {
        return Err(DecodeError::Malformed("the chunk tables cover fewer samples than the track claims".into()));
    }

    // Keyframes: `stss` lists sync samples (1-based); without it every sample is a sync sample.
    let keyframes: Option<Vec<bool>> = track.stss.as_ref().map(|stss| {
        let mut flags = vec![false; total];
        for number in stss.samples.iter() {
            if let Some(slot) = flags.get_mut(*number as usize - 1) {
                *slot = true;
            }
        }
        flags
    });

    Ok((0..total)
        .map(|i| Sample {
            offset: chunk_offsets[i],
            size: sizes[i],
            pts: pts[i],
            dur: dur[i].max(1e-6),
            keyframe: keyframes.as_ref().is_none_or(|k| k[i]),
        })
        .collect())
}

/// Nominal frame rate from the timestamps (only used to pace the pipeline, never for the clock).
/// B-frames mean file order is decode order, so the span is taken from the presentation times.
fn estimate_frame_rate(samples: &[Sample]) -> f64 {
    if samples.len() < 2 {
        return 30.0;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for s in samples {
        lo = lo.min(s.pts);
        hi = hi.max(s.pts);
    }
    let span = hi - lo;
    if !(span > 0.0) {
        return 30.0;
    }
    ((samples.len() - 1) as f64 / span).clamp(1.0, 240.0)
}

impl H264Mp4Decoder {
    /// Record a presentation time handed to the decoder; pictures surface in display order.
    fn remember(&mut self, pts: f64) {
        let at = self.fed.partition_point(|p| *p < pts);
        self.fed.insert(at, pts);
    }

    /// The presentation time of the picture the decoder just released: the smallest time it has
    /// not accounted for yet. Falls back to one frame after the last picture if the decoder ever
    /// emits more pictures than samples (it does not, but a broken stream must not panic).
    fn take_pts(&mut self) -> f64 {
        if self.fed.is_empty() {
            self.last_pts + self.delta
        } else {
            self.fed.remove(0)
        }
    }

    /// Turn one MP4 sample (length-prefixed NAL units) into an Annex B access unit.
    fn annex_b(&self, sample: &Sample, out: &mut Vec<u8>) -> Result<(), DecodeError> {
        out.clear();
        if sample.keyframe {
            out.extend_from_slice(&self.config);
        }
        let start = sample.offset as usize;
        let end = start.checked_add(sample.size as usize).filter(|e| *e <= self.data.len()).ok_or_else(|| {
            DecodeError::Malformed("a sample points past the end of the file".to_string())
        })?;
        let mut pos = start;
        while pos < end {
            if pos + self.length_size > end {
                return Err(DecodeError::Malformed("a NAL length prefix runs past its sample".into()));
            }
            let mut len = 0usize;
            for i in 0..self.length_size {
                len = (len << 8) | self.data[pos + i] as usize;
            }
            pos += self.length_size;
            if len == 0 || pos + len > end {
                return Err(DecodeError::Malformed("a NAL unit runs past its sample".into()));
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&self.data[pos..pos + len]);
            pos += len;
        }
        Ok(())
    }
}

impl VideoDecoder for H264Mp4Decoder {
    fn info(&self) -> VideoInfo {
        self.info.clone()
    }

    fn next_frame(&mut self) -> Result<Option<VideoFrame>, DecodeError> {
        if let Some(frame) = self.tail.pop_front() {
            return Ok(Some(frame));
        }
        if self.drained {
            return Ok(None);
        }
        let mut annex = Vec::new();
        while self.next < self.samples.len() {
            let index = self.next;
            let sample_pts = self.samples[index].pts;
            self.annex_b(&self.samples[index], &mut annex)?;
            self.next += 1;
            self.remember(sample_pts);
            // Copy the picture out before touching any other field: the decoded buffer borrows
            // the decoder for its lifetime.
            let decoded: Option<((u32, u32), Vec<u8>)> = {
                let picture = self.decoder.decode(&annex).map_err(|e| DecodeError::Malformed(format!("H.264 decode failed: {e}")))?;
                picture.map(raw_rgba)
            };
            let Some((coded, rgba)) = decoded else { continue };
            let pts = self.take_pts();
            self.last_pts = pts;
            // The stream's own geometry is authoritative once a picture has decoded.
            if self.coded != coded {
                self.coded = coded;
                let (dw, dh) = display_dims(self.coded, self.scale, self.rotation);
                self.info.width = dw;
                self.info.height = dh;
            }
            if pts + 1e-9 < self.discard_before {
                continue;
            }
            return Ok(Some(displayed(coded, rgba, self.scale, self.rotation, pts)));
        }
        // End of the sample table: let the decoder release pictures it reordered.
        let flushed: Vec<((u32, u32), Vec<u8>)> = {
            let pictures = self.decoder.flush_remaining().unwrap_or_default();
            pictures.into_iter().map(raw_rgba).collect()
        };
        for (coded, rgba) in flushed {
            let pts = self.take_pts();
            self.last_pts = pts;
            if pts + 1e-9 < self.discard_before {
                continue;
            }
            self.tail.push_back(displayed(coded, rgba, self.scale, self.rotation, pts));
        }
        self.drained = true;
        Ok(self.tail.pop_front())
    }

    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError> {
        // A seekable H.264 stream can only restart at a keyframe, so start at the last one at or
        // before the target and drop pictures until the clock catches up.
        let target = seconds.max(0.0);
        let start = self
            .samples
            .iter()
            .rposition(|s| s.keyframe && s.pts <= target + 1e-9)
            .or_else(|| self.samples.iter().position(|s| s.keyframe))
            .ok_or_else(|| DecodeError::Unsupported("the video track has no keyframe to seek to".into()))?;
        self.decoder = new_decoder()?;
        self.next = start;
        self.discard_before = target;
        self.drained = false;
        self.tail.clear();
        self.fed.clear();
        self.last_pts = self.samples[start].pts - self.delta;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: u32 = 10;
    const RED: [u8; 3] = [220, 32, 32];
    const GREEN: [u8; 3] = [32, 200, 48];
    const BLUE: [u8; 3] = [40, 48, 220];

    fn clip() -> Vec<u8> {
        crate::mp4_fixture::solid_clip(64, 48, FPS, &[RED, GREEN, BLUE])
    }

    fn centre(frame: &VideoFrame) -> [u8; 3] {
        let index = ((frame.height as usize / 2) * frame.width as usize + frame.width as usize / 2) * 4;
        [frame.rgba[index], frame.rgba[index + 1], frame.rgba[index + 2]]
    }

    /// Name the channel a colour is built from, so the assertion survives YUV rounding.
    fn hue(pixel: [u8; 3]) -> &'static str {
        let [r, g, b] = pixel.map(u32::from);
        if r > g + 40 && r > b + 40 {
            "red"
        } else if g > r + 40 && g > b + 40 {
            "green"
        } else if b > r + 40 && b > g + 40 {
            "blue"
        } else {
            "mixed"
        }
    }

    #[test]
    fn the_track_states_its_geometry_and_frame_rate() {
        let decoder = open(clip()).expect("open the clip");
        let info = decoder.info();
        assert_eq!((info.width, info.height), (64, 48));
        assert!((info.frame_rate - FPS as f64).abs() < 0.5, "frame rate was {}", info.frame_rate);
        // Three 10 fps pictures occupy 0..0.3 s: the duration covers the last picture's
        // display time, not just the time it starts at.
        let duration = info.duration.expect("a duration");
        assert!((duration - 0.3).abs() < 1e-6, "duration was {duration}");
    }

    #[test]
    fn every_frame_decodes_in_order_with_its_own_picture() {
        let mut decoder = open(clip()).expect("open the clip");
        let mut frames = Vec::new();
        while let Some(frame) = decoder.next_frame().expect("decode") {
            frames.push(frame);
            assert!(frames.len() < 32, "the decoder never reached the end of the stream");
        }
        assert_eq!(frames.len(), 3);
        assert_eq!(hue(centre(&frames[0])), "red");
        assert_eq!(hue(centre(&frames[1])), "green");
        assert_eq!(hue(centre(&frames[2])), "blue");
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!((frame.width, frame.height), (64, 48));
            assert!((frame.pts - index as f64 / FPS as f64).abs() < 1e-6, "frame {index} had pts {}", frame.pts);
            assert_eq!(frame.rgba.len(), 64 * 48 * 4);
        }
    }

    #[test]
    fn seek_lands_on_the_picture_the_clock_asked_for() {
        let mut decoder = open(clip()).expect("open the clip");
        decoder.next_frame().expect("decode");

        // Forward past the only sync sample: the decoder restarts at frame 0 and rolls forward.
        decoder.seek(0.2).expect("seek");
        let frame = decoder.next_frame().expect("decode").expect("a frame");
        assert!((frame.pts - 0.2).abs() < 1e-6, "seek(0.2) produced pts {}", frame.pts);
        assert_eq!(hue(centre(&frame)), "blue");

        // Backwards to the first frame.
        decoder.seek(0.0).expect("seek");
        let frame = decoder.next_frame().expect("decode").expect("a frame");
        assert_eq!(frame.pts, 0.0);
        assert_eq!(hue(centre(&frame)), "red");

        // Mid-stream: the nearest frame at or before the target.
        decoder.seek(0.1).expect("seek");
        let frame = decoder.next_frame().expect("decode").expect("a frame");
        assert!((frame.pts - 0.1).abs() < 1e-6, "seek(0.1) produced pts {}", frame.pts);
        assert_eq!(hue(centre(&frame)), "green");

        // Past the end still decodes from the last sync sample rather than failing.
        decoder.seek(9.0).expect("seek");
        assert!(decoder.next_frame().expect("decode").is_none());
    }

    // ---- Real files (see tests/assets/README.md for the ffmpeg commands that made them) ----

    /// The three B-frames / rotation / non-square-pixel clips are small committed files because
    /// the test-time encoder (OpenH264) cannot produce any of those three features.
    mod real_files {
        use super::*;

        const RAMP: &[u8] = include_bytes!("../tests/assets/video/ramp_bframes.mp4");
        const ROTATED: &[u8] = include_bytes!("../tests/assets/video/rotated.mp4");
        const ROTATED_270: &[u8] = include_bytes!("../tests/assets/video/rotated270.mp4");
        const ANAMORPHIC: &[u8] = include_bytes!("../tests/assets/video/anamorphic.mp4");

        fn all_frames(bytes: &[u8]) -> Vec<VideoFrame> {
            let mut decoder = open(bytes.to_vec()).expect("open the clip");
            let mut frames = Vec::new();
            while let Some(frame) = decoder.next_frame().expect("decode") {
                frames.push(frame);
                assert!(frames.len() < 64, "the decoder never reached the end of the stream");
            }
            frames
        }

        fn pixel(frame: &VideoFrame, x: u32, y: u32) -> [u8; 3] {
            let i = ((y * frame.width + x) * 4) as usize;
            [frame.rgba[i], frame.rgba[i + 1], frame.rgba[i + 2]]
        }

        fn mean(frame: &VideoFrame) -> f32 {
            frame.rgba.chunks_exact(4).map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0).sum::<f32>()
                / (frame.width * frame.height) as f32
        }

        fn hue_at(frame: &VideoFrame, x: u32, y: u32) -> &'static str {
            hue(pixel(&frame, x, y))
        }

        #[test]
        fn bframes_present_in_display_order_not_file_order() {
            let decoder = open(RAMP.to_vec()).expect("open");
            let info = decoder.info();
            assert_eq!((info.width, info.height), (128, 96));
            let duration = info.duration.expect("duration");
            assert!((duration - 1.2).abs() < 0.02, "duration was {duration}");

            let frames = all_frames(RAMP);
            assert_eq!(frames.len(), 12, "every sample must surface exactly once");
            for (k, frame) in frames.iter().enumerate() {
                let want = k as f64 / 10.0;
                assert!((frame.pts - want).abs() < 1e-3, "frame {k} had pts {}, want {want}", frame.pts);
            }
            // The clip is a luma ramp (luma 20·k, limited range): frame k's mean RGB is
            // 1.164·(20k − 16), clamped at black. A decode-order attribution publishes the
            // pictures out of order and breaks the ramp.
            let means: Vec<f32> = frames.iter().map(mean).collect();
            for (k, got) in means.iter().enumerate() {
                let want = (1.164 * (20.0 * k as f32 - 16.0)).max(0.0);
                assert!((got - want).abs() < 8.0, "frame {k} brightness {got} does not match the ramp ({want}); means {means:?}");
            }
        }

        #[test]
        fn seek_into_a_bframe_clip_lands_on_the_same_picture_as_sequential_playback() {
            let sequential = all_frames(RAMP);
            let mut decoder = open(RAMP.to_vec()).expect("open");
            decoder.seek(0.55).expect("seek");
            let frame = decoder.next_frame().expect("decode").expect("a frame");
            // A seek returns the first picture at or after the target, decoded from the previous
            // sync sample; its pixels must equal what ordinary playback would have shown.
            assert!((frame.pts - 0.6).abs() < 1e-3, "seek(0.55) produced pts {}", frame.pts);
            assert_eq!(frame.rgba, sequential[6].rgba, "seeked picture differs from sequential frame 6");
            let next = decoder.next_frame().expect("decode").expect("a frame");
            assert!((next.pts - 0.7).abs() < 1e-3, "playback after a seek was not monotonic (pts {})", next.pts);
        }

        #[test]
        fn rotation_metadata_turns_the_picture_upright() {
            let decoder = open(ROTATED.to_vec()).expect("open");
            let info = decoder.info();
            assert_eq!((info.width, info.height), (96, 128), "the displayed size is the coded size swapped");
            let frames = all_frames(ROTATED);
            assert_eq!(frames.len(), 6);
            let first = &frames[0];
            assert_eq!((first.width, first.height), (96, 128));
            assert_eq!(hue_at(first, 24, 96), "red", "the stored top-left corner is now bottom-left");
            assert_eq!(hue_at(first, 72, 32), "blue", "the stored bottom-right corner is now top-right");
        }

        #[test]
        fn the_other_rotation_direction_also_matches_a_player() {
            let frames = all_frames(ROTATED_270);
            let first = &frames[0];
            assert_eq!((first.width, first.height), (96, 128));
            assert_eq!(hue_at(first, 72, 32), "red", "a -90° matrix puts the stored top-left at top-right");
            assert_eq!(hue_at(first, 24, 96), "blue");
        }

        #[test]
        fn non_square_pixels_are_stretched_to_the_display_size() {
            let decoder = open(ANAMORPHIC.to_vec()).expect("open");
            let info = decoder.info();
            assert_eq!((info.width, info.height), (256, 96), "a 2:1 sample aspect ratio doubles the display width");
            let frames = all_frames(ANAMORPHIC);
            let first = &frames[0];
            assert_eq!((first.width, first.height), (256, 96));
            assert_eq!(hue_at(first, 32, 48), "red", "the stored left half fills the left half of the display");
            assert_eq!(hue_at(first, 200, 48), "mixed", "the grey right half stays grey (not stretched red)");
        }
    }

    #[test]
    fn something_that_is_not_an_mp4_is_an_error() {
        let error = match open(b"this is not an MP4 file at all".to_vec()) {
            Ok(_) => panic!("garbage must not open"),
            Err(error) => error,
        };
        assert!(matches!(error, DecodeError::Malformed(_)), "got {error:?}");
    }

    #[test]
    fn a_non_h264_track_is_unsupported_rather_than_a_panic() {
        let bytes = crate::mp4_fixture::clip_with_tag(64, 48, FPS, &[RED], b"vp09");
        let error = match open(bytes) {
            Ok(_) => panic!("a VP9 track must not open"),
            Err(error) => error,
        };
        assert!(matches!(error, DecodeError::Unsupported(_) | DecodeError::Malformed(_)), "got {error:?}");
    }

    #[test]
    fn a_truncated_clip_errors_without_hanging() {
        let whole = clip();
        let cut = whole[..whole.len() / 2].to_vec();
        match open(cut) {
            Err(error) => assert!(matches!(error, DecodeError::Malformed(_) | DecodeError::Unsupported(_)), "got {error:?}"),
            Ok(mut decoder) => {
                let mut failure = None;
                for _ in 0..8 {
                    match decoder.next_frame() {
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    }
                }
                let failure = failure.expect("a truncated clip must not decode cleanly");
                assert!(matches!(failure, DecodeError::Malformed(_)), "a truncated clip failed with {failure:?}");
            }
        }
    }
}

