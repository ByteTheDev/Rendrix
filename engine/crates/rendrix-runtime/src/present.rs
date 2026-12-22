//! Getting frames onto the screen.
//!
//! A [`Presenter`] owns a window's renderer and swapchain. On Windows and Linux it runs them on a
//! thread of their own: the page's thread hands over a [`Frame`], a snapshot that shares the
//! painted display list and its shaped text, and goes on running scripts while the frame waits for
//! the display. Elsewhere, and with threading turned off, the same code runs in place.
//!
//! * One frame is in flight at most. The page starts its next one when the last was presented, so
//!   frames never pile up and input is as fresh as without a thread.
//! * When a frame shows motion (see `rendrix_core::motion`) and the page is late with the next
//!   one, the thread moves the last frame forward itself.
//! * A frame that samples resources scripts can write to (canvases, effect uniforms) is finished
//!   before they run again.
//! * Swapchain configuration stays on the page's thread, which owns the window: some window
//!   systems call back into it, and it must not be waiting for another thread then.

use crate::session::Session;
use rendrix_core::Motion;
use rendrix_gfx::renderer::FrameStats;
use rendrix_gfx::text::{FontSeed, ShapedText};
use rendrix_gfx::{DisplayList, Renderer, TextSystem};
use rendrix_js::canvas_ops::{flush_uploads, take_uploads, Uploads};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Why there is no image to draw into.
#[derive(Debug, Clone, PartialEq)]
pub enum Miss {
    /// None was free in time, as for a covered window on some compositors.
    Timeout,
    /// The swapchain no longer fits the window.
    Stale,
    Fatal(String),
}

/// Where finished frames go: a window's swapchain, or a texture in tests.
pub trait Screen: Send {
    /// Make images `size` pixels large from now on.
    fn configure(&mut self, device: &wgpu::Device, size: (u32, u32));
    /// The next image to draw into. May wait for the display.
    fn acquire(&mut self) -> Result<wgpu::TextureView, Miss>;
    /// Show the image acquired last.
    fn present(&mut self);
    fn surface(&self) -> Option<&wgpu::Surface<'static>> {
        None
    }
}

/// A window's swapchain.
pub struct WindowScreen {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    frame: Option<wgpu::SurfaceTexture>,
    /// Told right before each presentation; Wayland paces redraws by it.
    notify: Box<dyn Fn() + Send>,
}

impl WindowScreen {
    pub fn new(surface: wgpu::Surface<'static>, config: wgpu::SurfaceConfiguration, notify: Box<dyn Fn() + Send>) -> WindowScreen {
        WindowScreen { surface, config, frame: None, notify }
    }
}

impl Screen for WindowScreen {
    fn configure(&mut self, device: &wgpu::Device, (width, height): (u32, u32)) {
        self.frame = None;
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(device, &self.config);
    }

    fn acquire(&mut self) -> Result<wgpu::TextureView, Miss> {
        let frame = self.surface.get_current_texture().map_err(|e| match e {
            wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost => Miss::Stale,
            wgpu::SurfaceError::Timeout => Miss::Timeout,
            e => Miss::Fatal(format!("surface: {e}")),
        })?;
        let view = frame.texture.create_view(&Default::default());
        self.frame = Some(frame);
        Ok(view)
    }

    fn present(&mut self) {
        if let Some(f) = self.frame.take() {
            (self.notify)();
            f.present();
        }
    }

    fn surface(&self) -> Option<&wgpu::Surface<'static>> {
        Some(&self.surface)
    }
}

/// Everything one frame needs, independent of the engine that painted it.
struct Frame {
    uploads: Uploads,
    scene: Scene,
    text: ShapedText,
    /// The engine's fonts, when they changed since the last frame.
    fonts: Option<FontSeed>,
    measure: bool,
}

/// What stays on screen until the next frame.
struct Scene {
    list: Arc<DisplayList>,
    motions: Vec<Motion>,
    size: (u32, u32),
    scale: f32,
    /// The engine time it was painted for, and that clock at a known instant.
    painted: f64,
    clock: (Instant, f64),
}

impl Scene {
    fn now(&self) -> f64 {
        self.clock.1 + self.clock.0.elapsed().as_secs_f64()
    }

    /// When its motion comes to rest.
    fn ends(&self) -> f64 {
        self.motions.iter().map(Motion::ends).fold(f64::NEG_INFINITY, f64::max)
    }

    fn advance(&mut self, now: f64) {
        // The engine keeps the list too, so the first call copies it.
        let list = Arc::make_mut(&mut self.list);
        for m in &self.motions {
            m.apply(&mut list.items, now);
        }
    }
}

/// The renderer and what it draws to. Whoever holds the lock may use them.
struct Output {
    renderer: Renderer,
    screen: Option<Box<dyn Screen>>,
    /// Fonts of the render thread, the same as the engine's.
    text: Option<TextSystem>,
    size: (u32, u32),
}

impl Output {
    fn draw(&mut self, scene: &Scene) -> Result<(), Miss> {
        let mut text = self.text.take().expect("a render thread gets its fonts with its first frame");
        let r = self.draw_with(&scene.list, &mut text, scene.size, scene.scale);
        self.text = Some(text);
        r
    }

    fn draw_with(&mut self, list: &DisplayList, text: &mut TextSystem, size: (u32, u32), scale: f32) -> Result<(), Miss> {
        let Some(screen) = &mut self.screen else { return Err(Miss::Timeout) };
        let view = screen.acquire()?;
        self.renderer.render(list, text, &view, size, scale);
        screen.present();
        Ok(())
    }
}

/// Counters since the presenter was made.
#[derive(Debug, Clone, Copy, Default)]
pub struct PresentStats {
    /// Frames painted by the page, and those the render thread made from the last of them.
    pub frames: u64,
    pub advanced: u64,
    /// Frames that found no image to draw into.
    pub missed: u64,
    /// Time the last frame waited for the render thread, and took on it, the display included.
    pub queued_micros: u64,
    pub drawn_micros: u64,
}

#[derive(Default)]
struct State {
    frame: Option<(Frame, Instant)>,
    /// Frames handed over, and those dealt with. They differ by one at most.
    submitted: u64,
    done: u64,
    stop: bool,
    /// Nobody sees the window, or its size is about to change: leave the screen alone.
    paused: bool,
    /// The page wants to be told when it can start its next frame.
    waiting: bool,
    /// The last frame did not reach the screen, for this reason.
    missed: Option<Miss>,
    interval: Duration,
    stats: PresentStats,
    rendered: Option<(FrameStats, u64)>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    output: Mutex<Output>,
    /// Asks the page's thread for a redraw.
    wake: Box<dyn Fn() + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Presents one window's frames. Belongs to the window's own thread.
pub struct Presenter {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Revision of the fonts the render thread has.
    fonts: u64,
}

/// Whether windows render on a thread of their own on this platform unless told otherwise.
pub const THREADED: bool = cfg!(any(windows, target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"));

impl Presenter {
    /// `wake` may be called from any thread and should make the page draw another frame.
    pub fn new(renderer: Renderer, screen: Box<dyn Screen>, size: (u32, u32), threaded: bool, wake: Box<dyn Fn() + Send + Sync>) -> Presenter {
        let state = State { interval: Duration::from_nanos(16_666_667), ..State::default() };
        let output = Output { renderer, screen: Some(screen), text: None, size };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new(), output: Mutex::new(output), wake });
        let thread = threaded.then(|| {
            let shared = shared.clone();
            // Without a thread, frames are drawn in place.
            std::thread::Builder::new().name("rendrix-render".into()).spawn(move || run(&shared)).ok()
        });
        Presenter { shared, thread: thread.flatten(), fonts: 0 }
    }

    pub fn threaded(&self) -> bool {
        self.thread.is_some()
    }

    /// Whether the page may start a frame. If not, `wake` is called once it may.
    pub fn ready(&self) -> bool {
        let mut st = lock(&self.shared.state);
        st.waiting = st.submitted != st.done;
        !st.waiting
    }

    /// Wait until the last frame is on the screen.
    pub fn wait(&self) {
        let mut st = lock(&self.shared.state);
        while st.submitted != st.done {
            st = self.shared.changed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Hand over the session's current frame, waiting for the one before if necessary.
    pub fn submit(&mut self, session: &mut Session, size: (u32, u32), scale: f32) {
        self.wait();
        let resized = {
            let mut out = lock(&self.shared.output);
            let stale = lock(&self.shared.state).missed.take() == Some(Miss::Stale);
            let resized = out.size != size;
            if resized || stale {
                out.size = size;
                let Output { renderer, screen, .. } = &mut *out;
                if let Some(s) = screen {
                    s.configure(renderer.device(), size);
                }
            }
            resized
        };
        if self.thread.is_none() {
            let engine = session.engine.borrow();
            let mut out = lock(&self.shared.output);
            flush_uploads(&engine, &mut out.renderer);
            let t = Instant::now();
            let missed = out.draw_with(engine.display_list(), &mut engine.text_borrow(), size, scale).err();
            let rendered = observe(&mut out.renderer, session.measure_gpu);
            drop(out);
            let lost = missed.is_some();
            lock(&self.shared.state).finish(missed, rendered, Duration::ZERO, t.elapsed());
            if lost {
                (self.shared.wake)();
            }
            return;
        }
        let measure = session.measure_gpu;
        let clock = (Instant::now(), session.now_s());
        let mut engine = session.engine.borrow_mut();
        let live = engine.draws_live_resources();
        let motions = engine.take_motions();
        let list = engine.display_snapshot();
        let uploads = take_uploads(&engine);
        let (text, fonts) = {
            let mut t = engine.text_borrow();
            let fonts = (self.fonts != t.font_revision()).then(|| t.font_seed());
            self.fonts = t.font_revision();
            (t.shape_list(&list), fonts)
        };
        let scene = Scene { list, motions, size, scale, painted: engine.now, clock };
        drop(engine);
        {
            let mut st = lock(&self.shared.state);
            st.frame = Some((Frame { uploads, scene, text, fonts, measure }, Instant::now()));
            st.submitted += 1;
        }
        self.shared.changed.notify_all();
        // A window follows its frame while it is being resized, so the two change together.
        if live || resized {
            self.wait();
        }
    }

    /// Why the last frame is not on the screen, if it is not. It has to be handed over again.
    pub fn missed(&self) -> Option<Miss> {
        lock(&self.shared.state).missed.clone()
    }

    /// Stop touching the screen while the window is hidden, minimised or changing size. The next
    /// frame is still drawn.
    pub fn pause(&self, on: bool) {
        lock(&self.shared.state).paused = on;
    }

    /// Time between two refreshes of the display.
    pub fn set_interval(&self, interval: Duration) {
        lock(&self.shared.state).interval = interval;
    }

    pub fn stats(&self) -> PresentStats {
        lock(&self.shared.state).stats
    }

    /// Counters of the last frame and the renderer's texture memory, if it was measured.
    pub fn rendered(&self) -> Option<(FrameStats, u64)> {
        lock(&self.shared.state).rendered
    }

    /// Draw the session's current frame into memory.
    pub fn capture(&mut self, session: &Session, size: (u32, u32), scale: f32) -> Vec<u8> {
        self.wait();
        let mut out = lock(&self.shared.output);
        let engine = session.engine.borrow();
        flush_uploads(&engine, &mut out.renderer);
        let mut text = engine.text_borrow();
        out.renderer.render_to_rgba(engine.display_list(), &mut text, size, scale)
    }

    /// Use another device after losing one. `make` gets the surface it has to work with and returns
    /// the renderer to go on with.
    pub fn replace_renderer<T>(&mut self, make: impl FnOnce(Option<&wgpu::Surface<'static>>) -> Result<(Renderer, T), String>) -> Result<T, String> {
        self.wait();
        let mut out = lock(&self.shared.output);
        let (renderer, t) = make(out.screen.as_ref().and_then(|s| s.surface()))?;
        out.renderer = renderer;
        let size = out.size;
        let Output { renderer, screen, .. } = &mut *out;
        if let Some(s) = screen {
            s.configure(renderer.device(), size);
        }
        Ok(t)
    }

    /// Replace the screen, or take it away while the platform has no window for it.
    pub fn set_screen(&mut self, screen: Option<Box<dyn Screen>>) {
        self.wait();
        let mut out = lock(&self.shared.output);
        // The old one goes first: a window has one swapchain at a time.
        out.screen = None;
        out.screen = screen;
        out.size = (0, 0);
    }

    pub fn has_screen(&self) -> bool {
        lock(&self.shared.output).screen.is_some()
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        {
            let mut st = lock(&self.shared.state);
            st.stop = true;
            // Nobody will look at it any more.
            st.frame = None;
        }
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl State {
    fn finish(&mut self, missed: Option<Miss>, rendered: Option<(FrameStats, u64)>, queued: Duration, drawn: Duration) {
        self.stats.frames += 1;
        self.stats.missed += u64::from(missed.is_some());
        (self.stats.queued_micros, self.stats.drawn_micros) = (queued.as_micros() as u64, drawn.as_micros() as u64);
        self.rendered = rendered;
        self.missed = missed;
    }
}

fn observe(renderer: &mut Renderer, measure: bool) -> Option<(FrameStats, u64)> {
    renderer.set_timing(measure);
    measure.then(|| (renderer.frame_stats(), renderer.texture_bytes()))
}

/// How long after a presentation the page's next frame counts as late.
fn grace(interval: Duration) -> Duration {
    interval + interval / 2
}

fn run(s: &Shared) {
    // The scene on screen, the engine time it shows, and when to move it on by ourselves.
    let mut shown: Option<(Scene, f64)> = None;
    let mut due: Option<Instant> = None;
    loop {
        let next = {
            let mut st = lock(&s.state);
            loop {
                if st.stop {
                    return;
                }
                if let Some(f) = st.frame.take() {
                    break Some(f);
                }
                st = match due.filter(|_| !st.paused) {
                    Some(at) => {
                        let left = at.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break None;
                        }
                        s.changed.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0
                    }
                    None => s.changed.wait(st).unwrap_or_else(|e| e.into_inner()),
                };
            }
        };
        let started = Instant::now();
        let own = next.is_none();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut out = lock(&s.output);
            let Some((frame, sent)) = next else {
                let Some((scene, time)) = &mut shown else { return (None, None, Duration::ZERO) };
                *time = scene.now().max(*time);
                scene.advance(*time);
                return (out.draw(scene).err(), None, Duration::ZERO);
            };
            if let Some(f) = frame.fonts {
                match &mut out.text {
                    Some(t) => t.use_fonts(f),
                    None => out.text = Some(TextSystem::from_seed(f)),
                }
            }
            frame.uploads.apply(&mut out.renderer);
            let mut scene = frame.scene;
            // The page may have started this frame before the moment we last showed.
            let time = shown.as_ref().filter(|_| !scene.motions.is_empty()).map_or(scene.painted, |s| s.1.max(scene.painted));
            if time > scene.painted {
                scene.advance(time);
            }
            let text = out.text.as_mut().expect("fonts come with the first frame");
            text.give(frame.text);
            let missed = out.draw(&scene).err();
            shown = Some((scene, time));
            (missed, observe(&mut out.renderer, frame.measure), started - sent)
        }));
        let (missed, rendered, queued, failed) = match outcome {
            Ok((m, r, q)) => (m, r, q, false),
            Err(p) => {
                let what = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                (Some(Miss::Fatal(format!("the render thread panicked: {what}"))), None, Duration::ZERO, true)
            }
        };
        let lost = missed.is_some();
        let wake = {
            let mut st = lock(&s.state);
            if own {
                st.stats.advanced += u64::from(!lost);
                if lost {
                    st.missed = missed;
                }
            } else {
                st.finish(missed, rendered, queued, started.elapsed());
                st.done = st.submitted;
            }
            // Motion goes on unless the screen is gone; the page then decides.
            due = shown.as_ref().filter(|(scene, time)| !lost && *time < scene.ends()).map(|_| if own { started + st.interval } else { Instant::now() + grace(st.interval) });
            std::mem::take(&mut st.waiting) || lost
        };
        s.changed.notify_all();
        if wake {
            (s.wake)();
        }
        if failed {
            // Its state may be half updated. The page sees the reason and gives up.
            let mut st = lock(&s.state);
            while !st.stop {
                if st.frame.take().is_some() {
                    st.done = st.submitted;
                    s.changed.notify_all();
                }
                st = s.changed.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            return;
        }
    }
}
