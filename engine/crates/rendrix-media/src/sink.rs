//! Audio output behind a trait, so playback works identically with and without hardware.
//!
//! The clock that drives `HTMLMediaElement.currentTime` is the sink's count of frames the
//! device has actually consumed — never a wall clock or a timer. [`MemorySink`] provides that
//! count without hardware: deterministically in tests ([`MemorySink::manual`], advanced by
//! [`MemorySink::advance`]) and at real time in headless runs ([`MemorySink::real_time`]).
//! [`open_device`] is the only path that touches an OS audio device, it exists only when the
//! `device` feature is on, and nothing in the test suite calls it.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Why an audio device could not be opened. Rendered into an `error` event, never a panic.
#[derive(Debug, Clone, PartialEq)]
pub struct SinkError(pub String);

impl std::fmt::Display for SinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub trait AudioSink {
    /// Frames per second of *media time* this sink plays at. `frames_played() / rate()` is
    /// elapsed media time while the stream runs.
    fn rate(&self) -> u32;

    /// Queue interleaved `f32` frames in the decoder's rate/channel layout.
    /// Returns the frames accepted; `0` means the queue is full (call again later).
    fn write(&self, samples: &[f32]) -> usize;

    /// Frames the device has consumed since the stream started. Monotonic.
    fn frames_played(&self) -> u64;

    /// Frames written but not yet consumed.
    fn frames_queued(&self) -> u64;

    /// Drop everything queued (a seek or a pause). Never moves `frames_played` backwards.
    fn flush(&self);

    /// Linear gain applied by the output stage (0.0 = muted).
    fn set_gain(&self, gain: f32);

    /// A device-level failure that happened after the stream started.
    fn error(&self) -> Option<String>;

    /// Move a hardware-free sink's clock forward by `frames`, as if the device had played them.
    /// A real device advances on its own; this is a no-op there.
    fn advance(&self, _frames: u64) {}
}

impl<T: AudioSink + ?Sized> AudioSink for std::sync::Arc<T> {
    fn rate(&self) -> u32 {
        (**self).rate()
    }
    fn write(&self, samples: &[f32]) -> usize {
        (**self).write(samples)
    }
    fn frames_played(&self) -> u64 {
        (**self).frames_played()
    }
    fn frames_queued(&self) -> u64 {
        (**self).frames_queued()
    }
    fn flush(&self) {
        (**self).flush()
    }
    fn set_gain(&self, gain: f32) {
        (**self).set_gain(gain)
    }
    fn error(&self) -> Option<String> {
        (**self).error()
    }
    fn advance(&self, frames: u64) {
        (**self).advance(frames)
    }
}

fn gain_bits(gain: f32) -> u32 {
    gain.clamp(0.0, 1.0).to_bits()
}

#[cfg(feature = "device")]
fn gain_value(bits: &AtomicU32) -> f32 {
    f32::from_bits(bits.load(Ordering::Relaxed))
}

/// Queue accounting shared by both backends. `written` and `played` are absolute and monotonic;
/// `flush` moves the baseline so samples dropped by a seek stop counting as queued (a device that
/// underruns keeps reporting frames played — silence — so the counters alone cannot tell).
#[derive(Default)]
struct QueueCounters {
    written: AtomicU64,
    played: AtomicU64,
    base_written: AtomicU64,
    base_played: AtomicU64,
}

impl QueueCounters {
    fn queued(&self) -> u64 {
        let written = self.written.load(Ordering::SeqCst).saturating_sub(self.base_written.load(Ordering::SeqCst));
        let played = self.played.load(Ordering::SeqCst).saturating_sub(self.base_played.load(Ordering::SeqCst));
        written.saturating_sub(played)
    }
    fn reset_baseline(&self) {
        self.base_written.store(self.written.load(Ordering::SeqCst), Ordering::SeqCst);
        self.base_played.store(self.played.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------------------------
// In-memory sink: the headless and test backend.
// ---------------------------------------------------------------------------------------------

/// How a hardware-free sink advances its frame count.
enum Mode {
    /// Frames advance only when the test says so: a deterministic "device".
    Manual,
    /// Frames advance with real time, clamped to what has been written: a simulated device.
    RealTime(Mutex<RealTime>),
}

struct RealTime {
    origin: Instant,
    base: u64,
    written_at_origin: u64,
}

pub struct MemorySink {
    rate: u32,
    channels: u16,
    capacity_frames: u64,
    counters: QueueCounters,
    gain: AtomicU32,
    mode: Mode,
}

impl MemorySink {
    /// A sink whose frame counter only moves when [`MemorySink::advance`] is called. This is what
    /// tests use: the clock is driven by the "device", deterministically.
    pub fn manual(rate: u32, channels: u16) -> MemorySink {
        MemorySink {
            rate,
            channels: channels.max(1),
            capacity_frames: rate as u64 * 4,
            counters: QueueCounters::default(),
            gain: AtomicU32::new(gain_bits(1.0)),
            mode: Mode::Manual,
        }
    }

    /// A sink that consumes at real time, for headless app runs: playback progresses, sound comes
    /// out nowhere, and no audio device is ever opened.
    pub fn real_time(rate: u32, channels: u16) -> MemorySink {
        MemorySink {
            mode: Mode::RealTime(Mutex::new(RealTime { origin: Instant::now(), base: 0, written_at_origin: 0 })),
            ..MemorySink::manual(rate, channels)
        }
    }

     /// Everything written so far, played or not (test assertions).
    pub fn frames_written(&self) -> u64 {
        self.counters.written.load(Ordering::SeqCst)
    }
}

impl AudioSink for MemorySink {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn write(&self, samples: &[f32]) -> usize {
        let frames = samples.len() / self.channels as usize;
        let room = self.capacity_frames.saturating_sub(self.frames_queued()) as usize;
        let accept = frames.min(room);
        if accept > 0 {
            self.counters.written.fetch_add(accept as u64, Ordering::SeqCst);
        }
        accept
    }

    fn frames_played(&self) -> u64 {
        if let Mode::RealTime(rt) = &self.mode {
            let rt = rt.lock().expect("audio clock");
            let by_time = (rt.origin.elapsed().as_secs_f64() * self.rate as f64) as u64;
            let available = self.counters.written.load(Ordering::SeqCst).saturating_sub(rt.written_at_origin);
            let played = rt.base + by_time.min(available);
            self.counters.played.fetch_max(played, Ordering::SeqCst);
        }
        self.counters.played.load(Ordering::SeqCst)
    }

    fn frames_queued(&self) -> u64 {
        self.counters.queued()
    }

    fn flush(&self) {
        self.counters.reset_baseline();
        if let Mode::RealTime(rt) = &self.mode {
            let played = self.counters.played.load(Ordering::SeqCst);
            if let Ok(mut rt) = rt.lock() {
                rt.origin = Instant::now();
                rt.base = played;
                rt.written_at_origin = self.counters.written.load(Ordering::SeqCst);
            }
        }
    }

    fn set_gain(&self, gain: f32) {
        self.gain.store(gain_bits(gain), Ordering::Relaxed);
    }

    fn error(&self) -> Option<String> {
        None
    }

    /// Simulate the device consuming `frames` more frames. Manual sinks only.
    fn advance(&self, frames: u64) {
        if matches!(self.mode, Mode::Manual) {
            self.counters.played.fetch_add(frames, Ordering::SeqCst);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Device sink (cpal). Only compiled with the `device` feature, so a platform without a backend
// still builds; opening the device is the only hardware touch and its failure is reported.
// ---------------------------------------------------------------------------------------------

#[cfg(feature = "device")]
pub use device::{open_device, DeviceSink};

#[cfg(feature = "device")]
mod device {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use std::collections::VecDeque;
    use std::sync::Arc;

    struct Shared {
        queue: Mutex<VecDeque<f32>>,
        counters: QueueCounters,
        gain: AtomicU32,
        error: Mutex<Option<String>>,
    }

    pub struct DeviceSink {
        rate: u32,
        input_channels: usize,
        /// Dropping the sink drops the stream, which stops the device callback.
        #[allow(dead_code)] // dropping the sink drops the stream and stops the device
        stream: cpal::Stream,
        shared: Arc<Shared>,
    }

    /// Open the default output device. `input_rate`/`input_channels` describe the samples handed
    /// to [`AudioSink::write`]; the sink resamples them to the device's own configuration.
    pub fn open_device(input_rate: u32, input_channels: u16) -> Result<DeviceSink, SinkError> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| SinkError("no audio output device is available".into()))?;
        let supported = device.default_output_config().map_err(|e| SinkError(format!("audio output device configuration is unavailable: {e}")))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let out_rate = config.sample_rate;
        let out_channels = config.channels as usize;
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            counters: QueueCounters::default(),
            gain: AtomicU32::new(gain_bits(1.0)),
            error: Mutex::new(None),
        });
        let in_channels = input_channels.max(1) as usize;
        let build = |resampler: Resampler| {
            let sh = shared.clone();
            match format {
                SampleFormat::F32 => build_stream::<f32>(&device, &config, sh, resampler),
                SampleFormat::I16 => build_stream::<i16>(&device, &config, sh, resampler),
                SampleFormat::U16 => build_stream::<u16>(&device, &config, sh, resampler),
                SampleFormat::I32 => build_stream::<i32>(&device, &config, sh, resampler),
                other => Err(SinkError(format!("audio output sample format {other:?} is not supported yet"))),
            }
        };
        let stream = build(Resampler::new(input_rate.max(1) as f64, out_rate as f64, in_channels, out_channels))?;
        stream.play().map_err(|e| SinkError(format!("audio output device did not start: {e}")))?;
        Ok(DeviceSink { rate: out_rate, input_channels: in_channels, stream, shared })
    }

    fn build_stream<T>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>, mut resampler: Resampler) -> Result<cpal::Stream, SinkError>
    where
        T: SizedSample + FromSample<f32> + Send + 'static,
    {
        let mut scratch = Vec::new();
        let out_channels = resampler.out_channels.max(1);
        let counters = shared.clone();
        let errors = shared.clone();
        device
            .build_output_stream(
                config.clone(),
                move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                    resampler.fill(data, &shared, &mut scratch);
                    counters.counters.played.fetch_add((data.len() / out_channels) as u64, Ordering::SeqCst);
                },
                move |e| {
                    if let Ok(mut slot) = errors.error.lock() {
                        *slot = Some(format!("audio output device error: {e}"));
                    }
                },
                None,
            )
            .map_err(|e| SinkError(format!("audio output device could not be opened: {e}")))
    }

    impl AudioSink for DeviceSink {
        fn rate(&self) -> u32 {
            self.rate
        }

        fn write(&self, samples: &[f32]) -> usize {
            let channels = self.input_channels.max(1);
            let frames = samples.len() / channels;
            let accept = match self.shared.queue.lock() {
                Ok(q) => frames.min(QUEUE_SAMPLES.saturating_sub(q.len()) / channels),
                Err(_) => 0,
            };
            if accept > 0 {
                if let Ok(mut q) = self.shared.queue.lock() {
                    q.extend(samples[..accept * channels].iter().copied());
                    self.shared.counters.written.fetch_add(accept as u64, Ordering::SeqCst);
                }
            }
            accept
        }

        fn frames_played(&self) -> u64 {
            self.shared.counters.played.load(Ordering::SeqCst)
        }

        fn frames_queued(&self) -> u64 {
            self.shared.counters.queued()
        }

        fn flush(&self) {
            if let Ok(mut q) = self.shared.queue.lock() {
                q.clear();
            }
            self.shared.counters.reset_baseline();
        }

        fn set_gain(&self, gain: f32) {
            self.shared.gain.store(gain_bits(gain), Ordering::Relaxed);
        }

        fn error(&self) -> Option<String> {
            self.shared.error.lock().ok().and_then(|e| e.clone())
        }
    }

    /// Interleaved samples queued ahead of the device callback (about 1 s at 48 kHz stereo).
    const QUEUE_SAMPLES: usize = 48_000 * 2 * 2;

    /// Linear-interpolating sample-rate converter with channel mapping, run inside the device
    /// callback. Approximate by design (no anti-aliasing filter); documented in the matrix.
    struct Resampler {
        step: f64,
        in_channels: usize,
        out_channels: usize,
        buf: VecDeque<f32>,
        pos: f64,
    }

    impl Resampler {
        fn new(in_rate: f64, out_rate: f64, in_channels: usize, out_channels: usize) -> Resampler {
            Resampler { step: in_rate / out_rate.max(1.0), in_channels: in_channels.max(1), out_channels: out_channels.max(1), buf: VecDeque::new(), pos: 0.0 }
        }

        fn buf_frames(&self) -> usize {
            self.buf.len() / self.in_channels
        }

        fn fill<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], shared: &Shared, scratch: &mut Vec<f32>) {
            let out_frames = out.len() / self.out_channels;
            let need = ((self.pos + out_frames as f64 * self.step) as usize) + 2;
            // Pull what the callback needs; an underrun just yields silence.
            if let Ok(mut q) = shared.queue.try_lock() {
                let want = need.saturating_sub(self.buf_frames()) * self.in_channels;
                let take = want.min(q.len());
                scratch.clear();
                scratch.extend(q.drain(..take));
                self.buf.extend(scratch.drain(..));
            }
            let gain = gain_value(&shared.gain);
            let frames = self.buf_frames();
            for i in 0..out_frames {
                let t = self.pos + i as f64 * self.step;
                let j = t.floor() as usize;
                let frac = (t - j as f64) as f32;
                for ch in 0..self.out_channels {
                    let src = if self.in_channels == 1 { 0 } else { ch.min(self.in_channels - 1) };
                    let a = if j < frames { self.buf[j * self.in_channels + src] } else { 0.0 };
                    let b = if j + 1 < frames { self.buf[(j + 1) * self.in_channels + src] } else { a };
                    out[i * self.out_channels + ch] = T::from_sample((a + (b - a) * frac) * gain);
                }
            }
            self.pos += out_frames as f64 * self.step;
            let drop = self.pos.floor();
            if drop > 0.0 {
                self.pos -= drop;
                let excess = self.buf.len().saturating_sub(drop as usize * self.in_channels);
                let keep = self.buf.len() - excess;
                let excess = self.buf.len() - keep;
                self.buf.drain(..excess);
            }
        }
    }
}
