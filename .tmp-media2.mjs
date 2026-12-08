import fs from 'node:fs';

const read = (p) => fs.readFileSync(p, 'utf8').replace(/\r\n/g, '\n');
const p = 'engine/crates/rendrix-js/src/media.rs';
let s = read(p);
let changed = 0;
const sub = (from, to) => {
  if (!s.includes(from)) throw new Error('anchor missing: ' + from.slice(0, 70));
  s = s.replace(from, to);
  changed++;
};

// ---- imports -------------------------------------------------------------------------------
sub(
  `use rendrix_media::{AudioDecoder, AudioSink, MemorySink, Player};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;`,
  `use crate::video_pipeline::VideoPipeline;
use rendrix_media::video::{VideoDecoder, VideoInfo};
use rendrix_media::{AudioDecoder, AudioSink, MemorySink, Player};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;`,
);

// ---- module doc ----------------------------------------------------------------------------
sub(
  `//! No test and no headless run ever opens an audio device: a sink is only created on \`play()\`,`,
  `//! A \`<video>\` also drives its pictures through here: a decode-ahead worker supplies frames
//! (see [\`crate::video_pipeline\`]) and the newest one due at the playback clock is handed to the
//! engine, which uploads it as the element's texture.
//!
//! No test and no headless run ever opens an audio device: a sink is only created on \`play()\`,`,
);

// ---- the loader result ---------------------------------------------------------------------
sub(
  `/// A decoded resource handed back from the loader thread.
struct Loaded {
    node: NodeId,
    token: u32,
    result: Result<Box<dyn AudioDecoder>, (u16, String)>,
}`,
  `/// A decoded resource handed back from the loader thread: the audio track, plus the video track
/// when the container had one and a video decoder could open it.
struct LoadedMedia {
    audio: Box<dyn AudioDecoder>,
    video: Option<Box<dyn VideoDecoder>>,
    video_info: Option<VideoInfo>,
}

struct Loaded {
    node: NodeId,
    token: u32,
    result: Result<LoadedMedia, (u16, String)>,
}

/// Open both tracks of `bytes`. A container with video but no audio would still be a valid media
/// resource, so an audio-open failure only fails the load when there is nothing else to play.
fn open_media(bytes: Vec<u8>) -> Result<LoadedMedia, (u16, String)> {
    let video = rendrix_media::video::open(bytes.clone());
    let (video, video_info) = match video {
        Ok(decoder) => {
            let info = decoder.info();
            (Some(decoder), Some(info))
        }
        Err(_) => (None, None),
    };
    match rendrix_media::open(bytes) {
        Ok(audio) => Ok(LoadedMedia { audio, video, video_info }),
        Err(e) => match video {
            Some(_) => Err((MEDIA_ERR_SRC_NOT_SUPPORTED, format!("{e}: containers with video but no decodable audio track are not supported yet"))),
            None => Err((MEDIA_ERR_DECODE, e.to_string())),
        },
    }
}`,
);

// ---- entry state ---------------------------------------------------------------------------
sub(
  `    /// \`play()\` arrived while the resource was still loading: start when it lands.
    pending_play: bool,
}`,
  `    /// \`play()\` arrived while the resource was still loading: start when it lands.
    pending_play: bool,
    /// The video track, until playback starts (it moves into \`pipeline\`).
    video_decoder: Option<Box<dyn VideoDecoder>>,
    video_info: Option<VideoInfo>,
    /// Decode-ahead worker for the video track, while playing.
    pipeline: Option<VideoPipeline>,
    /// Presentation time of the picture currently shown, so it is uploaded once.
    shown_pts: f64,
}`,
);

sub(
  `            ended: false,
            last_timeupdate: 0.0,
            pending_play: false,
        }`,
  `            ended: false,
            last_timeupdate: 0.0,
            pending_play: false,
            video_decoder: None,
            video_info: None,
            pipeline: None,
            shown_pts: f64::NEG_INFINITY,
        }`,
);

// ---- load paths ----------------------------------------------------------------------------
sub(
  `            let result = match rest.split_once(',') {
                Some((meta, data)) => {
                    let bytes = if meta.ends_with(";base64") { crate::host::base64_decode(data) } else { None };
                    match bytes {
                        Some(b) => rendrix_media::open(b).map_err(|e| (MEDIA_ERR_DECODE, e.to_string())),
                        None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
                    }
                }
                None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
            };`,
  `            let result = match rest.split_once(',') {
                Some((meta, data)) => {
                    let bytes = if meta.ends_with(";base64") { crate::host::base64_decode(data) } else { None };
                    match bytes {
                        Some(b) => open_media(b),
                        None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
                    }
                }
                None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
            };`,
);

sub(
  `            let result = match bytes {
                Some(b) => rendrix_media::open(b).map_err(|e| (MEDIA_ERR_DECODE, e.to_string())),
                None => Err((MEDIA_ERR_NETWORK, format!("asset '{src}' is not in the bundle"))),
            };`,
  `            let result = match bytes {
                Some(b) => open_media(b),
                None => Err((MEDIA_ERR_NETWORK, format!("asset '{src}' is not in the bundle"))),
            };`,
);

// ---- apply_loaded --------------------------------------------------------------------------
sub(
  `            match loaded.result {
                Ok(decoder) => {
                    entry.duration = decoder.info().duration;
                    entry.decoder = Some(decoder);
                    entry.ready_state = HAVE_METADATA;
                    entry.network_state = NETWORK_IDLE;
                    queued.push("loadedmetadata");
                    queued.push("canplay");
                    if entry.duration.is_some_and(|d| d > 0.05) {
                        queued.push("canplaythrough");
                    }
                }`,
  `            match loaded.result {
                Ok(media) => {
                    entry.duration = media.audio.info().duration.or(media.video_info.as_ref().and_then(|v| v.duration));
                    entry.decoder = Some(media.audio);
                    entry.video_decoder = media.video;
                    entry.video_info = media.video_info;
                    entry.ready_state = HAVE_METADATA;
                    entry.network_state = NETWORK_IDLE;
                    queued.push("loadedmetadata");
                    queued.push("canplay");
                    if entry.duration.is_some_and(|d| d > 0.05) {
                        queued.push("canplaythrough");
                    }
                }`,
);

// ---- play: start the pipeline --------------------------------------------------------------
sub(
  `        entry.ended = false;
        entry.ready_state = entry.ready_state.max(HAVE_FUTURE_DATA);
        Ok(Some("play"))`,
  `        entry.ended = false;
        entry.ready_state = entry.ready_state.max(HAVE_FUTURE_DATA);
        // Pictures: start decoding ahead of the clock (a video with no decoder in this build just
        // keeps playing its audio track).
        if entry.pipeline.is_none() {
            if let Some(decoder) = entry.video_decoder.take() {
                entry.shown_pts = f64::NEG_INFINITY;
                entry.pipeline = Some(VideoPipeline::start(decoder));
            }
        }
        if let Some(pipeline) = entry.pipeline.as_ref() {
            pipeline.set_playing(true);
        }
        Ok(Some("play"))`,
);

// ---- pause: stop decoding ahead ------------------------------------------------------------
sub(
  `        let paused = match self.entries.get_mut(&node).and_then(|e| e.player.as_mut()) {
            Some(player) if !player.paused() => {
                player.pause();
                true
            }
            _ => false,
        };`,
  `        let paused = match self.entries.get_mut(&node) {
            Some(entry) => match entry.player.as_mut() {
                Some(player) if !player.paused() => {
                    player.pause();
                    if let Some(pipeline) = entry.pipeline.as_ref() {
                        pipeline.set_playing(false);
                    }
                    true
                }
                _ => false,
            },
            None => false,
        };`,
);

// ---- seek: tell the pipeline ---------------------------------------------------------------
sub(
  `            Some(entry) if entry.player.is_some() => {
                let player = entry.player.as_mut().expect("player exists");
                let _ = player.seek(target);
                entry.last_timeupdate = target;
                entry.ended = false;
                true
            }`,
  `            Some(entry) if entry.player.is_some() => {
                let player = entry.player.as_mut().expect("player exists");
                let _ = player.seek(target);
                entry.last_timeupdate = target;
                entry.ended = false;
                entry.shown_pts = f64::NEG_INFINITY;
                if let Some(pipeline) = entry.pipeline.as_ref() {
                    pipeline.request_seek(target);
                }
                true
            }`,
);

// ---- state: video size ---------------------------------------------------------------------
sub(
  `            entry.error.as_ref().map_or(0.0, |(code, _)| *code as f64),
            entry.network_state as f64,
            0.0,
            0.0,
        ]`,
  `            entry.error.as_ref().map_or(0.0, |(code, _)| *code as f64),
            entry.network_state as f64,
            entry.video_info.as_ref().map_or(0.0, |v| v.width as f64),
            entry.video_info.as_ref().map_or(0.0, |v| v.height as f64),
        ]`,
);

// ---- release: stop the worker, drop the texture --------------------------------------------
sub(
  `    /// Drop everything an element owns (its device stream included).
    pub fn release(&mut self, node: NodeId) {
        self.entries.remove(&node);
    }`,
  `    /// Drop everything an element owns (its device stream and decode thread included).
    pub fn release(&mut self, node: NodeId) {
        if let Some(entry) = self.entries.remove(&node) {
            if let Some(pipeline) = entry.pipeline {
                pipeline.stop();
            }
        }
    }

    /// Test seam (same pattern as the dialog mock): run \`audio\`/\`video\` for this element instead
    /// of decoding \`src\`, so the whole element → pipeline → texture path can be exercised without
    /// a video file or a codec in the build.
    pub fn set_media_mock(&mut self, node: NodeId, audio: Box<dyn AudioDecoder>, video: Option<Box<dyn VideoDecoder>>) {
        self.next_token += 1;
        let token = self.next_token;
        let mut entry = Entry::new("mock:".to_string(), token);
        let info = video.as_ref().map(|v| v.info());
        entry.duration = audio.info().duration;
        entry.decoder = Some(audio);
        entry.video_info = info.clone();
        entry.video_decoder = video;
        entry.ready_state = HAVE_METADATA;
        entry.network_state = NETWORK_IDLE;
        self.entries.insert(node, entry);
        self.queue(node, "loadedmetadata");
        self.queue(node, "canplay");
        let video_width = info.map(|v| v.width);
        let _ = video_width;
    }`,
);

// ---- pump: pull frames ---------------------------------------------------------------------
sub(
  `    /// Once per frame: finish async loads, feed the sinks, detect end of stream.
    pub fn pump(&mut self) {`,
  `    /// Once per frame: finish async loads, feed the sinks, show the due video frame, detect end of
    /// stream. \`engine\` receives each picture the element shows.
    pub fn pump(&mut self, engine: &Rc<RefCell<Engine>>) {`,
);

sub(
  `            let position = player.position();
            if player.ended() {`,
  `            let position = player.position();
            // Pictures: the newest frame whose presentation time has arrived becomes the element's
            // texture. Uploading is the only per-frame work; layout is untouched.
            if let Some(pipeline) = entry.pipeline.as_ref() {
                if let Some(frame) = pipeline.take_frame(position) {
                    if frame.pts != entry.shown_pts {
                        entry.shown_pts = frame.pts;
                        engine.borrow_mut().set_video_frame(*node, frame.width, frame.height, frame.rgba);
                    }
                }
            }
            if player.ended() {`,
);

// ---- network loader returns both tracks ----------------------------------------------------
sub(
  `#[cfg(not(target_arch = "wasm32"))]
fn fetch_and_open(url: &str) -> Result<Box<dyn AudioDecoder>, (u16, String)> {`,
  `#[cfg(not(target_arch = "wasm32"))]
fn fetch_and_open(url: &str) -> Result<LoadedMedia, (u16, String)> {`,
);

sub(
  `    rendrix_media::open(bytes).map_err(|e| (MEDIA_ERR_DECODE, e.to_string()))
}`,
  `    open_media(bytes)
}`,
);

fs.writeFileSync(p, s);
console.log('media.rs patched, replacements: ' + changed);
