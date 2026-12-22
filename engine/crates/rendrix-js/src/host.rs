//! Native operations behind `__native(op, ...args)`: DOM access, timers, storage, networking, console, window control.

use std::collections::BTreeSet;
use crate::desktop::{find_menu_item, Accelerator, DesktopBackend, DesktopEvent, HeadlessDesktop, NotificationEventKind, NotificationPermission, NotificationRequest, TrayMenuItem, TraySpec};
use crate::engine_trait::{Host, Val};
use crate::media::{MediaClock, MediaOutput, MediaRegistry};
use rendrix_core::Engine;
use rendrix_dom::{MutationKind, NodeId};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use web_time::Instant;

// `crypto.subtle.digest` hash backends (pure Rust, available on native and wasm).
use sha1::Digest as _;

/// Menus nest at most this deep.
const MAX_MENU_DEPTH: usize = 4;

fn parse_tray_menu(value: &serde_json::Value, seen: &mut BTreeSet<String>, depth: usize) -> Result<Vec<TrayMenuItem>, String> {
    let Some(items) = value.as_array() else { return Ok(Vec::new()) };
    if depth >= MAX_MENU_DEPTH {
        return Err(format!("tray menus nest at most {MAX_MENU_DEPTH} levels"));
    }
    let mut out = Vec::with_capacity(items.len());
    for i in items {
        let kind = i["type"].as_str();
        let submenu = parse_tray_menu(&i["submenu"], seen, depth + 1)?;
        let item = TrayMenuItem {
            id: i["id"].as_str().unwrap_or("").to_string(),
            label: i["label"].as_str().unwrap_or("").to_string(),
            enabled: i["enabled"].as_bool().unwrap_or(true),
            separator: kind == Some("separator"),
            checked: (kind == Some("checkbox") && submenu.is_empty()).then(|| i["checked"].as_bool().unwrap_or(false)),
            submenu,
        };
        // Items that can be chosen are told apart by id; a submenu's parent needs none.
        if !item.separator && (item.submenu.is_empty() || !item.id.is_empty()) && (item.id.is_empty() || !seen.insert(item.id.clone())) {
            return Err("every tray menu item needs a unique, non-empty id".to_string());
        }
        out.push(item);
    }
    Ok(out)
}

#[derive(Debug, Clone, Default)]
pub struct Permissions {
    pub network: bool,
    /// Optional host/domain allowlist (e.g. `["api.example.com", "*.example.org"]`). Empty = all hosts when `network` is true.
    pub network_allowlist: Vec<String>,
    /// Allow binding local TCP/HTTP/WebSocket servers.
    pub network_server: bool,
    /// Directories scripts may read from / write to. Empty = no access.
    pub fs_read: Vec<PathBuf>,
    pub fs_write: Vec<PathBuf>,
    /// Show OS notifications (`Notification`).
    pub notifications: bool,
    /// Register system-wide keyboard shortcuts (`rendrix.globalShortcut`).
    pub shortcuts: bool,
    /// Put an icon in the system tray / menu bar (`rendrix.tray`).
    pub tray: bool,
    /// Environment variable read/write allowlists (`["*"]` allows all).
    pub env_read: Vec<String>,
    pub env_write: Vec<String>,
    /// Allow spawning native child processes without a shell.
    pub process: bool,
    /// Optional executable allowlist when `process` is true.
    pub process_allowlist: Vec<String>,
    /// Allow OS keychain credential storage.
    pub keychain: bool,
    /// Reserved explicit capability gates for screen/media capture and background services.
    pub screen_capture: bool,
    pub media_capture: bool,
    pub background_service: bool,
    /// Allow opening SQLite databases at paths outside `:memory:` / app data dir.
    pub db: bool,
    /// Optional per-task execution timeout override (ms).
    pub max_execution_ms: Option<u64>,
    /// Optional JS heap limit override (MiB).
    pub max_memory_mb: Option<usize>,
    /// Optional Content Security Policy metadata string.
    pub csp: Option<String>,
}

impl Permissions {
    pub fn allow_all() -> Permissions {
        Permissions {
            network: true,
            fs_read: vec![PathBuf::from("/")],
            fs_write: vec![],
            notifications: true,
            shortcuts: true,
            tray: true,
            process: true,
            db: true,
            keychain: true,
            background_service: true,
            network_server: true,
            env_read: vec!["*".into()],
            ..Default::default()
        }
    }

    pub fn is_host_allowed(&self, host: &str) -> bool {
        if self.network_allowlist.is_empty() {
            return true;
        }
        let target = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        self.network_allowlist.iter().any(|entry| {
            let pat = entry.trim().to_ascii_lowercase();
            if pat == "*" || pat == target {
                true
            } else if let Some(suffix) = pat.strip_prefix("*.") {
                target == suffix || target.ends_with(&format!(".{suffix}"))
            } else {
                false
            }
        })
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "network": self.network,
            "network_allowlist": self.network_allowlist,
            "network_server": self.network_server,
            "fs_read": self.fs_read.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
            "fs_write": self.fs_write.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
            "notifications": self.notifications,
            "shortcuts": self.shortcuts,
            "tray": self.tray,
            "env_read": self.env_read,
            "env_write": self.env_write,
            "process": self.process,
            "process_allowlist": self.process_allowlist,
            "keychain": self.keychain,
            "screen_capture": self.screen_capture,
            "media_capture": self.media_capture,
            "background_service": self.background_service,
            "db": self.db,
            "max_execution_ms": self.max_execution_ms,
            "max_memory_mb": self.max_memory_mb,
            "csp": self.csp,
        })
    }

    /// Revoke a named permission at runtime (permissions can only be narrowed, never escalated).
    pub fn revoke(&mut self, name: &str) -> bool {
        match name {
            "network" => { self.network = false; true }
            "network_server" => { self.network_server = false; true }
            "fs_read" => { self.fs_read.clear(); true }
            "fs_write" => { self.fs_write.clear(); true }
            "notifications" => { self.notifications = false; true }
            "shortcuts" => { self.shortcuts = false; true }
            "tray" => { self.tray = false; true }
            "env_read" => { self.env_read.clear(); true }
            "env_write" => { self.env_write.clear(); true }
            "process" => { self.process = false; self.process_allowlist.clear(); true }
            "keychain" => { self.keychain = false; true }
            "screen_capture" => { self.screen_capture = false; true }
            "media_capture" => { self.media_capture = false; true }
            "background_service" => { self.background_service = false; true }
            "db" => { self.db = false; true }
            _ => false,
        }
    }
}

/// One cookie in the session jar. `expires` is a Unix timestamp in seconds;
/// `None` means a session cookie (lives until the process exits).
#[derive(Debug, Clone)]
struct CookieEntry {
    value: String,
    expires: Option<f64>,
    secure: bool,
}

impl CookieEntry {
    fn expired(&self) -> bool {
        self.expires.map(|t| t <= now_secs()).unwrap_or(false)
    }
}

/// The document's origin in the single-origin `rendrix://app` runtime.
/// Namespaced with a scheme so an external `http://app/...` host can never collide with it.
const DOC_COOKIE_HOST: &str = "rendrix://app";

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { (m - 3) as i64 } else { (m + 9) as i64 };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parse the common HTTP-date forms used by `Set-Cookie: Expires=...`:
/// RFC 1123 (`Wed, 21 Oct 2015 07:28:00 GMT`), RFC 850 (`Wednesday, 21-Oct-15 07:28:00 GMT`)
/// and asctime (`Wed Oct 21 07:28:00 2015`).
fn parse_http_date(s: &str) -> Option<f64> {
    let normalized: String = s
        .trim()
        .chars()
        .map(|c| if c == ',' || c == '-' { ' ' } else { c })
        .collect();
    let parts: Vec<&str> = normalized.split_whitespace().collect();
    let time_i = parts.iter().position(|p| p.contains(':'))?;
    let mut time = parts[time_i].split(':');
    let hh: i64 = time.next()?.parse().ok()?;
    let mm: i64 = time.next()?.parse().ok()?;
    let ss: i64 = time.next()?.parse().ok()?;
    let month_names = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month_i = parts.iter().position(|p| {
        let p = p.get(..3).unwrap_or(p).to_ascii_lowercase();
        month_names.iter().position(|m| *m == p).is_some()
    })?;
    let month = month_names.iter().position(|m| *m == parts[month_i].get(..3).unwrap_or(parts[month_i]).to_ascii_lowercase())? as u32 + 1;
    let numbers: Vec<i64> = parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != time_i)
        .filter_map(|(_, p)| p.parse::<i64>().ok())
        .collect();
    // In all three accepted formats the day precedes the year, so the first
    // 1..=31 token is the day and the last numeric token is the year.
    let day = numbers.iter().find(|n| **n >= 1 && **n <= 31)? as &i64;
    let day = *day as u32;
    let raw_year = *numbers.last()?;
    let year = if raw_year < 100 {
        if raw_year < 70 { raw_year + 2000 } else { raw_year + 1900 }
    } else {
        raw_year
    };
    Some((days_from_civil(year, month, day) * 86400 + hh * 3600 + mm * 60 + ss) as f64)
}

#[derive(Debug, Clone, PartialEq)]
pub enum WindowCommand {
    SetTitle(String),
    Close,
    Resize(f32, f32),
    Quit,
    SetMinSize(f32, f32),
    SetMaxSize(f32, f32),
    SetPosition(f32, f32),
    SetAlwaysOnTop(bool),
    SetDecorations(bool),
    SetResizable(bool),
    SetClickThrough(bool),
    SetTransparent(bool),
    SetFullscreen(bool),
    Minimize,
    Maximize,
    Unmaximize,
    Focus,
    Center,
    SetTaskbarProgress(String, f32),
    SetBadge(String),
    Relaunch,
}

/// A completed (or in-progress, for streams/sockets) host-side async operation.
///
/// All async completions travel over this one channel, which the frame driver already polls
/// every tick (`poll_fetches` → `__rendrix_fetchDone`). Streaming/system events are tagged in
/// `status_text` and routed by the prelude before the fetch map is consulted:
/// - plain fetches: `status_text` is the HTTP reason phrase (or `""` for failures, with `error` set);
/// - `"rendrix:dialog"`: one-shot file-dialog result, `body` is JSON (`string[] | null`);
/// - `"rendrix:ws-open"`, `"rendrix:ws-message"`, `"rendrix:ws-close"`, `"rendrix:ws-error"`:
///   WebSocket lifecycle (see `DomHost::start_ws`);
/// - `"rendrix:update"`: app-update manifest payload.
/// Dedicated `__rendrix_wsDone` / `__rendrix_dialogDone` entry points would be nicer; until the
/// event-loop owner (`runtime.rs`) grows them, this multiplexing keeps every async API working
/// without touching the frame pump.
pub struct FetchResult {
    pub id: u32,
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub error: Option<String>,
    /// Whether delivering this item releases one `pending_fetches` slot. One-shot operations
    /// (`true`) acquire a slot when they start; streaming WebSocket messages (`false`) ride on
    /// the slot acquired at connect time, released by the close event.
    pub releases_slot: bool,
}

/// System-event tags (see `FetchResult`).
pub const TAG_DIALOG: &str = "rendrix:dialog";
pub const TAG_WS_OPEN: &str = "rendrix:ws-open";
pub const TAG_WS_MESSAGE: &str = "rendrix:ws-message";
pub const TAG_WS_CLOSE: &str = "rendrix:ws-close";
pub const TAG_WS_ERROR: &str = "rendrix:ws-error";
pub const TAG_UPDATE: &str = "rendrix:update";
pub const TAG_DB: &str = "rendrix:db";
pub const TAG_NET: &str = "rendrix:net";
/// Maximum WebSocket messages delivered to script per frame; the rest wait for the next tick.
pub const WS_MAX_PER_TICK: usize = 16;

/// One outbound HTTP request handed to a platform backend (see `DomHost::http_backend`). The backend
/// completes it by sending exactly one `FetchResult` (with `releases_slot: true`) on `reply`.
pub struct HttpRequest {
    pub id: u32,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub reply: Sender<FetchResult>,
}

pub type HttpBackend = Rc<dyn Fn(HttpRequest)>;

/// A platform's own WebSocket, for targets where the engine cannot open a socket itself (see
/// [`DomHost::set_socket_backend`]).
///
/// The host keeps every piece of frame-loop bookkeeping — the `pending_fetches` slot the connect
/// acquired, the per-frame delivery cap, and the event ordering script sees — and the backend only
/// opens, writes, closes and reports. Each socket is identified by the id script's `WebSocket`
/// object was created with, and every event the backend reports for it travels over `events` as a
/// [`FetchResult`] tagged in `status_text` (`TAG_WS_OPEN`/`MESSAGE`/`CLOSE`/`ERROR`): exactly the
/// sequence the native thread sends, so open → message… → close is preserved. A socket reports
/// exactly one terminal event (`CLOSE` or `ERROR`) and nothing after it; that event must release
/// the connect slot.
pub trait SocketBackend {
    /// Start connecting. Report later events on `events`; never block.
    fn connect(&self, id: u32, url: &str, protocols: &[String], origin: Option<&str>, events: Sender<FetchResult>);
    /// Write one message to an open socket. `Err` means the socket is gone (script sees
    /// `InvalidStateError`).
    fn send(&self, id: u32, data: &[u8], is_text: bool) -> Result<(), String>;
    /// Start a close handshake. The backend reports the resulting `CLOSE` event on its own.
    fn close(&self, id: u32, code: u16, reason: &str);
}

/// Where `localStorage`/`sessionStorage` really live on this platform (see
/// [`DomHost::set_storage_backend`]).
///
/// The host keeps both areas in memory and treats that copy as authoritative, so script reads
/// never wait on the platform. A backend is what makes the copy durable: it seeds the mirror at
/// startup ([`StorageBackend::load`]) and hears about every change afterwards. Native builds have
/// no backend — they commit to SQLite instead (see [`crate::store`]) — and the web target's backend
/// forwards each change to the page, which owns the browser's `Storage` objects.
pub trait StorageBackend {
    /// Everything `area` ("local" or "session") already holds, to seed the host's mirror.
    fn load(&self, area: &str) -> Vec<(String, String)>;
    fn set(&self, area: &str, key: &str, value: &str);
    fn remove(&self, area: &str, key: &str);
    fn clear(&self, area: &str);
}

/// Size limit for one app's `localStorage`: 5 MiB of UTF-8 bytes counted over every key and value,
/// the quota a browser gives one origin. Enforced on every write, on every target, in the host's
/// mirror — so it holds for the page-backed web backend as well (see docs/STORAGE.md).
pub const STORAGE_QUOTA: u64 = 5 * 1024 * 1024;

#[derive(Default)]
struct Storage {
    local: BTreeMap<String, String>,
    session: BTreeMap<String, String>,
    /// Native only: the SQLite database behind `localStorage`. `None` when persistence is disabled
    /// (tests, `disable_storage_persistence`) or the file could not be opened — then storage still
    /// works for the life of the process and the app is told nothing, as a browser with storage
    /// blocked would.
    #[cfg(not(target_arch = "wasm32"))]
    db: Option<crate::store::Store>,
}

impl Storage {
    fn area(&mut self, name: &str) -> &mut BTreeMap<String, String> {
        if name == "session" {
            &mut self.session
        } else {
            &mut self.local
        }
    }

    /// Bytes the `local` area holds: every key plus value, UTF-8 (the quota's unit).
    fn local_bytes(&self) -> u64 {
        self.local.iter().map(|(k, v)| (k.len() + v.len()) as u64).sum()
    }

    /// Store one pair. Fails (and leaves memory and disk untouched) on quota or I/O, so script sees
    /// a `QuotaExceededError`/`UnknownError` instead of a value that silently never persisted.
    fn put(&mut self, area: &str, key: String, value: String) -> Result<(), String> {
        // The in-memory mirror can be stale after another instance frees space.
        // Let SQLite check the shared quota under its write lock.
        #[cfg(not(target_arch = "wasm32"))]
        if area != "session" {
            if let Some(db) = &mut self.db {
                db.put(&key, &value).map_err(|e| e.message(&key))?;
                self.local.insert(key, value);
                return Ok(());
            }
        }
        if area != "session" {
            let replaced = self.local.get(&key).map(|v| (key.len() + v.len()) as u64).unwrap_or(0);
            let total = self.local_bytes().saturating_sub(replaced) + (key.len() + value.len()) as u64;
            if total > STORAGE_QUOTA {
                return Err(format!(
                    "QuotaExceededError: localStorage holds {} of {STORAGE_QUOTA} bytes; '{key}' needs {} more",
                    total - (key.len() + value.len()) as u64,
                    (key.len() + value.len()) as u64
                ));
            }
        }
        self.area(area).insert(key, value);
        Ok(())
    }

    fn remove(&mut self, area: &str, key: &str) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        if area != "session" {
            if let Some(db) = &mut self.db {
                db.remove(key).map_err(|e| e.message(key))?;
            }
        }
        self.area(area).remove(key);
        Ok(())
    }

    fn clear(&mut self, area: &str) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        if area != "session" {
            if let Some(db) = &mut self.db {
                db.clear().map_err(|e| e.message(""))?;
            }
        }
        self.area(area).clear();
        Ok(())
    }
}

/// `<base>/Rendrix/<app>`: the per-app data directory. `RENDRIX_STORAGE_DIR` overrides the base so
/// tests and portable installs can keep an app's state next to it.
#[cfg(not(target_arch = "wasm32"))]
fn storage_dir(app_name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("RENDRIX_STORAGE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_DATA_HOME")).map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let safe: String = app_name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    Some(base.join("Rendrix").join(safe))
}

pub struct DomHost {
    #[cfg(not(target_arch = "wasm32"))]
    lifetime: crate::lifetime::Lifetime,
    pub(crate) paths: RefCell<rendrix_gfx::canvas::PathStore>,
    #[cfg(not(target_arch = "wasm32"))]
    pub gpu: RefCell<crate::webgpu::Gpu>,
    pub engine: Rc<RefCell<Engine>>,
    start: Instant,
    pub timers: BTreeMap<u32, (f64, Option<f64>)>,
    pub raf_requested: bool,
    pub console: Vec<(String, String)>,
    /// Monotonic count of console entries ever pushed (survives ring draining at 2000).
    pub console_seq: u64,
    pub echo_console: bool,
    storage: Storage,
    /// The platform's real storage, when it is not a file (see [`StorageBackend`]).
    storage_backend: Option<Rc<dyn StorageBackend>>,
    fetch_tx: Sender<FetchResult>,
    fetch_rx: Receiver<FetchResult>,
    cookie_tx: Sender<(String, Vec<String>)>,
    cookie_rx: Receiver<(String, Vec<String>)>,
    pub pending_fetches: usize,
    pub immediate_fetches: Vec<FetchResult>,
    pub permissions: Permissions,
    pub window_commands: Vec<WindowCommand>,
    /// `window.open(url, target, features)` requests waiting for the platform shell to create
    /// a window. Drained by `window.rs`; kept out of `WindowCommand` so the frame pump's
    /// exhaustive match is untouched.
    pub window_open_requests: Vec<WindowOpenRequest>,
    /// `window.close()` on a secondary window (main-window close still uses `WindowCommand::Close`).
    pub window_close_requests: Vec<u32>,
    pub clipboard: String,
    /// Connected gamepads as a JSON array in Gamepad-API shape (`index`, `id`, `axes`, `buttons`); read by `navigator.getGamepads()`.
    pub gamepads_json: String,
    /// `navigator.maxTouchPoints` (0 on devices without a touch screen).
    pub max_touch_points: u32,
    /// The platform's own WebSocket implementation, when it has one (see [`SocketBackend`]).
    socket_backend: Option<Rc<dyn SocketBackend>>,
    /// Browser/platform HTTP implementation (wasm has no threads or sockets); native builds use `ureq`.
    pub http_backend: Option<HttpBackend>,
    /// Randomness source for `crypto.getRandomValues` where the OS RNG is not reachable from Rust (wasm).
    pub rng: Option<Box<dyn FnMut() -> f64>>,
    /// `rendrix.shell.openExternal(url)` requests the platform shell should open (wasm; native spawns the OS handler directly).
    pub external_urls: Vec<String>,
    pub quit_requested: bool,
    pub app_name: String,
    /// Test seam: when set, `dialog_open`/`dialog_save` resolve immediately with this value
    /// (`Some(paths)` = user picked, `None` = user cancelled) instead of showing OS UI.
    dialog_mock: Option<Option<Vec<String>>>,
    /// The OS backend installed by a native shell; `None` keeps [`DomHost::headless_desktop`].
    desktop: Option<Box<dyn DesktopBackend>>,
    /// The default in-memory backend. Tests read what was requested and inject user actions here.
    pub headless_desktop: HeadlessDesktop,
    live_notifications: BTreeSet<u32>,
    permission_pending: bool,
    shortcuts: BTreeMap<String, Accelerator>,
    tray: Option<TraySpec>,
    /// Overflow for WebSocket events beyond `WS_MAX_PER_TICK`; oldest first.
    pub(crate) ws_overflow: VecDeque<FetchResult>,
    ws_cmds: HashMap<u32, Sender<WsCommand>>,
    #[cfg(not(target_arch = "wasm32"))]
    ws_owners: HashMap<u32, std::sync::Arc<crate::socket::SocketOwner>>,
    /// Files verified and staged by `start_update_download` in this session (canonical path -> SHA-256 hex).
    /// `update_install` refuses any path not present here so scripts cannot replace/exec/delete arbitrary files.
    #[cfg(not(target_arch = "wasm32"))]
    staged_updates: std::sync::Arc<StagedUpdates>,
    /// Session cookie jar: host → name → entry with value and optional expiry. No persistence,
    /// but `Max-Age`/`Expires` are honoured and expired cookies are dropped on access.
    cookie_jar: HashMap<String, HashMap<String, CookieEntry>>,
    /// Accessibility preferences: what `matchMedia` answers for `prefers-reduced-motion` and
    /// `prefers-contrast`. A platform that can ask the real system (the browser can) calls
    /// [`DomHost::set_media_prefs`]; otherwise these come from `RENDRIX_REDUCED_MOTION=1` /
    /// `RENDRIX_CONTRAST_MORE=1` at startup.
    pub prefs_reduced_motion: bool,
    pub prefs_contrast_more: bool,
    pub prefs_contrast_less: bool,
    /// `<audio>`/`<video>` loading, decoding and playback (see [`crate::media`]).
    pub media: MediaRegistry,
    #[cfg(not(target_arch = "wasm32"))]
    pub crypto_keys: crate::crypto_ext::CryptoKeyStore,
    #[cfg(not(target_arch = "wasm32"))]
    pub fs_state: crate::fs_ext::FsState,
    #[cfg(not(target_arch = "wasm32"))]
    pub sys_state: crate::sys::SysState,
    #[cfg(not(target_arch = "wasm32"))]
    pub db_state: crate::db::DbState,
    #[cfg(not(target_arch = "wasm32"))]
    pub net_state: crate::net::NetState,
    pub mobile_backend: Box<dyn crate::mobile::MobileBackend>,
    pub mobile_lifecycle: String,
    pub window_state_json: String,
    pub cached_memory_stats: String,
    pub pending_gc: bool,
    pub pending_memory_limit: Option<usize>,
}

/// A secondary-window request from script (`window.open`).
#[derive(Debug, Clone, PartialEq)]
pub struct WindowOpenRequest {
    pub id: u32,
    pub url: String,
    pub target: String,
    pub features: String,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Clone)]
enum WsCommand {
    Send(Vec<u8>, bool),
    Close(u16, String),
}

pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    sha1::Sha1::digest(data).into()
}

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn id(args: &[Val], i: usize) -> Result<NodeId, String> {
    args.get(i).and_then(|v| v.as_f64()).map(|n| n as NodeId).ok_or_else(|| format!("argument {i} must be a node id"))
}

fn opt_id(args: &[Val], i: usize) -> Option<NodeId> {
    match args.get(i) {
        Some(Val::Num(n)) => Some(*n as NodeId),
        _ => None,
    }
}

fn s(args: &[Val], i: usize) -> String {
    match args.get(i) {
        Some(Val::Str(s)) => s.clone(),
        Some(Val::Num(n)) => n.to_string(),
        Some(Val::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn ids(v: Vec<NodeId>) -> Val {
    Val::List(v.into_iter().map(|i| Val::Num(i as f64)).collect())
}

fn rect_val(r: Option<[f32; 4]>) -> Val {
    match r {
        Some(r) => Val::List(r.iter().map(|v| Val::Num(*v as f64)).collect()),
        None => Val::Null,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct StagedUpdates(std::sync::Mutex<BTreeMap<PathBuf, String>>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StagedUpdates {
    fn drop(&mut self) {
        for path in self.0.get_mut().unwrap_or_else(|e| e.into_inner()).keys() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl DomHost {
    pub fn new(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions) -> DomHost {
        DomHost::build(engine, app_name, permissions, true)
    }

    /// A host with no durable storage and no data-directory side effects (tests and benchmarks).
    pub fn in_memory(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions) -> DomHost {
        DomHost::build(engine, app_name, permissions, false)
    }

    // `durable` only drives the native SQLite open; the web target keeps its areas in memory.
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
    pub(crate) fn build(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions, durable: bool) -> DomHost {
        let (fetch_tx, fetch_rx) = channel();
        let (cookie_tx, cookie_rx) = channel();
        // `mut` is needed only where a durable store is wired up (native, or the web hook).
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut storage = Storage::default();
        // Native: localStorage is a SQLite database in the per-user data directory, keyed by app
        // name (see `crate::store` and docs/STORAGE.md). The web target keeps its areas in memory
        // and backs them with the page's own Web Storage through a [`StorageBackend`].
        #[cfg(not(target_arch = "wasm32"))]
        let db_dir = durable.then(|| storage_dir(app_name)).flatten();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(dir) = &db_dir {
            match crate::store::Store::open(&dir.join("storage.db")) {
                Ok(mut db) => {
                    db.import_legacy(dir);
                    storage.local = db.load().unwrap_or_default();
                    storage.db = Some(db);
                }
                Err(e) => eprintln!("rendrix: localStorage will not survive this run: {e}"),
            }
        }
        DomHost {
            #[cfg(not(target_arch = "wasm32"))]
            lifetime: Default::default(),
            paths: RefCell::default(),
            #[cfg(not(target_arch = "wasm32"))]
            gpu: RefCell::default(),
            engine,
            start: Instant::now(),
            timers: BTreeMap::new(),
            raf_requested: false,
            console: Vec::new(),
            console_seq: 0,
            echo_console: true,
            storage,
            storage_backend: None,
            fetch_tx,
            fetch_rx,
            cookie_tx,
            cookie_rx,
            pending_fetches: 0,
            immediate_fetches: Vec::new(),
            permissions,
            window_commands: Vec::new(),
            window_open_requests: Vec::new(),
            window_close_requests: Vec::new(),
            clipboard: String::new(),
            gamepads_json: "[]".to_string(),
            max_touch_points: 0,
            socket_backend: None,
            http_backend: None,
            rng: None,
            external_urls: Vec::new(),
            quit_requested: false,
            app_name: app_name.to_string(),
            dialog_mock: None,
            desktop: None,
            headless_desktop: HeadlessDesktop::default(),
            live_notifications: BTreeSet::new(),
            permission_pending: false,
            shortcuts: BTreeMap::new(),
            tray: None,
            ws_overflow: VecDeque::new(),
            ws_cmds: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            ws_owners: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            staged_updates: Default::default(),
            cookie_jar: HashMap::new(),
            prefs_reduced_motion: detect_reduced_motion(),
            prefs_contrast_more: detect_contrast_more(),
            prefs_contrast_less: false,
            media: MediaRegistry::new(),
            #[cfg(not(target_arch = "wasm32"))]
            crypto_keys: crate::crypto_ext::CryptoKeyStore::new(),
            #[cfg(not(target_arch = "wasm32"))]
            fs_state: crate::fs_ext::FsState::new(),
            #[cfg(not(target_arch = "wasm32"))]
            sys_state: crate::sys::SysState::new(),
            #[cfg(not(target_arch = "wasm32"))]
            db_state: crate::db::DbState::new(db_dir.as_deref()),
            #[cfg(not(target_arch = "wasm32"))]
            net_state: crate::net::NetState::new(),
            mobile_backend: Box::new(crate::mobile::UnsupportedMobileBackend),
            mobile_lifecycle: "active".to_string(),
            window_state_json: "{}".to_string(),
            cached_memory_stats: "{}".to_string(),
            pending_gc: false,
            pending_memory_limit: None,
        }
    }

    /// Test seam for file dialogs: `Some(paths)` resolves with those paths, `None` cancels.
    /// `clear` restores real OS dialogs.
    pub fn set_dialog_mock(&mut self, result: Option<Option<Vec<String>>>) {
        self.dialog_mock = result;
    }

    // ----- desktop shell services ---------------------------------------------------------

    /// Install the OS backend (native window driver only).
    pub fn set_desktop_backend(&mut self, backend: Box<dyn DesktopBackend>) {
        self.desktop = Some(backend);
    }

    fn desktop(&mut self) -> &mut dyn DesktopBackend {
        match self.desktop.as_mut() {
            Some(b) => b.as_mut(),
            None => &mut self.headless_desktop,
        }
    }

    /// Hand the OS backend over to another runtime (hot reload), withdrawing this script's
    /// shortcuts and tray icon. [`DomHost::adopt_desktop_backend`] restores them if it comes back.
    pub fn release_desktop_backend(&mut self) -> Option<Box<dyn DesktopBackend>> {
        let names: Vec<Accelerator> = self.shortcuts.values().cloned().collect();
        let had_tray = self.tray.is_some();
        for a in &names {
            self.desktop().unregister_shortcut(a);
        }
        if had_tray {
            self.desktop().remove_tray();
        }
        self.desktop.take()
    }

    pub fn adopt_desktop_backend(&mut self, backend: Option<Box<dyn DesktopBackend>>) {
        let Some(backend) = backend else { return };
        self.desktop = Some(backend);
        let names: Vec<Accelerator> = self.shortcuts.values().cloned().collect();
        let tray = self.tray.clone();
        for a in &names {
            if let Err(e) = self.desktop().register_shortcut(a) {
                eprintln!("[rendrix] could not restore shortcut {}: {e}", a.canonical());
            }
        }
        if let Some(t) = tray {
            if let Err(e) = self.desktop().set_tray(&t) {
                eprintln!("[rendrix] could not restore the tray icon: {e}");
            }
        }
    }

    /// An OS backend is installed and something can still call back, so the loop must poll it.
    pub fn desktop_needs_poll(&self) -> bool {
        self.desktop.as_ref().is_some_and(|d| d.needs_polling()) && (!self.shortcuts.is_empty() || self.tray.is_some() || !self.live_notifications.is_empty() || self.permission_pending)
    }

    pub fn desktop_events_queued(&self) -> bool {
        self.desktop.is_none() && self.headless_desktop.has_events()
    }

    /// Events to deliver to script, filtered to registrations that are still live.
    pub fn take_desktop_events(&mut self) -> Vec<DesktopEvent> {
        let mut events = self.desktop().poll();
        let reports_dismissal = self.desktop().reports_dismissal();
        events.retain(|e| match e {
            DesktopEvent::Notification { id, kind } => match kind {
                NotificationEventKind::Close | NotificationEventKind::Error => self.live_notifications.remove(id),
                NotificationEventKind::Show if !reports_dismissal => self.live_notifications.remove(id),
                _ => self.live_notifications.contains(id),
            },
            DesktopEvent::Shortcut(name) => self.shortcuts.contains_key(name),
            DesktopEvent::TrayClick => self.tray.is_some(),
            DesktopEvent::TraySelect(id) => match self.tray.as_mut().and_then(|t| find_menu_item(&mut t.menu, id)) {
                Some(item) => {
                    // The backends flip a checkable item themselves; mirror it here.
                    item.checked = item.checked.map(|c| !c);
                    true
                }
                None => false,
            },
            DesktopEvent::PermissionChanged => std::mem::take(&mut self.permission_pending),
        });
        events
    }

    /// Platforms with no OS shell backend refuse these APIs rather than pretending.
    const NO_SHELL_SERVICES: bool = cfg!(target_os = "android");

    /// The checked state of a tray menu item, for checkable items.
    pub(crate) fn tray_item_checked(&mut self, id: &str) -> Option<bool> {
        self.tray.as_mut().and_then(|t| find_menu_item(&mut t.menu, id)).and_then(|i| i.checked)
    }

    /// `"denied"` unless the app declares the `notifications` permission, then whatever the
    /// platform says (`"default"` until the user answers a browser's or iOS's prompt).
    fn notification_permission(&self) -> &'static str {
        if !self.permissions.notifications || Self::NO_SHELL_SERVICES {
            return "denied";
        }
        self.desktop.as_ref().map_or_else(|| self.headless_desktop.permission(), |d| d.permission()).name()
    }

    /// Returns whether an answer is still to come.
    fn request_notification_permission(&mut self) -> bool {
        if self.notification_permission() != NotificationPermission::Default.name() {
            return false;
        }
        if !self.permission_pending {
            self.permission_pending = true;
            self.desktop().request_permission();
        }
        true
    }

    fn require(allowed: bool, name: &str) -> Result<(), String> {
        if Self::NO_SHELL_SERVICES {
            return Err(format!("{name} is only available on desktop"));
        }
        if !allowed {
            return Err(format!("not permitted: add \"{name}\": true to \"permissions\" in rendrix.json"));
        }
        Ok(())
    }

    /// Bytes behind an `icon` option: a `data:` URL or a bundled asset.
    fn icon_bytes(&self, url: &str) -> Option<Vec<u8>> {
        if url.is_empty() {
            return None;
        }
        if let Some(data) = url.strip_prefix("data:") {
            let (meta, body) = data.split_once(',')?;
            return meta.ends_with(";base64").then(|| base64_decode(body)).flatten();
        }
        let path = url.strip_prefix("rendrix://app/").unwrap_or(url).trim_start_matches("./").trim_start_matches('/');
        self.engine.borrow().read_asset(path)
    }

    fn show_notification(&mut self, id: u32, opts_json: &str) -> Result<(), String> {
        Self::require(self.permissions.notifications, "notifications")?;
        if self.notification_permission() != "granted" {
            return Err("notification permission has not been granted".to_string());
        }
        let o: serde_json::Value = serde_json::from_str(opts_json).map_err(|e| e.to_string())?;
        let text = |k: &str| o[k].as_str().unwrap_or("").to_string();
        let request = NotificationRequest {
            id,
            app_name: self.app_name.clone(),
            title: text("title"),
            body: text("body"),
            tag: text("tag"),
            silent: o["silent"].as_bool().unwrap_or(false),
            icon: self.icon_bytes(&text("icon")),
        };
        self.desktop().notify(&request)?;
        self.live_notifications.insert(id);
        Ok(())
    }

    fn close_notification(&mut self, id: u32) {
        if self.live_notifications.remove(&id) {
            self.desktop().close_notification(id);
        }
    }

    fn register_shortcut(&mut self, text: &str) -> Result<String, String> {
        Self::require(self.permissions.shortcuts, "shortcuts")?;
        let accelerator = Accelerator::parse(text)?;
        let name = accelerator.canonical();
        if self.shortcuts.contains_key(&name) {
            return Err(format!("shortcut '{text}' is already registered"));
        }
        self.desktop().register_shortcut(&accelerator)?;
        self.shortcuts.insert(name.clone(), accelerator);
        Ok(name)
    }

    fn unregister_shortcut(&mut self, name: &str) {
        if let Some(a) = self.shortcuts.remove(name) {
            self.desktop().unregister_shortcut(&a);
        }
    }

    fn set_tray(&mut self, spec_json: &str) -> Result<(), String> {
        Self::require(self.permissions.tray, "tray")?;
        let o: serde_json::Value = serde_json::from_str(spec_json).map_err(|e| e.to_string())?;
        let icon_url = o["icon"].as_str().unwrap_or("");
        let icon = self.icon_bytes(icon_url);
        if !icon_url.is_empty() && icon.is_none() {
            return Err(format!("tray icon '{icon_url}' is not a bundled asset or base64 data URL"));
        }
        let menu = parse_tray_menu(&o["menu"], &mut BTreeSet::new(), 0)?;
        let spec = TraySpec { tooltip: o["tooltip"].as_str().unwrap_or("").to_string(), icon, menu };
        self.desktop().set_tray(&spec)?;
        self.tray = Some(spec);
        Ok(())
    }

    fn remove_tray(&mut self) {
        if self.tray.take().is_some() {
            self.desktop().remove_tray();
        }
    }

    /// Route WebSockets to the platform's own implementation instead of a thread per socket.
    pub fn set_socket_backend(&mut self, backend: Rc<dyn SocketBackend>) {
        self.socket_backend = Some(backend);
    }

    /// The user's accessibility preferences, as the platform sees them. Also drives the style
    /// engine, so `@media (prefers-reduced-motion: reduce)` in a stylesheet follows it.
    pub fn set_media_prefs(&mut self, reduced_motion: bool, contrast_more: bool, contrast_less: bool) {
        self.prefs_reduced_motion = reduced_motion;
        self.prefs_contrast_more = contrast_more;
        self.prefs_contrast_less = contrast_less;
        self.engine.borrow_mut().set_reduced_motion(reduced_motion);
    }

    /// Disable persistence of localStorage (tests): values live in memory only.
    pub fn disable_storage_persistence(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.storage.db = None;
        }
    }

    /// Hand storage to the platform: seed both areas from what it already holds and mirror every
    /// later change out to it. Replaces the native SQLite store, so nothing writes both.
    pub fn set_storage_backend(&mut self, backend: Rc<dyn StorageBackend>) {
        for area in ["local", "session"] {
            let loaded = backend.load(area);
            self.storage.area(area).extend(loaded);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.storage.db = None;
        }
        self.storage_backend = Some(backend);
    }

    /// A change the platform saw in the real storage (the boot snapshot, or a `storage` event
    /// from another tab): make script reads see it. Never echoed back to the platform.
    pub fn storage_apply(&mut self, area: &str, key: Option<&str>, value: Option<&str>) {
        let map = self.storage.area(area);
        match (key, value) {
            (Some(k), Some(v)) => {
                map.insert(k.to_string(), v.to_string());
            }
            (Some(k), None) => {
                map.remove(k);
            }
            (None, _) => map.clear(),
        }
    }

    /// Mirror one change out to the platform, when one is installed. Native builds have already
    /// committed it in [`Storage::put`] and have no backend.
    fn storage_changed(&mut self, area: &str, key: Option<&str>, value: Option<&str>) {
        if let Some(backend) = &self.storage_backend {
            match (key, value) {
                (Some(k), Some(v)) => backend.set(area, k, v),
                (Some(k), None) => backend.remove(area, k),
                (None, _) => backend.clear(area),
            }
        }
    }

    pub fn now_ms(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }

    /// Where played `<audio>`/`<video>` sends sound. Silently in memory unless a windowed shell
    /// asks for the OS output device; no test or headless run ever opens one.
    pub fn set_media_output(&mut self, output: MediaOutput) {
        self.media.set_output(output);
    }

    /// Use a clock that only [`DomHost::media_advance`] moves (tests).
    pub fn set_media_clock(&mut self, clock: MediaClock) {
        self.media.set_clock(clock);
    }

    /// Advance every hardware-free sink by `ms` of media time, as a device would.
    pub fn media_advance(&mut self, ms: f64) {
        self.media.advance(ms);
    }

    /// Pump media once per frame and hand back the events to dispatch, in order.
    pub fn media_pump(&mut self) -> Vec<(NodeId, &'static str)> {
        let engine = self.engine.clone();
        self.media.pump(&engine);
        self.media.take_events()
    }

    /// A media element that just got a `src` (or entered the document) starts loading, as on the
    /// web — except that the load starts on insertion or on the `src` attribute rather than on
    /// the markup scan, which for a bundled document is the same moment.
    fn autoload_media(&mut self, node: NodeId) {
        let engine = self.engine.clone();
        let (tag, src, connected) = {
            let e = engine.borrow();
            (e.doc.tag(node).unwrap_or("").to_string(), e.doc.get_attr(node, "src").map(str::to_string), e.doc.is_connected(node))
        };
        if !connected || (tag != "audio" && tag != "video") {
            return;
        }
        let Some(src) = src else { return };
        if self.media.src_of(node) == Some(src.as_str()) {
            return;
        }
        let network = self.permissions.network;
        self.media.set_src(node, &src, &engine, network);
    }

    pub fn take_console(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.console)
    }

    /// Timers whose deadline has passed; one-shot timers are removed, intervals re-armed.
    pub fn take_due_timers(&mut self, now_ms: f64) -> Vec<u32> {
        let due: Vec<u32> = self.timers.iter().filter(|(_, (t, _))| *t <= now_ms).map(|(i, _)| *i).collect();
        for i in &due {
            if let Some((t, interval)) = self.timers.get(i).copied() {
                match interval {
                    Some(iv) => {
                        self.timers.insert(*i, ((t + iv).max(now_ms + 1.0), Some(iv)));
                    }
                    None => {
                        self.timers.remove(i);
                    }
                }
            }
        }
        due
    }

    pub fn next_timer_ms(&self) -> Option<f64> {
        self.timers.values().map(|(t, _)| *t).fold(None, |a: Option<f64>, t| Some(a.map_or(t, |x| x.min(t))))
    }

    pub fn poll_fetches(&mut self) -> Vec<FetchResult> {
        let mut out = std::mem::take(&mut self.immediate_fetches);
        // Harvest session cookies first so follow-up requests in the same tick see them.
        while let Ok((host, values)) = self.cookie_rx.try_recv() {
            self.apply_cookies(&host, &values);
        }
        // Oldest overflowed socket events first, preserving per-socket FIFO order (including CLOSE/ERROR).
        let mut budget = WS_MAX_PER_TICK;
        while let Some(front) = self.ws_overflow.front() {
            if front.status_text == TAG_WS_MESSAGE {
                if budget == 0 {
                    break;
                }
                budget -= 1;
            }
            let r = self.ws_overflow.pop_front().expect("checked front");
            if r.releases_slot {
                self.pending_fetches = self.pending_fetches.saturating_sub(1);
            }
            out.push(r);
        }
        while let Ok(r) = self.fetch_rx.try_recv() {
            if r.status_text == TAG_WS_CLOSE || r.status_text == TAG_WS_ERROR {
                self.ws_cmds.remove(&r.id);
                #[cfg(not(target_arch = "wasm32"))]
                self.ws_owners.remove(&r.id);
            }
            let is_ws = matches!(r.status_text.as_str(), TAG_WS_OPEN | TAG_WS_MESSAGE | TAG_WS_CLOSE | TAG_WS_ERROR);
            if is_ws {
                let queued_for_socket = self.ws_overflow.iter().any(|q| q.id == r.id);
                if queued_for_socket || (r.status_text == TAG_WS_MESSAGE && budget == 0) {
                    self.ws_overflow.push_back(r);
                    continue;
                }
                if r.status_text == TAG_WS_MESSAGE {
                    budget -= 1;
                }
            }
            if r.releases_slot {
                self.pending_fetches = self.pending_fetches.saturating_sub(1);
            }
            out.push(r);
        }
        out
    }

    /// A uniform f64 in [0, 1) from the operating system's CSPRNG (backs `crypto.getRandomValues`).
    #[cfg(target_arch = "wasm32")]
    fn rand(&mut self) -> f64 {
        match self.rng.as_mut() {
            Some(f) => f(),
            None => panic!("no random number source installed for this platform"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn rand(&mut self) -> f64 {
        let mut buf = [0u8; 8];
        if getrandom::getrandom(&mut buf).is_err() {
            // Never fall back to a predictable source for crypto: fail loudly instead.
            panic!("the operating system random number generator is unavailable");
        }
        (u64::from_le_bytes(buf) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn start_fetch(&mut self, fid: u32, url: String, method: String, headers: Vec<(String, String)>, body: Option<Vec<u8>>) {
        let done = |id, status: u16, text: &str, headers: Vec<(String, String)>, body: Vec<u8>| FetchResult { id, status, status_text: text.to_string(), headers, body, error: None, releases_slot: true };
        let fail = |id, msg: String| FetchResult { id, status: 0, status_text: String::new(), headers: vec![], body: vec![], error: Some(msg), releases_slot: true };
        if let Some(rest) = url.strip_prefix("data:") {
            let r = match rest.split_once(',') {
                Some((meta, data)) => {
                    let bytes = if meta.ends_with(";base64") { base64_decode(data) } else { Some(percent_decode(data)) };
                    match bytes {
                        Some(b) => done(fid, 200, "OK", vec![("content-type".into(), meta.trim_end_matches(";base64").to_string())], b),
                        None => fail(fid, "invalid data: URL".into()),
                    }
                }
                None => fail(fid, "invalid data: URL".into()),
            };
            self.immediate_fetches.push(r);
            return;
        }
        if !url.contains("://") {
            // Relative URL → bundled asset.
            let bytes = self.engine.borrow().read_asset(&url);
            let r = match bytes {
                Some(b) => done(fid, 200, "OK", vec![("content-type".into(), guess_mime(&url).into())], b),
                None => done(fid, 404, "Not Found", vec![], vec![]),
            };
            self.immediate_fetches.push(r);
            return;
        }
        if !self.permissions.network {
            self.immediate_fetches.push(fail(fid, "network access is not permitted for this app".into()));
            return;
        }
        let req_host = url_host(&url);
        if let Some(h) = &req_host {
            if !self.permissions.is_host_allowed(h) {
                self.immediate_fetches.push(fail(fid, format!("network access to host '{h}' is blocked by permissions.network_allowlist")));
                return;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if method.eq_ignore_ascii_case("GET") {
            if let Some((status, text, hdrs, body_bytes)) = self.net_state.cache.get(&url) {
                if let Ok(mut m) = self.net_state.metrics.lock() {
                    m.cache_hits += 1;
                    m.record_http(&method, &url, status, body_bytes.len(), 0.0, None);
                }
                self.immediate_fetches.push(done(fid, status, &text, hdrs, body_bytes));
                return;
            }
        }
        self.pending_fetches += 1;
        let tx = self.fetch_tx.clone();
        let cookie_tx = self.cookie_tx.clone();
        // Session cookie jar: attach stored cookies, harvest `Set-Cookie` on the way back.
        let is_https = url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
        let mut headers = headers;
        if let Some(h) = &req_host {
            // Drop cookies whose Max-Age/Expires has passed before attaching them.
            if let Some(jar) = self.cookie_jar.get_mut(h) {
                jar.retain(|_, e| !e.expired());
            }
            if let Some(jar) = self.cookie_jar.get(h) {
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie")) {
                    let mut pairs: Vec<String> = jar
                        .iter()
                        .filter(|(_, e)| !e.secure || is_https)
                        .map(|(k, v)| format!("{}={}", k, v.value))
                        .collect();
                    if !pairs.is_empty() {
                        pairs.sort();
                        headers.push(("Cookie".to_string(), pairs.join("; ")));
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (&cookie_tx, &req_host);
            match self.http_backend.clone() {
                Some(backend) => backend(HttpRequest { id: fid, url, method, headers, body, reply: tx }),
                None => {
                    self.pending_fetches = self.pending_fetches.saturating_sub(1);
                    self.immediate_fetches.push(fail(fid, "no network backend is available on this platform".into()));
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let lifetime = self.lifetime.token();
        #[cfg(not(target_arch = "wasm32"))]
        let net_metrics = self.net_state.metrics.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let req_timeout_ms = self.net_state.connect_timeout_ms.max(100);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            if lifetime.cancelled() { return; }
            let started = std::time::Instant::now();
            let mut req = ureq::request(&method, &url).timeout(std::time::Duration::from_millis(req_timeout_ms));
            for (k, v) in &headers {
                req = req.set(k, v);
            }
            let resp = match body {
                Some(b) => req.send_bytes(&b),
                None => req.call(),
            };
            let result = match resp {
                Ok(r) | Err(ureq::Error::Status(_, r)) => {
                    let status = r.status();
                    let text = r.status_text().to_string();
                    let final_host = url_host(r.get_url()).or(req_host);
                    let mut hdrs: Vec<(String, String)> = Vec::new();
                    for name in r.headers_names() {
                        for val in r.all(&name) {
                            hdrs.push((name.clone(), val.to_string()));
                        }
                    }
                    if let Some(h) = final_host {
                        let set_cookies: Vec<String> = hdrs.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).map(|(_, v)| v.clone()).collect();
                        if !set_cookies.is_empty() {
                            let _ = cookie_tx.send((h, set_cookies));
                        }
                    }
                    let mut buf = Vec::new();
                    use std::io::Read;
                    match lifetime.reader(r.into_reader()).take(64 * 1024 * 1024).read_to_end(&mut buf) {
                        Ok(_) => {
                            if let Ok(mut m) = net_metrics.lock() {
                                m.record_http(&method, &url, status, buf.len(), started.elapsed().as_secs_f64() * 1000.0, None);
                            }
                            FetchResult { id: fid, status, status_text: text, headers: hdrs, body: buf, error: None, releases_slot: true }
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            if let Ok(mut m) = net_metrics.lock() {
                                m.record_http(&method, &url, 0, 0, started.elapsed().as_secs_f64() * 1000.0, Some(&msg));
                            }
                            FetchResult { id: fid, status: 0, status_text: String::new(), headers: vec![], body: vec![], error: Some(msg), releases_slot: true }
                        }
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    if let Ok(mut m) = net_metrics.lock() {
                        m.record_http(&method, &url, 0, 0, started.elapsed().as_secs_f64() * 1000.0, Some(&msg));
                    }
                    FetchResult { id: fid, status: 0, status_text: String::new(), headers: vec![], body: vec![], error: Some(msg), releases_slot: true }
                }
            };
            let _ = tx.send(result);
        });
    }

    fn fs_allowed(list: &[PathBuf], path: &str) -> Option<PathBuf> {
        // No filesystem on the web target: every fs op fails with the permission error below.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (list, path);
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let p = match std::fs::canonicalize(path) {
                Ok(canon) => canon,
                Err(_) => {
                    // Reject dangling symlinks: opening/writing them would create a target outside
                    // the allowed directory.
                    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                        return None;
                    }
                    // For writes to new files: canonicalise the parent directory and join the leaf.
                    let pb = PathBuf::from(path);
                    let name = pb.file_name()?;
                    let parent = match pb.parent() {
                        Some(d) if !d.as_os_str().is_empty() => d,
                        _ => std::path::Path::new("."),
                    };
                    std::fs::canonicalize(parent).ok()?.join(name)
                }
            };
            list.iter().any(|root| std::fs::canonicalize(root).map(|r| p.starts_with(r)).unwrap_or(false)).then_some(p)
        }
    }

    // ------------------------------------------------------------------------------------
    // Cookies (session jar)
    // ------------------------------------------------------------------------------------

    fn apply_cookies(&mut self, host: &str, values: &[String]) {
        for v in values {
            let mut parts = v.split(';');
            let Some(pair) = parts.next() else { continue };
            let (name, value) = match pair.split_once('=') {
                Some((n, val)) => (n.trim().to_string(), val.trim().to_string()),
                None => continue,
            };
            if name.is_empty() {
                continue;
            }
            let attrs: Vec<String> = parts.map(|a| a.trim().to_ascii_lowercase()).collect();
            let mut expires: Option<f64> = None;
            let mut delete = false;
            let mut secure = false;
            for attr in &attrs {
                if attr == "secure" {
                    secure = true;
                } else if let Some((k, v)) = attr.split_once('=') {
                    match k.trim() {
                        "max-age" => {
                            if let Ok(secs) = v.trim().parse::<f64>() {
                                if secs <= 0.0 {
                                    delete = true;
                                } else {
                                    expires = Some(now_secs() + secs);
                                }
                            }
                        }
                        "expires" => {
                            if let Some(t) = parse_http_date(v.trim()) {
                                expires = Some(t);
                            }
                        }
                        _ => {}
                    }
                }
            }
            let jar = self.cookie_jar.entry(host.to_string()).or_default();
            if delete || expires.map(|t| t <= now_secs()).unwrap_or(false) {
                jar.remove(&name);
            } else {
                jar.insert(name, CookieEntry { value, expires, secure });
            }
        }
    }

    // ------------------------------------------------------------------------------------
    // Native file dialogs (A2). The blocking OS UI always runs on a worker thread; the frame
    // loop only sees the completion event. `set_dialog_mock` bypasses the OS for tests.
    // ------------------------------------------------------------------------------------

    fn start_dialog(&mut self, id: u32, save: bool, opts_json: &str) {
        let opts: serde_json::Value = serde_json::from_str(opts_json).unwrap_or(serde_json::Value::Null);
        if let Some(mock) = self.dialog_mock.clone() {
            let body = serde_json::to_vec(&mock).unwrap_or_default();
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_DIALOG.into(), headers: vec![], body, error: None, releases_slot: false });
            return;
        }
        let title = opts.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let default_path = opts.get("defaultPath").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let directory = opts.get("properties").and_then(|v| v.as_array()).is_some_and(|a| a.iter().any(|p| p.as_str() == Some("openDirectory")));
        let multiple = opts.get("multiple").and_then(|v| v.as_bool()).unwrap_or(false);
        let filters: Vec<(String, Vec<String>)> = opts
            .get("filters")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|f| {
                        let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("Files").to_string();
                        let exts = f.get("extensions").and_then(|v| v.as_array()).map(|e| e.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                        (name, exts)
                    })
                    .collect()
            })
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (&title, &default_path, directory, multiple, &filters, save);
            // No OS dialog hook on the web target: reject actionably (the prelude resolves `null`
            // only when no error is attached) instead of pretending the user cancelled.
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_DIALOG.into(), headers: vec![], body: b"null".to_vec(), error: Some("file dialogs are not available on the web target (use an <input type=file> element instead)".into()), releases_slot: false });
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = (&title, &default_path, directory, multiple, &filters, save);
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_DIALOG.into(), headers: vec![], body: b"null".to_vec(), error: Some("file dialogs are not available on Android/iOS yet".into()), releases_slot: false });
        }
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        {
        self.pending_fetches += 1;
        let tx = self.fetch_tx.clone();
        std::thread::spawn(move || {
            let mut dlg = rfd::FileDialog::new();
            if !title.is_empty() {
                dlg = dlg.set_title(&title);
            }
            for (name, exts) in &filters {
                dlg = dlg.add_filter(name, exts);
            }
            let paths: Option<Vec<String>> = if save {
                if !default_path.is_empty() {
                    dlg = dlg.set_file_name(&default_path);
                }
                dlg.save_file().map(|p| vec![p.to_string_lossy().into_owned()])
            } else if directory {
                dlg.pick_folder().map(|p| vec![p.to_string_lossy().into_owned()])
            } else if multiple {
                dlg.pick_files().map(|ps| ps.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
            } else {
                dlg.pick_file().map(|p| vec![p.to_string_lossy().into_owned()])
            };
            let body = serde_json::to_vec(&paths).unwrap_or_default();
            let _ = tx.send(FetchResult { id, status: 0, status_text: TAG_DIALOG.into(), headers: vec![], body, error: None, releases_slot: true });
        });
        }
    }

    /// Open a URL in the OS default handler (browser, mail client). Fire-and-forget: the child
    /// process is spawned detached and never blocks the frame loop.
    #[cfg(target_arch = "wasm32")]
    fn open_external(&mut self, url: &str) -> Result<(), String> {
        validate_external_url(url)?;
        self.external_urls.push(url.to_string());
        Ok(())
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn open_external(&mut self, _url: &str) -> Result<(), String> {
        Err("openExternal is not available on Android/iOS yet".to_string())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    fn open_external(&mut self, url: &str) -> Result<(), String> {
        validate_external_url(url)?;
        #[cfg(target_os = "windows")]
        {
            // Call ShellExecuteW directly rather than `cmd /C start` so shell metacharacters
            // (`&`, `|`, `^`, `%VAR%`, `"`) in URLs can never execute commands.
            #[link(name = "shell32")]
            extern "system" {
                fn ShellExecuteW(
                    hwnd: *mut core::ffi::c_void,
                    lp_operation: *const u16,
                    lp_file: *const u16,
                    lp_parameters: *const u16,
                    lp_directory: *const u16,
                    n_show_cmd: i32,
                ) -> isize;
            }
            let op: Vec<u16> = "open\0".encode_utf16().collect();
            let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
            const SW_SHOWNORMAL: i32 = 1;
            let ret = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    op.as_ptr(),
                    target.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if ret <= 32 {
                return Err(format!("could not open URL (ShellExecuteW error {ret})"));
            }
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(target_os = "macos")]
            let mut cmd = { let mut c = std::process::Command::new("open"); c.arg(url); c };
            #[cfg(not(target_os = "macos"))]
            let mut cmd = { let mut c = std::process::Command::new("xdg-open"); c.arg(url); c };
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|_| ()).map_err(|e| format!("could not open URL: {e}"))
        }
    }

    // ------------------------------------------------------------------------------------
    // WebSocket client (A5). Either the platform's own socket ([`SocketBackend`]) or one OS
    // thread per socket; either way the frame loop only sees tagged completion events (capped at
    // WS_MAX_PER_TICK messages per tick in `poll_fetches`).
    // ------------------------------------------------------------------------------------

    /// Connect a socket: validate, take a `pending_fetches` slot, then either hand it to the
    /// platform's backend (which reports events on the host's own channel) or — where the engine
    /// can open sockets itself — spawn the thread below.
    fn start_ws(&mut self, id: u32, url: String, protocols: Vec<String>, origin: Option<String>) {
        if let Some(reason) = ws_refusal(&self.permissions, &url) {
            self.immediate_fetches.push(FetchResult { id, status: 1006, status_text: TAG_WS_ERROR.into(), headers: vec![], body: reason.into_bytes(), error: None, releases_slot: false });
            return;
        }
        self.pending_fetches += 1;
        if let Some(backend) = self.socket_backend.clone() {
            backend.connect(id, &url, &protocols, origin.as_deref(), self.fetch_tx.clone());
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.start_ws_thread(id, url, protocols, origin);
        #[cfg(target_arch = "wasm32")]
        {
            // No threads here: a target without a [`SocketBackend`] cannot open sockets at all.
            self.pending_fetches = self.pending_fetches.saturating_sub(1);
            self.immediate_fetches.push(FetchResult { id, status: 1006, status_text: TAG_WS_ERROR.into(), headers: vec![], body: b"WebSocket is not available on this target".to_vec(), error: None, releases_slot: false });
        }
    }

    /// The native transport: one OS thread per socket, the only implementation on targets with
    /// threads. Unreachable there when a [`SocketBackend`] is installed.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_ws_thread(&mut self, id: u32, url: String, protocols: Vec<String>, origin: Option<String>) {
        let tx = self.fetch_tx.clone();
        let (cmd_tx, cmd_rx) = channel::<WsCommand>();
        self.ws_cmds.insert(id, cmd_tx);
        let owner = std::sync::Arc::default();
        let handle = std::sync::Arc::downgrade(&owner);
        self.ws_owners.insert(id, owner);
        let network = self.permissions.network;
        let lifetime = self.lifetime.token();
        std::thread::spawn(move || {
            if lifetime.cancelled() { return; }
            let emit = |tag: &str, status: u16, body: Vec<u8>, releases_slot: bool| {
                let _ = tx.send(FetchResult { id, status, status_text: tag.into(), headers: vec![], body, error: None, releases_slot });
            };
            let (mut socket, negotiated) = match crate::socket::connect(handle, network, url, protocols, origin) {
                Ok(pair) => pair,
                Err(e) => {
                    emit(TAG_WS_ERROR, 1006, format!("WebSocket connect failed: {e}").into_bytes(), true);
                    return;
                }
            };
            // Short reads so outgoing app messages and close frames are never stuck behind a
            // blocking `read`. 50 ms keeps end-to-end latency well under a frame budget slice.
            match socket.get_mut() {
                tungstenite::stream::MaybeTlsStream::Plain(s) => {
                    let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(5)));
                    let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(50)));
                }
                tungstenite::stream::MaybeTlsStream::Rustls(s) => {
                    let _ = s.get_mut().set_write_timeout(Some(std::time::Duration::from_secs(5)));
                    let _ = s.get_mut().set_read_timeout(Some(std::time::Duration::from_millis(50)));
                }
                _ => {}
            }
            emit(TAG_WS_OPEN, 0, negotiated.into_bytes(), false);
            while !lifetime.cancelled() {
                loop {
                    let cmd = match cmd_rx.try_recv() {
                        Ok(cmd) => cmd,
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    };
                    match cmd {
                        WsCommand::Send(data, is_text) => {
                            let msg = if is_text { tungstenite::Message::Text(String::from_utf8_lossy(&data).into_owned().into()) } else { tungstenite::Message::Binary(data.into()) };
                            if socket.send(msg).is_err() {
                                emit(TAG_WS_CLOSE, 1006, b"send failed".to_vec(), true);
                                return;
                            }
                        }
                        WsCommand::Close(code, reason) => {
                            let frame = tungstenite::protocol::CloseFrame { code: tungstenite::protocol::frame::coding::CloseCode::from(code), reason: reason.into() };
                            let _ = socket.send(tungstenite::Message::Close(Some(frame)));
                            let _ = socket.flush();
                            emit(TAG_WS_CLOSE, code, Vec::new(), true);
                            return;
                        }
                    }
                }
                match socket.read() {
                    Ok(tungstenite::Message::Text(t)) => emit(TAG_WS_MESSAGE, 1, t.as_bytes().to_vec(), false),
                    Ok(tungstenite::Message::Binary(b)) => emit(TAG_WS_MESSAGE, 0, b.to_vec(), false),
                    Ok(tungstenite::Message::Ping(payload)) => {
                        let _ = socket.send(tungstenite::Message::Pong(payload));
                    }
                    Ok(tungstenite::Message::Pong(_)) => {}
                    Ok(tungstenite::Message::Close(frame)) => {
                        let (code, reason) = match frame {
                            Some(f) => (u16::from(f.code), f.reason.as_bytes().to_vec()),
                            None => (1005, Vec::new()),
                        };
                        emit(TAG_WS_CLOSE, code, reason, true);
                        return;
                    }
                    Ok(tungstenite::Message::Frame(_)) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {}
                    Err(_) => {
                        emit(TAG_WS_CLOSE, 1006, b"connection lost".to_vec(), true);
                        return;
                    }
                }
            }
        });
    }

    fn ws_send_to(&mut self, id: u32, data: Vec<u8>, is_text: bool) -> Result<(), String> {
        if let Some(backend) = &self.socket_backend {
            return backend.send(id, &data, is_text);
        }
        match self.ws_cmds.get(&id) {
            Some(tx) => tx.send(WsCommand::Send(data, is_text)).map_err(|_| "WebSocket is closed".to_string()),
            None => Err("WebSocket is closed".to_string()),
        }
    }

    fn ws_close_socket(&mut self, id: u32, code: u16, reason: String) {
        // Whichever transport owns the socket answers with a close event that releases the
        // connect slot, so no counter fix-up is needed here.
        if let Some(backend) = &self.socket_backend {
            backend.close(id, code, &reason);
            return;
        }
        if let Some(tx) = self.ws_cmds.remove(&id) {
            let _ = tx.send(WsCommand::Close(code, reason));
        }
    }

    // ------------------------------------------------------------------------------------
    // Minimal update client (S1): manifest check → hashed download → staged install.
    // ------------------------------------------------------------------------------------

    #[cfg(target_arch = "wasm32")]
    fn start_update_check(&mut self, id: u32, _feed_url: String, _current: String) {
        self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"app updates do not apply to the web target"}"#.to_vec(), error: None, releases_slot: false });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_update_check(&mut self, id: u32, feed_url: String, current: String) {
        if !self.permissions.network {
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"network access is not permitted for this app"}"#.to_vec(), error: None, releases_slot: false });
            return;
        }
        self.pending_fetches += 1;
        let tx = self.fetch_tx.clone();
        let lifetime = self.lifetime.token();
        std::thread::spawn(move || {
            if lifetime.cancelled() { return; }
            let body = match ureq::get(&feed_url).timeout(std::time::Duration::from_secs(30)).call() {
                Ok(r) => {
                    let mut buf = String::new();
                    use std::io::Read;
                    match lifetime.reader(r.into_reader()).take(1024 * 1024).read_to_string(&mut buf) {
                        Ok(_) => update_available_json(&buf, &current),
                        Err(e) => format!(r#"{{"error":"manifest read failed: {e}"}}"#),
                    }
                }
                Err(e) => format!(r#"{{"error":"update check failed: {e}"}}"#),
            };
            let _ = tx.send(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: body.into_bytes(), error: None, releases_slot: true });
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn start_update_download(&mut self, id: u32, _url: String, _sha256: String) {
        self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"app updates do not apply to the web target"}"#.to_vec(), error: None, releases_slot: false });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_update_download(&mut self, id: u32, url: String, sha256: String) {
        if !self.permissions.network {
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"network access is not permitted for this app"}"#.to_vec(), error: None, releases_slot: false });
            return;
        }
        let is_https = url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
        let is_http_loopback = url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) && is_loopback_host(&url);
        if !(is_https || is_http_loopback) {
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"update download URL must use https://"}"#.to_vec(), error: None, releases_slot: false });
            return;
        }
        let sha256 = sha256.trim().to_ascii_lowercase();
        if !is_http_loopback && !(sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit())) {
            self.immediate_fetches.push(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: br#"{"error":"update download requires a 64-character SHA-256 hex digest"}"#.to_vec(), error: None, releases_slot: false });
            return;
        }
        self.pending_fetches += 1;
        let tx = self.fetch_tx.clone();
        let staged_updates = std::sync::Arc::downgrade(&self.staged_updates);
        let lifetime = self.lifetime.token();
        std::thread::spawn(move || {
            if lifetime.cancelled() { return; }
            let body = match ureq::get(&url).timeout(std::time::Duration::from_secs(300)).call() {
                Ok(r) => {
                    let (path, mut file) = match create_staged_update_file() {
                        Ok(pair) => pair,
                        Err(e) => return fail_update(&tx, id, &format!("cannot stage download: {e}")),
                    };
                    use std::io::{Read, Write};
                    // Incremental SHA-256 without loading the artifact into memory.
                    let (mut hasher, mut reader) = (Sha256::new(), lifetime.reader(r.into_reader()));
                    let mut buf = [0u8; 64 * 1024];
                    let mut downloaded: u64 = 0;
                    let fail = |e: String| {
                        let _ = std::fs::remove_file(&path);
                        fail_update(&tx, id, &e);
                    };
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                hasher.update(&buf[..n]);
                                downloaded += n as u64;
                                if downloaded > 512 * 1024 * 1024 {
                                    drop(file);
                                    return fail("artifact exceeds the 512 MiB update limit".into());
                                }
                                if file.write_all(&buf[..n]).is_err() {
                                    drop(file);
                                    return fail("cannot write staged download".into());
                                }
                            }
                            Err(e) => {
                                drop(file);
                                return fail(format!("download failed: {e}"));
                            }
                        }
                    }
                    if file.sync_all().is_err() {
                        drop(file);
                        return fail("cannot flush staged download".into());
                    }
                    drop(file);
                    let digest = hasher.finalize();
                    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    if !sha256.is_empty() && hex != sha256 {
                        return fail(format!("SHA-256 mismatch: manifest wants {sha256}, got {hex}"));
                    }
                    let Some(staged) = staged_updates.upgrade() else {
                        return fail("session closed".into());
                    };
                    let Ok(canon) = std::fs::canonicalize(&path) else {
                        return fail("cannot resolve staged path".into());
                    };
                    staged.0.lock().unwrap_or_else(|e| e.into_inner()).insert(canon, hex);
                    format!(r#"{{"downloaded":{}}}"#, serde_json::to_string(&path.to_string_lossy()).unwrap_or_default())
                }
                Err(e) => format!(r#"{{"error":"download failed: {e}"}}"#),
            };
            let _ = tx.send(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: body.into_bytes(), error: None, releases_slot: true });
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn update_install(&mut self, _staged: &str) -> Result<(), String> {
        Err("app updates do not apply to the web target".to_string())
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn update_install(&mut self, _staged: &str) -> Result<(), String> {
        Err("self-update does not apply on Android/iOS: ship updates through the app store".to_string())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    fn update_install(&mut self, staged: &str) -> Result<(), String> {
        let canonical = std::fs::canonicalize(staged)
            .map_err(|_| "staged update file does not exist (call update.download first)".to_string())?;
        let expected_hash = self
            .staged_updates.0
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&canonical))
            .ok_or_else(|| "refusing to install unstaged path (call update.download first)".to_string())?;
        if !canonical.is_file() {
            return Err("staged update file does not exist (call update.download first)".to_string());
        }
        // Re-verify the digest right before replacing the executable to close local TOCTOU gaps.
        let actual_hash = sha256_file(&canonical).map_err(|e| format!("cannot verify staged update: {e}"))?;
        if actual_hash != expected_hash {
            return Err("staged update changed on disk after download".to_string());
        }
        let current = std::env::current_exe().map_err(|e| format!("cannot locate running executable: {e}"))?;
        replace_executable(&canonical, &current).map_err(|e| format!("cannot install update: {e}"))?;
        // Relaunch, then quit this instance (`quitAndInstall` semantics).
        std::process::Command::new(&current).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map_err(|e| format!("installed, but relaunch failed: {e}"))?;
        self.quit_requested = true;
        self.window_commands.push(WindowCommand::Quit);
        Ok(())
    }
}

/// Validate a URL passed to `rendrix.shell.openExternal`.
fn validate_external_url(url: &str) -> Result<(), String> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("openExternal URL must not contain control characters or whitespace".to_string());
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if url_host(url).is_none() {
            return Err("openExternal URL must include a host".to_string());
        }
        return Ok(());
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        if rest.is_empty() {
            return Err("openExternal mailto: URL must include a recipient".to_string());
        }
        return Ok(());
    }
    Err("openExternal only supports http(s) and mailto URLs".to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn create_staged_update_file() -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut rnd = [0u8; 16];
    getrandom::getrandom(&mut rnd).map_err(|e| std::io::Error::other(e.to_string()))?;
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let path = std::env::temp_dir().join(format!("rendrix-update-{}-{hex}.bin", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path)?;
    Ok((path, file))
}

#[cfg(not(target_arch = "wasm32"))]
fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Put `staged` in place of the running executable `current`.
///
/// The download is staged in the temp directory, which is often a different filesystem or drive
/// from the install location (`/tmp` is tmpfs on many Linux distributions; `%TEMP%` on `C:` vs an
/// app on `D:` on Windows), where cross-device `rename` fails. So the file is always copied to a
/// sibling next to `current` first, then swapped within that same directory.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn replace_executable(staged: &std::path::Path, current: &std::path::Path) -> std::io::Result<()> {
    let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let sibling = current.with_file_name(format!(".{name}.rendrix-new"));
    std::fs::copy(staged, &sibling)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(current).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755) | 0o111;
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(windows)]
    {
        // A running .exe cannot be overwritten, but it *can* be moved aside within the same directory.
        let backup = current.with_extension("old.exe");
        let _ = std::fs::remove_file(&backup);
        if let Err(e) = std::fs::rename(current, &backup) {
            let _ = std::fs::remove_file(&sibling);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&sibling, current) {
            let _ = std::fs::rename(&backup, current);
            let _ = std::fs::remove_file(&sibling);
            return Err(e);
        }
    }
    #[cfg(not(windows))]
    {
        if let Err(e) = std::fs::rename(&sibling, current) {
            let _ = std::fs::remove_file(&sibling);
            return Err(e);
        }
    }
    let _ = std::fs::remove_file(staged);
    Ok(())
}

fn is_loopback_host(url: &str) -> bool {
    url_host(url).is_some_and(|h| h == "localhost" || h == "127.0.0.1" || h == "[::1]" || h == "::1")
}

/// Public wrapper around [`url_host`] used by `crate::net`.
pub fn url_host_pub(url: &str) -> Option<String> {
    url_host(url)
}

/// Lower-cased `host` (no port) of an `http(s)` URL, for the session cookie jar.
fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
        Some((h, _)) => h.to_string(),
        None => host.split(':').next().unwrap_or("").to_string(),
    };
    if host.is_empty() { None } else { Some(host.to_ascii_lowercase()) }
}

/// Why a WebSocket connect is refused before it starts, if it is: the app may not use the network
/// (loopback echo servers are always allowed) or the URL is not a WebSocket URL. Shared by the
/// native thread transport and the platform backends so both answer identically.
pub(crate) fn ws_refusal(permissions: &Permissions, url: &str) -> Option<String> {
    let host = url_host(url);
    let is_local = host.as_deref().is_some_and(|h| h == "localhost" || h == "127.0.0.1" || h == "[::1]" || h == "::1");
    if !permissions.network && !is_local {
        return Some("network access is not permitted for this app".to_string());
    }
    if let Some(h) = host {
        if !is_local && !permissions.is_host_allowed(&h) {
            return Some(format!("network access to host '{h}' is blocked by permissions.network_allowlist"));
        }
    }
    if !(url.starts_with("ws://") || url.starts_with("wss://")) {
        return Some("WebSocket URL must start with ws:// or wss://".to_string());
    }
    None
}

/// OS "reduce motion" preference. No new system dependency is approved for this phase, so this
/// is best-effort: explicit opt-out via `RENDRIX_REDUCED_MOTION=1`, otherwise off. A real
/// per-OS query (SystemParametersInfo / NSWorkspace / org.gnome.desktop) is S1 follow-up work.
fn detect_reduced_motion() -> bool {
    std::env::var_os("RENDRIX_REDUCED_MOTION").is_some_and(|v| v == "1" || v == "true")
}

fn detect_contrast_more() -> bool {
    std::env::var_os("RENDRIX_CONTRAST_MORE").is_some_and(|v| v == "1" || v == "true")
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Minimal SHA-256 for update-artifact verification (FIPS 180-4). Kept in-tree because no
/// general hashing dependency is approved for this phase.
struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Sha256 {
    fn new() -> Sha256 {
        Sha256 {
            h: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buf: [0; 64],
            buf_len: 0,
            total: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total += data.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::round(&mut self.h, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::round(&mut self.h, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0x00]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = [0u8; 32];
        for (i, w) in self.h.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    fn round(h: &mut [u32; 8], block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate().take(16) {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) = (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
}

/// Compare dotted version strings (`1.10.0` > `1.9.0`); trailing non-numeric parts fall back to
/// lexicographic order.
fn version_compare(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| s.split('.').map(|p| p.parse::<u64>().unwrap_or(u64::MAX)).collect::<Vec<_>>();
    match parse(a).cmp(&parse(&b)) {
        std::cmp::Ordering::Equal => a.cmp(b),
        other => other,
    }
}

/// Answer an update check from a fetched manifest body.
fn update_available_json(manifest: &str, current: &str) -> String {
    let v: serde_json::Value = match serde_json::from_str(manifest) {
        Ok(v) => v,
        Err(e) => return format!(r#"{{"error":"invalid update manifest: {e}"}}"#),
    };
    let version = v.get("version").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let sha256 = v.get("sha256").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if version.is_empty() || url.is_empty() {
        return r#"{"error":"update manifest needs 'version' and 'url'"}"#.to_string();
    }
    let available = version_compare(&version, current) == std::cmp::Ordering::Greater;
    let obj = serde_json::json!({ "updateAvailable": available, "version": version, "url": url, "sha256": sha256, "currentVersion": current });
    serde_json::to_string(&obj).unwrap_or_default()
}

fn fail_update(tx: &Sender<FetchResult>, id: u32, msg: &str) {
    let body = format!(r#"{{"error":{}}}"#, serde_json::to_string(msg).unwrap_or_default());
    let _ = tx.send(FetchResult { id, status: 0, status_text: TAG_UPDATE.into(), headers: vec![], body: body.into_bytes(), error: None, releases_slot: true });
}

fn guess_mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "txt" => "text/plain",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

impl Host for DomHost {
    fn call(&mut self, op: &str, a: &[Val]) -> Result<Val, String> {
        let engine = self.engine.clone();
        // Most ops touch the DOM; borrow lazily per arm to keep geometry ops able to run layout.
        macro_rules! doc {
            () => {
                engine.borrow_mut()
            };
        }
        Ok(match op {
            // ---- creation ----
            "create_element" => Val::Num(doc!().doc.create_element(&s(a, 0)) as f64),
            "create_text" => Val::Num(doc!().doc.create_text(&s(a, 0)) as f64),
            "create_comment" => Val::Num(doc!().doc.create_comment(&s(a, 0)) as f64),
            "create_fragment" => Val::Num(doc!().doc.create_fragment() as f64),
            "clone_node" => Val::Num(doc!().doc.clone_node(id(a, 0)?, a.get(1).is_some_and(|v| v.as_bool())) as f64),
            // ---- tree ----
            "append_child" => {
                let (parent, child) = (id(a, 0)?, id(a, 1)?);
                doc!().doc.append_child(parent, child).map_err(|e| e.to_string())?;
                self.autoload_media(child);
                Val::Undefined
            }
            "insert_before" => {
                let (parent, child) = (id(a, 0)?, id(a, 1)?);
                doc!().doc.insert_before(parent, child, opt_id(a, 2)).map_err(|e| e.to_string())?;
                self.autoload_media(child);
                Val::Undefined
            }
            "remove_child" => {
                doc!().doc.remove_child(id(a, 0)?, id(a, 1)?).map_err(|e| e.to_string())?;
                Val::Undefined
            }
            "replace_child" => {
                doc!().doc.replace_child(id(a, 0)?, id(a, 1)?, id(a, 2)?).map_err(|e| e.to_string())?;
                Val::Undefined
            }
            "parent" => Val::from_opt_id(doc!().doc.parent(id(a, 0)?)),
            "first_child" => Val::from_opt_id(doc!().doc.first_child(id(a, 0)?)),
            "last_child" => Val::from_opt_id(doc!().doc.last_child(id(a, 0)?)),
            "next_sibling" => Val::from_opt_id(doc!().doc.next_sibling(id(a, 0)?)),
            "prev_sibling" => Val::from_opt_id(doc!().doc.prev_sibling(id(a, 0)?)),
            "children" => {
                let e = doc!();
                ids(e.doc.children(id(a, 0)?).collect())
            }
            "contains" => Val::Bool(doc!().doc.contains(id(a, 0)?, id(a, 1)?)),
            "is_connected" => Val::Bool(doc!().doc.is_connected(id(a, 0)?)),
            "event_path" => ids(doc!().doc.event_path(id(a, 0)?)),
            "document_element" => Val::from_opt_id(doc!().doc.document_element()),
            "head" => Val::from_opt_id(doc!().doc.head()),
            "body" => Val::from_opt_id(doc!().doc.body()),
            "document_root" => Val::Num(doc!().doc.root() as f64),
            // ---- node info ----
            "node_type" => Val::Num(doc!().doc.node_type(id(a, 0)?) as u8 as f64),
            "tag" => doc!().doc.tag(id(a, 0)?).map(Val::from).unwrap_or(Val::Null),
            "text_data" => doc!().doc.text(id(a, 0)?).map(Val::from).unwrap_or(Val::Null),
            "set_text_data" => {
                doc!().doc.set_text(id(a, 0)?, &s(a, 1));
                Val::Undefined
            }
            "text_content" => Val::Str(doc!().doc.text_content(id(a, 0)?)),
            "set_text_content" => {
                doc!().doc.set_text_content(id(a, 0)?, &s(a, 1));
                Val::Undefined
            }
            "inner_html" => Val::Str(doc!().doc.inner_html(id(a, 0)?)),
            "outer_html" => Val::Str(doc!().doc.outer_html(id(a, 0)?)),
            "set_inner_html" => {
                doc!().doc.set_inner_html(id(a, 0)?, &s(a, 1));
                Val::Undefined
            }
            "parse_fragment" => Val::Num(doc!().doc.parse_fragment(&s(a, 0)) as f64),
            // ---- attributes ----
            "get_attr" => doc!().doc.get_attr(id(a, 0)?, &s(a, 1)).map(Val::from).unwrap_or(Val::Null),
            "set_attr" => {
                doc!().doc.set_attr(id(a, 0)?, &s(a, 1), &s(a, 2));
                // A media element's `src` attribute starts a load, whether it came from markup or
                // from `setAttribute`.
                if s(a, 1) == "src" {
                    self.autoload_media(id(a, 0)?);
                }
                Val::Undefined
            }
            "remove_attr" => {
                doc!().doc.remove_attr(id(a, 0)?, &s(a, 1));
                Val::Undefined
            }
            "attrs" => {
                let e = doc!();
                match e.doc.element(id(a, 0)?) {
                    Some(el) => Val::List(el.attrs.iter().flat_map(|(k, v)| [Val::Str(k.clone()), Val::Str(v.clone())]).collect()),
                    None => Val::List(vec![]),
                }
            }
            // ---- queries ----
            "query" => {
                let e = doc!();
                Val::from_opt_id(e.doc.query_selector(id(a, 0)?, &s(a, 1)).map_err(|e| e.to_string())?)
            }
            "query_all" => {
                let e = doc!();
                ids(e.doc.query_selector_all(id(a, 0)?, &s(a, 1)).map_err(|e| e.to_string())?)
            }
            "matches" => Val::Bool(doc!().doc.matches(id(a, 0)?, &s(a, 1)).map_err(|e| e.to_string())?),
            "closest" => Val::from_opt_id(doc!().doc.closest(id(a, 0)?, &s(a, 1)).map_err(|e| e.to_string())?),
            "by_id" => Val::from_opt_id(doc!().doc.get_element_by_id(&s(a, 0))),
            "by_tag" => ids(doc!().doc.get_elements_by_tag_name(id(a, 0)?, &s(a, 1))),
            "by_class" => ids(doc!().doc.get_elements_by_class_name(id(a, 0)?, &s(a, 1))),
            // ---- form state ----
            "value" => Val::Str(doc!().doc.value(id(a, 0)?)),
            "set_value" => {
                doc!().doc.set_form_value(id(a, 0)?, &s(a, 1));
                Val::Undefined
            }
            "checked" => Val::Bool(doc!().doc.is_checked(id(a, 0)?)),
            "set_checked" => {
                doc!().doc.set_checked(id(a, 0)?, a.get(1).is_some_and(|v| v.as_bool()));
                Val::Undefined
            }
            "selection" => {
                let e = doc!();
                match e.doc.element(id(a, 0)?) {
                    Some(el) => {
                        let (x, y) = (el.form.selection_start, el.form.selection_end);
                        let v = e.doc.value(id(a, 0)?);
                        // UTF-16 offsets for JS.
                        let u16 = |b: usize| v[..b.min(v.len())].encode_utf16().count() as f64;
                        Val::List(vec![Val::Num(u16(x.min(y))), Val::Num(u16(x.max(y)))])
                    }
                    None => Val::Null,
                }
            }
            "set_selection" => {
                let mut e = doc!();
                let v = e.doc.value(id(a, 0)?);
                let to_byte = |u: usize| {
                    let mut count = 0;
                    for (b, c) in v.char_indices() {
                        if count >= u {
                            return b;
                        }
                        count += c.len_utf16();
                    }
                    v.len()
                };
                let (x, y) = (to_byte(num(a, 1) as usize), to_byte(num(a, 2) as usize));
                e.doc.set_selection(id(a, 0)?, x, y);
                e.reset_caret();
                Val::Undefined
            }
            // ---- constraint-validation bubble ----
            "show_validation" => {
                let mut e = doc!();
                let n = id(a, 0)?;
                let message = match a.get(1) {
                    Some(Val::Str(s)) => s.to_string(),
                    _ => return Err("show_validation: message must be a string".into()),
                };
                e.show_validation_bubble(n, message);
                Val::Undefined
            }
            "dismiss_validation" => {
                let mut e = doc!();
                let n = id(a, 0)?;
                e.dismiss_validation_bubble(Some(n));
                Val::Undefined
            }
            // ---- focus ----
            "focus" => {
                let mut e = doc!();
                let n = id(a, 0)?;
                let prev = e.doc.focused();
                if e.doc.is_focusable(n) {
                    e.doc.set_focus(Some(n));
                    e.reset_caret();
                }
                Val::from_opt_id(prev)
            }
            "blur" => {
                let mut e = doc!();
                let n = id(a, 0)?;
                if e.doc.focused() == Some(n) {
                    e.doc.set_focus(None);
                }
                Val::Undefined
            }
            "focused" => Val::from_opt_id(doc!().doc.focused()),
            "is_focusable" => Val::Bool(doc!().doc.is_focusable(id(a, 0)?)),
            "is_text_control" => Val::Bool(doc!().doc.is_text_control(id(a, 0)?)),
            // ---- geometry & style ----
            "rect" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                rect_val(e.element_rect(id(a, 0)?))
            }
            "layout_size" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                match e.layout_size(id(a, 0)?) {
                    Some((w, h)) => Val::List(vec![Val::Num(w as f64), Val::Num(h as f64)]),
                    None => Val::Null,
                }
            }
            "box_sizes" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                match e.box_sizes(id(a, 0)?) {
                    Some((bw, bh, cw, ch)) => Val::List(vec![
                        Val::Num(bw as f64),
                        Val::Num(bh as f64),
                        Val::Num(cw as f64),
                        Val::Num(ch as f64),
                    ]),
                    None => Val::Null,
                }
            }
            "scroll_metrics" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                match e.scroll_metrics(id(a, 0)?) {
                    Some((sw, sh, cw, ch)) => Val::List([sw, sh, cw, ch].iter().map(|v| Val::Num(*v as f64)).collect()),
                    None => Val::Null,
                }
            }
            "get_scroll" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                let n = id(a, 0)?;
                let (x, y) = if matches!(a.get(1), Some(Val::Bool(true))) { e.scroll_target(n) } else { e.get_scroll(n) };
                Val::List(vec![Val::Num(x as f64), Val::Num(y as f64)])
            }
            // ---- view transitions ----
            "vt_capture" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                Val::Num(f64::from(e.capture_view_transition()))
            }
            "vt_start" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                Val::Num(e.start_view_transition(num(a, 0) as u32))
            }
            "vt_end" => {
                doc!().end_view_transition(num(a, 0) as u32);
                Val::Undefined
            }
            "set_scroll" => {
                let mut e = doc!();
                e.ensure_layout();
                let n = id(a, 0)?;
                let (cx, cy) = e.get_scroll(n);
                let x = if matches!(a.get(1), Some(Val::Num(_))) { num(a, 1) as f32 } else { cx };
                let y = if matches!(a.get(2), Some(Val::Num(_))) { num(a, 2) as f32 } else { cy };
                // `behavior: 'smooth'`, or `'auto'` under `scroll-behavior: smooth`, animates.
                let behavior = s(a, 3);
                if behavior == "smooth" || behavior != "instant" && e.prefers_smooth_scroll(n) {
                    e.set_time(self.start.elapsed().as_secs_f64());
                    e.smooth_scroll_to(n, x, y);
                } else {
                    e.set_scroll(n, x, y);
                }
                Val::Undefined
            }
            "computed" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                Val::Str(e.computed_value(id(a, 0)?, &s(a, 1)))
            }
            "hit_test" => {
                let mut e = doc!();
                e.set_time(self.start.elapsed().as_secs_f64());
                e.ensure_layout();
                Val::from_opt_id(e.hit_test(num(a, 0) as f32, num(a, 1) as f32))
            }
            "gamepads" => Val::Str(self.gamepads_json.clone()),
            "touch_points" => Val::Num(self.max_touch_points as f64),
            "viewport" => {
                let e = doc!();
                Val::List(vec![Val::Num(e.viewport.0 as f64), Val::Num(e.viewport.1 as f64), Val::Num(e.scale as f64)])
            }
            "media_matches" => {
                let q = s(a, 0);
                let e = doc!();
                let parsed = rendrix_css::parser::MediaQueryList::parse(&q);
                let mut matched = parsed.matches(&e.media_context());
                // The style engine does not track OS accessibility settings; the host owns them.
                let ql = q.to_ascii_lowercase();
                if ql.contains("prefers-reduced-motion") {
                    matched = if ql.contains("reduce") && !ql.contains("no-preference") {
                        self.prefs_reduced_motion
                    } else if ql.contains("no-preference") {
                        !self.prefs_reduced_motion
                    } else {
                        matched
                    };
                }
                if ql.contains("prefers-contrast") {
                    matched = if ql.contains("more") {
                        self.prefs_contrast_more
                    } else if ql.contains("less") {
                        self.prefs_contrast_less
                    } else if ql.contains("no-preference") {
                        !self.prefs_contrast_more && !self.prefs_contrast_less
                    } else {
                        matched
                    };
                }
                Val::Bool(matched)
            }
            // Width, height, and whether the pixels are there yet.
            "image_info" => match doc!().image_entry(&s(a, 0)) {
                Some(i) => Val::List(vec![Val::Num(i.width as f64), Val::Num(i.height as f64), Val::Bool(i.is_decoded())]),
                None => Val::Null,
            },
            "add_stylesheet" => {
                doc!().add_stylesheet(&s(a, 0));
                Val::Undefined
            }
            // ---- memory ----
            "detach_epoch" => Val::Num(doc!().doc.detach_epoch as f64),
            "take_freed" => {
                let all = {
                    let mut e = doc!();
                    // Sweep now so script-side state for unreachable nodes is dropped promptly.
                    e.doc.collect_garbage();
                    e.take_freed_for_js()
                };
                // Media elements stop playing and release their output device with the element.
                for node in &all {
                    self.media.release(*node);
                }
                ids(all)
            }
            "retain" => {
                doc!().doc.retain(id(a, 0)?);
                Val::Undefined
            }
            "release" => {
                doc!().doc.release(id(a, 0)?);
                Val::Undefined
            }
            // ---- mutation observation ----
            "observe_mutations" => {
                doc!().doc.set_record_mutations(a.first().is_some_and(|v| v.as_bool()));
                Val::Undefined
            }
            "take_mutations" => {
                let recs = doc!().doc.take_mutations();
                Val::List(
                    recs.into_iter()
                        .map(|r| {
                            Val::List(vec![
                                Val::Str(match r.kind {
                                    MutationKind::ChildList => "childList",
                                    MutationKind::Attributes => "attributes",
                                    MutationKind::CharacterData => "characterData",
                                }
                                .into()),
                                Val::Num(r.target as f64),
                                ids(r.added),
                                ids(r.removed),
                                Val::from_opt_id(r.previous_sibling),
                                Val::from_opt_id(r.next_sibling),
                                r.attribute_name.map(Val::Str).unwrap_or(Val::Null),
                                r.old_value.map(Val::Str).unwrap_or(Val::Null),
                                ids(r.ancestors),
                            ])
                        })
                        .collect(),
                )
            }
            // ---- time ----
            "now" => Val::Num(self.now_ms()),
            "timer_set" => {
                let (tid, delay) = (num(a, 0) as u32, num(a, 1).max(0.0));
                let repeat = a.get(2).is_some_and(|v| v.as_bool());
                self.timers.insert(tid, (self.now_ms() + delay, repeat.then_some(delay.max(1.0))));
                Val::Undefined
            }
            "timer_clear" => {
                self.timers.remove(&(num(a, 0) as u32));
                Val::Undefined
            }
            "raf_request" => {
                self.raf_requested = true;
                Val::Undefined
            }
            "random" => Val::Num(self.rand()),
            "crypto_digest" => {
                let alg = s(a, 0).trim().to_ascii_lowercase();
                let data = base64_decode(&s(a, 1)).ok_or_else(|| "EncodingError: invalid digest input".to_string())?;
                let out = match alg.as_str() {
                    "sha-1" => sha1::Sha1::digest(&data).to_vec(),
                    "sha-256" => sha2::Sha256::digest(&data).to_vec(),
                    "sha-384" => sha2::Sha384::digest(&data).to_vec(),
                    "sha-512" => sha2::Sha512::digest(&data).to_vec(),
                    _ => return Err(format!("NotSupportedError: digest algorithm '{}' is not supported", s(a, 0))),
                };
                Val::Str(base64_encode(&out))
            }
            // ---- console ----
            "console" => {
                let (level, msg) = (s(a, 0), s(a, 1));
                if self.echo_console {
                    if matches!(level.as_str(), "error" | "warn") {
                        eprintln!("[{level}] {msg}");
                    } else {
                        println!("[{level}] {msg}");
                    }
                }
                self.console.push((level, msg));
                self.console_seq += 1;
                if self.console.len() > 2000 {
                    self.console.drain(..500);
                }
                Val::Undefined
            }
            // ---- cookies (document.cookie <-> session jar) ----
            "cookie_get" => {
                if let Some(jar) = self.cookie_jar.get_mut(DOC_COOKIE_HOST) {
                    jar.retain(|_, e| !e.expired());
                }
                let pairs = self
                    .cookie_jar
                    .get(DOC_COOKIE_HOST)
                    .map(|jar| {
                        let mut p: Vec<String> = jar.iter().map(|(k, v)| format!("{k}={}", v.value)).collect();
                        p.sort();
                        p
                    })
                    .unwrap_or_default();
                Val::Str(pairs.join("; "))
            }
            "cookie_set" => {
                self.apply_cookies(DOC_COOKIE_HOST, &[s(a, 0)]);
                Val::Undefined
            }
            "cookie_enabled" => Val::Bool(true),
            // ---- storage ----
            "storage_get" => self.storage.area(&s(a, 0)).get(&s(a, 1)).cloned().map(Val::Str).unwrap_or(Val::Null),
            "storage_set" => {
                let (area, key, value) = (s(a, 0), s(a, 1), s(a, 2));
                self.storage.put(&area, key.clone(), value.clone())?;
                self.storage_changed(&area, Some(&key), Some(&value));
                Val::Undefined
            }
            "storage_remove" => {
                let (area, key) = (s(a, 0), s(a, 1));
                self.storage.remove(&area, &key)?;
                self.storage_changed(&area, Some(&key), None);
                Val::Undefined
            }
            "storage_clear" => {
                let area = s(a, 0);
                self.storage.clear(&area)?;
                self.storage_changed(&area, None, None);
                Val::Undefined
            }
            "storage_keys" => Val::List(self.storage.area(&s(a, 0)).keys().cloned().map(Val::Str).collect()),
            "storage_quota" => Val::Num(STORAGE_QUOTA as f64),
            // ---- network ----
            "fetch_start" => {
                let headers: Vec<(String, String)> = match a.get(3) {
                    Some(Val::List(l)) => l.chunks(2).filter_map(|c| Some((c.first()?.as_str()?.to_string(), c.get(1)?.as_str()?.to_string()))).collect(),
                    _ => vec![],
                };
                let body = a.get(4).and_then(|v| v.as_str()).and_then(base64_decode);
                self.start_fetch(num(a, 0) as u32, s(a, 1), s(a, 2).to_uppercase(), headers, body);
                Val::Undefined
            }
            "base64_encode_str" => Val::Str(base64_encode(s(a, 0).as_bytes())),
            // ---- media elements (`<audio>`, `<video>`) ----
            "media_load" => {
                let engine = self.engine.clone();
                let network = self.permissions.network;
                let (node, src) = (id(a, 0)?, s(a, 1));
                self.media.set_src(node, &src, &engine, network);
                Val::Undefined
            }
            "media_play" => match self.media.play(id(a, 0)?) {
                Ok(()) => Val::Null,
                Err((name, message)) => return Err(format!("{name}: {message}")),
            },
            "media_pause" => {
                self.media.pause(id(a, 0)?);
                Val::Undefined
            }
            "media_seek" => {
                self.media.seek(id(a, 0)?, num(a, 1));
                Val::Undefined
            }
            "media_set" => {
                self.media.set_property(id(a, 0)?, &s(a, 1), num(a, 2));
                Val::Undefined
            }
            "media_state" => {
                let node = id(a, 0)?;
                let state = self.media.state(node);
                Val::List(state.iter().map(|v| Val::Num(*v)).collect())
            }
            "media_error_message" => self.media.error_message(id(a, 0)?).map(Val::Str).unwrap_or(Val::Null),
            "media_release" => {
                let node = id(a, 0)?;
                self.media.release(node);
                self.engine.borrow_mut().clear_video_frame(node);
                Val::Undefined
            }
            // ---- clipboard ----
            "clipboard_read" => Val::Str(self.clipboard.clone()),
            "clipboard_write" => {
                self.clipboard = s(a, 0);
                Val::Undefined
            }
            // ---- desktop shell services (permission-gated) ----
            "notification_permission" => Val::Str(self.notification_permission().to_string()),
            "notification_request" => Val::Bool(self.request_notification_permission()),
            "notification_show" => {
                self.show_notification(num(a, 0) as u32, &s(a, 1))?;
                Val::Undefined
            }
            "notification_close" => {
                self.close_notification(num(a, 0) as u32);
                Val::Undefined
            }
            "shortcut_register" => Val::Str(self.register_shortcut(&s(a, 0))?),
            "shortcut_unregister" => {
                let name = Accelerator::parse(&s(a, 0))?.canonical();
                self.unregister_shortcut(&name);
                Val::Str(name)
            }
            "shortcut_unregister_all" => {
                for name in self.shortcuts.keys().cloned().collect::<Vec<_>>() {
                    self.unregister_shortcut(&name);
                }
                Val::Undefined
            }
            "shortcut_is_registered" => Val::Bool(Accelerator::parse(&s(a, 0)).is_ok_and(|x| self.shortcuts.contains_key(&x.canonical()))),
            "tray_set" => {
                self.set_tray(&s(a, 0))?;
                Val::Undefined
            }
            "tray_remove" => {
                self.remove_tray();
                Val::Undefined
            }
            // ---- native dialogs (A2): async, resolved through the completion pipe ----
            "dialog_open" => {
                self.start_dialog(num(a, 0) as u32, false, &s(a, 1));
                Val::Undefined
            }
            "dialog_save" => {
                self.start_dialog(num(a, 0) as u32, true, &s(a, 1));
                Val::Undefined
            }
            "open_external" => {
                self.open_external(&s(a, 0))?;
                Val::Undefined
            }
            // ---- multi-window requests (A1): drained by the platform shell, never blocking ----
            "window_open" => {
                self.window_open_requests.push(WindowOpenRequest { id: num(a, 0) as u32, url: s(a, 1), target: s(a, 2), features: s(a, 3) });
                Val::Num(num(a, 0))
            }
            "window_close_id" => {
                self.window_close_requests.push(num(a, 0) as u32);
                Val::Undefined
            }
            // ---- WebSocket client (A5): connect/send/close never block the frame loop ----
            "ws_connect" => {
                let protos = match a.get(2) {
                    Some(Val::List(l)) => l.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                    Some(Val::Str(p)) => vec![p.clone()],
                    _ => vec![],
                };
                let origin = a.get(3).and_then(|v| v.as_str()).map(str::to_string);
                self.start_ws(num(a, 0) as u32, s(a, 1), protos, origin);
                Val::Undefined
            }
            "ws_send" => {
                // Payload is always base64 (text is UTF-8 first); `is_text` selects the frame type.
                let is_text = a.get(2).is_some_and(|v| v.as_bool());
                let data = base64_decode(&s(a, 1)).ok_or_else(|| "ws_send: invalid base64 payload".to_string())?;
                self.ws_send_to(num(a, 0) as u32, data, is_text).map_err(|e| e.to_string())?;
                Val::Undefined
            }
            "ws_close" => {
                self.ws_close_socket(num(a, 0) as u32, a.get(1).and_then(|v| v.as_f64()).unwrap_or(1005.0) as u16, s(a, 2));
                Val::Undefined
            }
            // ---- app updates (S1): manifest check → hashed download → staged install ----
            "update_check" => {
                self.start_update_check(num(a, 0) as u32, s(a, 1), s(a, 2));
                Val::Undefined
            }
            "update_download" => {
                self.start_update_download(num(a, 0) as u32, s(a, 1), s(a, 2));
                Val::Undefined
            }
            "update_install" => {
                self.update_install(&s(a, 0))?;
                Val::Undefined
            }
            // ---- accessibility snapshot (A7): JSON for tests; screen readers use the winit bridge ----
            "a11y_snapshot" => {
                {
                    let mut e = self.engine.borrow_mut();
                    e.set_time(self.start.elapsed().as_secs_f64());
                    e.ensure_layout();
                }
                Val::Str(a11y::snapshot_json(self))
            }
            // ---- window ----
            "window_title" => {
                self.window_commands.push(WindowCommand::SetTitle(s(a, 0)));
                Val::Undefined
            }
            "window_close" => {
                self.window_commands.push(WindowCommand::Close);
                Val::Undefined
            }
            "window_resize" => {
                self.window_commands.push(WindowCommand::Resize(num(a, 0) as f32, num(a, 1) as f32));
                Val::Undefined
            }
            "quit" => {
                self.quit_requested = true;
                self.window_commands.push(WindowCommand::Quit);
                Val::Undefined
            }
            // ---- filesystem (permission-gated) ----
            "fs_read_text" => {
                let p = Self::fs_allowed(&self.permissions.fs_read, &s(a, 0)).ok_or_else(|| "filesystem read is not permitted for this path".to_string())?;
                Val::Str(std::fs::read_to_string(p).map_err(|e| e.to_string())?)
            }
            "fs_write_text" => {
                let p = Self::fs_allowed(&self.permissions.fs_write, &s(a, 0)).ok_or_else(|| "filesystem write is not permitted for this path".to_string())?;
                std::fs::write(p, s(a, 1)).map_err(|e| e.to_string())?;
                Val::Undefined
            }
            "fs_exists" => Val::Bool(Self::fs_allowed(&self.permissions.fs_read, &s(a, 0)).is_some_and(|p| p.exists())),
            "fs_read_dir" => {
                let p = Self::fs_allowed(&self.permissions.fs_read, &s(a, 0)).ok_or_else(|| "filesystem read is not permitted for this path".to_string())?;
                let mut names: Vec<String> = std::fs::read_dir(p).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                Val::List(names.into_iter().map(Val::Str).collect())
            }
            "window_set_min_size" => { self.window_commands.push(WindowCommand::SetMinSize(num(a, 0) as f32, num(a, 1) as f32)); Val::Undefined }
            "window_set_max_size" => { self.window_commands.push(WindowCommand::SetMaxSize(num(a, 0) as f32, num(a, 1) as f32)); Val::Undefined }
            "window_set_position" => { self.window_commands.push(WindowCommand::SetPosition(num(a, 0) as f32, num(a, 1) as f32)); Val::Undefined }
            "window_set_always_on_top" => { self.window_commands.push(WindowCommand::SetAlwaysOnTop(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_set_decorations" => { self.window_commands.push(WindowCommand::SetDecorations(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_set_resizable" => { self.window_commands.push(WindowCommand::SetResizable(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_set_click_through" => { self.window_commands.push(WindowCommand::SetClickThrough(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_set_transparent" => { self.window_commands.push(WindowCommand::SetTransparent(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_set_fullscreen" => { self.window_commands.push(WindowCommand::SetFullscreen(a.first().is_some_and(|v| v.as_bool()))); Val::Undefined }
            "window_minimize" => { self.window_commands.push(WindowCommand::Minimize); Val::Undefined }
            "window_maximize" => { self.window_commands.push(WindowCommand::Maximize); Val::Undefined }
            "window_unmaximize" => { self.window_commands.push(WindowCommand::Unmaximize); Val::Undefined }
            "window_focus" => { self.window_commands.push(WindowCommand::Focus); Val::Undefined }
            "window_center" => { self.window_commands.push(WindowCommand::Center); Val::Undefined }
            "window_set_taskbar_progress" => { self.window_commands.push(WindowCommand::SetTaskbarProgress(s(a, 0), num(a, 1) as f32)); Val::Undefined }
            "window_set_badge" => { self.window_commands.push(WindowCommand::SetBadge(s(a, 0))); Val::Undefined }
            "window_relaunch" => { self.window_commands.push(WindowCommand::Relaunch); Val::Undefined }
            "window_get_state" => Val::Str(self.window_state_json.clone()),
            "runtime_permissions" => Val::Str(self.permissions.to_json().to_string()),
            "runtime_revoke_permission" => Val::Bool(self.permissions.revoke(&s(a, 0))),
            "runtime_memory_stats" => Val::Str(self.cached_memory_stats.clone()),
            "runtime_gc" => { self.pending_gc = true; Val::Undefined }
            "runtime_set_memory_limit" => {
                let bytes = num(a, 0).max(0.0) as usize;
                if bytes > 0 { self.pending_memory_limit = Some(bytes); }
                Val::Undefined
            }
            "runtime_resource_stats" => {
                Val::Str(self.resource_stats_json().to_string())
            }
            other if other.starts_with("compress_") => match crate::compress::compress_op(other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            other if other.starts_with("mobile_") => match crate::mobile::mobile_op(self.mobile_backend.as_mut(), &self.mobile_lifecycle, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("crypto_") => match crate::crypto_ext::crypto_op(&mut self.crypto_keys, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("fs_") => match crate::fs_ext::fs_ext_op(&mut self.fs_state, &self.permissions, &self.lifetime, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("sys_") => match crate::sys::sys_op(&mut self.sys_state, &self.permissions, &self.lifetime, &self.app_name, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("db_") || other.starts_with("kv_") || other.starts_with("idb_") || other.starts_with("keychain_") => {
                match crate::db::db_op(&mut self.db_state, &self.permissions, &self.lifetime, &self.fetch_tx, &mut self.pending_fetches, &self.app_name, other, a) {
                    Some(r) => r?,
                    None => return Err(format!("unknown native operation '{other}'")),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("net_") => {
                match crate::net::net_op(&mut self.net_state, &self.permissions, &self.lifetime, &self.fetch_tx, &mut self.pending_fetches, other, a) {
                    Some(r) => r?,
                    None => return Err(format!("unknown native operation '{other}'")),
                }
            }
            other if other.starts_with("canvas_") => match crate::canvas_ops::canvas_op(self, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other if other.starts_with("gpu_") || other.starts_with("gfx_") => crate::webgpu::gpu_op(self, other, a)?,
            other if other.starts_with("scene3d_") => match crate::scene3d::scene_op(self, other, a) {
                Some(r) => r?,
                None => return Err(format!("unknown native operation '{other}'")),
            },
            other => return Err(format!("unknown native operation '{other}'")),
        })
    }
}

impl DomHost {
    /// Snapshot of live native resource counts across all subsystems (DevTools / leak diagnostics).
    pub fn resource_stats_json(&self) -> serde_json::Value {
        #[cfg(not(target_arch = "wasm32"))]
        {
            return serde_json::json!({
                "timers": self.timers.len(),
                "pendingFetches": self.pending_fetches,
                "wsSockets": self.ws_cmds.len(),
                "liveNotifications": self.live_notifications.len(),
                "shortcuts": self.shortcuts.len(),
                "trayActive": self.tray.is_some(),
                "cryptoKeys": self.crypto_keys.len(),
                "fs": self.fs_state.counts(),
                "sys": self.sys_state.counts(),
                "db": self.db_state.counts(),
                "net": self.net_state.counts(),
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            serde_json::json!({
                "timers": self.timers.len(),
                "pendingFetches": self.pending_fetches,
                "wsSockets": self.ws_cmds.len(),
                "liveNotifications": self.live_notifications.len(),
                "shortcuts": self.shortcuts.len(),
                "trayActive": self.tray.is_some(),
            })
        }
    }
}

#[allow(dead_code)]
type _Unused = HashMap<(), ()>;

/// Accessibility tree (A7): an AccessKit snapshot built from the DOM after layout.
///
/// The full-fidelity tree belongs in `rendrix-core` during `Engine::update` (see the migration
/// table in `docs/ENGINE_ASSESSMENT.md` §4 — proposed to the engine owner); this module builds
/// an equivalent snapshot from public engine queries so the platform bridge and the manual
/// screen-reader matrix are unblocked. Bounds are physical pixels (`rect × scale`).
pub mod a11y {
    use super::DomHost;
    use rendrix_dom::NodeId;

    /// Window root id. DOM node ids start at 0, so DOM nodes are offset by one.
    pub fn node_id(dom: NodeId) -> accesskit::NodeId {
        accesskit::NodeId((dom as u64).wrapping_add(1))
    }

    fn role_from_aria(role: &str) -> Option<accesskit::Role> {
        use accesskit::Role as R;
        Some(match role {
            "button" => R::Button,
            "link" => R::Link,
            "checkbox" => R::CheckBox,
            "radio" => R::RadioButton,
            "textbox" => R::TextInput,
            "searchbox" => R::SearchInput,
            "combobox" => R::ComboBox,
            "listbox" => R::ListBox,
            "option" => R::ListBoxOption,
            "heading" => R::Heading,
            "img" => R::Image,
            "presentation" | "none" => R::GenericContainer,
            "dialog" => R::Dialog,
            "alertdialog" => R::AlertDialog,
            "alert" => R::Alert,
            "status" => R::Status,
            "progressbar" => R::ProgressIndicator,
            "slider" => R::Slider,
            "switch" => R::Switch,
            "tab" => R::Tab,
            "tablist" => R::TabList,
            "tabpanel" => R::TabPanel,
            "menu" => R::Menu,
            "menubar" => R::MenuBar,
            "menuitem" => R::MenuItem,
            "menuitemcheckbox" => R::MenuItemCheckBox,
            "menuitemradio" => R::MenuItemRadio,
            "form" => R::Form,
            "group" => R::Group,
            "region" => R::Region,
            "navigation" => R::Navigation,
            "main" => R::Main,
            "complementary" => R::Complementary,
            "banner" => R::Banner,
            "contentinfo" => R::ContentInfo,
            "search" => R::Search,
            "table" => R::Table,
            "row" => R::Row,
            "cell" | "gridcell" => R::Cell,
            "columnheader" => R::ColumnHeader,
            "rowheader" => R::RowHeader,
            "list" => R::List,
            "listitem" => R::ListItem,
            _ => return None,
        })
    }

    fn role_for(tag: &str, input_type: Option<&str>) -> accesskit::Role {
        use accesskit::Role as R;
        match tag {
            "button" => R::Button,
            "a" => R::Link,
            "input" => match input_type.unwrap_or("text") {
                "checkbox" => R::CheckBox,
                "radio" => R::RadioButton,
                "button" | "submit" | "reset" | "image" => R::Button,
                "password" => R::PasswordInput,
                "email" => R::EmailInput,
                "number" => R::NumberInput,
                "url" => R::UrlInput,
                "tel" => R::PhoneNumberInput,
                "search" => R::SearchInput,
                "date" => R::DateInput,
                "time" => R::TimeInput,
                "month" => R::MonthInput,
                "week" => R::WeekInput,
                "datetime-local" => R::DateTimeInput,
                "range" => R::Slider,
                "file" | "color" | "hidden" => R::GenericContainer,
                _ => R::TextInput,
            },
            "textarea" => R::MultilineTextInput,
            "select" => R::ComboBox,
            "option" => R::MenuListOption,
            "img" => R::Image,
            "label" => R::Label,
            "form" => R::Form,
            "ul" | "ol" | "dl" => R::List,
            "li" | "dt" | "dd" => R::ListItem,
            "table" => R::Table,
            "tr" => R::Row,
            "td" | "th" => R::Cell,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => R::Heading,
            "p" | "pre" => R::Paragraph,
            "blockquote" => R::Blockquote,
            "code" => R::Code,
            "em" => R::Emphasis,
            "strong" => R::Strong,
            "abbr" => R::Abbr,
            "article" => R::Article,
            "aside" => R::Complementary,
            "section" => R::Section,
            "header" => R::Header,
            "footer" => R::Footer,
            "main" => R::Main,
            "nav" => R::Navigation,
            "dialog" => R::Dialog,
            "video" => R::Video,
            "audio" => R::Audio,
            "canvas" => R::Canvas,
            _ => R::GenericContainer,
        }
    }

    fn is_skipped_subtree(tag: &str) -> bool {
        matches!(tag, "head" | "script" | "style" | "template" | "noscript" | "meta" | "link" | "title")
    }

    fn truncate(s: &str, max: usize) -> String {
        if s.len() <= max {
            return s.to_string();
        }
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    }

    /// An `aria-*` boolean: `"true"`, `"false"`, or (for a bare attribute) true.
    fn aria_bool(doc: &rendrix_dom::Document, id: NodeId, name: &str) -> Option<bool> {
        match doc.get_attr(id, name)?.trim().to_ascii_lowercase().as_str() {
            "true" | "" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    /// An `aria-*` toggle with the ARIA tri-state (`checked`/`pressed` are true|false|mixed).
    fn aria_toggled(doc: &rendrix_dom::Document, id: NodeId, name: &str) -> Option<accesskit::Toggled> {
        match doc.get_attr(id, name)?.trim().to_ascii_lowercase().as_str() {
            "true" => Some(accesskit::Toggled::True),
            "false" => Some(accesskit::Toggled::False),
            "mixed" => Some(accesskit::Toggled::Mixed),
            _ => None,
        }
    }

    /// An `aria-*` relation that has to be resolved to node ids after the walk.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Rel {
        LabelledBy,
        DescribedBy,
        Controls,
        ActiveDescendant,
    }

    /// Accessible name: `aria-label` → `aria-labelledby` → `<label>`/`alt`/`title` → text content.
    fn name_for(doc: &rendrix_dom::Document, id: NodeId, tag: &str) -> Option<String> {
        if let Some(label) = doc.get_attr(id, "aria-label").filter(|s| !s.trim().is_empty()) {
            return Some(truncate(label.trim(), 500));
        }
        if let Some(ids) = doc.get_attr(id, "aria-labelledby") {
            let mut parts = Vec::new();
            for part in ids.split_whitespace() {
                if let Some(n) = doc.get_element_by_id(part) {
                    let t = doc.text_content(n);
                    if !t.trim().is_empty() {
                        parts.push(t.trim().to_string());
                    }
                }
            }
            if !parts.is_empty() {
                return Some(truncate(&parts.join(" "), 500));
            }
        }
        // <label for=id> or a wrapping <label>.
        if matches!(tag, "input" | "textarea" | "select" | "button") {
            if let Some(el_id) = doc.get_attr(id, "id") {
                let el_id = el_id.to_string();
                for n in doc.depth_first(doc.root()) {
                    if doc.tag(n) == Some("label") && doc.get_attr(n, "for") == Some(el_id.as_str()) {
                        let t = doc.text_content(n);
                        if !t.trim().is_empty() {
                            return Some(truncate(t.trim(), 500));
                        }
                    }
                }
            }
            let mut p = doc.parent(id);
            while let Some(n) = p {
                if doc.tag(n) == Some("label") {
                    let t = doc.text_content(n);
                    if !t.trim().is_empty() {
                        return Some(truncate(t.trim(), 500));
                    }
                    break;
                }
                p = doc.parent(n);
            }
        }
        if tag == "img" {
            if let Some(alt) = doc.get_attr(id, "alt") {
                return Some(truncate(alt, 500));
            }
        }
        if matches!(tag, "a" | "button" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "label" | "option") {
            let t = doc.text_content(id);
            if !t.trim().is_empty() {
                return Some(truncate(t.trim(), 500));
            }
        }
        if let Some(title) = doc.get_attr(id, "title").filter(|s| !s.trim().is_empty()) {
            return Some(truncate(title.trim(), 500));
        }
        None
    }

    /// Build a full AccessKit tree update for the current document.
    pub fn build_tree(host: &DomHost) -> accesskit::TreeUpdate {
        use accesskit::{Action, AriaCurrent, HasPopup, Invalid, Live, Node, NodeId as AId, Rect, Role, Toggled, TreeInfo, TreeUpdate};
        let engine = host.engine.borrow();
        let doc = &engine.doc;
        let scale = engine.scale.max(0.001);
        let mut nodes: Vec<(AId, Node)> = Vec::new();
        let mut kids: std::collections::HashMap<u64, Vec<AId>> = std::collections::HashMap::new();
        // Accesskit ids present in this update; children of anything else hang off the window root.
        let mut included: std::collections::HashSet<u64> = std::collections::HashSet::new();
        // `aria-*` relations, applied once every node id in this update is known.
        let mut relations: Vec<(AId, Rel, Vec<AId>)> = Vec::new();
        // Window root.
        let root_aid = AId(0);
        included.insert(root_aid.0);
        let root_dom = doc.document_element().unwrap_or_else(|| doc.root());
        let mut root = Node::new(Role::Window);
        root.set_label(&host.app_name);
        nodes.push((root_aid, root));

        // `aria-hidden` subtrees and `hidden` elements are excluded; `display:none` (no rect)
        // excludes the element itself but the walk continues (cheap, harmless).
        let mut hidden_subtree: Vec<NodeId> = Vec::new();
        for n in doc.depth_first(root_dom) {
            if hidden_subtree.iter().any(|h| doc.event_path(n).contains(h)) {
                continue;
            }
            let Some(tag) = doc.tag(n).map(str::to_string) else {
                // Text node: expose non-blank text as a run so static content is readable.
                let t = doc.text_content(n);
                if t.trim().is_empty() {
                    continue;
                }
                let aid = node_id(n);
                let mut node = Node::new(Role::TextRun);
                node.set_value(truncate(&t, 2000));
                // Text nodes have no hit rect of their own; expose the nearest element
                // ancestor's bounds (per-character geometry is follow-up work).
                let mut pr = None;
                let mut q = doc.parent(n);
                while let Some(a) = q {
                    pr = engine.element_rect(a);
                    if pr.is_some() {
                        break;
                    }
                    q = doc.parent(a);
                }
                if let Some(r) = pr {
                    node.set_bounds(Rect::new((r[0] * scale) as f64, (r[1] * scale) as f64, ((r[0] + r[2]) * scale) as f64, ((r[1] + r[3]) * scale) as f64));
                }
                // Nearest included ancestor (the direct parent may be skipped, e.g. `hidden`).
                let mut key = u64::MAX;
                let mut p = doc.parent(n);
                while let Some(a) = p {
                    if included.contains(&node_id(a).0) {
                        key = node_id(a).0;
                        break;
                    }
                    p = doc.parent(a);
                }
                kids.entry(key).or_default().push(aid);
                included.insert(aid.0);
                nodes.push((aid, node));
                continue;
            };
            if is_skipped_subtree(&tag) {
                hidden_subtree.push(n);
                continue;
            }
            if doc.has_attr(n, "hidden") || doc.get_attr(n, "aria-hidden") == Some("true") {
                hidden_subtree.push(n);
                continue;
            }
            let input_type = if tag == "input" { doc.get_attr(n, "type").map(|t| t.to_ascii_lowercase()) } else { None };
            let mut role = match doc.get_attr(n, "role") {
                Some(r) => role_from_aria(&r.to_ascii_lowercase()).unwrap_or_else(|| role_for(&tag, input_type.as_deref())),
                None => role_for(&tag, input_type.as_deref()),
            };
            if tag == "a" && doc.get_attr(n, "href").is_none() && role == Role::Link {
                role = Role::GenericContainer;
            }
            // An image with an empty `alt` is decorative and must not be announced.
            if tag == "img" && doc.get_attr(n, "alt").is_some_and(|a| a.trim().is_empty()) {
                role = Role::GenericContainer;
            }
            let aid = node_id(n);
            let mut node = Node::new(role);
            node.set_html_tag(&tag);
            if let Some(id_attr) = doc.get_attr(n, "id") {
                node.set_html_id(id_attr);
                node.set_author_id(id_attr);
            }
            if let Some(name) = name_for(doc, n, &tag) {
                node.set_label(name);
            }
            let level = doc
                .get_attr(n, "aria-level")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .or_else(|| tag.strip_prefix('h').filter(|l| l.len() == 1).and_then(|l| l.parse::<usize>().ok()))
                .filter(|l| (1..=6).contains(l));
            if let Some(level) = level {
                node.set_level(level - 1);
            }
            // Relations reference other nodes: collect the targets now, resolve them to ids that
            // are actually in this update after the walk (a reference to a hidden node must drop).
            for (attr, kind) in [
                ("aria-labelledby", Rel::LabelledBy),
                ("aria-describedby", Rel::DescribedBy),
                ("aria-controls", Rel::Controls),
                ("aria-activedescendant", Rel::ActiveDescendant),
            ] {
                if let Some(ids) = doc.get_attr(n, attr) {
                    let targets: Vec<AId> = ids.split_whitespace().filter_map(|t| doc.get_element_by_id(t)).map(node_id).collect();
                    if !targets.is_empty() {
                        relations.push((aid, kind, targets));
                    }
                }
            }
            let described = doc
                .get_attr(n, "aria-describedby")
                .map(|ids| {
                    ids.split_whitespace()
                        .filter_map(|t| doc.get_element_by_id(t))
                        .map(|t| doc.text_content(t).trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|s| !s.trim().is_empty())
                .or_else(|| doc.get_attr(n, "aria-description").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));
            if let Some(d) = described {
                node.set_description(truncate(&d, 500));
            }
            if matches!(role, Role::TextInput | Role::MultilineTextInput | Role::PasswordInput | Role::EmailInput | Role::NumberInput | Role::UrlInput | Role::SearchInput) {
                node.set_value(truncate(&doc.value(n), 2000));
                if let Some(ph) = doc.get_attr(n, "placeholder").filter(|s| !s.is_empty()) {
                    node.set_placeholder(ph);
                }
                node.add_action(Action::SetValue);
            }
            if matches!(role, Role::Cell | Role::ColumnHeader | Role::RowHeader) {
                let span = |name: &str| doc.get_attr(n, name).and_then(|v| v.trim().parse::<usize>().ok()).filter(|v| *v > 1);
                if let Some(v) = span("colspan") {
                    node.set_column_span(v);
                }
                if let Some(v) = span("rowspan") {
                    node.set_row_span(v);
                }
            }
            if let Some(r) = doc.range_state(n) {
                node.set_numeric_value(r.value);
                node.set_min_numeric_value(r.min);
                node.set_max_numeric_value(r.max.max(r.min));
                node.set_numeric_value_step(r.arrow_step());
                node.set_numeric_value_jump(r.page_step());
                if let Some(t) = doc.get_attr(n, "aria-valuetext") {
                    node.set_value(t);
                }
                if !doc.has_attr(n, "disabled") {
                    node.add_action(Action::Increment);
                    node.add_action(Action::Decrement);
                    node.add_action(Action::SetValue);
                }
            }
            if tag == "a" {
                if let Some(href) = doc.get_attr(n, "href") {
                    node.set_url(href);
                }
            }
            // State the author declared with ARIA wins over what the element's own markup implies.
            if let Some(t) = aria_toggled(doc, n, "aria-checked").or_else(|| aria_toggled(doc, n, "aria-pressed")) {
                node.set_toggled(t);
            } else if matches!(role, Role::CheckBox | Role::RadioButton | Role::Switch | Role::MenuItemCheckBox | Role::MenuItemRadio) {
                node.set_toggled(Toggled::from(doc.is_checked(n)));
            }
            if let Some(sel) = aria_bool(doc, n, "aria-selected") {
                node.set_selected(sel);
            } else if tag == "option" {
                node.set_selected(doc.has_attr(n, "selected"));
            }
            if let Some(expanded) = aria_bool(doc, n, "aria-expanded") {
                node.set_expanded(expanded);
            }
            let disabled = doc.get_attr(n, "disabled").is_some() || aria_bool(doc, n, "aria-disabled") == Some(true);
            if disabled {
                node.set_disabled();
            }
            if doc.get_attr(n, "required").is_some() || aria_bool(doc, n, "aria-required") == Some(true) {
                node.set_required();
            }
            match doc.get_attr(n, "aria-invalid").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                Some("grammar") => node.set_invalid(Invalid::Grammar),
                Some("spelling") => node.set_invalid(Invalid::Spelling),
                Some("false") | None => {}
                Some(_) => node.set_invalid(Invalid::True),
            }
            // Live regions: `aria-live`, with the implicit values of the live roles.
            let live = match doc.get_attr(n, "aria-live").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                Some("polite") => Some(Live::Polite),
                Some("assertive") => Some(Live::Assertive),
                Some("off") => None,
                _ => match role {
                    Role::Alert | Role::AlertDialog => Some(Live::Assertive),
                    Role::Status | Role::ProgressIndicator => Some(Live::Polite),
                    _ => None,
                },
            };
            if let Some(live) = live {
                node.set_live(live);
            }
            if let Some(v) = doc.get_attr(n, "aria-setsize").and_then(|v| v.trim().parse::<usize>().ok()) {
                node.set_size_of_set(v);
            }
            if let Some(v) = doc.get_attr(n, "aria-posinset").and_then(|v| v.trim().parse::<usize>().ok()) {
                node.set_position_in_set(v);
            }
            let current = match doc.get_attr(n, "aria-current").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                Some("page") => Some(AriaCurrent::Page),
                Some("step") => Some(AriaCurrent::Step),
                Some("location") => Some(AriaCurrent::Location),
                Some("date") => Some(AriaCurrent::Date),
                Some("time") => Some(AriaCurrent::Time),
                Some("true") | Some("") => Some(AriaCurrent::True),
                _ => None,
            };
            if let Some(current) = current {
                node.set_aria_current(current);
            }
            let popup = match doc.get_attr(n, "aria-haspopup").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                Some("listbox") => Some(HasPopup::Listbox),
                Some("tree") => Some(HasPopup::Tree),
                Some("grid") => Some(HasPopup::Grid),
                Some("dialog") => Some(HasPopup::Dialog),
                Some("true") | Some("menu") | Some("") => Some(HasPopup::Menu),
                _ => None,
            };
            if let Some(popup) = popup {
                node.set_has_popup(popup);
            }
            if doc.is_focusable(n) {
                node.add_action(Action::Focus);
            }
            if !disabled
                && matches!(
                    role,
                    Role::Button
                        | Role::Link
                        | Role::CheckBox
                        | Role::RadioButton
                        | Role::Switch
                        | Role::Tab
                        | Role::MenuItem
                        | Role::MenuItemCheckBox
                        | Role::MenuItemRadio
                        | Role::MenuListOption
                        | Role::ListBoxOption
                )
            {
                node.add_action(Action::Click);
            }
            if let Some(r) = engine.element_rect(n) {
                node.set_bounds(Rect::new((r[0] * scale) as f64, (r[1] * scale) as f64, ((r[0] + r[2]) * scale) as f64, ((r[1] + r[3]) * scale) as f64));
            }
            if let Some(p) = doc.parent(n) {
                let mut key = u64::MAX;
                let mut a = Some(p);
                while let Some(x) = a {
                    if included.contains(&node_id(x).0) {
                        key = node_id(x).0;
                        break;
                    }
                    a = doc.parent(x);
                }
                kids.entry(key).or_default().push(aid);
            } else {
                kids.entry(u64::MAX).or_default().push(aid);
            }
            included.insert(aid.0);
            nodes.push((aid, node));
        }
        // Attach children lists (document order preserved by the depth-first walk).
        for (aid, node) in nodes.iter_mut() {
            if let Some(k) = kids.remove(&aid.0) {
                node.set_children(k);
            }
        }
        // Top-level nodes hang off the window root.
        if let Some(top) = kids.remove(&u64::MAX) {
            if let Some((_, node)) = nodes.iter_mut().find(|(id, _)| *id == root_aid) {
                let mut k: Vec<AId> = node.children().to_vec();
                k.extend(top);
                node.set_children(k);
            }
        }
        // Relations reference ids that must exist in this update; drop the ones that do not
        // (the target is hidden, removed, or outside the window).
        if !relations.is_empty() {
            let index: std::collections::HashMap<u64, usize> = nodes.iter().enumerate().map(|(i, (id, _))| (id.0, i)).collect();
            for (aid, kind, targets) in relations {
                let targets: Vec<AId> = targets.into_iter().filter(|t| included.contains(&t.0)).collect();
                if targets.is_empty() {
                    continue;
                }
                let Some(i) = index.get(&aid.0).copied() else { continue };
                let node = &mut nodes[i].1;
                match kind {
                    Rel::LabelledBy => node.set_labelled_by(targets),
                    Rel::DescribedBy => node.set_described_by(targets),
                    Rel::Controls => node.set_controls(targets),
                    Rel::ActiveDescendant => node.set_active_descendant(targets[0]),
                }
            }
        }
        // A live validation bubble is part of the tree: an `alert` carrying the message the
        // bubble shows, parented to the control it is anchored to. Without this the message would
        // exist only as pixels. The control it belongs to is marked invalid as well.
        if let Some((control, message)) = host.engine.borrow().validation_bubble() {
            let mut alert = Node::new(Role::Alert);
            alert.set_label(message.to_string());
            alert.set_live(Live::Assertive);
            if let Some((id, node)) = nodes.iter_mut().find(|(id, _)| id.0 == node_id(control).0) {
                let _ = id;
                node.set_invalid(Invalid::True);
            }
            let aid = AId(u64::MAX - 1);
            let parent = AId(node_id(control).0);
            let attached = match nodes.iter_mut().find(|(id, _)| *id == parent) {
                Some((_, node)) => {
                    let mut k = node.children().to_vec();
                    k.push(aid);
                    node.set_children(k);
                    true
                }
                None => false,
            };
            if !attached {
                if let Some((_, root)) = nodes.iter_mut().find(|(id, _)| *id == root_aid) {
                    let mut k = root.children().to_vec();
                    k.push(aid);
                    root.set_children(k);
                }
            }
            nodes.push((aid, alert));
        }
        let focus = doc.focused().map(node_id).unwrap_or(root_aid);
        let mut tree = TreeInfo::new(root_aid);
        tree.toolkit_name = Some("Rendrix".to_string());
        tree.toolkit_version = Some(env!("CARGO_PKG_VERSION").to_string());
        TreeUpdate { nodes, tree: Some(tree), tree_id: accesskit::TreeId::ROOT, focus }
    }

    /// The tree from the last push, kept by the window so the next push can be a diff.
    pub struct TreeCache {
        nodes: Vec<(accesskit::NodeId, accesskit::Node)>,
        focus: accesskit::NodeId,
    }

    /// Rebuild the tree and return only what changed since the previous push: nodes whose
    /// properties differ, and the focus. `None` when nothing changed, so a repaint that does not
    /// touch semantics sends nothing to the platform. Node removals need no entry of their own:
    /// the parent whose child list changed is emitted, and the platform drops what it no longer
    /// reaches.
    pub fn update(host: &DomHost, cache: &mut Option<TreeCache>) -> Option<accesskit::TreeUpdate> {
        use accesskit::{NodeId as AId, Node};
        let full = build_tree(host);
        let Some(previous) = cache.as_ref() else {
            *cache = Some(TreeCache { nodes: full.nodes.clone(), focus: full.focus });
            return Some(full);
        };
        let before: std::collections::HashMap<u64, &Node> = previous.nodes.iter().map(|(id, node)| (id.0, node)).collect();
        let changed: Vec<(AId, Node)> = full.nodes.iter().filter(|(id, node)| before.get(&id.0).is_none_or(|old| *old != node)).cloned().collect();
        let focus_changed = previous.focus != full.focus;
        *cache = Some(TreeCache { nodes: full.nodes.clone(), focus: full.focus });
        if changed.is_empty() && !focus_changed {
            return None;
        }
        Some(accesskit::TreeUpdate { nodes: changed, tree: None, tree_id: accesskit::TreeId::ROOT, focus: full.focus })
    }

    /// Compact JSON snapshot of the tree (`[{id, role, name}]`) for headless tests and the
    /// `a11y_snapshot` host op. Not the screen-reader path — that uses `build_tree`.
    pub fn snapshot_json(host: &DomHost) -> String {
        let update = build_tree(host);
        let mut names: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
        let mut roles: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
        for (id, node) in &update.nodes {
            roles.insert(id.0, format!("{:?}", node.role()));
            if let Some(label) = node.label() {
                names.insert(id.0, label.to_string());
            } else if let Some(value) = node.value() {
                if !value.trim().is_empty() {
                    names.insert(id.0, value.chars().take(60).collect());
                }
            }
        }
        let items: Vec<serde_json::Value> = update
            .nodes
            .iter()
            .map(|(id, node)| {
                serde_json::json!({
                    "id": id.0,
                    "role": roles.get(&id.0).cloned().unwrap_or_default(),
                    "name": names.get(&id.0).cloned().unwrap_or_default(),
                    "children": node.children().iter().map(|c| c.0).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::to_string(&items).unwrap_or_default()
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use crate::engine_trait::Host;

    fn host() -> DomHost {
        let doc = rendrix_dom::Document::parse("<html><body><p>x</p></body></html>");
        let engine = Engine::with_document(doc, Box::new(rendrix_core::MapAssets::default()));
        let mut h = DomHost::in_memory(std::rc::Rc::new(RefCell::new(engine)), "test-app", Permissions::allow_all());
        h.echo_console = false;
        h
    }

    /// A `StorageBackend` that records what the host forwards, like a page owning the real
    /// `localStorage`: it answers reads from the seeded copy until the host changes something.
    #[derive(Default)]
    struct RecordingStorage {
        seeded: RefCell<Vec<(String, String)>>,
        log: RefCell<Vec<String>>,
    }

    impl StorageBackend for RecordingStorage {
        fn load(&self, area: &str) -> Vec<(String, String)> {
            self.seeded.borrow().iter().filter(|(a, _)| a == area).map(|(_, kv)| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).unwrap()).collect()
        }
        fn set(&self, area: &str, key: &str, value: &str) {
            self.log.borrow_mut().push(format!("set {area} {key} {value}"));
        }
        fn remove(&self, area: &str, key: &str) {
            self.log.borrow_mut().push(format!("remove {area} {key}"));
        }
        fn clear(&self, area: &str) {
            self.log.borrow_mut().push(format!("clear {area}"));
        }
    }

    fn str_val(s: &str) -> Val {
        Val::Str(s.to_string())
    }

    #[test]
    fn storage_backend_seeds_the_mirror_and_forwards_every_change() {
        let mut h = host();
        let backend = Rc::new(RecordingStorage::default());
        backend.seeded.borrow_mut().push(("local".to_string(), "theme=dark".to_string()));
        backend.seeded.borrow_mut().push(("session".to_string(), "tab=7".to_string()));
        h.set_storage_backend(backend.clone());
        // Seeded values are readable straight away, without asking the backend again.
        assert_eq!(h.call("storage_get", &[str_val("local"), str_val("theme")]), Ok(str_val("dark")));
        assert_eq!(h.call("storage_get", &[str_val("session"), str_val("tab")]), Ok(str_val("7")));
        assert_eq!(h.call("storage_keys", &[str_val("local")]), Ok(Val::List(vec![str_val("theme")])));
        h.call("storage_set", &[str_val("local"), str_val("user"), str_val("ada")]).unwrap();
        h.call("storage_set", &[str_val("session"), str_val("step"), str_val("2")]).unwrap();
        h.call("storage_remove", &[str_val("local"), str_val("theme")]).unwrap();
        h.call("storage_clear", &[str_val("session")]).unwrap();
        assert_eq!(backend.log.borrow().as_slice(), ["set local user ada", "set session step 2", "remove local theme", "clear session"]);
        // A change made in another tab lands in the mirror and is not sent back out.
        h.storage_apply("local", Some("theme"), Some("light"));
        h.storage_apply("local", Some("user"), None);
        assert_eq!(h.call("storage_get", &[str_val("local"), str_val("theme")]), Ok(str_val("light")));
        assert_eq!(h.call("storage_get", &[str_val("local"), str_val("user")]), Ok(Val::Null));
        assert_eq!(backend.log.borrow().len(), 4);
    }

    /// A `SocketBackend` standing in for a platform socket: it records what the host asks for
    /// and lets the test decide which lifecycle events arrive and when.
    #[derive(Default)]
    struct FakeSockets {
        connects: RefCell<Vec<(u32, String, Vec<String>)>>,
        sent: RefCell<Vec<(u32, Vec<u8>, bool)>>,
        closed: RefCell<Vec<(u32, u16, String)>>,
        events: RefCell<Option<Sender<FetchResult>>>,
    }

    impl FakeSockets {
        fn emit(&self, tag: &str, status: u16, body: &[u8], releases_slot: bool) {
            let events = self.events.borrow();
            events.as_ref().unwrap().send(FetchResult { id: 1, status, status_text: tag.into(), headers: vec![], body: body.to_vec(), error: None, releases_slot }).unwrap();
        }
    }

    impl SocketBackend for FakeSockets {
        fn connect(&self, id: u32, url: &str, protocols: &[String], _origin: Option<&str>, events: Sender<FetchResult>) {
            self.connects.borrow_mut().push((id, url.to_string(), protocols.to_vec()));
            *self.events.borrow_mut() = Some(events);
        }
        fn send(&self, id: u32, data: &[u8], is_text: bool) -> Result<(), String> {
            self.sent.borrow_mut().push((id, data.to_vec(), is_text));
            Ok(())
        }
        fn close(&self, id: u32, code: u16, reason: &str) {
            self.closed.borrow_mut().push((id, code, reason.to_string()));
        }
    }

    #[test]
    fn socket_backend_serves_the_native_event_sequence() {
        let mut h = host();
        let sockets = Rc::new(FakeSockets::default());
        h.set_socket_backend(sockets.clone());
        h.call("ws_connect", &[Val::Num(1.0), str_val("ws://localhost:9/chat"), Val::List(vec![str_val("chat")]), str_val("https://app.test")]).unwrap();
        assert_eq!(sockets.connects.borrow().as_slice(), [(1, "ws://localhost:9/chat".to_string(), vec!["chat".to_string()])]);
        // The connect took the frame-loop slot the terminal event will release.
        assert_eq!(h.pending_fetches, 1);

        sockets.emit(TAG_WS_OPEN, 0, b"chat", false);
        for i in 0..20 {
            sockets.emit(TAG_WS_MESSAGE, 1, format!("m{i}").as_bytes(), false);
        }
        sockets.emit(TAG_WS_CLOSE, 1000, b"bye", true);
        // Open and this frame's 16 messages; the remaining 4 messages and CLOSE stay queued in
        // strict FIFO order so CLOSE never arrives ahead of trailing messages.
        let first = h.poll_fetches();
        let tags: Vec<(u16, String)> = first.iter().map(|r| (r.status, String::from_utf8_lossy(&r.body).to_string())).collect();
        assert_eq!(tags.first(), Some(&(0, "chat".to_string())));
        assert_eq!(tags.iter().filter(|(status, _)| *status == 1).count(), WS_MAX_PER_TICK);
        assert!(first.iter().all(|r| r.status_text != TAG_WS_CLOSE), "CLOSE must not overtake overflowed messages");
        assert_eq!(h.pending_fetches, 1, "connect slot stays held until CLOSE is delivered");
        let rest = h.poll_fetches();
        assert_eq!(rest.len(), 20 - WS_MAX_PER_TICK + 1);
        assert_eq!(rest.last().map(|r| (r.status_text.as_str(), r.status, String::from_utf8_lossy(&r.body).to_string())), Some((TAG_WS_CLOSE, 1000, "bye".to_string())));
        assert_eq!(h.pending_fetches, 0);

        h.call("ws_send", &[Val::Num(1.0), str_val(&base64_encode(b"hello")), Val::Bool(true)]).unwrap();
        assert_eq!(sockets.sent.borrow().as_slice(), [(1, b"hello".to_vec(), true)]);
        h.call("ws_close", &[Val::Num(1.0), Val::Num(1000.0), str_val("done")]).unwrap();
        assert_eq!(sockets.closed.borrow().as_slice(), [(1, 1000, "done".to_string())]);
    }

    #[test]
    fn socket_backend_is_not_asked_to_connect_what_the_host_refuses() {
        let mut h = host();
        h.permissions.network = false;
        let sockets = Rc::new(FakeSockets::default());
        h.set_socket_backend(sockets.clone());
        h.call("ws_connect", &[Val::Num(1.0), str_val("wss://example.com/socket"), Val::List(vec![]), Val::Null]).unwrap();
        let refused = h.poll_fetches();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].status_text, TAG_WS_ERROR);
        assert_eq!(String::from_utf8_lossy(&refused[0].body), "network access is not permitted for this app");
        assert!(sockets.connects.borrow().is_empty());
        assert_eq!(h.pending_fetches, 0);
        // A non-WebSocket URL is refused the same way, and a loopback socket needs no permission.
        h.call("ws_connect", &[Val::Num(2.0), str_val("http://localhost:9/"), Val::List(vec![]), Val::Null]).unwrap();
        assert_eq!(String::from_utf8_lossy(&h.poll_fetches()[0].body), "WebSocket URL must start with ws:// or wss://");
        h.call("ws_connect", &[Val::Num(3.0), str_val("ws://127.0.0.1:9/"), Val::List(vec![]), Val::Null]).unwrap();
        assert_eq!(sockets.connects.borrow().len(), 1);
    }

    #[test]
    fn replace_executable_installs_next_to_the_target_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("rendrix-replace-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (staged, current) = (dir.join("staged.bin"), dir.join("app"));
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&current, b"old").unwrap();
        replace_executable(&staged, &current).unwrap();
        assert_eq!(std::fs::read(&current).unwrap(), b"new");
        assert!(!staged.exists(), "the staged download is consumed");
        assert!(!dir.join(".app.rendrix-new").exists(), "no temporary sibling is left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(std::fs::metadata(&current).unwrap().permissions().mode() & 0o111, 0, "the installed file must be executable");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_matches_known_vectors() {
        let mut h = Sha256::new();
        h.update(b"abc");
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut h = Sha256::new();
        h.update(b"");
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn version_compare_orders_dotted_versions() {
        assert_eq!(version_compare("1.10.0", "1.9.0"), std::cmp::Ordering::Greater);
        assert_eq!(version_compare("2.0", "2.0.0"), std::cmp::Ordering::Less);
        assert_eq!(update_available_json(r#"{"version":"1.2.0","url":"https://x/y","sha256":"abc"}"#, "1.1.9").contains(r#""updateAvailable":true"#), true);
        assert!(update_available_json(r#"{"version":"1.1.9","url":"https://x/y"}"#, "1.1.9").contains(r#""updateAvailable":false"#));
        assert!(update_available_json("not json", "1.0").contains("error"));
        assert!(update_available_json(r#"{"version":"1.0"}"#, "0.9").contains("error"));
    }

    #[test]
    fn cookie_jar_stores_sends_and_deletes() {
        let mut h = host();
        h.apply_cookies("example.com", &["a=1; Path=/".to_string(), "b=2; Secure".to_string()]);
        let jar = h.cookie_jar.get("example.com").unwrap();
        assert_eq!(jar.get("a").map(|e| e.value.as_str()), Some("1"));
        h.apply_cookies("example.com", &["a=gone; Max-Age=0".to_string()]);
        assert!(!h.cookie_jar.get("example.com").unwrap().contains_key("a"));
        // Expiry: a past Expires date is deleted, a Max-Age entry records its deadline.
        h.apply_cookies("example.com", &["old=x; Expires=Wed, 21 Oct 2015 07:28:00 GMT".to_string()]);
        assert!(!h.cookie_jar.get("example.com").unwrap().contains_key("old"));
        h.apply_cookies("example.com", &["fresh=y; Max-Age=600".to_string()]);
        let e = h.cookie_jar.get("example.com").unwrap().get("fresh").unwrap();
        assert!(e.expires.is_some() && !e.expired());
        assert_eq!(url_host("https://example.com:8080/p?q=1"), Some("example.com".into()));
        assert_eq!(url_host("http://user@[::1]:80/"), Some("::1".into()));
        assert_eq!(url_host("data:text/plain,hi"), None);
    }

    #[test]
    fn dialogs_resolve_from_the_mock_without_os_ui() {
        let mut h = host();
        h.set_dialog_mock(Some(Some(vec!["/tmp/a.txt".to_string()])));
        h.call("dialog_open", &[Val::Num(7.0), Val::Str("{}".into())]).unwrap();
        let done = h.poll_fetches();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].id, done[0].status_text.as_str()), (7, TAG_DIALOG));
        assert_eq!(String::from_utf8(done[0].body.clone()).unwrap(), r#"["/tmp/a.txt"]"#);
        h.set_dialog_mock(Some(None));
        h.call("dialog_save", &[Val::Num(8.0), Val::Str("{}".into())]).unwrap();
        let done = h.poll_fetches();
        assert_eq!(String::from_utf8(done[0].body.clone()).unwrap(), "null");
    }

    #[test]
    fn open_external_rejects_non_web_schemes() {
        let mut h = host();
        assert!(h.open_external("file:///etc/passwd").is_err());
        assert!(h.open_external("javascript:alert(1)").is_err());
        assert!(validate_external_url("https://example.com/?a=1&b=2").is_ok());
        assert!(validate_external_url("https://example.com/\ncalc.exe").is_err());
        assert!(validate_external_url("https://example.com/ foo").is_err());
        assert!(validate_external_url("https://").is_err());
        assert!(validate_external_url("mailto:").is_err());
        assert!(validate_external_url("mailto:user@example.com").is_ok());
    }

    #[test]
    fn update_install_rejects_unstaged_paths_and_download_requires_https_and_hash() {
        let mut h = host();
        let dir = std::env::temp_dir().join(format!("rendrix-update-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let arbitrary = dir.join("not-staged.bin");
        std::fs::write(&arbitrary, b"arbitrary").unwrap();
        let err = h.update_install(arbitrary.to_str().unwrap()).unwrap_err();
        assert!(err.contains("unstaged"), "{err}");
        assert!(arbitrary.exists(), "unstaged file must not be removed or moved");

        // Non-loopback http:// and missing SHA-256 must be rejected before starting a download.
        h.start_update_download(1, "http://example.com/app.exe".into(), "a".repeat(64));
        let r1 = h.poll_fetches();
        assert!(String::from_utf8_lossy(&r1[0].body).contains("https://"));

        h.start_update_download(2, "https://example.com/app.exe".into(), String::new());
        let r2 = h.poll_fetches();
        assert!(String::from_utf8_lossy(&r2[0].body).contains("SHA-256"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cookie_jar_respects_secure_flag_and_isolates_doc_cookies() {
        let mut h = host();
        h.apply_cookies("example.com", &["plain=1".into(), "secret=2; Secure".into()]);
        let jar = h.cookie_jar.get("example.com").unwrap();
        assert!(!jar.get("plain").unwrap().secure);
        assert!(jar.get("secret").unwrap().secure);
        // External `http://app/` must not collide with `document.cookie`.
        h.apply_cookies("app", &["ext=1".into()]);
        assert_eq!(h.call("cookie_get", &[]), Ok(Val::Str(String::new())));
        h.call("cookie_set", &[str_val("doc=2")]).unwrap();
        assert_eq!(h.call("cookie_get", &[]), Ok(Val::Str("doc=2".into())));
        assert!(!h.cookie_jar.get("app").unwrap().contains_key("doc"));
    }

    #[test]
    fn websocket_echo_over_loopback() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            loop {
                match ws.read() {
                    Ok(tungstenite::Message::Text(t)) => {
                        if ws.send(tungstenite::Message::Text(t)).is_err() {
                            break;
                        }
                    }
                    Ok(tungstenite::Message::Close(_)) => break,
                    Err(_) => break,
                    _ => {}
                }
            }
        });
        let mut h = host();
        // Localhost works without the network permission (loopback test exception).
        h.permissions.network = false;
        h.call("ws_connect", &[Val::Num(1.0), Val::Str(format!("ws://127.0.0.1:{port}/")), Val::List(vec![])]).unwrap();
        let mut seen_open = false;
        let mut seen_echo = false;
        for _ in 0..500 {
            for r in h.poll_fetches() {
                match r.status_text.as_str() {
                    TAG_WS_OPEN => {
                        seen_open = true;
                        h.call("ws_send", &[Val::Num(1.0), Val::Str(crate::host::base64_encode(b"hello")), Val::Bool(true)]).unwrap();
                    }                    TAG_WS_MESSAGE => {
                        assert_eq!((r.status, String::from_utf8(r.body.clone()).unwrap()), (1, "hello".to_string()));
                        seen_echo = true;
                        h.call("ws_close", &[Val::Num(1.0), Val::Num(1000.0), Val::Str(String::new())]).unwrap();
                    }
                    TAG_WS_CLOSE => {
                        assert!(seen_echo);
                        return;
                    }
                    other => panic!("unexpected event {other}: {}", String::from_utf8_lossy(&r.body)),
                }
            }
            if seen_open && !seen_echo {
                std::thread::sleep(std::time::Duration::from_millis(2));
            } else if !seen_open {
                std::thread::sleep(std::time::Duration::from_millis(2));
            } else {
                // Close handshake needs a worker turn (~50 ms read cadence).
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        panic!("websocket echo did not complete (open={seen_open}, echo={seen_echo})");
    }

    #[test]
    fn a11y_tree_has_roles_names_and_focus() {
        let h = host();
        {
            let mut e = h.engine.borrow_mut();
            e.set_time(1.0);
            e.ensure_layout();
        }
        let update = a11y::build_tree(&h);
        assert!(update.tree.is_some());
        let roles: Vec<String> = update.nodes.iter().map(|(_, n)| format!("{:?}", n.role())).collect();
        assert!(roles.contains(&"Window".to_string()), "{roles:?}");
        assert!(roles.contains(&"TextRun".to_string()), "{roles:?}");
        let json: serde_json::Value = serde_json::from_str(&a11y::snapshot_json(&h)).unwrap();
        assert!(json.as_array().unwrap().iter().any(|n| n["role"] == "Window"));
        // Focus lands on the window root when nothing is focused.
        assert_eq!(update.focus.0, 0);
    }
}
