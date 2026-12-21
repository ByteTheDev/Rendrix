//! The native window driver: winit event loop → per-window `Session` → `Presenter` → wgpu surface.

use crate::bundle::AppBundle;
use crate::present::{Miss, Presenter, WindowScreen, THREADED};
use crate::session::{KeyInput, Mods, Session, SystemClipboard};
use accesskit_winit::Adapter;
use rendrix_css::Cursor;
use rendrix_gfx::{GpuContext, Renderer};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowAttributes, WindowId};

/// Phone/tablet shell: one full-screen window, touch input, on-demand soft keyboard.
const MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));

/// Everything the driver needs to present and interact with one native window. Each window owns
/// an independent `Session` (engine + JS context), so script state is isolated per window and an
/// idle window costs no work. Per-window application state is intentionally *not* shared: shared
/// documents/clipboard beyond the OS clipboard are follow-up work (see the A1 notes in
/// `docs/COMPATIBILITY.md`).
struct WindowState {
    window: Arc<Window>,
    /// Renderer and swapchain. Has no screen while Android has the app suspended (the native window
    /// is gone); it gets one back on resume.
    presenter: Presenter,
    instance: wgpu::Instance,
    config: wgpu::SurfaceConfiguration,
    session: Session,
    pace: Pace,
    /// When the monitor list and window placement were last handed to scripts, unless stale.
    placement: Option<Instant>,
    mods: ModifiersState,
    devtools: Option<crate::devtools::Devtools>,
    // OS window ids may be reused while children are still open.
    owner: u64,
    frame_wake: Option<Instant>,
    cursor_pos: PhysicalPosition<f64>,
    /// Script-facing id from `window.open` (`None` for the primary window).
    script_id: Option<(u64, u32)>,
    /// Screen-reader bridge. `Some` once the adapter is attached; updates are pushed only when
    /// assistive technology is active (`update_if_active`) and only on repainted frames.
    a11y: Option<Adapter>,
    /// The tree handed to the adapter last, so a repaint only sends what changed.
    a11y_cache: Option<rendrix_js::host::a11y::TreeCache>,
    /// A file drag is hovering this window (for `dragenter` vs `dragover` synthesis).
    hovered_file: bool,
    /// Soft keyboard / IME currently requested (mobile toggles it with the focused control).
    /// Desktop-only builds never read this (the IME stays enabled); it exists on mobile only.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ime_on: bool,
}

/// When a window may start its frames.
struct Pace {
    /// Start of the last frame.
    last: Instant,
    /// Not before this, although something asked for one.
    not_before: Option<Instant>,
    /// Time between two refreshes of the window's display.
    refresh: Duration,
    /// Time between two frames when the application limits its frame rate.
    limit: Option<Duration>,
    /// Nobody can see the window.
    hidden: bool,
    /// Nothing was presented yet, or what was is gone.
    blank: bool,
}

/// Frames of a hidden window: enough for `requestAnimationFrame` code to notice, as in browsers.
const HIDDEN_INTERVAL: Duration = Duration::from_secs(1);

/// How old the monitor list and window placement scripts see may get while the page repaints.
const PLACEMENT_REFRESH: Duration = Duration::from_millis(500);

/// Bytes of decoded images handed to the GPU in one frame.
const UPLOAD_BUDGET: usize = 16 << 20;

impl Pace {
    /// How long to put a frame off, if at all.
    fn hold(&self, now: Instant) -> Option<Instant> {
        self.not_before.filter(|t| *t > now)
    }

    /// Decide when the next frame may start. A frame that presented something is followed at the
    /// presenter's pace, which is the display's. One that did not has nothing to wait for, so it
    /// is timed here: `requestAnimationFrame` runs once per refresh either way.
    fn after_frame(&mut self, presented: bool) {
        let gap = if self.hidden { Some(HIDDEN_INTERVAL) } else { [self.limit, (!presented).then_some(self.refresh)].into_iter().flatten().max() };
        self.not_before = gap.map(|g| self.last + g);
    }
}

/// Time between refreshes of the display showing `window`.
fn refresh_interval(window: &Window) -> Duration {
    let hz = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000).clamp(10_000, 1_000_000);
    Duration::from_secs_f64(1000.0 / hz as f64)
}

/// A window's swapchain for its presenter.
fn screen(window: &Arc<Window>, surface: wgpu::Surface<'static>, config: &wgpu::SurfaceConfiguration) -> Box<WindowScreen> {
    let w = window.clone();
    Box::new(WindowScreen::new(surface, config.clone(), Box::new(move || w.pre_present_notify())))
}

struct App {
    bundle: AppBundle,
    windows: HashMap<WindowId, WindowState>,
    next_owner: u64,
    error: Option<String>,
    start: Instant,
    /// Delivers AccessKit action requests to the main loop thread (AT callbacks may fire on any
    /// thread, but `Session` is main-thread only).
    a11y_proxy: Option<EventLoopProxy<accesskit_winit::Event>>,
    /// `RENDRIX_DUMP_FRAME=<file.png>` writes every presented frame (throttled) to that file.
    dump: Option<(std::path::PathBuf, Instant)>,
    /// `RENDRIX_TRACE_EVENTS=1` prints every window event (debugging input).
    trace: bool,
    /// Install an independent overlay inspector in each new window when requested.
    devtools: bool,
    /// `--devtools-port`: attachable CDP-subset WebSocket server, or `None` when disabled.
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    devtools_server: Option<crate::devtools_protocol::DevtoolsServer>,
    /// D2 hot reload: mtime of the CLI sidecar file last consumed.
    hot_mtime: Option<std::time::SystemTime>,
    /// Desktop gamepads (`gilrs`); `None` when the OS backend is unavailable.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pads: Option<crate::gamepad::Pads>,
    /// Whether any gamepad was connected at the last poll (keeps the loop polling at ~60 Hz).
    pads_active: bool,
}

/// The event loop's user event type (AccessKit requests).
pub type UserEvent = accesskit_winit::Event;

pub fn run(bundle: AppBundle, devtools: bool) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    {
        return run_with_devtools_port(bundle, devtools, None);
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
    {
        #[cfg(target_os = "ios")]
        prepare_ios_environment();
        let event_loop = EventLoop::<UserEvent>::with_user_event().build().map_err(|e| format!("event loop: {e}"))?;
        run_event_loop(bundle, event_loop, devtools)
    }
}

/// Start a desktop window with optional overlay inspector and optional attachable CDP-subset
/// devtools server bound to `127.0.0.1:<port>`.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub fn run_with_devtools_port(bundle: AppBundle, devtools: bool, devtools_port: Option<u16>) -> Result<(), String> {
    let server = match devtools_port {
        Some(port) => {
            let s = crate::devtools_protocol::DevtoolsServer::start(port, &bundle.name, &bundle.window_title())?;
            eprintln!("[devtools] listening on http://127.0.0.1:{} ({})", s.port(), s.ws_url());
            Some(s)
        }
        None => None,
    };
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().map_err(|e| format!("event loop: {e}"))?;
    run_event_loop_inner(bundle, event_loop, devtools, server)
}

/// The container root is read-only on iOS, so the default `~/.local/share` cannot hold
/// `localStorage`.
#[cfg(target_os = "ios")]
fn prepare_ios_environment() {
    if let Some(home) = std::env::var_os("HOME") {
        std::env::set_var("XDG_DATA_HOME", std::path::Path::new(&home).join("Library/Application Support"));
    }
}

/// Drive an already-built event loop (Android builds it around its `AndroidApp` handle).
pub fn run_event_loop(bundle: AppBundle, event_loop: EventLoop<UserEvent>, devtools: bool) -> Result<(), String> {
    run_event_loop_inner(
        bundle,
        event_loop,
        devtools,
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        None,
    )
}

fn run_event_loop_inner(
    bundle: AppBundle,
    event_loop: EventLoop<UserEvent>,
    devtools: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    devtools_server: Option<crate::devtools_protocol::DevtoolsServer>,
) -> Result<(), String> {
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App { bundle, windows: HashMap::new(), next_owner: 0, error: None, start: Instant::now(), a11y_proxy: None, trace: std::env::var_os("RENDRIX_TRACE_EVENTS").is_some(), devtools, #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))] devtools_server, dump: std::env::var_os("RENDRIX_DUMP_FRAME").map(|p| (std::path::PathBuf::from(p), Instant::now() - Duration::from_secs(1))), hot_mtime: None, #[cfg(not(any(target_os = "android", target_os = "ios")))] pads: crate::gamepad::Pads::new(), pads_active: false };
    app.a11y_proxy = Some(event_loop.create_proxy());
    event_loop.run_app(&mut app).map_err(|e| format!("event loop: {e}"))?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn wake_at(deadline: f64, now: f64) -> Option<Instant> {
    let delay = Duration::try_from_secs_f64((deadline - now).max(0.0)).ok()?;
    Instant::now().checked_add(delay)
}

fn mods_of(m: ModifiersState) -> Mods {
    Mods { ctrl: m.control_key(), shift: m.shift_key(), alt: m.alt_key(), meta: m.super_key() }
}

fn dom_key(key: &Key) -> String {
    match key {
        // The iOS soft keyboard delivers Return as a newline character.
        Key::Character(s) if s.as_str() == "\n" => "Enter".into(),
        Key::Character(s) => s.to_string(),
        Key::Named(n) => match n {
            NamedKey::Space => " ".into(),
            NamedKey::Control => "Control".into(),
            NamedKey::Super => "Meta".into(),
            other => format!("{other:?}"),
        },
        Key::Dead(_) => "Dead".into(),
        Key::Unidentified(_) => "Unidentified".into(),
    }
}

/// `KeyboardEvent.code`. winit names the specification's `MetaLeft`/`MetaRight` (the Windows key,
/// Command on macOS) `SuperLeft`/`SuperRight`; every other `KeyCode` variant already matches.
fn dom_code(key: PhysicalKey) -> String {
    match key {
        PhysicalKey::Code(KeyCode::SuperLeft) => "MetaLeft".into(),
        PhysicalKey::Code(KeyCode::SuperRight) => "MetaRight".into(),
        PhysicalKey::Code(c) => format!("{c:?}"),
        PhysicalKey::Unidentified(_) => "Unidentified".into(),
    }
}

fn translate_key(ev: &KeyEvent, mods: ModifiersState) -> KeyInput {
    let code = dom_code(ev.physical_key);
    KeyInput { key: dom_key(&ev.logical_key), code, text: ev.text.as_ref().map(|t| t.to_string()), repeat: ev.repeat, mods: mods_of(mods) }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    #[test]
    fn command_and_windows_keys_use_the_dom_meta_names() {
        assert_eq!(dom_code(PhysicalKey::Code(KeyCode::SuperLeft)), "MetaLeft");
        assert_eq!(dom_code(PhysicalKey::Code(KeyCode::SuperRight)), "MetaRight");
        assert_eq!(dom_code(PhysicalKey::Code(KeyCode::KeyA)), "KeyA");
        assert_eq!(dom_code(PhysicalKey::Code(KeyCode::ControlLeft)), "ControlLeft");
    }
}

/// The application identity a Linux window manager sees: Wayland's `app_id` and X11's `WM_CLASS`.
/// Compositors match it to a `.desktop` file to pick the icon, name and taskbar grouping; winit
/// sets no `app_id` at all unless asked, which leaves every Wayland window anonymous. Restricted to
/// the characters a desktop-file id allows.
#[cfg_attr(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))), allow(dead_code))]
fn desktop_app_id(name: &str) -> String {
    let id: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let id = id.trim_matches('-');
    if id.is_empty() { "rendrix-app".into() } else { id.to_string() }
}

#[cfg(test)]
mod app_id_tests {
    use super::*;

    #[test]
    fn names_become_desktop_file_ids() {
        assert_eq!(desktop_app_id("My App"), "My-App");
        assert_eq!(desktop_app_id("  notes.v2  "), "notes.v2");
        assert_eq!(desktop_app_id("café ☕"), "caf");
        assert_eq!(desktop_app_id("☕☕"), "rendrix-app");
        assert_eq!(desktop_app_id(""), "rendrix-app");
    }
}

fn cursor_icon(c: Cursor) -> CursorIcon {
    match c {
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Text => CursorIcon::Text,
        Cursor::Move => CursorIcon::Move,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Help => CursorIcon::Help,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
        Cursor::NwseResize => CursorIcon::NwseResize,
        Cursor::NeswResize => CursorIcon::NeswResize,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Copy => CursorIcon::Copy,
        // Hiding the pointer needs window support; show the default arrow.
        Cursor::None => CursorIcon::Default,
        Cursor::Auto | Cursor::Default => CursorIcon::Default,
    }
}

/// `width`/`height` feature parsing for `window.open(url, target, features)` (`"width=800,height=600"`).
fn parse_window_features(features: &str, fallback: (u32, u32)) -> (u32, u32) {
    let mut w = fallback.0;
    let mut h = fallback.1;
    for part in features.split([',', ';']) {
        let mut kv = part.splitn(2, '=');
        match (kv.next().map(str::trim), kv.next().map(str::trim)) {
            (Some("width"), Some(v)) => {
                if let Ok(n) = v.parse::<u32>() {
                    w = n.clamp(120, 7680);
                }
            }
            (Some("height"), Some(v)) => {
                if let Ok(n) = v.parse::<u32>() {
                    h = n.clamp(80, 4320);
                }
            }
            _ => {}
        }
    }
    (w, h)
}

fn file_name_of(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The drawable size in physical pixels. On iOS winit's `inner_size` is only the safe area while
/// the view (and so the Metal layer) covers the whole window.
fn surface_size(window: &Window) -> PhysicalSize<u32> {
    #[cfg(target_os = "ios")]
    {
        window.outer_size()
    }
    #[cfg(not(target_os = "ios"))]
    {
        window.inner_size()
    }
}

/// OS insets as (top, right, bottom, left) physical pixels.
#[cfg(target_os = "ios")]
fn window_insets(window: &Window) -> [f64; 4] {
    let (Ok(inner), Ok(outer)) = (window.inner_position(), window.outer_position()) else { return [0.0; 4] };
    let (safe, full) = (window.inner_size(), window.outer_size());
    let (top, left) = ((inner.y - outer.y) as f64, (inner.x - outer.x) as f64);
    [top, full.width as f64 - left - safe.width as f64, full.height as f64 - top - safe.height as f64, left]
}

#[cfg(target_os = "android")]
fn window_insets(window: &Window) -> [f64; 4] {
    use winit::platform::android::WindowExtAndroid;
    let r = window.content_rect();
    // An empty rect means the activity has not reported its content area yet.
    if r.right <= r.left || r.bottom <= r.top {
        return [0.0; 4];
    }
    let full = window.inner_size();
    [r.top as f64, full.width as f64 - r.right as f64, full.height as f64 - r.bottom as f64, r.left as f64]
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn window_insets(_window: &Window) -> [f64; 4] {
    [0.0; 4]
}

/// Push the OS window insets into CSS `env(safe-area-inset-*)`. winit does not forward inset
/// changes on Android, so this also runs every frame; `set_safe_area` no-ops when unchanged.
fn refresh_safe_area(state: &mut WindowState) {
    let s = state.window.scale_factor();
    let [t, r, b, l] = window_insets(&state.window).map(|v| (v / s) as f32);
    state.session.set_safe_area(t, r, b, l);
}

/// Move the window to a new device when the driver lost the current one (a driver update or
/// reset, a removed GPU). Its surface stays; script is told what went with the old device.
fn recover_gpu(state: &mut WindowState) -> Result<(), String> {
    let lost = state.session.engine.borrow().gpu.as_ref().and_then(|g| g.health.lost());
    let Some(reason) = lost else { return Ok(()) };
    let (instance, format) = (state.instance.clone(), state.config.format);
    let ctx = state.presenter.replace_renderer(|surface| {
        let ctx = GpuContext::new(surface, Some(instance)).map_err(|e| format!("GPU device lost ({reason}) and not replaced: {e}"))?;
        Ok((Renderer::new(ctx.device.clone(), ctx.queue.clone(), format), ctx))
    })?;
    eprintln!("[rendrix] GPU device lost ({reason}); continuing on {}", ctx.adapter_name());
    state.session.replace_gpu(ctx);
    Ok(())
}

/// Match the surface and session to the window's current size.
fn resize_window_state(state: &mut WindowState) {
    let size = surface_size(&state.window);
    let empty = size.width == 0 || size.height == 0;
    // The last frame has the old size: nothing but a new one may be shown.
    state.presenter.pause(true);
    state.pace.not_before = None;
    state.placement = None;
    if empty {
        return;
    }
    (state.config.width, state.config.height) = (size.width, size.height);
    let s = state.window.scale_factor();
    state.session.resize((size.width as f64 / s) as f32, (size.height as f64 / s) as f32, s as f32);
    refresh_safe_area(state);
}

impl WindowState {
    /// Ask for a frame as soon as the window may have one.
    fn want_frame(&mut self) {
        match self.pace.hold(Instant::now()) {
            Some(at) => self.frame_wake = Some(self.frame_wake.map_or(at, |w| w.min(at))),
            None => self.window.request_redraw(),
        }
    }
}

impl App {
    /// Build one native window and boot a fresh `Session` (full app instance) in it.
    fn create_window_state(&mut self, event_loop: &ActiveEventLoop, width: u32, height: u32, title: &str, script_id: Option<(u64, u32)>) -> Result<WindowId, String> {
        // AccessKit requires the adapter to exist before the window is shown for the first time.
        let attrs = WindowAttributes::default().with_visible(false).with_title(title).with_inner_size(LogicalSize::new(width as f64, height as f64));
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            let id = desktop_app_id(&self.bundle.name);
            attrs.with_name(id.clone(), id)
        };
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| format!("create window: {e}"))?);
        let id = window.id();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends: rendrix_gfx::context::default_backends(), ..Default::default() });
        let surface = instance.create_surface(window.clone()).map_err(|e| format!("create surface: {e}"))?;
        let ctx = GpuContext::new(Some(&surface), Some(instance.clone()))?;
        let caps = surface.get_capabilities(&ctx.adapter);
        // Blend in sRGB space like CSS does: use a non-sRGB surface format.
        let format = caps.formats.iter().find(|f| !f.is_srgb()).copied().unwrap_or(caps.formats[0]);
        let size = surface_size(&window);
        let alpha_mode = caps.alpha_modes.iter().copied().find(|m| *m == wgpu::CompositeAlphaMode::Opaque).unwrap_or(caps.alpha_modes[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&ctx.device, &config);
        let renderer = Renderer::new(ctx.device.clone(), ctx.queue.clone(), format);
        let scale = window.scale_factor();
        let (lw, lh) = (size.width as f64 / scale, size.height as f64 / scale);
        if script_id.is_none() {
            eprintln!("[rendrix] adapter: {}  surface: {:?}  scale: {scale}", {
                let i = ctx.adapter.get_info();
                format!("{} ({:?})", i.name, i.backend)
            }, format);
        }
        #[cfg(not(target_os = "android"))]
        let desktop: Option<Box<dyn rendrix_js::desktop::DesktopBackend>> = Some(Box::new(crate::desktop_native::NativeDesktop::new()));
        // Android has no OS backend: the host refuses these APIs there.
        #[cfg(target_os = "android")]
        let desktop: Option<Box<dyn rendrix_js::desktop::DesktopBackend>> = None;
        let rendering = self.bundle.rendering.resolve();
        let mut session = Session::new_native(&self.bundle, Box::new(SystemClipboard::new()), (lw as f32, lh as f32, scale as f32), desktop, ctx)?;
        let waker = window.clone();
        let presenter = Presenter::new(renderer, screen(&window, surface, &config), (config.width, config.height), THREADED && rendering.render_thread, Box::new(move || waker.request_redraw()));
        {
            let mut engine = session.engine.borrow_mut();
            engine.threads = rendering.threads;
            if rendering.threads > 1 {
                engine.decode_images_in_background();
                engine.upload_budget = UPLOAD_BUDGET;
            }
            // Without a render thread there is nobody to continue it.
            engine.record_motion = presenter.threaded();
        }
        let refresh = refresh_interval(&window);
        presenter.set_interval(refresh);
        let pace = Pace { last: Instant::now(), not_before: None, refresh, limit: rendering.frame_interval, hidden: false, blank: true };
        // Mobile opens the soft keyboard only once a text control has focus.
        window.set_ime_allowed(!MOBILE);
        // Attach the screen-reader bridge before first show; a missing proxy (tests) skips it.
        let a11y = self.a11y_proxy.clone().map(|proxy| Adapter::with_event_loop_proxy(event_loop, &window, proxy));
        let mut devtools = self.devtools.then(crate::devtools::Devtools::new);
        if let Some(d) = &mut devtools {
            d.install(&mut session)?;
        }
        let owner = self.next_owner;
        self.next_owner += 1;
        window.set_visible(true);
        window.request_redraw();
        self.windows.insert(id, WindowState { owner, frame_wake: None, devtools, mods: ModifiersState::empty(), window, presenter, instance, config, session, pace, placement: None, cursor_pos: PhysicalPosition::new(0.0, 0.0), script_id, hovered_file: false, #[cfg(any(target_os = "android", target_os = "ios"))] ime_on: false, a11y, a11y_cache: None });
        let state = self.windows.get_mut(&id).expect("just inserted");
        if MOBILE {
            state.session.set_max_touch_points(5);
        }
        refresh_safe_area(state);
        Ok(id)
    }

    /// Secondary windows requested by script (`window.open`). Runs once per event-loop turn; each
    /// new window boots its own app instance, so this never blocks the frame loop beyond one boot.
    fn drain_window_requests(&mut self, event_loop: &ActiveEventLoop) {
        let mut opens = Vec::new();
        let mut closes = Vec::new();
        for state in self.windows.values() {
            let mut host = state.session.js.host.borrow_mut();
            opens.extend(std::mem::take(&mut host.window_open_requests).into_iter().map(|r| (r, state.owner)));
            closes.extend(host.window_close_requests.drain(..).map(|id| (state.owner, id)));
        }
        for (req, owner) in opens {
            if MOBILE {
                eprintln!("[rendrix] window.open is not supported on Android/iOS");
                continue;
            }
            // New windows start at the bundle size unless `features` says otherwise.
            let (w, h) = parse_window_features(&req.features, (self.bundle.width, self.bundle.height));
            let title = if req.url.is_empty() { self.bundle.window_title() } else { format!("{} — {}", self.bundle.window_title(), req.url) };
            if let Err(e) = self.create_window_state(event_loop, w, h, &title, Some((owner, req.id))) {
                eprintln!("[rendrix] window.open failed: {e}");
            }
        }
        if !closes.is_empty() {
            let ids: Vec<WindowId> = self.windows.iter().filter(|(_, s)| s.script_id.is_some_and(|id| closes.contains(&id))).map(|(wid, _)| *wid).collect();
            for wid in ids {
                self.windows.remove(&wid);
            }
            if self.windows.is_empty() {
                event_loop.exit();
            }
        }
    }

    fn logical(&self, id: WindowId, p: PhysicalPosition<f64>) -> (f32, f32) {
        let s = self.windows.get(&id).map(|g| g.window.scale_factor()).unwrap_or(1.0);
        ((p.x / s) as f32, (p.y / s) as f32)
    }

    /// Synthesize a drag-and-drop DOM event from an OS file event. Routed through the public
    /// `JsRuntime::dispatch` entry point, so no session-pump changes are needed.
    fn dispatch_files(&mut self, id: WindowId, kind: &str) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        let (x, y) = {
            let s = state.window.scale_factor();
            ((state.cursor_pos.x / s) as f32, (state.cursor_pos.y / s) as f32)
        };
        let target = state.session.engine.borrow().hit_test(x, y);
        let init = serde_json::json!({ "clientX": x, "clientY": y, "button": 0, "dataTransfer": { "files": [], "dropEffect": "copy" } });
        state.session.js.dispatch(kind, target, &init);
    }

    fn dispatch_drop(&mut self, id: WindowId, paths: Vec<std::path::PathBuf>) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        state.hovered_file = false;
        let (x, y) = {
            let s = state.window.scale_factor();
            ((state.cursor_pos.x / s) as f32, (state.cursor_pos.y / s) as f32)
        };
        let target = state.session.engine.borrow().hit_test(x, y);
        let files: Vec<serde_json::Value> = paths.iter().map(|p| serde_json::json!({ "name": file_name_of(p), "path": p.to_string_lossy() })).collect();
        let init = serde_json::json!({ "clientX": x, "clientY": y, "button": 0, "dataTransfer": { "files": files, "dropEffect": "copy" } });
        state.session.js.dispatch("drop", target, &init);
        state.window.request_redraw();
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let Some(window) = self.windows.remove(&id) else { return };
        // A protocol session belongs to the primary window for its entire life.
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        if window.script_id.is_none() {
            self.devtools_server = None;
        }
        drop(window);
        if self.windows.is_empty() {
            event_loop.exit();
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        if !state.presenter.has_screen() {
            return;
        }
        if let Some(at) = state.pace.hold(Instant::now()) {
            state.frame_wake = Some(state.frame_wake.map_or(at, |w| w.min(at)));
            return;
        }
        // One frame at a time: the presenter asks for this redraw again when it is done.
        if !state.presenter.ready() {
            return;
        }
        state.pace.last = Instant::now();
        if MOBILE {
            refresh_safe_area(state);
        }
        if let Err(e) = recover_gpu(state) {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        // The overlay ticks before the frame so its DOM changes are laid out and painted in
        // this same frame. It only pulls a snapshot while the panel is open.
        let repaint = state.devtools.as_mut().is_some_and(|d| d.tick(&mut state.session));
        let info = state.session.frame();
        if repaint {
            state.window.request_redraw();
        }
        if info.quit {
            if state.session.js.quit_requested() {
                event_loop.exit();
            } else {
                self.close_window(event_loop, id);
            }
            return;
        }
        if let Some(t) = &info.title {
            state.window.set_title(t);
        }
        if let Some((w, h)) = info.resize {
            let _ = state.window.request_inner_size(LogicalSize::new(w as f64, h as f64));
        }
        for cmd in &info.window_commands {
            use rendrix_js::WindowCommand as WC;
            match cmd {
                WC::SetMinSize(w, h) => state.window.set_min_inner_size(Some(LogicalSize::new(*w as f64, *h as f64))),
                WC::SetMaxSize(w, h) => state.window.set_max_inner_size(Some(LogicalSize::new(*w as f64, *h as f64))),
                WC::SetPosition(x, y) => state.window.set_outer_position(LogicalPosition::new(*x as f64, *y as f64)),
                WC::SetAlwaysOnTop(on) => {
                    state.window.set_window_level(if *on { winit::window::WindowLevel::AlwaysOnTop } else { winit::window::WindowLevel::Normal });
                }
                WC::SetDecorations(on) => state.window.set_decorations(*on),
                WC::SetResizable(on) => state.window.set_resizable(*on),
                WC::SetClickThrough(on) => { let _ = state.window.set_cursor_hittest(!*on); }
                WC::SetTransparent(on) => state.window.set_transparent(*on),
                WC::SetFullscreen(on) => {
                    state.window.set_fullscreen(if *on { Some(winit::window::Fullscreen::Borderless(None)) } else { None });
                }
                WC::Minimize => state.window.set_minimized(true),
                WC::Maximize => state.window.set_maximized(true),
                WC::Unmaximize => state.window.set_maximized(false),
                WC::Focus => state.window.focus_window(),
                WC::Center => {
                    if let Some(mon) = state.window.current_monitor() {
                        let ms = mon.size();
                        let ws = state.window.outer_size();
                        let mp = mon.position();
                        let x = mp.x + ((ms.width as i32 - ws.width as i32) / 2).max(0);
                        let y = mp.y + ((ms.height as i32 - ws.height as i32) / 2).max(0);
                        state.window.set_outer_position(PhysicalPosition::new(x, y));
                    }
                }
                WC::Relaunch => {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe).args(std::env::args().skip(1)).spawn();
                        event_loop.exit();
                    }
                }
                WC::SetTaskbarProgress(_, _) | WC::SetBadge(_) | WC::SetTitle(_) | WC::Close | WC::Resize(_, _) | WC::Quit => {}
            }
        }
        // Keep sys.monitors() and window.saveState() fresh. Asking the system takes longer than many
        // frames do, so only when something may have changed, or it has been a while.
        if !info.window_commands.is_empty() {
            state.placement = None;
        }
        if state.placement.is_none_or(|t| info.repainted && t.elapsed() > PLACEMENT_REFRESH) {
            state.placement = Some(Instant::now());
            state.pace.refresh = refresh_interval(&state.window);
            state.presenter.set_interval(state.pace.refresh);
            let monitors: Vec<serde_json::Value> = state
                .window
                .available_monitors()
                .enumerate()
                .map(|(idx, m)| {
                    let sz = m.size();
                    let pos = m.position();
                    serde_json::json!({
                        "name": m.name(),
                        "width": sz.width,
                        "height": sz.height,
                        "scaleFactor": m.scale_factor(),
                        "refreshRateMillihertz": m.refresh_rate_millihertz(),
                        "x": pos.x,
                        "y": pos.y,
                        "primary": idx == 0,
                    })
                })
                .collect();
            let ws = state.window.inner_size();
            let sf = state.window.scale_factor();
            let pos = state.window.outer_position().ok();
            let wstate = serde_json::json!({
                "width": ws.width as f64 / sf,
                "height": ws.height as f64 / sf,
                "x": pos.map(|p| p.x as f64 / sf),
                "y": pos.map(|p| p.y as f64 / sf),
                "maximized": state.window.is_maximized(),
                "minimized": state.window.is_minimized().unwrap_or(false),
                "fullscreen": state.window.fullscreen().is_some(),
            });
            let mut host = state.session.js.host.borrow_mut();
            host.sys_state.monitors_json = serde_json::Value::Array(monitors).to_string();
            host.window_state_json = wstate.to_string();
        }
        if let Some(c) = info.cursor {
            state.window.set_cursor(cursor_icon(c));
        }
        // Mobile: show the soft keyboard exactly while a text control has focus. Desktop keeps the
        // IME enabled permanently (composition must work before the first keystroke).
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if info.text_input != state.ime_on {
            state.ime_on = info.text_input;
            state.window.set_ime_allowed(info.text_input);
        }
        if let Some(r) = state.session.caret_rect() {
            state.window.set_ime_cursor_area(LogicalPosition::new(r[0] as f64, r[1] as f64), LogicalSize::new(r[2] as f64, r[3] as f64));
        }
        let size = surface_size(&state.window);
        if size.width == 0 || size.height == 0 {
            return;
        }
        let missed = state.presenter.missed();
        if let Some(Miss::Fatal(e)) = missed {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        let present = info.repainted || state.pace.blank || missed.is_some();
        if present {
            let (size, scale) = ((size.width, size.height), state.window.scale_factor() as f32);
            state.presenter.pause(state.pace.hidden);
            state.presenter.submit(&mut state.session, size, scale);
            state.session.observe(state.presenter.rendered());
            state.pace.blank = false;
            if let Some((path, last)) = &mut self.dump {
                if last.elapsed() > Duration::from_millis(150) {
                    *last = Instant::now();
                    let rgba = state.presenter.capture(&state.session, size, scale);
                    let _ = image::save_buffer(&*path, &rgba, size.0, size.1, image::ColorType::Rgba8);
                }
            }
        }
        state.pace.after_frame(present);
        // Fresh display list → push the accessibility tree, but only while AT is listening, and
        // only the nodes whose semantics changed since the last push.
        if info.repainted {
            if let Some(adapter) = state.a11y.as_mut() {
                if let Some(update) = rendrix_js::host::a11y::update(&state.session.js.host.borrow(), &mut state.a11y_cache) {
                    adapter.update_if_active(|| update);
                }
            }
        }
        state.frame_wake = info.next_wake_s.and_then(|t| wake_at(t, state.session.now_s()));
        if info.continuous {
            state.want_frame();
        }
    }
}

impl ApplicationHandler<accesskit_winit::Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.windows.is_empty() {
            // Back from suspension: the app state survived, only the native surface did not.
            for state in self.windows.values_mut() {
                if !state.presenter.has_screen() {
                    match state.instance.create_surface(state.window.clone()) {
                        Ok(surface) => state.presenter.set_screen(Some(screen(&state.window, surface, &state.config))),
                        Err(e) => {
                            self.error = Some(format!("recreate surface: {e}"));
                            event_loop.exit();
                            return;
                        }
                    }
                    resize_window_state(state);
                    // The new surface holds nothing yet: present even if the page is unchanged.
                    state.pace.blank = true;
                    state.window.request_redraw();
                }
            }
            return;
        }
        let (w, h) = (self.bundle.width, self.bundle.height);
        let title = self.bundle.window_title();
        if let Err(e) = self.create_window_state(event_loop, w, h, &title, None) {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        // Android destroys the native window here; the surface must not outlive it.
        if cfg!(target_os = "android") {
            for state in self.windows.values_mut() {
                state.presenter.set_screen(None);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // D2 hot reload: consume the CLI sidecar (mtime-polled, never blocks the loop).
        if let Some(path) = std::env::var_os("RENDRIX_HOT_FILE") {
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if mtime != self.hot_mtime {
                self.hot_mtime = mtime;
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                        let modules: std::collections::BTreeMap<String, String> = v["modules"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
                        for state in self.windows.values_mut() {
                            match crate::hot_reload::apply_module_update(&mut state.session, modules.clone()) {
                                Ok(ran) => eprintln!("[hot] applied: {}", ran.join(", ")),
                                Err(e) => eprintln!("[hot] rejected: {e}"),
                            }
                            state.window.request_redraw();
                        }
                    }
                }
            }
        }
        // Gamepads have no OS wake-up here: poll them each loop turn and keep the loop ticking while one is connected.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(pads) = self.pads.as_mut() {
            let snapshot = pads.poll();
            self.pads_active = snapshot.iter().any(|(_, s)| s.is_some());
            for state in self.windows.values_mut() {
                for (i, s) in &snapshot {
                    state.session.set_gamepad(*i, s.clone());
                }
            }
        }
        let mut earliest: Option<Instant> = None;
        let mut need_wait = false;
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        if let Some(server) = self.devtools_server.as_mut() {
            need_wait = true;
            let target_id = self
                .windows
                .iter()
                .find(|(_, s)| s.script_id.is_none())
                .map(|(wid, _)| *wid);
            if let Some(wid) = target_id {
                if let Some(state) = self.windows.get_mut(&wid) {
                    let presenter = &mut state.presenter;
                    let window = &state.window;
                    let outcome = server.poll(&mut state.session, &mut |session| {
                        let size = surface_size(window);
                        if size.width == 0 || size.height == 0 {
                            return Err("window has zero drawable size".into());
                        }
                        session.engine.borrow_mut().ensure_layout();
                        let rgba = presenter.capture(session, (size.width, size.height), window.scale_factor() as f32);
                        crate::devtools_protocol::encode_png(&rgba, size.width, size.height)
                    });
                    if outcome.handled {
                        window.request_redraw();
                    }
                    if outcome.close_requested {
                        event_loop.exit();
                        return;
                    }
                }
            }
        }
        for state in self.windows.values_mut() {
            let next = state.session.pump();
            let tick = state.session.js.tick_info();
            let wanted = state.session.engine.borrow().needs_update() || tick.wants_frame;
            if wanted {
                state.want_frame();
            }
            need_wait |= tick.pending_io;
            // Session clocks start at different instants. Convert each deadline
            // before comparing it with another window's or the I/O poll interval.
            if let Some(at) = next.and_then(|t| wake_at(t, state.session.now_s())) {
                earliest = Some(earliest.map_or(at, |e| e.min(at)));
            }
            if let Some(at) = state.frame_wake {
                if at <= Instant::now() {
                    state.frame_wake = None;
                    state.window.request_redraw();
                } else {
                    earliest = Some(earliest.map_or(at, |e| e.min(at)));
                }
            }
        }
        self.drain_window_requests(event_loop);
        if need_wait || self.pads_active {
            let poll = Instant::now() + Duration::from_millis(16);
            earliest = Some(earliest.map_or(poll, |e| e.min(poll)));
        }
        event_loop.set_control_flow(earliest.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.trace && !matches!(event, WindowEvent::RedrawRequested) {
            eprintln!("[event] {event:?}");
        }
        if !self.windows.contains_key(&id) {
            return;
        }
        // AT adapters inspect every event before the application does.
        if let Some(state) = self.windows.get_mut(&id) {
            if let Some(a) = state.a11y.as_mut() {
                a.process_event(&state.window, &event);
            }
        }
        match event {
            WindowEvent::CloseRequested => {
                self.close_window(event_loop, id);
                return;
            }
            WindowEvent::RedrawRequested => {
                self.redraw(event_loop, id);
                return;
            }
            // The event's size is ignored: on iOS it is the safe area, not the drawable.
            WindowEvent::Resized(_) => {
                if let Some(state) = self.windows.get_mut(&id) {
                    resize_window_state(state);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(state) = self.windows.get_mut(&id) {
                    resize_window_state(state);
                }
            }
            WindowEvent::Moved(_) => {
                // Possibly onto a display with another refresh rate.
                if let Some(state) = self.windows.get_mut(&id) {
                    state.placement = None;
                }
                return;
            }
            WindowEvent::Occluded(hidden) => {
                if let Some(state) = self.windows.get_mut(&id) {
                    state.pace.hidden = hidden;
                    state.pace.not_before = None;
                    state.presenter.pause(hidden);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                if let Some(s) = self.windows.get_mut(&id) {
                    s.mods = m.state();
                    s.session.set_mods(mods_of(s.mods));
                }
            }
            WindowEvent::Focused(f) => {
                if let Some(s) = self.windows.get_mut(&id) {
                    if !f {
                        s.mods = ModifiersState::empty();
                        s.session.set_mods(mods_of(s.mods));
                    }
                    s.session.set_window_focused(f);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.logical(id, position);
                if let Some(s) = self.windows.get_mut(&id) {
                    s.cursor_pos = position;
                    s.session.pointer_move(x, y);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(s) = self.windows.get_mut(&id) {
                    s.session.pointer_move(-1.0, -1.0);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                    MouseButton::Other(n) => n as u32,
                };
                let (x, y) = self.windows.get(&id).map(|s| {
                    let f = s.window.scale_factor();
                    ((s.cursor_pos.x / f) as f32, (s.cursor_pos.y / f) as f32)
                }).unwrap_or((0.0, 0.0));
                if let Some(s) = self.windows.get_mut(&id) {
                    match state {
                        ElementState::Pressed => s.session.pointer_down(x, y, b),
                        ElementState::Released => s.session.pointer_up(x, y, b),
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (pos, scale) = self.windows.get(&id).map(|s| (s.cursor_pos, s.window.scale_factor())).unwrap_or((PhysicalPosition::new(0.0, 0.0), 1.0));
                let (x, y) = ((pos.x / scale) as f32, (pos.y / scale) as f32);
                // winit: positive y scrolls content down (wheel up); the DOM's deltaY is the opposite.
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => (-dx * 48.0, -dy * 48.0),
                    MouseScrollDelta::PixelDelta(p) => ((-p.x / scale) as f32, ((-p.y / scale) as f32)),
                };
                if let Some(s) = self.windows.get_mut(&id) {
                    s.session.wheel(x, y, dx, dy);
                }
            }
            WindowEvent::Touch(touch) => {
                let s = self.windows.get(&id).map(|g| g.window.scale_factor()).unwrap_or(1.0);
                let (x, y) = ((touch.location.x / s) as f32, (touch.location.y / s) as f32);
                // winit touch ids are 64-bit; DOM touch identifiers are small ints.
                let tid = (touch.id & 0xffff) as u32;
                if let Some(st) = self.windows.get_mut(&id) {
                    if st.session.js.host.borrow().max_touch_points == 0 {
                        st.session.set_max_touch_points(5);
                    }
                    match touch.phase {
                        winit::event::TouchPhase::Started => st.session.touch_start(tid, x, y),
                        winit::event::TouchPhase::Moved => st.session.touch_move(tid, x, y),
                        winit::event::TouchPhase::Ended => st.session.touch_end(tid, x, y),
                        winit::event::TouchPhase::Cancelled => st.session.touch_cancel(tid),
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                // Android Back: the page may cancel it (`keydown` "GoBack"); otherwise leave the app.
                if cfg!(target_os = "android") && event.logical_key == Key::Named(NamedKey::BrowserBack) {
                    if event.state == ElementState::Pressed && !event.repeat {
                        if self.windows.get_mut(&id).is_some_and(|s| s.session.back_requested()) {
                            event_loop.exit();
                        }
                    }
                    return;
                }
                if let Some(s) = self.windows.get_mut(&id) {
                    let k = translate_key(&event, s.mods);
                    match event.state {
                        ElementState::Pressed => s.session.key_down(k),
                        ElementState::Released => s.session.key_up(k),
                    }
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if let Some(s) = self.windows.get_mut(&id) {
                    s.session.text_commit(&text);
                }
            }
            WindowEvent::HoveredFile(path) => {
                let first = !self.windows.get(&id).is_some_and(|s| s.hovered_file);
                if let Some(s) = self.windows.get_mut(&id) {
                    s.hovered_file = true;
                }
                self.dispatch_files(id, if first { "dragenter" } else { "dragover" });
                let _ = path;
            }
            WindowEvent::HoveredFileCancelled => {
                if let Some(s) = self.windows.get_mut(&id) {
                    s.hovered_file = false;
                }
                self.dispatch_files(id, "dragleave");
            }
            WindowEvent::DroppedFile(path) => {
                self.dispatch_drop(id, vec![path]);
            }
            _ => return,
        }
        if let Some(w) = self.windows.get(&id) {
            w.window.request_redraw();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: accesskit_winit::Event) {
        match event.window_event {
            accesskit_winit::WindowEvent::ActionRequested(req) => self.a11y_action(event.window_id, req),
            accesskit_winit::WindowEvent::InitialTreeRequested => {
                // A platform adapter wants the whole tree now instead of on the next repaint.
                if let Some(state) = self.windows.get_mut(&event.window_id) {
                    state.a11y_cache = None;
                    if let Some(a) = state.a11y.as_mut() {
                        if let Some(update) = rendrix_js::host::a11y::update(&state.session.js.host.borrow(), &mut state.a11y_cache) {
                            a.update_if_active(|| update);
                        }
                    }
                }
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let _ = self.start;
    }
}

impl App {
    /// Route a screen-reader action into the same `Session` entry points real input uses.
    /// Unmapped actions are ignored (the tree simply does not advertise them in v1, except
    /// where noted in `docs/COMPATIBILITY.md`).
    fn a11y_action(&mut self, window_id: WindowId, req: accesskit::ActionRequest) {
        use accesskit::{Action, ActionData};
        // Window root carries no actions.
        if req.target_node.0 == 0 {
            return;
        }
        let dom = req.target_node.0.saturating_sub(1) as u32;
        let Some(state) = self.windows.get_mut(&window_id) else { return };
        match req.action {
            Action::Click => {
                let center = state.session.engine.borrow().element_rect(dom).map(|r| (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0));
                if let Some((x, y)) = center {
                    state.session.pointer_down(x, y, 0);
                    state.session.pointer_up(x, y, 0);
                }
            }
            Action::Focus => {
                state.session.engine.borrow_mut().doc.focus_modality_keyboard = true;
                state.session.js.set_focus(Some(dom));
            }
            Action::Blur => state.session.js.set_focus(None),
            Action::Increment => state.session.nudge_range(dom, 1.0),
            Action::Decrement => state.session.nudge_range(dom, -1.0),
            Action::SetValue => {
                let is_range = state.session.engine.borrow().doc.is_range_input(dom);
                if is_range {
                    let v = match &req.data {
                        Some(ActionData::NumericValue(v)) => Some(*v),
                        Some(ActionData::Value(v)) => v.trim().parse().ok(),
                        _ => None,
                    };
                    if let Some(v) = v {
                        state.session.adjust_range(dom, v);
                    }
                } else if let Some(ActionData::Value(v)) = req.data {
                    let v = v.to_string();
                    state.session.engine.borrow_mut().doc.set_form_value(dom, &v);
                    state.session.engine.borrow_mut().reset_caret();
                    state.session.js.fire_input(dom, "insertReplacementText", Some(&v));
                }
            }
            Action::ReplaceSelectedText => {
                if let Some(ActionData::Value(v)) = req.data {
                    let v = v.to_string();
                    let (cur, (a, b)) = {
                        let e = state.session.engine.borrow();
                        let cur = e.doc.value(dom);
                        let sel = e.doc.element(dom).map(|el| (el.form.selection_start.min(el.form.selection_end), el.form.selection_start.max(el.form.selection_end))).unwrap_or((cur.len(), cur.len()));
                        (cur, sel)
                    };
                    let mut next = cur;
                    next.replace_range(a.min(next.len())..b.min(next.len()), &v);
                    state.session.engine.borrow_mut().doc.set_form_value(dom, &next);
                    state.session.engine.borrow_mut().reset_caret();
                    state.session.js.fire_input(dom, "insertReplacementText", Some(&v));
                }
            }
            _ => {
                if self.trace {
                    eprintln!("[a11y] unhandled action {:?}", req.action);
                }
            }
        }
        state.window.request_redraw();
    }
}
