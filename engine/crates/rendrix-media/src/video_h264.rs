//! H.264-in-MP4 video decoding: `mp4parse` reads the container, OpenH264 decodes the stream.
//!
//! Scope is deliberately narrow, because a browser-grade media stack is not what this engine
//! needs: **progressive** MP4 (`moov` before `mdat`, no fragments), a single H.264 video track,
//! and exactly the boxes an indexed, seekable stream needs (`stsd`/`avcC`, `stts`, `stsc`,
//! `stsz`, `stco`/`co64`, `stss`). No fMP4, no HLS, no VP9/AV1/WebM, no subtitles, no B-frame
//! reordering beyond the presentation timestamps the container states.
//!
//! OpenH264 is Cisco's decoder, built from its C source by the `cc` toolchain that already
//! compiles QuickJS and `ring` for every packaging target (BSD-2-Clause, so licensing is
//! unchanged). `mp4parse` is Mozilla's parser, the one Firefox ships (MPL-2.0, not GPL).

use crate::decode::DecodeError;
use crate::video::{VideoDecoder, VideoFrame, VideoInfo};
use mp4parse::{CodecType, SampleEntry, Track, TrackType};
use openh264::decoder::Decoder as H264Decoder;
use openh264::formats::YUVSource;
use std::collections::VecDeque;

/// One sample (access unit) of the video track, resolved from the sample tables.
struct Sample {
    offset: u64,
    size: u32,
    /// Presentation time in seconds from the start of the track.
    pts: f64,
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
    let duration = samples.last().map(|s| s.pts).filter(|d| *d > 0.0);
    let frame_rate = estimate_frame_rate(&samples);
    let decoder = H264Decoder::new().map_err(|e| DecodeError::Unsupported(format!("the H.264 decoder could not start: {e}")))?;
    Ok(Box::new(H264Mp4Decoder {
        data,
        samples,
        next: 0,
        config,
        length_size,
        decoder,
        info: VideoInfo { width, height, duration, frame_rate },
        discard_before: 0.0,
        tail: VecDeque::new(),
        drained: false,
    }))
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

    // Presentation times: each entry covers `sample_count` samples of `sample_delta` ticks.
    let mut pts = Vec::with_capacity(total);
    let mut ticks: u64 = 0;
    for entry in stts.samples.iter() {
        for _ in 0..entry.sample_count {
            pts.push(ticks as f64 / timescale as f64);
            ticks = ticks.saturating_add(entry.sample_delta as u64);
        }
    }
    pts.resize(total, 0.0);

    // Chunk → first sample and offsets. `stsc` entries are (first_chunk, samples_per_chunk),
    // 1-based on both sides, and apply until the next entry.
    let mut offsets = Vec::with_capacity(total);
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
            offsets.push(offset);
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
            offset: offsets[i],
            size: sizes[i],
            pts: pts[i],
            keyframe: keyframes.as_ref().is_none_or(|k| k[i]),
        })
        .collect())
}

/// Nominal frame rate from the timestamps (only used to pace the pipeline, never for the clock).
fn estimate_frame_rate(samples: &[Sample]) -> f64 {
    if samples.len() < 2 {
        return 30.0;
    }
    let span = samples[samples.len() - 1].pts - samples[0].pts;
    if span <= 0.0 {
        return 30.0;
    }
    ((samples.len() - 1) as f64 / span).clamp(1.0, 240.0)
}

impl H264Mp4Decoder {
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
            let (pts, keyframe) = (self.samples[index].pts, self.samples[index].keyframe);
            self.annex_b(&self.samples[index], &mut annex)?;
            self.next += 1;
            let decoded = self.decoder.decode(&annex).map_err(|e| DecodeError::Malformed(format!("H.264 decode failed: {e}")))?;
            let Some(yuv) = decoded else { continue };
            let (w, h) = yuv.dimensions();
            let (w, h) = (w as u32, h as u32);
            let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
            yuv.write_rgba8(&mut rgba);
            let frame = VideoFrame { width: w, height: h, rgba, pts };
            let _ = keyframe;
            if pts + 1e-9 < self.discard_before {
                continue;
            }
            // The stream's own geometry is authoritative once a picture has decoded.
            if self.info.width != w || self.info.height != h {
                self.info.width = w;
                self.info.height = h;
            }
            return Ok(Some(frame));
        }
        // End of the sample table: let the decoder release pictures it reordered.
        if let Ok(frames) = self.decoder.flush_remaining() {
            for yuv in frames {
                let (w, h) = yuv.dimensions();
                let (w, h) = (w as u32, h as u32);
                let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
                yuv.write_rgba8(&mut rgba);
                self.tail.push_back(VideoFrame { width: w, height: h, rgba, pts: self.samples.last().map(|s| s.pts).unwrap_or(0.0) });
            }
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
        self.decoder = H264Decoder::new().map_err(|e| DecodeError::Unsupported(format!("the H.264 decoder could not restart: {e}")))?;
        self.next = start;
        self.discard_before = target;
        self.drained = false;
        self.tail.clear();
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
        let duration = info.duration.expect("a duration");
        assert!((duration - 0.2).abs() < 1e-6, "duration was {duration}");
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

