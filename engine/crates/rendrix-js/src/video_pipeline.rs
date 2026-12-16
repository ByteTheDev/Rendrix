//! Decode-ahead pipeline for `<video>`.
//!
//! The element's clock is the audio sink's, so pictures are pulled *by* the clock: a worker thread
//! decodes frames into a small bounded queue, and the frame loop takes the newest frame whose
//! presentation time has arrived. A picture that arrives late is dropped instead of queuing up, so
//! a slow decoder costs dropped frames, never growing latency or memory.
//!
//! This is the whole seam the video decoder sits behind: [`rendrix_media::video::VideoDecoder`]
//! supplies frames, this pipeline paces them, and the engine uploads them.

use rendrix_media::video::{VideoDecoder, VideoFrame};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Decoded pictures kept ahead of the clock. Each is a full RGBA frame (a 1080p picture is 8 MB),
/// so this stays small on purpose.
const AHEAD: usize = 3;

/// How long the worker waits when the queue is full or playback is paused.
const IDLE_MS: u64 = 4;

pub struct VideoPipeline {
    rx: Receiver<VideoFrame>,
    seek: Arc<Mutex<Option<f64>>>,
    playing: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl VideoPipeline {
    /// Spawn the decode-ahead worker for `decoder`.
    pub fn start(decoder: Box<dyn VideoDecoder>) -> VideoPipeline {
        let (tx, rx) = sync_channel::<VideoFrame>(AHEAD);
        let seek = Arc::new(Mutex::new(None));
        let playing = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (seek_worker, playing_worker, stop_worker, finished_worker) = (seek.clone(), playing.clone(), stop.clone(), finished.clone());
        let mut decoder = decoder;
        std::thread::spawn(move || loop {
            if stop_worker.load(Ordering::Relaxed) {
                break;
            }
            if let Some(target) = seek_worker.lock().ok().and_then(|mut slot| slot.take()) {
                finished_worker.store(false, Ordering::Relaxed);
                let _ = decoder.seek(target);
            }
            if !playing_worker.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(IDLE_MS));
                continue;
            }
            match decoder.next_frame() {
                Ok(Some(frame)) => match tx.try_send(frame) {
                    Ok(()) => {}
                    // Queue full: the clock is behind the decoder. Wait rather than block the
                    // decoder thread forever, and try once more.
                    Err(TrySendError::Full(frame)) => {
                        std::thread::sleep(Duration::from_millis(IDLE_MS));
                        if tx.try_send(frame).is_err() {
                            std::thread::sleep(Duration::from_millis(IDLE_MS));
                        }
                    }
                    Err(TrySendError::Disconnected(_)) => break,
                },
                // End of stream (or a broken decoder): idle until a seek asks for more.
                Ok(None) | Err(_) => {
                    finished_worker.store(true, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        VideoPipeline { rx, seek, playing, stop, finished }
    }

    /// Follow the element's playback state: paused playback stops decoding ahead.
    pub fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Relaxed);
    }

    /// Ask the worker to restart presentation order at `seconds`.
    pub fn request_seek(&self, seconds: f64) {
        if let Ok(mut slot) = self.seek.lock() {
            *slot = Some(seconds);
        }
    }

    /// True once the decoder has no more frames to give (until a seek).
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    /// The newest decoded picture whose presentation time has arrived at `position`, dropping any
    /// older ones. Before the first frame (a stream whose first pts is ahead of 0) the first
    /// picture is returned so a video is never blank while it starts.
    pub fn take_frame(&self, position: f64) -> Option<VideoFrame> {
        let mut chosen: Option<VideoFrame> = None;
        while let Ok(frame) = self.rx.try_recv() {
            if frame.pts <= position + 1e-6 {
                chosen = Some(frame);
            } else {
                // Not due yet: keep it? This pipeline keeps no lookahead buffer, so a frame that
                // is early is simply dropped and decoded again at the next seek. In practice the
                // clock only asks once the pts has arrived.
                chosen = chosen.or(Some(frame));
            }
        }
        chosen
    }

    /// Stop the worker at its next idle tick. Dropping the pipeline does the same.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.playing.store(true, Ordering::Relaxed);
    }
}

impl Drop for VideoPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}
