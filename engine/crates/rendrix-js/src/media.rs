//! `<audio>`/`<video>` element state: loading, decoding, playback and the events a media
//! element fires.
//!
//! The DOM element itself is a thin JavaScript wrapper (see `prelude/dom.js`); everything
//! stateful lives here, keyed by node id, and reaches the element through host ops
//! (`media_state`, `media_play`, …). Loading runs on a worker thread for network URLs and
//! synchronously for bundled assets and `data:` URLs; decoding is [`rendrix_media`]'s.
//!
//! A `<video>` also drives its pictures from here: a decode-ahead worker (see
//! [`crate::video_pipeline`]) supplies frames, and the newest one due at the playback clock is
//! handed to the engine, which uploads it as the element's texture.
//!
//! No test and no headless run ever opens an audio device: a sink is only created on `play()`,
//! and only when the host was put in [`MediaOutput::Device`] mode (the windowed shells do that).
//! Everything else plays into [`MemorySink`], whose frame counter still drives the clock.

use crate::video_pipeline::VideoPipeline;
use rendrix_core::Engine;
use rendrix_dom::NodeId;
use rendrix_media::video::{VideoDecoder, VideoInfo};
use rendrix_media::SilentAudio;
use rendrix_media::{AudioDecoder, AudioSink, MemorySink, Player};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

/// `HTMLMediaElement.readyState` constants.
pub const HAVE_NOTHING: u8 = 0;
pub const HAVE_METADATA: u8 = 1;
pub const HAVE_CURRENT_DATA: u8 = 2;
pub const HAVE_FUTURE_DATA: u8 = 3;
pub const HAVE_ENOUGH_DATA: u8 = 4;

/// `HTMLMediaElement.networkState` constants.
pub const NETWORK_EMPTY: u8 = 0;
pub const NETWORK_IDLE: u8 = 1;
pub const NETWORK_LOADING: u8 = 2;
pub const NETWORK_NO_SOURCE: u8 = 3;

/// `MediaError.code` constants.
pub const MEDIA_ERR_ABORTED: u16 = 1;
pub const MEDIA_ERR_NETWORK: u16 = 2;
pub const MEDIA_ERR_DECODE: u16 = 3;
pub const MEDIA_ERR_SRC_NOT_SUPPORTED: u16 = 4;

/// How far apart `timeupdate` events fire (the web fires them every 15–250 ms).
const TIMEUPDATE_STEP: f64 = 0.25;

/// Where a played media element sends its audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOutput {
    /// Never touch audio hardware (tests, CI, headless runs).
    Silent,
    /// Open the OS output device on `play()`, and report a failure as an `error` event.
    Device,
}

/// The clock a hardware-free sink runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaClock {
    /// Real time: headless app runs behave like the app is playing.
    RealTime,
    /// Only tests move it, frame by frame, through [`MediaRegistry::advance`].
    Manual,
}

/// A decoded resource handed back from the loader: the audio track, plus the video track when the
/// container had one and a video decoder exists in this build.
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

/// Open both tracks of `bytes`.
fn open_media(bytes: Vec<u8>) -> Result<LoadedMedia, (u16, String)> {
    let (video, video_info) = match rendrix_media::video::open(bytes.clone()) {
        Ok(decoder) => {
            let info = decoder.info();
            (Some(decoder), Some(info))
        }
        Err(_) => (None, None),
    };
    match rendrix_media::open(bytes) {
        Ok(audio) => Ok(LoadedMedia { audio, video, video_info }),
        // A video-only file still plays: pictures with no audio track, and a silent stream so the
        // playback clock (the sink's frame count) has something to count.
        Err(_) if video.is_some() => {
            let seconds = video_info.as_ref().and_then(|v| v.duration);
            let audio = SilentAudio::new(48_000, 2, seconds);
            Ok(LoadedMedia { audio: Box::new(audio), video, video_info })
        }
        Err(e) => Err((MEDIA_ERR_DECODE, e.to_string())),
    }
}

struct Entry {
    #[cfg(not(target_arch = "wasm32"))]
    lifetime: crate::lifetime::Lifetime,
    src: String,
    token: u32,
    ready_state: u8,
    network_state: u8,
    duration: Option<f64>,
    error: Option<(u16, String)>,
    /// Set once the resource has been opened; moved into a [`Player`] on first `play()`.
    decoder: Option<Box<dyn AudioDecoder>>,
    player: Option<Player>,
    volume: f32,
    muted: bool,
    looping: bool,
    ended: bool,
    last_timeupdate: f64,
    /// `play()` arrived while the resource was still loading: start when it lands.
    pending_play: bool,
    /// The video track, until playback starts (then it moves into `pipeline`).
    video_decoder: Option<Box<dyn VideoDecoder>>,
    video_info: Option<VideoInfo>,
    /// Decode-ahead worker for the video track, while playing.
    pipeline: Option<VideoPipeline>,
    /// Presentation time of the picture the element currently shows, so it uploads once.
    shown_pts: f64,
}

impl Entry {
    fn new(src: String, token: u32) -> Entry {
        Entry {
            #[cfg(not(target_arch = "wasm32"))]
            lifetime: Default::default(),
            src,
            token,
            ready_state: HAVE_NOTHING,
            network_state: NETWORK_LOADING,
            duration: None,
            error: None,
            decoder: None,
            player: None,
            volume: 1.0,
            muted: false,
            looping: false,
            ended: false,
            last_timeupdate: 0.0,
            pending_play: false,
            video_decoder: None,
            video_info: None,
            pipeline: None,
            shown_pts: f64::NEG_INFINITY,
        }
    }

    fn fail(&mut self, code: u16, message: impl Into<String>) -> &'static str {
        self.error = Some((code, message.into()));
        self.network_state = NETWORK_NO_SOURCE;
        self.ready_state = HAVE_NOTHING;
        self.decoder = None;
        self.player = None;
        "error"
    }
}

pub struct MediaRegistry {
    entries: HashMap<NodeId, Entry>,
    events: VecDeque<(NodeId, &'static str)>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    output: MediaOutput,
    clock: MediaClock,
    next_token: u32,
}

impl Default for MediaRegistry {
    fn default() -> Self {
        MediaRegistry::new()
    }
}

impl MediaRegistry {
    pub fn new() -> MediaRegistry {
        let (tx, rx) = channel();
        MediaRegistry { entries: HashMap::new(), events: VecDeque::new(), tx, rx, output: MediaOutput::Silent, clock: MediaClock::RealTime, next_token: 0 }
    }

    pub fn set_output(&mut self, output: MediaOutput) {
        self.output = output;
    }

    /// Use a manually advanced clock (tests): playback advances only through [`Self::advance`].
    pub fn set_clock(&mut self, clock: MediaClock) {
        self.clock = clock;
    }

    /// The source an element is currently loading or playing, if any.
    pub fn src_of(&self, node: NodeId) -> Option<&str> {
        self.entries.get(&node).map(|e| e.src.as_str())
    }

    /// Move every hardware-free sink's clock forward by `ms` of media time, as if the device
    /// had played it. Tests use this instead of sleeping.
    pub fn advance(&mut self, ms: f64) {
        for entry in self.entries.values_mut() {
            if let Some(player) = entry.player.as_mut() {
                let rate = player.sink().rate().max(1) as f64;
                player.sink().advance((ms / 1000.0 * rate) as u64);
            }
        }
    }

    /// Whether anything is playing: the frame loop uses this to keep ticking.
    pub fn is_active(&self) -> bool {
        !self.events.is_empty() || self.entries.values().any(|e| e.network_state == NETWORK_LOADING || e.player.as_ref().is_some_and(|p| !p.paused()))
    }

    fn queue(&mut self, node: NodeId, event: &'static str) {
        self.events.push_back((node, event));
    }

    /// Take this frame's media events, in the order the elements should fire them.
    pub fn take_events(&mut self) -> Vec<(NodeId, &'static str)> {
        self.events.drain(..).collect()
    }

    /// Point the element at `src` (an empty string unloads it) and start loading.
    pub fn set_src(&mut self, node: NodeId, src: &str, engine: &Rc<RefCell<Engine>>, network_allowed: bool) {
        self.release(node);
        engine.borrow_mut().clear_video_frame(node);
        let src = src.trim();
        if src.is_empty() {
            return;
        }
        self.next_token += 1;
        let token = self.next_token;
        self.entries.insert(node, Entry::new(src.to_string(), token));
        self.queue(node, "loadstart");
        if let Some(rest) = src.strip_prefix("data:") {
            let result = match rest.split_once(',') {
                Some((meta, data)) => {
                    let bytes = if meta.ends_with(";base64") { crate::host::base64_decode(data) } else { None };
                    match bytes {
                        Some(b) => open_media(b),
                        None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
                    }
                }
                None => Err((MEDIA_ERR_DECODE, "invalid data: URL".to_string())),
            };
            self.apply_loaded(Loaded { node, token, result });
            return;
        }
        if !src.contains("://") {
            // Relative URL → bundled asset.
            let bytes = engine.borrow().read_asset(src);
            let result = match bytes {
                Some(b) => open_media(b),
                None => Err((MEDIA_ERR_NETWORK, format!("asset '{src}' is not in the bundle"))),
            };
            self.apply_loaded(Loaded { node, token, result });
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.apply_loaded(Loaded { node, token, result: Err((MEDIA_ERR_SRC_NOT_SUPPORTED, "loading media over the network is not supported on the web target yet".into())) });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !network_allowed {
                self.apply_loaded(Loaded { node, token, result: Err((MEDIA_ERR_SRC_NOT_SUPPORTED, "network access is not permitted for this app (add \"network\": true to \"permissions\" in rendrix.json)".into())) });
                return;
            }
            let (url, tx) = (src.to_string(), self.tx.clone());
            let lifetime = self.entries[&node].lifetime.token();
            std::thread::spawn(move || {
                if lifetime.cancelled() { return; }
                let result = fetch_and_open(&url, &lifetime);
                let _ = tx.send(Loaded { node, token, result });
            });
        }
    }

    fn apply_loaded(&mut self, loaded: Loaded) {
        let node = loaded.node;
        let mut queued: Vec<&'static str> = Vec::new();
        {
            let Some(entry) = self.entries.get_mut(&node) else { return };
            // A newer `src` superseded this load: its events must not land on the element.
            if entry.token != loaded.token {
                return;
            }
            match loaded.result {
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
                }
                Err((code, message)) => {
                    entry.pending_play = false;
                    queued.push(entry.fail(code, message));
                }
            }
        }
        for event in queued {
            self.queue(node, event);
        }
    }

    /// Test seam (the same shape as the dialog mock): run `audio`/`video` for this element instead
    /// of decoding `src`, so the element → pipeline → texture path is exercised without a video
    /// file or a video codec in the build.
    pub fn set_media_mock(&mut self, node: NodeId, audio: Box<dyn AudioDecoder>, video: Option<Box<dyn VideoDecoder>>) {
        self.next_token += 1;
        let token = self.next_token;
        let mut entry = Entry::new("mock:".to_string(), token);
        entry.duration = audio.info().duration;
        entry.decoder = Some(audio);
        entry.video_info = video.as_ref().map(|v| v.info());
        entry.video_decoder = video;
        entry.ready_state = HAVE_METADATA;
        entry.network_state = NETWORK_IDLE;
        self.entries.insert(node, entry);
        self.queue(node, "loadedmetadata");
        self.queue(node, "canplay");
    }

    /// Start or resume playback. Errors come back as the DOMException name plus a message, which
    /// `HTMLMediaElement.play()` rejects its promise with.
    pub fn play(&mut self, node: NodeId) -> Result<(), (String, String)> {
        match self.play_inner(node) {
            Ok(event) => {
                if let Some(event) = event {
                    self.queue(node, event);
                }
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn play_inner(&mut self, node: NodeId) -> Result<Option<&'static str>, (String, String)> {
        let Some(entry) = self.entries.get_mut(&node) else {
            return Err(("NotSupportedError".into(), "the media element has no source".into()));
        };
        if entry.src.is_empty() {
            return Err(("NotSupportedError".into(), "the media element has no source".into()));
        }
        if let Some((_, message)) = &entry.error {
            return Err(("NotSupportedError".into(), message.clone()));
        }
        if entry.player.is_none() {
            let Some(decoder) = entry.decoder.take() else {
                // Still fetching the resource: start when it lands, which is when the web settles
                // the play() promise too.
                if entry.network_state == NETWORK_LOADING {
                    entry.pending_play = true;
                    return Ok(Some("play"));
                }
                return Err(("NotSupportedError".into(), "the media resource is not loaded yet".into()));
            };
            let info = decoder.info();
            let sink = match self.output {
                MediaOutput::Silent => match self.clock {
                    MediaClock::RealTime => Box::new(MemorySink::real_time(info.sample_rate, info.channels)) as Box<dyn AudioSink>,
                    MediaClock::Manual => Box::new(MemorySink::manual(info.sample_rate, info.channels)) as Box<dyn AudioSink>,
                },
                MediaOutput::Device => match open_output(info.sample_rate, info.channels) {
                    Ok(sink) => sink,
                    Err(message) => {
                        entry.error = Some((MEDIA_ERR_SRC_NOT_SUPPORTED, message.clone()));
                        return Err(("NotSupportedError".into(), message));
                    }
                },
            };
            let mut player = Player::new(decoder, sink);
            player.set_volume(entry.volume);
            player.set_muted(entry.muted);
            player.set_looping(entry.looping);
            entry.player = Some(player);
        }
        let volume = entry.volume;
        let muted = entry.muted;
        let looping = entry.looping;
        let player = entry.player.as_mut().expect("player was just created");
        player.set_volume(volume);
        player.set_muted(muted);
        player.set_looping(looping);
        if let Err(e) = player.play() {
            let message = e.to_string();
            entry.error = Some((MEDIA_ERR_DECODE, message.clone()));
            return Err(("NotSupportedError".into(), message));
        }
        entry.ended = false;
        entry.ready_state = entry.ready_state.max(HAVE_FUTURE_DATA);
        // Pictures: start decoding ahead of the clock. An element with no video track (or no video
        // decoder in this build) simply plays its audio.
        if entry.pipeline.is_none() {
            if let Some(decoder) = entry.video_decoder.take() {
                entry.shown_pts = f64::NEG_INFINITY;
                entry.pipeline = Some(VideoPipeline::start(decoder));
            }
        }
        if let Some(pipeline) = entry.pipeline.as_ref() {
            pipeline.set_playing(true);
        }
        Ok(Some("play"))
    }

    pub fn pause(&mut self, node: NodeId) {
        let paused = match self.entries.get_mut(&node) {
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
        };
        if paused {
            self.queue(node, "pause");
        }
    }

    pub fn set_property(&mut self, node: NodeId, name: &str, value: f64) {
        let Some(entry) = self.entries.get_mut(&node) else { return };
        match name {
            "volume" => {
                if value.is_finite() {
                    entry.volume = value.clamp(0.0, 1.0) as f32;
                }
                let volume = entry.volume;
                if let Some(player) = entry.player.as_mut() {
                    player.set_volume(volume);
                }
            }
            "muted" => {
                entry.muted = value != 0.0;
                let muted = entry.muted;
                if let Some(player) = entry.player.as_mut() {
                    player.set_muted(muted);
                }
            }
            "loop" => {
                entry.looping = value != 0.0;
                let looping = entry.looping;
                if let Some(player) = entry.player.as_mut() {
                    player.set_looping(looping);
                }
            }
            _ => {}
        }
    }

    /// Seek to `seconds`; fires `seeking` then `seeked`, as the web does.
    pub fn seek(&mut self, node: NodeId, seconds: f64) {
        let target = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        let seeked = match self.entries.get_mut(&node) {
            Some(entry) if entry.player.is_some() => {
                let player = entry.player.as_mut().expect("player exists");
                let _ = player.seek(target);
                entry.last_timeupdate = target;
                entry.ended = false;
                entry.shown_pts = f64::NEG_INFINITY;
                if let Some(pipeline) = entry.pipeline.as_ref() {
                    pipeline.request_seek(target);
                }
                true
            }
            Some(entry) => {
                // Before playback a seek only moves the start point.
                entry.last_timeupdate = target;
                false
            }
            None => false,
        };
        if seeked {
            self.queue(node, "seeking");
            self.queue(node, "seeked");
            self.queue(node, "timeupdate");
        }
    }

    /// The state the element's getters read: `[currentTime, duration, readyState, paused(0/1),
    /// ended(0/1), volume, muted(0/1), loop(0/1), errorCode, networkState, videoWidth, videoHeight]`.
    pub fn state(&self, node: NodeId) -> [f64; 12] {
        let Some(entry) = self.entries.get(&node) else {
            return [0.0, f64::NAN, HAVE_NOTHING as f64, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, NETWORK_EMPTY as f64, 0.0, 0.0];
        };
        let position = entry.player.as_ref().map(|p| p.position()).unwrap_or(0.0);
        let paused = entry.player.as_ref().is_none_or(|p| p.paused());
        let ended = entry.player.as_ref().is_some_and(|p| p.ended()) || entry.ended;
        let duration = entry.duration.or_else(|| entry.player.as_ref().and_then(|p| p.duration())).unwrap_or(f64::NAN);
        [
            position,
            duration,
            entry.ready_state as f64,
            if paused { 1.0 } else { 0.0 },
            if ended { 1.0 } else { 0.0 },
            entry.volume as f64,
            if entry.muted { 1.0 } else { 0.0 },
            if entry.looping { 1.0 } else { 0.0 },
            entry.error.as_ref().map_or(0.0, |(code, _)| *code as f64),
            entry.network_state as f64,
            entry.video_info.as_ref().map_or(0.0, |v| v.width as f64),
            entry.video_info.as_ref().map_or(0.0, |v| v.height as f64),
        ]
    }

    /// The failure message behind a non-zero `MediaError.code`.
    pub fn error_message(&self, node: NodeId) -> Option<String> {
        self.entries.get(&node).and_then(|e| e.error.as_ref().map(|(_, m)| m.clone()))
    }

    /// Drop everything an element owns (its device stream and decode thread included).
    pub fn release(&mut self, node: NodeId) {
        if let Some(entry) = self.entries.remove(&node) {
            self.events.retain(|(id, _)| *id != node);
            if let Some(pipeline) = entry.pipeline {
                pipeline.stop();
            }
        }
    }

    /// Once per frame: finish async loads, feed the sinks, show the due video frame, detect end of
    /// stream. `engine` receives each picture the element shows.
    pub fn pump(&mut self, engine: &Rc<RefCell<Engine>>) {
        while let Ok(loaded) = self.rx.try_recv() {
            self.apply_loaded(loaded);
        }
        // A `play()` that waited for the load starts as soon as the resource is decodable.
        let ready: Vec<NodeId> = self
            .entries
            .iter()
            .filter(|(_, e)| e.pending_play && e.player.is_none() && e.decoder.is_some())
            .map(|(node, _)| *node)
            .collect();
        for node in ready {
            if let Some(entry) = self.entries.get_mut(&node) {
                entry.pending_play = false;
            }
            let _ = self.play(node);
        }
        let mut events: Vec<(NodeId, &'static str)> = Vec::new();
        for (node, entry) in self.entries.iter_mut() {
            let Some(player) = entry.player.as_mut() else { continue };
            player.pump();
            if let Some(message) = player.error().map(|m| m.to_string()) {
                entry.error = Some((MEDIA_ERR_DECODE, message));
                entry.player = None;
                events.push((*node, "error"));
                continue;
            }
            let position = player.position();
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
            if player.ended() {
                if !entry.ended {
                    entry.ended = true;
                    entry.ready_state = HAVE_CURRENT_DATA;
                    events.push((*node, "ended"));
                }
                continue;
            }
            if player.paused() {
                continue;
            }
            entry.ready_state = entry.ready_state.max(HAVE_ENOUGH_DATA);
            if position - entry.last_timeupdate >= TIMEUPDATE_STEP || position < entry.last_timeupdate {
                entry.last_timeupdate = position;
                events.push((*node, "timeupdate"));
            }
        }
        self.events.extend(events);
    }
}

/// Open the OS audio device when this platform has a backend for it. Balanced with the
/// target-gated `device` feature in Cargo.toml: elsewhere playback reports an actionable
/// `error` event instead of failing to build.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn open_output(rate: u32, channels: u16) -> Result<Box<dyn AudioSink>, String> {
    rendrix_media::open_device(rate, channels).map(|s| Box::new(s) as Box<dyn AudioSink>).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn open_output(rate: u32, channels: u16) -> Result<Box<dyn AudioSink>, String> {
    let _ = (rate, channels);
    Err("this platform has no audio output backend yet; playback stays silent".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_and_open(url: &str, lifetime: &crate::lifetime::Token) -> Result<LoadedMedia, (u16, String)> {
    let response = ureq::get(url).timeout(Duration::from_secs(30)).call();
    let reader = match response {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err((MEDIA_ERR_NETWORK, e.to_string())),
    };
    let status = reader.status();
    if status >= 400 {
        return Err((MEDIA_ERR_NETWORK, format!("HTTP {status} while loading the media resource")));
    }
    let mut bytes = Vec::new();
    use std::io::Read;
    if let Err(e) = lifetime.reader(reader.into_reader()).take(256 * 1024 * 1024).read_to_end(&mut bytes) {
        return Err((MEDIA_ERR_NETWORK, e.to_string()));
    }
    open_media(bytes)
}
