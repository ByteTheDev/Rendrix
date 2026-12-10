//! Browser-backed dedicated Workers.
//!
//! The native registry runs one QuickJS context per OS thread; the web target has neither, so a
//! worker here is the browser's own `Worker` running the bundle module as an ordinary script. The
//! registry still owns every rule — module resolution, liveness, the 16-events-per-frame cap and
//! the order script sees them — and calls this backend only to start, write to and stop one.
//!
//! Messages cross as the prelude's own codec (JSON + tagged binary, `__wEncode`/`__wDecode` in
//! `prelude/web.js`), so `postMessage` keeps `structuredClone` semantics in both directions: what
//! the worker posts is encoded here before it enters the frame pump, and what script posts is
//! decoded here before it reaches the browser worker.

use rendrix_js::runtime::{WorkerBackend, WorkerEvent};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

struct Entry {
    worker: web_sys::Worker,
    /// Where the worker's events go; kept so `terminate` can report `Closed` itself (the browser
    /// fires no event for it).
    events: Sender<WorkerEvent>,
    /// Kept alive as long as the worker; dropped in [`BrowserWorkers::terminate`], never from
    /// inside a callback.
    listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
}

#[derive(Default)]
pub struct BrowserWorkers {
    workers: RefCell<HashMap<u32, Entry>>,
}

impl BrowserWorkers {
    pub fn new() -> std::rc::Rc<BrowserWorkers> {
        std::rc::Rc::new(BrowserWorkers::default())
    }

    fn forget(&self, id: u32) {
        if let Some(entry) = self.workers.borrow_mut().remove(&id) {
            entry.worker.set_onmessage(None);
            entry.worker.set_onerror(None);
        }
    }
}

impl WorkerBackend for BrowserWorkers {
    fn spawn(&self, id: u32, key: &str, _source: &str, kind: &str, modules: &HashMap<String, String>, events: Sender<WorkerEvent>) {
        let fail = |message: String| {
            let _ = events.send(WorkerEvent::Error { worker: id, message });
            let _ = events.send(WorkerEvent::Closed { worker: id });
        };
        let worker = match create_worker(key, kind, modules) {
            Ok(w) => w,
            Err(e) => return fail(e),
        };
        let message = {
            let events = events.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                let value = e.dyn_into::<web_sys::MessageEvent>().map(|m| m.data()).unwrap_or(JsValue::UNDEFINED);
                let json = match encode(&value) {
                    Ok(json) => json,
                    Err(message) => {
                        let _ = events.send(WorkerEvent::Error { worker: id, message });
                        return;
                    }
                };
                let _ = events.send(WorkerEvent::Message { worker: id, json });
            })
        };
        let error = {
            let events = events.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                let message = js_sys::Reflect::get(&e, &JsValue::from_str("message")).ok().and_then(|m| m.as_string()).unwrap_or_else(|| "worker error".to_string());
                let _ = events.send(WorkerEvent::Error { worker: id, message });
            })
        };
        worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(error.as_ref().unchecked_ref()));
        self.workers.borrow_mut().insert(id, Entry { worker, events, listeners: vec![message, error] });
    }

    fn post(&self, id: u32, json: &str) {
        let workers = self.workers.borrow();
        let Some(entry) = workers.get(&id) else { return };
        if let Ok(value) = decode(json) {
            let _ = entry.worker.post_message(&value);
        }
    }

    fn terminate(&self, id: u32) {
        let Some((worker, events)) = self.workers.borrow().get(&id).map(|e| (e.worker.clone(), e.events.clone())) else { return };
        worker.terminate();
        self.forget(id);
        let _ = events.send(WorkerEvent::Closed { worker: id });
    }
}

/// Ask the page glue for a browser `Worker` running module `key`. The glue owns the real
/// `Worker`/`Blob`/`URL` constructors (the app's prelude replaces the engine realm's globals).
fn create_worker(key: &str, kind: &str, modules: &HashMap<String, String>) -> Result<web_sys::Worker, String> {
    let factory = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("__rendrixEngineWorker"))
        .ok()
        .filter(|f| f.is_function())
        .ok_or_else(|| "this page cannot start Workers: update rendrix-web.js alongside the engine".to_string())?;
    let factory: js_sys::Function = factory.unchecked_into();
    let modules_json = serde_json::to_string(modules).map_err(|e| e.to_string())?;
    factory.call3(&JsValue::UNDEFINED, &JsValue::from_str(key), &JsValue::from_str(kind), &JsValue::from_str(&modules_json)).map(|w| w.unchecked_into()).map_err(|e| js_message(&e))
}

fn encode(value: &JsValue) -> Result<String, String> {
    let f = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("__wEncode")).map_err(|_| "worker message codec is unavailable".to_string())?;
    if !f.is_function() {
        return Err("worker message codec is unavailable".to_string());
    }
    let f: js_sys::Function = f.unchecked_into();
    f.call1(&JsValue::UNDEFINED, value).ok().and_then(|v| v.as_string()).ok_or_else(|| "The object could not be cloned.".to_string())
}

fn decode(json: &str) -> Result<JsValue, String> {
    let f = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("__wDecode")).map_err(|_| "worker message codec is unavailable".to_string())?;
    let f: js_sys::Function = f.unchecked_into();
    f.call1(&JsValue::UNDEFINED, &JsValue::from_str(json)).map_err(|e| js_message(&e))
}

fn js_message(e: &JsValue) -> String {
    js_sys::Reflect::get(e, &JsValue::from_str("message")).ok().and_then(|m| m.as_string()).unwrap_or_else(|| format!("{e:?}"))
}
