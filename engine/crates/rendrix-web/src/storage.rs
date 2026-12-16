//! `localStorage`/`sessionStorage` for the web target.
//!
//! The engine runs in a Web Worker, and the Web Storage API does not exist in workers at all —
//! only the page can touch `localStorage`. Script storage reads are synchronous, so the host keeps
//! both areas in memory and this module bridges them: the page hands over a snapshot with the boot
//! message (see [`WebStorage::new`]), and every write the app makes is queued here, reported in the
//! frame JSON, and applied to the browser's real `Storage` by the page.

use rendrix_js::StorageBackend;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

/// One queued write as the frame report carries it: `[area, key, value]`. A null `key` clears the
/// whole area; a null `value` removes one key.
pub type StorageWrite = (String, Option<String>, Option<String>);

pub struct WebStorage {
    snapshot: Value,
    writes: Rc<RefCell<Vec<StorageWrite>>>,
}

impl WebStorage {
    /// `snapshot` is `{ "local": { key: value, … }, "session": { … } }`, what the page read from
    /// the browser at mount. A missing area (blocked storage, sandboxed iframe) starts empty.
    pub fn new(snapshot: Value) -> WebStorage {
        WebStorage { snapshot, writes: Rc::new(RefCell::new(Vec::new())) }
    }

    /// The writes not yet handed to the page. Drained by [`crate::WebApp::frame`].
    pub fn writes(&self) -> Rc<RefCell<Vec<StorageWrite>>> {
        self.writes.clone()
    }

    fn queue(&self, write: StorageWrite) {
        self.writes.borrow_mut().push(write);
    }
}

impl StorageBackend for WebStorage {
    fn load(&self, area: &str) -> Vec<(String, String)> {
        self.snapshot
            .get(area)
            .and_then(Value::as_object)
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default()
    }
    fn set(&self, area: &str, key: &str, value: &str) {
        self.queue((area.to_string(), Some(key.to_string()), Some(value.to_string())));
    }
    fn remove(&self, area: &str, key: &str) {
        self.queue((area.to_string(), Some(key.to_string()), None));
    }
    fn clear(&self, area: &str) {
        self.queue((area.to_string(), None, None));
    }
}

/// The pending writes as the frame report's `storage` array, oldest first.
pub fn take_report(writes: &Rc<RefCell<Vec<StorageWrite>>>) -> Value {
    let drained: Vec<StorageWrite> = std::mem::take(&mut *writes.borrow_mut());
    Value::Array(drained.into_iter().map(|(a, k, v)| Value::Array(vec![Value::String(a), k.map(Value::String).unwrap_or(Value::Null), v.map(Value::String).unwrap_or(Value::Null)])).collect())
}

