//! Playback: a decoder feeding a sink, with a position clock driven by the sink's frame count.

use crate::decode::{AudioDecoder, AudioInfo, DecodeError};
use crate::sink::AudioSink;

/// How far ahead of the device we keep decoded audio queued.
const BUFFER_TARGET_SECS: f64 = 0.25;

#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackError {
    /// The resource cannot be played (unknown codec, broken file).
    Unsupported(String),
    /// The resource is fine but no audio output could be opened.
    Output(String),
}

impl std::fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaybackError::Unsupported(m) | PlaybackError::Output(m) => f.write_str(m),
        }
    }
}

impl From<DecodeError> for PlaybackError {
    fn from(e: DecodeError) -> PlaybackError {
        PlaybackError::Unsupported(e.to_string())
    }
}

/// One playing `<audio>`/`<video>` resource.
///
/// The clock is `base_time + (sink.frames_played() - base_played) / sink.rate()`: the sink counts
/// frames the output device has actually consumed, so `position()` is monotonic while playing and
/// lands exactly on the target after a seek, with no timer involved.
pub struct Player {
    decoder: Box<dyn AudioDecoder>,
    sink: Box<dyn AudioSink>,
    info: AudioInfo,
    base_time: f64,
    base_played: u64,
    paused: bool,
    ended: bool,
    /// Playback ran out: nothing is queued and the clock sits at the end until a seek.
    stopped: bool,
    looping: bool,
    volume: f32,
    muted: bool,
    playback_rate: f64,
    /// Decoded tail the sink had no room for; written first on the next pump.
    pending: Vec<f32>,
    scratch: Vec<f32>,
    eof: bool,
    error: Option<String>,
}

impl Player {
    pub fn new(decoder: Box<dyn AudioDecoder>, sink: Box<dyn AudioSink>) -> Player {
        let info = decoder.info();
        Player {
            decoder,
            sink,
            info,
            base_time: 0.0,
            base_played: 0,
            paused: true,
            ended: false,
            stopped: false,
            looping: false,
            volume: 1.0,
            muted: false,
            playback_rate: 1.0,
            pending: Vec::new(),
            scratch: Vec::new(),
            eof: false,
            error: None,
        }
    }

    pub fn playback_rate(&self) -> f64 {
        self.playback_rate
    }

    pub fn set_playback_rate(&mut self, rate: f64) {
        if rate.is_finite() && rate > 0.0 {
            let pos = self.position();
            self.base_time = pos;
            self.base_played = self.sink.frames_played();
            self.playback_rate = rate.clamp(0.125, 8.0);
        }
    }

    pub fn info(&self) -> &AudioInfo {
        &self.info
    }

    pub fn sink(&self) -> &dyn AudioSink {
        self.sink.as_ref()
    }

    /// Media duration in seconds; `None` while unknown (the element reports `NaN`).
    pub fn duration(&self) -> Option<f64> {
        self.info.duration
    }

    /// Media time of the sample the device is playing now.
    pub fn position(&self) -> f64 {
        let raw = if self.paused || self.stopped {
            self.base_time
        } else {
            let rate = self.sink.rate().max(1) as f64;
            self.base_time + (self.sink.frames_played().saturating_sub(self.base_played) as f64 / rate) * self.playback_rate
        };
        match self.info.duration {
            Some(d) if d.is_finite() => raw.min(d.max(0.0)),
            _ => raw.max(0.0),
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { self.volume };
        self.apply_gain();
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.apply_gain();
    }

    fn apply_gain(&self) {
        self.sink.set_gain(if self.muted { 0.0 } else { self.volume });
    }

    /// A failure the element should surface as an `error` event.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn play(&mut self) -> Result<(), PlaybackError> {
        if let Some(e) = self.error.clone() {
            return Err(PlaybackError::Unsupported(e));
        }
        // `play()` on a finished element restarts from the beginning, as the web platform does.
        if self.ended {
            self.seek(0.0)?;
        }
        if !self.paused {
            return Ok(());
        }
        // Frames the device "played" while paused were silence, not our samples: resync the queue
        // baseline so the buffer filled next counts as queued.
        self.sink.flush();
        self.base_played = self.sink.frames_played();
        self.paused = false;
        self.ended = false;
        self.apply_gain();
        self.pump();
        Ok(())
    }

    pub fn pause(&mut self) {
        if self.paused {
            return;
        }
        let pos = self.position();
        self.paused = true;
        self.stopped = false;
        self.base_time = pos;
        self.sink.flush();
        self.pending.clear();
        self.eof = false;
        let _ = self.decoder.seek(pos);
        self.base_played = self.sink.frames_played();
    }

    /// Seek to `seconds` of media time. The next decoded sample is the one playing at that time,
    /// and `position()` reports `seconds` immediately afterwards.
    pub fn seek(&mut self, seconds: f64) -> Result<(), PlaybackError> {
        let target = match self.info.duration {
            Some(d) if d.is_finite() => seconds.max(0.0).min(d.max(0.0)),
            _ => seconds.max(0.0),
        };
        self.decoder.seek(target)?;
        self.sink.flush();
        self.pending.clear();
        self.eof = false;
        self.ended = false;
        self.stopped = false;
        self.base_time = target;
        self.base_played = self.sink.frames_played();
        if !self.paused {
            self.pump();
        }
        Ok(())
    }

    /// Feed the sink, detect end of stream, and restart when looping. Cheap when the buffer is
    /// full; the frame loop calls it every frame while playing.
    pub fn pump(&mut self) {
        if self.paused || self.stopped {
            return;
        }
        if self.error.is_none() {
            if let Some(e) = self.sink.error() {
                self.error = Some(e);
                self.paused = true;
                self.base_time = self.position();
                return;
            }
        }
        let channels = self.info.channels.max(1) as usize;
        let target = (self.sink.rate().max(1) as f64 * BUFFER_TARGET_SECS) as u64;
        let mut rounds = 0;
        while rounds < 64 && !self.eof && self.sink.frames_queued() < target {
            rounds += 1;
            // Flush whatever the sink could not take last time before decoding more.
            while !self.pending.is_empty() {
                let written = self.sink.write(&self.pending);
                if written == 0 {
                    return;
                }
                self.pending.drain(..written * channels);
            }
            self.scratch.clear();
            match self.decoder.decode(&mut self.scratch) {
                Ok(0) => {
                    self.eof = true;
                    let played = self.base_time + self.sink.frames_played().saturating_sub(self.base_played) as f64 / self.sink.rate().max(1) as f64;
                    self.decoder.set_duration(played);
                    if self.info.duration.is_none() {
                        self.info.duration = self.decoder.info().duration.or(Some(played));
                    }
                }
                Ok(_) => {
                    let block = std::mem::take(&mut self.scratch);
                    let written = self.sink.write(&block);
                    if written * channels < block.len() {
                        self.pending.extend_from_slice(&block[written * channels..]);
                        return;
                    }
                }
                // A broken packet stream ends playback rather than spinning the frame loop.
                Err(e) => {
                    self.eof = true;
                    if let DecodeError::Unsupported(m) = e {
                        self.error = Some(m);
                    }
                }
            }
        }
        if self.eof && self.pending.is_empty() && self.sink.frames_queued() == 0 {
            if self.looping {
                let _ = self.seek(0.0);
                if !self.paused {
                    self.pump();
                }
            } else {
                // The web platform keeps `paused` false once playback runs out: only `ended`
                // turns true, and a seek from there keeps playing.
                let end = self.position();
                self.stopped = true;
                self.ended = true;
                self.sink.flush();
                self.base_time = match self.info.duration {
                    Some(d) if d.is_finite() => end.min(d),
                    _ => end,
                };
                self.base_played = self.sink.frames_played();
            }
        }
    }
}
