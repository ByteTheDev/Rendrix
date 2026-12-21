//! Dedicated Workers on targets without OS threads (wasm32): the browser's own `Worker`s.
//!
//! The message pump is the native one — the `Worker` prelude class queues intents in a plain-JS
//! outbox that `JsRuntime::poll_workers` drains into this registry, and worker→main events come
//! back out of [`WorkerRegistry::drain_capped`] capped at [`WORKER_MAX_PER_TICK`] per frame — so
//! script sees the same ordering and the same per-frame budget. What changes is who runs the
//! worker script: a [`WorkerBackend`], which `rendrix-web` implements over the browser's
//! `Worker`. The payload codec is the prelude's own (JSON + tagged binary, see `prelude/web.js`),
//! so `postMessage` keeps `structuredClone` semantics across the boundary.

use crate::engine_trait::resolve_module;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};

pub const WORKER_MAX_PER_TICK: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum WorkerEvent {
    Message { worker: u32, json: String },
    Error { worker: u32, message: String },
    Console { worker: u32, level: String, text: String },
    Closed { worker: u32 },
}

impl WorkerEvent {
    pub fn worker(&self) -> u32 {
        match self {
            WorkerEvent::Message { worker, .. } | WorkerEvent::Error { worker, .. } | WorkerEvent::Console { worker, .. } | WorkerEvent::Closed { worker } => *worker,
        }
    }
}

/// The platform's own Workers (see [`WorkerRegistry::set_backend`]).
///
/// The registry owns every rule — which module a spec names, when a worker is alive, the per-frame
/// cap — so a backend only starts, writes to and stops the worker it is handed, and reports what
/// the worker sends on `events`.
pub trait WorkerBackend {
    /// Start worker `id` running module `key` (`source` is that module's text; `modules` is the
    /// whole bundle map, for resolving the worker's own imports). `kind` is `"classic"` or
    /// `"module"`. Report `message`/`error`/`closed` events on `events`; never block.
    fn spawn(&self, id: u32, key: &str, source: &str, kind: &str, modules: &HashMap<String, String>, events: Sender<WorkerEvent>);
    /// Deliver one already-encoded message (see the prelude's codec) to a live worker.
    fn post(&self, id: u32, json: &str);
    /// Stop a worker. The backend reports `Closed` for it, as the native thread does.
    fn terminate(&self, id: u32);
}

pub struct WorkerRegistry {
    queue: VecDeque<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
    tx: Sender<WorkerEvent>,
    backend: Option<std::rc::Rc<dyn WorkerBackend>>,
    modules: HashMap<String, String>,
    network: bool,
    /// Workers started and not yet reported closed (the platform's liveness, not the queue's).
    live: BTreeSet<u32>,
}

impl Default for WorkerRegistry {
    fn default() -> Self {
        let (tx, rx) = channel();
        WorkerRegistry { queue: VecDeque::new(), rx, tx, backend: None, modules: HashMap::new(), network: false, live: BTreeSet::new() }
    }
}

impl WorkerRegistry {
    pub fn new() -> WorkerRegistry {
        WorkerRegistry::default()
    }

    /// Route worker lifecycle to the platform. Without a backend a spawn fails loudly, which is
    /// what a target with neither threads nor browser Workers should do.
    pub fn set_backend(&mut self, backend: std::rc::Rc<dyn WorkerBackend>) {
        self.shutdown();
        self.backend = Some(backend);
    }

    pub fn set_modules(&mut self, modules: HashMap<String, String>) {
        self.modules = modules;
    }

    pub fn set_network(&mut self, allow: bool) {
        self.network = allow;
    }

    /// Bundle module the `new Worker(url)` spec names, if the bundle has it.
    fn resolve(&self, url: &str) -> Option<(String, String)> {
        let mut spec = url.trim().to_string();
        if let Some(rest) = spec.strip_prefix("rendrix://app/") {
            spec = rest.to_string();
        }
        spec = spec.split(['?', '#']).next().unwrap_or("").to_string();
        spec = spec.trim_start_matches('/').to_string();
        if spec.is_empty() {
            return None;
        }
        let key = resolve_module(&self.modules, "", &spec)?;
        let source = self.modules.get(&key)?.clone();
        Some((key, source))
    }

    pub fn spawn(&mut self, id: u32, url: &str, kind: &str) {
        let fail = |queue: &mut VecDeque<WorkerEvent>, message: String| {
            queue.push_back(WorkerEvent::Error { worker: id, message });
            queue.push_back(WorkerEvent::Closed { worker: id });
        };
        let Some(backend) = self.backend.clone() else {
            fail(&mut self.queue, "Workers are not supported on this target: no Worker backend is installed".into());
            return;
        };
        let Some((key, source)) = self.resolve(url) else {
            fail(&mut self.queue, format!("Worker module not found for '{url}' (bundle-relative path, e.g. new Worker('worker.js'))"));
            return;
        };
        let kind = if kind == "module" { "module" } else { "classic" };
        backend.spawn(id, &key, &source, kind, &self.modules, self.tx.clone());
        self.live.insert(id);
    }

    pub fn post(&mut self, id: u32, json: &str) {
        if let Some(backend) = &self.backend {
            if self.live.contains(&id) {
                backend.post(id, json);
            }
        }
    }

    pub fn terminate(&mut self, id: u32) {
        if let Some(backend) = &self.backend {
            if self.live.remove(&id) {
                backend.terminate(id);
            }
        }
    }

    /// Note a delivered `Closed` event so the id can be reused and no longer counts as alive.
    pub fn note_closed(&mut self, id: u32) {
        self.live.remove(&id);
    }

    /// Drain worker events, at most `cap` (the rest stays queued). Returns the events plus whether
    /// anything was left over.
    pub fn drain_capped(&mut self, cap: usize) -> (Vec<WorkerEvent>, bool) {
        while let Ok(ev) = self.rx.try_recv() {
            self.queue.push_back(ev);
        }
        let n = cap.min(self.queue.len());
        let out: Vec<WorkerEvent> = self.queue.drain(..n).collect();
        (out, !self.queue.is_empty())
    }

    pub fn pending_delivery(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn alive(&self) -> bool {
        !self.live.is_empty()
    }

    /// Stop every live worker. The browser tears its own workers down with the realm, so this
    /// only has to ask.
    pub fn shutdown(&mut self) {
        let live: Vec<u32> = self.live.iter().copied().collect();
        for id in live {
            self.terminate(id);
        }
        self.live.clear();
        self.queue.clear();
        (self.tx, self.rx) = channel();
    }
}

impl Drop for WorkerRegistry {
    fn drop(&mut self) {
        if !self.live.is_empty() {
            self.shutdown();
        }
    }
}
