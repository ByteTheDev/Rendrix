//! Pure-Rust audio decoding behind a small trait.
//!
//! One implementation today ([`SymphoniaDecoder`], backed by symphonia), which covers the
//! container/codec pairs the web ships most often: WAV/FLAC/Vorbis/MP3/AAC-in-MP4. The trait
//! exists so a future codec crate (Opus, an OS-native decoder where one is free) can slot in
//! without touching the element API, the clock or the sink.

use std::fmt;
use std::io::Cursor;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, Packet, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

/// Everything the element API needs from a decoded stream before the first frame is read.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u16,
    /// Media duration in seconds. `None` when the container does not state it (a CBR/VBR MP3
    /// without a Xing/Info header): `HTMLMediaElement.duration` is then `NaN`, as on the web,
    /// until the stream ends.
    pub duration: Option<f64>,
    pub codec: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DecodeError {
    /// The bytes are not a container/codec this build can decode.
    Unsupported(String),
    /// The container/codec is known but the data is broken.
    Malformed(String),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Unsupported(m) => write!(f, "unsupported media: {m}"),
            DecodeError::Malformed(m) => write!(f, "malformed media: {m}"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl From<SymphoniaError> for DecodeError {
    fn from(e: SymphoniaError) -> DecodeError {
        match e {
            SymphoniaError::Unsupported(m) => DecodeError::Unsupported(m.to_string()),
            SymphoniaError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => DecodeError::Malformed("unexpected end of stream".into()),
            other => DecodeError::Malformed(other.to_string()),
        }
    }
}

/// A seekable audio stream, decoded to interleaved `f32` frames in the source's own rate.
pub trait AudioDecoder: Send {
    fn info(&self) -> AudioInfo;

    /// Append up to the next packet's worth of interleaved `f32` samples to `out`.
    /// Returns the number of frames appended; `0` means end of stream.
    fn decode(&mut self, out: &mut Vec<f32>) -> Result<usize, DecodeError>;

    /// Seek to `seconds` into the stream (accurate: the next decoded frame is the one playing at
    /// that media time, or the first frame after it).
    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError>;

    /// Update the duration once it is known (end of stream) so the element can report it.
    fn set_duration(&mut self, _seconds: f64) {}
}

/// Open `bytes` (any symphonia-supported container) as a decoder.
pub fn open(bytes: Vec<u8>) -> Result<Box<dyn AudioDecoder>, DecodeError> {
    SymphoniaDecoder::open(bytes).map(|d| Box::new(d) as Box<dyn AudioDecoder>)
}

pub struct SymphoniaDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    info: AudioInfo,
    time_base: Option<TimeBase>,
    buffer: Option<SampleBuffer<f32>>,
    /// A packet read ahead by `seek` to learn where the seek actually landed.
    pending: Option<Packet>,
    /// Frames to discard from the front of the next decoded audio so a seek lands on the exact
    /// frame asked for (a container can only seek to a packet boundary).
    trim_frames: u64,
}

impl SymphoniaDecoder {
    pub fn open(bytes: Vec<u8>) -> Result<SymphoniaDecoder, DecodeError> {
        let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), MediaSourceStreamOptions::default());
        let probed = symphonia::default::get_probe()
            .format(&Hint::new(), source, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
            .map_err(|e| match e {
                SymphoniaError::Unsupported(m) => DecodeError::Unsupported(m.to_string()),
                other => DecodeError::Malformed(other.to_string()),
            })?;
        let format = probed.format;
        let track = format.default_track().ok_or_else(|| DecodeError::Unsupported("no decodable audio track".into()))?;
        let params = track.codec_params.clone();
        let track_id = track.id;
        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions { verify: false, ..Default::default() })
            .map_err(|e| DecodeError::Unsupported(e.to_string()))?;
        let sample_rate = params.sample_rate.ok_or_else(|| DecodeError::Malformed("stream does not state a sample rate".into()))?;
        let channels = params.channels.map(|c| c.count()).unwrap_or(2) as u16;
        let duration = params.n_frames.map(|n| n as f64 / sample_rate as f64);
        let info = AudioInfo { sample_rate, channels: channels.max(1), duration, codec: format!("{:?}", params.codec).to_ascii_lowercase() };
        Ok(SymphoniaDecoder { format, decoder, track_id, info, time_base: params.time_base, buffer: None, pending: None, trim_frames: 0 })
    }
}

impl AudioDecoder for SymphoniaDecoder {
    fn info(&self) -> AudioInfo {
        self.info.clone()
    }

    fn decode(&mut self, out: &mut Vec<f32>) -> Result<usize, DecodeError> {
        let start_len = out.len();
        let channels = self.info.channels.max(1) as usize;
        loop {
            let packet = match self.pending.take() {
                Some(p) => p,
                None => match self.format.next_packet() {
                    Ok(p) => p,
                    // Clean end of stream, including the truncated-final-packet case.
                    Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(0),
                    Err(SymphoniaError::ResetRequired) => return Ok(0),
                    Err(e) => return Err(e.into()),
                },
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let frames = decoded.frames() as u64;
                    if frames == 0 {
                        continue;
                    }
                    if self.info.sample_rate == 0 {
                        self.info.sample_rate = spec.rate;
                    }
                    // Take the buffer out of `self` so this borrow of `self.decoder` stays disjoint.
                    let mut buffer = self.buffer.take();
                    if buffer.as_ref().is_none_or(|b| b.capacity() < frames as usize) {
                        buffer = Some(SampleBuffer::<f32>::new(frames, spec));
                    }
                    {
                        let b = buffer.as_mut().expect("sample buffer");
                        b.copy_interleaved_ref(decoded);
                        out.extend_from_slice(b.samples());
                    }
                    self.buffer = buffer;
                    if self.trim_frames > 0 {
                        let appended = (out.len() - start_len) / channels;
                        let drop = self.trim_frames.min(appended as u64) as usize;
                        if drop > 0 {
                            out.drain(start_len..start_len + drop * channels);
                            self.trim_frames -= drop as u64;
                        }
                        if out.len() == start_len {
                            continue;
                        }
                    }
                    return Ok((out.len() - start_len) / channels);
                }
                // A corrupt packet mid-file should not end playback: skip it and continue.
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(0),
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), DecodeError> {
        let seconds = seconds.max(0.0);
        let target = SeekTo::Time { time: Time::from(seconds), track_id: Some(self.track_id) };
        self.format.seek(SeekMode::Accurate, target)?;
        self.decoder.reset();
        self.pending = None;
        self.trim_frames = 0;
        // A container seeks to a packet boundary at or before the requested time. Read the packet
        // we landed on to learn its exact timestamp, so the first frame handed to the sink is the
        // frame playing at `seconds` rather than the start of the packet around it.
        let Some(time_base) = self.time_base else { return Ok(()) };
        loop {
            match self.format.next_packet() {
                Ok(p) if p.track_id() != self.track_id => continue,
                Ok(p) => {
                    let landed = time_base.calc_time(p.ts());
                    let landed_secs = landed.seconds as f64 + landed.frac;
                    let rate = self.info.sample_rate.max(1) as f64;
                    let want = (seconds * rate).round() as u64;
                    let have = (landed_secs * rate).round() as u64;
                    self.trim_frames = want.saturating_sub(have);
                    self.pending = Some(p);
                    break;
                }
                Err(_) => break,
            }
        }
        Ok(())
    }

    fn set_duration(&mut self, seconds: f64) {
        if self.info.duration.is_none() {
            self.info.duration = Some(seconds);
        }
    }
}
