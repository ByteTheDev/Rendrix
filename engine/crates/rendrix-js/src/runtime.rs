//! The JavaScript runtime: prelude installation, module loading, and the task/event loop glue.

use crate::desktop::DesktopEvent;

/// How often an idle window looks for OS shell events while a shortcut, tray icon or
/// notification is live.
const DESKTOP_POLL_MS: f64 = 100.0;

use crate::engine_trait::{JsEngine, JsError, Val};
use crate::host::{base64_encode, DomHost, Permissions, WindowCommand};
#[cfg(not(target_arch = "wasm32"))]
use crate::quickjs::QuickJsEngine;
use crate::sourcemap::{remap_stack, SourceMap};
use rendrix_core::Engine;
use rendrix_dom::NodeId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
#[path = "worker.rs"]
mod worker;
#[cfg(target_arch = "wasm32")]
#[path = "worker_stub.rs"]
mod worker;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "worker_stub.rs"]
pub mod worker_stub;
pub use worker::{WorkerEvent, WorkerRegistry, WORKER_MAX_PER_TICK};
#[cfg(target_arch = "wasm32")]
pub use worker::WorkerBackend;

const EVENTS_JS: &str = include_str!("prelude/events.js");
const DOM_JS: &str = include_str!("prelude/dom.js");
const WEB_JS: &str = include_str!("prelude/web.js");
const PLATFORM_JS: &str = include_str!("prelude/platform.js");
#[cfg(not(target_arch = "wasm32"))]
const NATIVE_JS: &str = include_str!("prelude/native.js");
#[cfg(target_arch = "wasm32")]
const NATIVE_JS: &str = "";
const JSX_RUNTIME_JS: &str = include_str!("prelude/jsx-runtime.js");
/// CLDR subset behind `Intl` and the locale-aware `toLocale*`/`localeCompare` hooks. The web target
/// runs this prelude inside a Web Worker, where the host already has a complete `Intl`, so the data
/// and formatter are left out of wasm builds rather than shipping a dataset they would not use.
#[cfg(not(target_arch = "wasm32"))]
const LOCALE_DATA_JS: &str = include_str!("prelude/locale-data.js");
#[cfg(target_arch = "wasm32")]
const LOCALE_DATA_JS: &str = "";
#[cfg(not(target_arch = "wasm32"))]
const INTL_JS: &str = include_str!("prelude/intl.js");
#[cfg(target_arch = "wasm32")]
const INTL_JS: &str = "";

/// `navigator.gpu` and `rendrix.gfx`; browsers keep their own.
#[cfg(not(target_arch = "wasm32"))]
const GPU_BOOT_JS: &str = include_str!("prelude/gpu-boot.js");
#[cfg(target_arch = "wasm32")]
const GPU_BOOT_JS: &str = "";

/// What the platform layer should do next.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TickInfo {
    /// `requestAnimationFrame` callbacks are waiting for the next frame.
    pub wants_frame: bool,
    /// Milliseconds (runtime clock) when the next timer is due.
    pub next_timer_ms: Option<f64>,
    /// A fetch is in flight (poll again soon).
    pub pending_io: bool,
}

pub struct JsRuntime {
    pub engine: Rc<RefCell<Engine>>,
    pub host: Rc<RefCell<DomHost>>,
    js: Box<dyn JsEngine>,
    /// Uncaught errors and diagnostics collected since the last `take_errors`.
    errors: Vec<String>,
    /// Wall-clock budget armed around every task (script eval, timer, rAF callback, microtask
    /// drain). Expiry preempts the script via the engine interrupt handler (L4 runaway guard).
    task_budget: Duration,
    /// Bundler-emitted source maps by module key, for remapping error stacks to original sources.
    maps: HashMap<String, SourceMap>,
    /// Dedicated workers (A4): per-worker threads + the event channel into the frame pump.
    workers: WorkerRegistry,
}

/// Default per-task execution budget: generous enough to never trip on legitimate work, tight
/// enough to keep a runaway script from hanging the frame loop.
pub const DEFAULT_TASK_BUDGET: Duration = Duration::from_secs(5);

impl JsRuntime {
    /// Native runtime on the bundled QuickJS engine.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions) -> Result<JsRuntime, JsError> {
        Self::build(engine, app_name, permissions, true)
    }

    /// A runtime with no durable storage and no data-directory side effects (tests and benchmarks).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn in_memory(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions) -> Result<JsRuntime, JsError> {
        Self::build(engine, app_name, permissions, false)
    }

    /// QuickJS is native-only: the web target supplies its own engine through [`JsRuntime::new_with_engine`].
    #[cfg(not(target_arch = "wasm32"))]
    fn build(engine: Rc<RefCell<Engine>>, app_name: &str, permissions: Permissions, durable: bool) -> Result<JsRuntime, JsError> {
        Self::new_with_engine_durable(engine, app_name, permissions, durable, |host| Ok(Box::new(QuickJsEngine::new(host)?) as Box<dyn JsEngine>))
    }

    /// Runtime on any [`JsEngine`]: `make_engine` receives the host the engine must route
    /// `__native(op, ...args)` calls to (the browser backend uses this on the web target).
    pub fn new_with_engine(
        engine: Rc<RefCell<Engine>>,
        app_name: &str,
        permissions: Permissions,
        make_engine: impl FnOnce(Rc<RefCell<DomHost>>) -> Result<Box<dyn JsEngine>, JsError>,
    ) -> Result<JsRuntime, JsError> {
        Self::new_with_engine_durable(engine, app_name, permissions, true, make_engine)
    }

    fn new_with_engine_durable(
        engine: Rc<RefCell<Engine>>,
        app_name: &str,
        permissions: Permissions,
        durable: bool,
        make_engine: impl FnOnce(Rc<RefCell<DomHost>>) -> Result<Box<dyn JsEngine>, JsError>,
    ) -> Result<JsRuntime, JsError> {
        let task_budget = permissions
            .max_execution_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_TASK_BUDGET);
        let mem_limit = permissions.max_memory_mb.map(|mb| mb.saturating_mul(1024 * 1024));
        let host = Rc::new(RefCell::new(DomHost::build(engine.clone(), app_name, permissions, durable)));
        let mut js: Box<dyn JsEngine> = make_engine(host.clone())?;
        if let Some(limit) = mem_limit {
            js.set_memory_limit(limit);
        }
        let prelude = format!("(function(global){{'use strict';\nconst N = global.__native;\ndelete global.__native;\n{EVENTS_JS}\n{DOM_JS}\n{WEB_JS}\n{PLATFORM_JS}\n{NATIVE_JS}\n{LOCALE_DATA_JS}\n{INTL_JS}\n{GPU_BOOT_JS}\n}})(globalThis);");
        js.eval_script("rendrix:prelude", &prelude)?;
        js.add_module("rendrix", "export default globalThis.rendrix; export const { version, quit, window, fs, clipboard, store, dialog, shell, update, globalShortcut, tray, sys, env, process, ipc, app, db, kv, preferences, credentials, net, http, ws, mobile, security, permissions, runtime, features, gfx } = globalThis.rendrix;".to_string());
        js.add_module("rendrix/jsx-runtime", JSX_RUNTIME_JS.to_string());
        js.add_module("rendrix/jsx-dev-runtime", JSX_RUNTIME_JS.to_string());
        Ok(JsRuntime { engine, host, js, errors: Vec::new(), task_budget, maps: HashMap::new(), workers: WorkerRegistry::new() })
    }

    /// Register a bundler-emitted source map for the module under `name`, so error stacks that
    /// reference the compiled file remap to the original source. Invalid maps are ignored —
    /// remapping must never break error reporting.
    pub fn add_source_map(&mut self, name: &str, json: &str) {
        if let Ok(map) = SourceMap::parse(json) {
            self.maps.insert(name.to_string(), map);
        }
    }

    /// Remap an error's stack frames through the registered bundle source maps.
    fn remap_error(&self, mut e: JsError) -> JsError {
        if let Some(stack) = e.stack.take() {
            e.stack = Some(remap_stack(&self.maps, &stack));
        }
        e
    }

    /// Override the per-task execution budget (primarily for tests; the default is generous).
    pub fn set_task_budget(&mut self, budget: Duration) {
        self.task_budget = budget;
    }

    /// Arm the runaway-script deadline for the task about to execute.
    fn arm_budget(&mut self) {
        let budget = self.task_budget;
        self.js.set_execution_deadline(Some(budget));
    }

    /// Clear the runaway-script deadline once the task (including its microtask drain) is done.
    fn disarm_budget(&mut self) {
        self.js.clear_execution_deadline();
    }

    #[cfg(feature = "native-modules")]
    pub fn native_diagnostics(&self) -> Vec<serde_json::Value> { self.js.native_diagnostics() }

    pub fn engine_name(&self) -> &'static str {
        self.js.name()
    }

    pub fn memory_stats_json(&self) -> String {
        self.js.memory_stats_json()
    }

    pub fn set_memory_limit(&mut self, bytes: usize) {
        self.js.set_memory_limit(bytes);
    }

    pub fn add_module(&mut self, name: &str, source: String) {
        self.js.add_module(name, source);
    }

    pub fn memory_usage(&self) -> usize {
        self.js.memory_usage()
    }

    pub fn collect_garbage(&mut self) {
        self.js.collect_garbage();
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    fn record(&mut self, context: &str, e: JsError) {
        let e = self.remap_error(e);
        let text = format!("{context}: {e}");
        self.host.borrow_mut().call_console("error", &text);
        self.errors.push(text);
    }

    /// After every task: drain microtasks, deliver mutation records, report unhandled rejections.
    fn finish_task(&mut self) {
        if let Err(e) = self.js.run_jobs() {
            self.record("microtask", e);
        }
        if let Err(e) = self.js.call_global("__rendrix_afterTask", vec![]) {
            self.record("afterTask", e);
        }
        if let Err(e) = self.js.run_jobs() {
            self.record("microtask", e);
        }
        for r in self.js.take_rejections() {
            if let Err(e) = self.js.call_global("__rendrix_unhandledRejection", vec![Val::Str(r.clone())]) {
                self.record("unhandledrejection", e);
            }
            let _ = self.js.run_jobs();
        }
        self.disarm_budget();
    }

    /// Run a classic script.
    pub fn run_script(&mut self, name: &str, source: &str) -> Result<(), JsError> {
        self.arm_budget();
        let r = self.js.eval_script(name, source);
        self.finish_task();
        r.map_err(|e| self.remap_error(e))
    }

    /// Evaluate an ES module (and its imports) registered under `name`.
    pub fn run_module(&mut self, name: &str) -> Result<(), JsError> {
        self.arm_budget();
        let r = self.js.eval_module(name);
        self.finish_task();
        r.map_err(|e| self.remap_error(e))
    }

    /// Fire DOMContentLoaded / load once all startup scripts have run.
    pub fn boot(&mut self) {
        self.arm_budget();
        if let Err(e) = self.js.call_global("__rendrix_boot", vec![]) {
            self.record("boot", e);
        }
        self.finish_task();
    }

    fn call(&mut self, func: &str, args: Vec<Val>) -> Val {
        self.arm_budget();
        match self.js.call_global(func, args) {
            Ok(v) => v,
            Err(e) => {
                self.record(func, e);
                Val::Undefined
            }
        }
    }

    /// Dispatch a trusted event. Returns `true` if no listener called `preventDefault`.
    pub fn dispatch(
        &mut self,
        event_type: &str,
        target: Option<NodeId>,
        init: &serde_json::Value,
    ) -> bool {
        let init_json = if init.is_null() {
            Val::Undefined
        } else {
            Val::Str(init.to_string())
        };
        let target = target.map(|t| Val::Num(t as f64)).unwrap_or(Val::Num(-1.0));
        let r = self.call(
            "__rendrix_dispatch",
            vec![Val::Str(event_type.to_string()), target, init_json],
        );
        self.finish_task();
        !matches!(r, Val::Bool(false))
    }

    /// Move focus (with blur/focus events). `None` clears focus.
    pub fn set_focus(&mut self, id: Option<NodeId>) {
        self.call(
            "__rendrix_focus",
            vec![id.map(|i| Val::Num(i as f64)).unwrap_or(Val::Null)],
        );
        self.finish_task();
    }

    /// Fire an `input` event on a control after the platform edited its value.
    pub fn fire_input(&mut self, id: NodeId, input_type: &str, data: Option<&str>) {
        self.call(
            "__rendrix_fireInput",
            vec![
                Val::Num(id as f64),
                Val::Str(input_type.into()),
                data.map(|d| Val::Str(d.into())).unwrap_or(Val::Null),
            ],
        );
        self.finish_task();
    }

    /// Fire a `change` event (e.g. when a text field loses focus after editing).
    pub fn fire_change(&mut self, id: NodeId) {
        self.dispatch("change", Some(id), &serde_json::json!({ "bubbles": true }));
    }

    /// Implicit form submission (Enter in a single-line field).
    pub fn submit_form(&mut self, id: NodeId) {
        self.call("__rendrix_submitForm", vec![Val::Num(id as f64)]);
        self.finish_task();
    }

    pub fn viewport_changed(&mut self) {
        self.call("__rendrix_viewportChanged", vec![]);
        self.finish_task();
    }

    /// Accessibility preferences changed: `MediaQueryList` objects fire `change`, without a
    /// `resize` (the layout did not move, only what it matches).
    pub fn media_prefs_changed(&mut self) {
        self.call("__rendrix_mediaPrefsChanged", vec![]);
        self.finish_task();
    }

    /// Run due timers and completed fetches. Call once per event-loop iteration.
    pub fn tick(&mut self) -> TickInfo {
        let (do_gc, new_limit) = {
            let mut h = self.host.borrow_mut();
            let gc = std::mem::take(&mut h.pending_gc);
            let lim = h.pending_memory_limit.take();
            (gc, lim)
        };
        if let Some(bytes) = new_limit {
            self.js.set_memory_limit(bytes);
        }
        if do_gc {
            self.js.collect_garbage();
        }
        self.host.borrow_mut().cached_memory_stats = self.js.memory_stats_json();
        let now = self.host.borrow().now_ms();
        let due = self.host.borrow_mut().take_due_timers(now);
        for id in due {
            self.call("__rendrix_timer", vec![Val::Num(id as f64)]);
            self.finish_task();
        }
        let done = self.host.borrow_mut().poll_fetches();
        for f in done {
            let mut flat = Vec::new();
            for (k, v) in &f.headers {
                flat.push(Val::Str(k.clone()));
                flat.push(Val::Str(v.clone()));
            }
            self.call(
                "__rendrix_fetchDone",
                vec![
                    Val::Num(f.id as f64),
                    Val::Num(f.status as f64),
                    Val::Str(f.status_text),
                    Val::List(flat),
                    Val::Str(base64_encode(&f.body)),
                    f.error.map(Val::Str).unwrap_or(Val::Undefined),
                ],
            );
            self.finish_task();
        }
        // Media elements: feed the sinks, then fire this frame's load/playback events.
        let media_events = self.host.borrow_mut().media_pump();
        for (node, event) in media_events {
            self.dispatch(event, Some(node), &serde_json::json!({}));
        }
        let events = self.host.borrow_mut().take_desktop_events();        for event in events {
            let (kind, id, detail) = match event {
                DesktopEvent::Notification { id, kind } => ("notification", id, kind.name().to_string()),
                DesktopEvent::Shortcut(name) => ("shortcut", 0, name),
                DesktopEvent::TrayClick => ("tray-click", 0, String::new()),
                DesktopEvent::TraySelect(item) => {
                    // `id` carries the state of a checkable item: 0 plain, 1 unchecked, 2 checked.
                    let state = self.host.borrow_mut().tray_item_checked(&item).map_or(0, |c| 1 + u32::from(c));
                    ("tray-select", state, item)
                }
                DesktopEvent::PermissionChanged => ("permission", 0, String::new()),
            };
            self.call("__rendrix_desktopEvent", vec![Val::Str(kind.into()), Val::Num(id as f64), Val::Str(detail)]);
            self.finish_task();
        }
        self.poll_gpu();
        self.tick_info()
    }

    /// Settle finished `mapAsync` and `onSubmittedWorkDone` promises.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_gpu(&mut self) {
        let done = {
            let host = self.host.borrow();
            let ctx = host.engine.borrow().gpu.clone();
            let done = host.gpu.borrow_mut().poll(ctx.as_ref());
            done
        };
        if !done.is_empty() {
            let flat = done.into_iter().flat_map(|(t, ok)| [Val::Num(t as f64), Val::Bool(ok)]).collect();
            self.call("__rendrix_gpuEvent", vec![Val::Str("done".into()), Val::List(flat)]);
            self.finish_task();
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn poll_gpu(&mut self) {}

    /// Draw this session with `ctx` from now on: accelerated canvases and `navigator.gpu` use it.
    /// When it replaces a lost device, script hears about everything that went with the old one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach_gpu(&mut self, ctx: rendrix_gfx::GpuContext) {
        let (replaced, lost) = {
            let mut e = self.engine.borrow_mut();
            let lost = e.canvases.attach_gpu(ctx.clone());
            let replaced = e.gpu.replace(ctx);
            if !lost.is_empty() || replaced.is_some() {
                e.doc.dirty.paint = true;
            }
            (replaced, lost)
        };
        let reason = replaced.map(|old| old.health.lost().unwrap_or_else(|| "the device was replaced".to_string()));
        if reason.is_some() {
            self.host.borrow().gpu.borrow_mut().reset();
            self.engine.borrow_mut().clear_effects();
        }
        let mut args = vec![Val::Str("attached".into()), Val::List(lost.into_iter().map(|n| Val::Num(n as f64)).collect())];
        args.extend(reason.map(Val::Str));
        self.call("__rendrix_gpuEvent", args);
        self.finish_task();
    }

    /// Put what the frame's scripts drew with WebGPU on the page.
    pub fn present_gpu(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.host.borrow().gpu.borrow_mut().present(&self.engine.borrow());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn gpu_busy(&self) -> bool {
        self.host.borrow().gpu.borrow().busy()
    }

    #[cfg(target_arch = "wasm32")]
    fn gpu_busy(&self) -> bool {
        false
    }

    pub fn tick_info(&self) -> TickInfo {
        let h = self.host.borrow();
        let mut next_timer_ms = h.next_timer_ms();
        if h.desktop_needs_poll() {
            let poll = h.now_ms() + DESKTOP_POLL_MS;
            next_timer_ms = Some(next_timer_ms.map_or(poll, |t| t.min(poll)));
        }
        TickInfo {
            wants_frame: h.raf_requested || !h.window_commands.is_empty() || !h.window_open_requests.is_empty() || !h.window_close_requests.is_empty(),
            next_timer_ms,
            pending_io: h.pending_fetches > 0 || !h.immediate_fetches.is_empty() || !h.ws_overflow.is_empty() || h.desktop_events_queued() || h.media.is_active() || self.gpu_busy(),
        }
    }

    // ------------------------------------------------------------------------------------
    // Dedicated workers (A4) pump glue. The `Worker` prelude class queues intents
    // (`create`/`post`/`terminate`) in a plain-JS outbox — no new host ops — drained here; worker
    // threads report back over an `mpsc` channel, delivered into script capped per frame.
    // ------------------------------------------------------------------------------------

    /// Snapshot of bundle modules workers resolve `new Worker(url)` against (wired from
    /// `Session::new`; in-flight workers keep the snapshot they were spawned with).
    pub fn set_worker_modules(&mut self, modules: HashMap<String, String>) {
        self.workers.set_modules(modules);
    }

    /// Whether workers may fetch `http(s)` URLs (mirrors the bundle `network` permission).
    pub fn set_worker_network(&mut self, allow: bool) {
        self.workers.set_network(allow);
    }

    /// Route worker lifecycle to the platform's own Workers (the web target passes the browser's).
    #[cfg(target_arch = "wasm32")]
    pub fn set_worker_backend(&mut self, backend: std::rc::Rc<dyn WorkerBackend>) {
        self.workers.set_backend(backend);
    }

    /// Pump worker threads once: drain the main→worker outbox, then deliver up to
    /// [`WORKER_MAX_PER_TICK`] worker→main events into script. Never blocks. Returns the
    /// delivered events so the frame driver can schedule a wake while more are queued.
    pub fn poll_workers(&mut self) -> Vec<WorkerEvent> {
        // 1. Main→worker intents queued by the `Worker` prelude class: [kind, id, a, b].
        self.arm_budget();
        let outbox: Vec<(String, u32, String, String)> =
            match self.js.call_global("__rendrix_workerTakeOutbox", vec![]) {
                Ok(Val::List(items)) => items
                    .into_iter()
                    .filter_map(|v| match v {
                        Val::List(f) => {
                            let mut it = f.into_iter();
                            let kind = it.next()?.as_str()?.to_string();
                            let id = it.next()?.as_f64()?;
                            let a = it
                                .next()
                                .and_then(|v| v.as_str().map(str::to_string))
                                .unwrap_or_default();
                            let b = it
                                .next()
                                .and_then(|v| v.as_str().map(str::to_string))
                                .unwrap_or_default();
                            (id >= 0.0).then(|| (kind, id as u32, a, b))
                        }
                        _ => None,
                    })
                    .collect(),
                Ok(_) => Vec::new(),
                Err(e) => {
                    self.record("workerOutbox", e);
                    Vec::new()
                }
            };
        self.finish_task();
        for (kind, id, a, b) in outbox {
            match kind.as_str() {
                "create" => self.workers.spawn(id, &a, &b),
                "post" => self.workers.post(id, &a),
                "terminate" => self.workers.terminate(id),
                _ => {}
            }
        }
        // 2. Worker→main events, capped per frame (the spill stays queued for the next frame).
        let (events, _) = self.workers.drain_capped(WORKER_MAX_PER_TICK);
        for ev in &events {
            self.deliver_worker_event(ev);
        }
        events
    }

    fn deliver_worker_event(&mut self, ev: &WorkerEvent) {
        match ev {
            WorkerEvent::Message { worker, json } => {
                self.arm_budget();
                if let Err(e) = self.js.call_global(
                    "__rendrix_workerDeliver",
                    vec![Val::Num(*worker as f64), Val::Str(json.clone())],
                ) {
                    self.record("workerMessage", e);
                }
                self.finish_task();
            }
            WorkerEvent::Error { worker, message } => {
                self.arm_budget();
                if let Err(e) = self.js.call_global(
                    "__rendrix_workerError",
                    vec![Val::Num(*worker as f64), Val::Str(message.clone())],
                ) {
                    self.record("workerError", e);
                }
                self.finish_task();
            }
            WorkerEvent::Closed { worker } => {
                self.arm_budget();
                if let Err(e) = self
                    .js
                    .call_global("__rendrix_workerClosed", vec![Val::Num(*worker as f64)])
                {
                    self.record("workerClosed", e);
                }
                self.finish_task();
                self.workers.note_closed(*worker);
            }
            WorkerEvent::Console {
                worker,
                level,
                text,
            } => {
                self.host
                    .borrow_mut()
                    .call_console(level, &format!("[worker {worker}] {text}"));
            }
        }
    }

    /// True when a capped drain left worker events queued (the frame driver should wake soon).
    pub fn worker_pending(&self) -> bool {
        self.workers.pending_delivery()
    }

    /// True when any worker slot is still alive (drives platform wake cadence while workers run).
    pub fn worker_alive(&self) -> bool {
        self.workers.alive()
    }

    /// Prompt exit of every worker, waiting only a bounded budget (never deadlocks shutdown).
    pub fn shutdown_workers(&mut self) {
        self.workers.shutdown();
    }

    /// Run `requestAnimationFrame` callbacks for this frame (timestamp in ms).
    pub fn run_animation_frame(&mut self, timestamp_ms: f64) {
        self.host.borrow_mut().raf_requested = false;
        let more = self.call("__rendrix_raf", vec![Val::Num(timestamp_ms)]);
        if matches!(more, Val::Bool(true)) {
            self.host.borrow_mut().raf_requested = true;
        }
        self.finish_task();
    }

    /// Notify Resize/IntersectionObservers after layout (runs inside the frame, after `Engine::update`).
    /// A single JS entry point (`checkObservers`) fans out to both observer kinds so an
    /// idle frame costs one cheap call that early-returns when no observers exist.
    pub fn after_layout(&mut self) {
        self.call("__rendrix_checkObservers", vec![]);
        self.finish_task();
    }

    pub fn take_window_commands(&mut self) -> Vec<WindowCommand> {
        std::mem::take(&mut self.host.borrow_mut().window_commands)
    }

    pub fn quit_requested(&self) -> bool {
        self.host.borrow().quit_requested
    }

    /// Evaluate an expression and return its value (primitives and arrays of them), for tests and diagnostics.
    pub fn eval(&mut self, expr: &str) -> Result<Val, JsError> {
        self.arm_budget();
        let src = format!("globalThis.__rendrix_eval_get = function(){{ return ({expr}); }};");
        let r = self
            .js
            .eval_script("eval", &src)
            .and_then(|_| self.js.call_global("__rendrix_eval_get", vec![]));
        self.finish_task();
        r.map_err(|e| self.remap_error(e))
    }
}

impl DomHost {
    pub fn call_console(&mut self, level: &str, msg: &str) {
        use crate::engine_trait::Host;
        let _ = self.call("console", &[Val::Str(level.into()), Val::Str(msg.into())]);
    }
}
