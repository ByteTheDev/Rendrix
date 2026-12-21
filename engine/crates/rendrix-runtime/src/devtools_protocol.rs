//! Attachable CDP-subset devtools protocol over localhost HTTP + WebSocket.
//!
//! Zero cost when disabled: no thread is spawned and no socket is bound unless `--devtools-port`
//! is passed. When enabled, the server binds strictly to `127.0.0.1:<port>` (pass `0` for an
//! ephemeral port), serves CDP discovery metadata at `/json/version` and `/json/list`, and
//! accepts WebSocket connections at `/devtools/page/1` (plus `/devtools/browser` and `/`).
//!
//! Security posture:
//! - Loopback bind only (`127.0.0.1`).
//! - `Host` header must name a loopback host (`127.0.0.1`, `localhost`, `[::1]`) to prevent DNS
//!   rebinding.
//! - On WebSocket upgrade, if an `Origin` header is present it must be loopback, `devtools://`,
//!   or `rendrix://`; non-loopback browser origins are rejected with `403 Forbidden`.
//! - Bounded concurrent clients, HTTP header size, and WebSocket message size.
//!
//! Zero new runtime dependencies: uses `std::net`, `serde_json`, and the existing
//! `rendrix_js::host::{base64_encode, sha1_digest}` helpers.

use crate::devtools;
use crate::hot_reload;
use crate::inspector;
use crate::session::{KeyInput, Mods, Session};
use image::ImageEncoder;
use rendrix_dom::{NodeId, NodeKind};
use rendrix_js::host::{base64_encode, sha1_digest};
use rendrix_js::Val;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const PROTOCOL_VERSION: &str = "1.3";
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_CLIENTS: usize = 8;
const MAX_HTTP_HEADERS: usize = 16 * 1024;
const MAX_WS_MESSAGE: usize = 4 * 1024 * 1024;
const MAX_TREE_NODES: usize = 2000;

/// CSS properties surfaced by `CSS.getComputedStyleForNode` (non-empty values only).
const COMPUTED_PROPS: &[&str] = &[
    "display",
    "position",
    "float",
    "clear",
    "writing-mode",
    "z-index",
    "opacity",
    "visibility",
    "overflow",
    "overflow-x",
    "overflow-y",
    "box-sizing",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "top",
    "right",
    "bottom",
    "left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border",
    "border-width",
    "border-style",
    "border-color",
    "border-radius",
    "outline",
    "color",
    "color-scheme",
    "background-color",
    "background-image",
    "font",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "line-height",
    "letter-spacing",
    "text-align",
    "text-decoration",
    "text-transform",
    "text-overflow",
    "text-shadow",
    "white-space",
    "flex-direction",
    "flex-wrap",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "justify-content",
    "align-items",
    "align-self",
    "gap",
    "grid-template-columns",
    "grid-template-rows",
    "transform",
    "transform-origin",
    "filter",
    "backdrop-filter",
    "clip-path",
    "mask-image",
    "box-shadow",
    "cursor",
    "pointer-events",
    "user-select",
    "object-fit",
];

enum ServerEvent {
    Connected { id: u64, tx: Sender<WsOut> },
    Disconnected { id: u64 },
    Message { id: u64, text: String },
}

enum WsOut {
    Text(String),
    Pong(Vec<u8>),
    Close,
}

struct ClientState {
    tx: Sender<WsOut>,
    runtime_enabled: bool,
    log_enabled: bool,
    dom_enabled: bool,
    css_enabled: bool,
    page_enabled: bool,
    overlay_enabled: bool,
    last_console_seq: u64,
    last_doc_version: u64,
}

struct Shared {
    port: u16,
    app_name: String,
    app_title: String,
    shutdown: AtomicBool,
    active_clients: AtomicUsize,
    next_client_id: AtomicU64,
    events: Sender<ServerEvent>,
}

/// Result returned by [`DevtoolsServer::poll`].
#[derive(Debug, Default, Clone, Copy)]
pub struct PollOutcome {
    /// True when at least one protocol command ran (callers should schedule a repaint).
    pub handled: bool,
    /// True when a client invoked `Rendrix.close`.
    pub close_requested: bool,
}

/// Localhost CDP-subset HTTP + WebSocket server.
pub struct DevtoolsServer {
    addr: SocketAddr,
    shared: Arc<Shared>,
    rx: Receiver<ServerEvent>,
    clients: HashMap<u64, ClientState>,
    listener_thread: Option<JoinHandle<()>>,
    devtools_overlay: Option<devtools::Devtools>,
}

impl DevtoolsServer {
    /// Bind `127.0.0.1:<port>` (use `0` for an ephemeral OS port) and start accepting clients.
    pub fn start(port: u16, app_name: &str, app_title: &str) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("devtools server failed to bind 127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            port: addr.port(),
            app_name: app_name.to_string(),
            app_title: if app_title.is_empty() { app_name.to_string() } else { app_title.to_string() },
            shutdown: AtomicBool::new(false),
            active_clients: AtomicUsize::new(0),
            next_client_id: AtomicU64::new(1),
            events: tx,
        });
        let thread_shared = shared.clone();
        let listener_thread = thread::Builder::new()
            .name("rendrix-devtools".into())
            .spawn(move || accept_loop(listener, thread_shared))
            .map_err(|e| format!("devtools server thread: {e}"))?;
        Ok(Self {
            addr,
            shared,
            rx,
            clients: HashMap::new(),
            listener_thread: Some(listener_thread),
            devtools_overlay: None,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn discovery_url(&self) -> String {
        format!("http://127.0.0.1:{}/json/list", self.port())
    }

    pub fn ws_url(&self) -> String {
        format!("ws://127.0.0.1:{}/devtools/page/1", self.port())
    }

    /// Process queued protocol messages and emit subscribed events on the session thread.
    pub fn poll(
        &mut self,
        session: &mut Session,
        capture_png: &mut dyn FnMut(&mut Session) -> Result<Vec<u8>, String>,
    ) -> PollOutcome {
        let mut outcome = PollOutcome::default();
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                ServerEvent::Connected { id, tx } => {
                    let console_seq = session.js.host.borrow().console_seq;
                    let doc_version = session.engine.borrow().doc.version;
                    self.clients.insert(
                        id,
                        ClientState {
                            tx,
                            runtime_enabled: false,
                            log_enabled: false,
                            dom_enabled: false,
                            css_enabled: false,
                            page_enabled: false,
                            overlay_enabled: false,
                            last_console_seq: console_seq,
                            last_doc_version: doc_version,
                        },
                    );
                }
                ServerEvent::Disconnected { id } => {
                    self.clients.remove(&id);
                }
                ServerEvent::Message { id, text } => {
                    outcome.handled = true;
                    if self.handle_message(id, &text, session, capture_png, &mut outcome) {
                        // client requested close; still flush response above
                    }
                }
            }
        }
        self.flush_events(session);
        outcome
    }

    fn send_json(tx: &Sender<WsOut>, value: &Value) {
        if let Ok(text) = serde_json::to_string(value) {
            let _ = tx.send(WsOut::Text(text));
        }
    }

    fn flush_events(&mut self, session: &Session) {
        if self.clients.is_empty() {
            return;
        }
        let doc_version = session.engine.borrow().doc.version;
        let host = session.js.host.borrow();
        let console_seq = host.console_seq;
        let base_seq = console_seq.saturating_sub(host.console.len() as u64);
        for client in self.clients.values_mut() {
            if (client.runtime_enabled || client.log_enabled) && client.last_console_seq < console_seq {
                let start_idx = client.last_console_seq.saturating_sub(base_seq) as usize;
                for (level, msg) in host.console.iter().skip(start_idx.min(host.console.len())) {
                    if client.runtime_enabled {
                        Self::send_json(&client.tx, &console_event(level, msg));
                    }
                    if client.log_enabled && matches!(level.as_str(), "error" | "warn" | "warning") {
                        Self::send_json(&client.tx, &log_event(level, msg));
                    }
                }
                client.last_console_seq = console_seq;
            }
            if client.dom_enabled && client.last_doc_version != doc_version {
                client.last_doc_version = doc_version;
                Self::send_json(&client.tx, &json!({ "method": "DOM.documentUpdated", "params": {} }));
            }
        }
    }

    fn ensure_overlay(&mut self, session: &mut Session) -> Result<&mut devtools::Devtools, String> {
        if self.devtools_overlay.is_none() {
            let mut d = devtools::Devtools::new();
            d.install(session)?;
            self.devtools_overlay = Some(d);
        }
        Ok(self.devtools_overlay.as_mut().expect("just installed"))
    }

    fn handle_message(
        &mut self,
        client_id: u64,
        raw: &str,
        session: &mut Session,
        capture_png: &mut dyn FnMut(&mut Session) -> Result<Vec<u8>, String>,
        outcome: &mut PollOutcome,
    ) -> bool {
        let Some(tx) = self.clients.get(&client_id).map(|c| c.tx.clone()) else {
            return false;
        };
        let req: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                Self::send_json(
                    &tx,
                    &json!({ "id": Value::Null, "error": { "code": -32700, "message": format!("Parse error: {e}") } }),
                );
                return false;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let Some(method) = req.get("method").and_then(Value::as_str) else {
            Self::send_json(
                &tx,
                &json!({ "id": id, "error": { "code": -32600, "message": "Invalid Request: missing method" } }),
            );
            return false;
        };
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let result = self.dispatch(client_id, method, &params, session, capture_png, outcome, &tx);
        match result {
            Ok(val) => {
                if !id.is_null() {
                    Self::send_json(&tx, &json!({ "id": id, "result": val }));
                }
            }
            Err((code, message)) => {
                if !id.is_null() {
                    Self::send_json(&tx, &json!({ "id": id, "error": { "code": code, "message": message } }));
                }
            }
        }
        outcome.close_requested
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        client_id: u64,
        method: &str,
        params: &Value,
        session: &mut Session,
        capture_png: &mut dyn FnMut(&mut Session) -> Result<Vec<u8>, String>,
        outcome: &mut PollOutcome,
        tx: &Sender<WsOut>,
    ) -> Result<Value, (i32, String)> {
        let invalid = |m: String| (-32602, m);
        let runtime_err = |m: String| (-32000, m);

        match method {
            // ---- Runtime ----
            "Runtime.enable" => {
                let (console_snapshot, console_seq) = {
                    let h = session.js.host.borrow();
                    (h.console.clone(), h.console_seq)
                };
                if let Some(c) = self.clients.get_mut(&client_id) {
                    if !c.runtime_enabled {
                        for (level, msg) in &console_snapshot {
                            Self::send_json(tx, &console_event(level, msg));
                        }
                    }
                    c.runtime_enabled = true;
                    c.last_console_seq = console_seq;
                }
                Ok(json!({}))
            }
            "Runtime.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.runtime_enabled = false;
                }
                Ok(json!({}))
            }
            "Runtime.evaluate" => {
                let expr = params
                    .get("expression")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Runtime.evaluate requires string 'expression'".into()))?;
                let return_by_value = params.get("returnByValue").and_then(Value::as_bool).unwrap_or(true);
                Ok(eval_cdp(session, expr, return_by_value))
            }

            // ---- Log ----
            "Log.enable" => {
                let (console_snapshot, console_seq) = {
                    let h = session.js.host.borrow();
                    (h.console.clone(), h.console_seq)
                };
                if let Some(c) = self.clients.get_mut(&client_id) {
                    if !c.log_enabled {
                        for (level, msg) in &console_snapshot {
                            if matches!(level.as_str(), "error" | "warn" | "warning") {
                                Self::send_json(tx, &log_event(level, msg));
                            }
                        }
                    }
                    c.log_enabled = true;
                    c.last_console_seq = console_seq;
                }
                Ok(json!({}))
            }
            "Log.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.log_enabled = false;
                }
                Ok(json!({}))
            }

            // ---- DOM ----
            "DOM.enable" => {
                let doc_version = session.engine.borrow().doc.version;
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.dom_enabled = true;
                    c.last_doc_version = doc_version;
                }
                Ok(json!({}))
            }
            "DOM.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.dom_enabled = false;
                }
                Ok(json!({}))
            }
            "DOM.getDocument" => {
                let depth = params.get("depth").and_then(Value::as_i64).unwrap_or(2);
                session.engine.borrow_mut().ensure_layout();
                let e = session.engine.borrow();
                let root = e.doc.root();
                let mut budget = MAX_TREE_NODES;
                Ok(json!({ "root": serialize_node(&e, root, depth, &mut budget) }))
            }
            "DOM.describeNode" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let depth = params.get("depth").and_then(Value::as_i64).unwrap_or(1);
                let e = session.engine.borrow();
                let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                let mut budget = MAX_TREE_NODES;
                Ok(json!({ "node": serialize_node(&e, dom_id, depth, &mut budget) }))
            }
            "DOM.querySelector" => {
                let selector = params
                    .get("selector")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("DOM.querySelector requires string 'selector'".into()))?;
                let e = session.engine.borrow();
                let scope = match params.get("nodeId").and_then(Value::as_u64) {
                    Some(nid) => resolve_dom_id(&e, nid).map_err(invalid)?,
                    None => e.doc.root(),
                };
                let found = e
                    .doc
                    .query_selector(scope, selector)
                    .map_err(|err| invalid(format!("invalid selector '{selector}': {err}")))?;
                Ok(json!({ "nodeId": found.map(cdp_id).unwrap_or(0) }))
            }
            "DOM.querySelectorAll" => {
                let selector = params
                    .get("selector")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("DOM.querySelectorAll requires string 'selector'".into()))?;
                let e = session.engine.borrow();
                let scope = match params.get("nodeId").and_then(Value::as_u64) {
                    Some(nid) => resolve_dom_id(&e, nid).map_err(invalid)?,
                    None => e.doc.root(),
                };
                let found = e
                    .doc
                    .query_selector_all(scope, selector)
                    .map_err(|err| invalid(format!("invalid selector '{selector}': {err}")))?;
                let node_ids: Vec<u32> = found.into_iter().map(cdp_id).collect();
                Ok(json!({ "nodeIds": node_ids }))
            }
            "DOM.getOuterHTML" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let e = session.engine.borrow();
                let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                Ok(json!({ "outerHTML": e.doc.outer_html(dom_id) }))
            }
            "DOM.getBoxModel" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                session.engine.borrow_mut().ensure_layout();
                let e = session.engine.borrow();
                let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                let model = build_box_model(&e, dom_id)
                    .ok_or_else(|| runtime_err(format!("node {node_id} has no layout box")))?;
                Ok(json!({ "model": model }))
            }
            "DOM.getNodeForLocation" => {
                let x = params
                    .get("x")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| invalid("DOM.getNodeForLocation requires numeric 'x'".into()))? as f32;
                let y = params
                    .get("y")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| invalid("DOM.getNodeForLocation requires numeric 'y'".into()))? as f32;
                session.engine.borrow_mut().ensure_layout();
                let hit = session.engine.borrow().hit_test(x, y);
                let id = hit.map(cdp_id).unwrap_or(0);
                Ok(json!({ "backendNodeId": id, "nodeId": id }))
            }
            "DOM.setAttributeValue" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("DOM.setAttributeValue requires string 'name'".into()))?;
                let value = params
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("DOM.setAttributeValue requires string 'value'".into()))?;
                {
                    let mut e = session.engine.borrow_mut();
                    let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                    if e.doc.element(dom_id).is_none() {
                        return Err(invalid(format!("node {node_id} is not an element")));
                    }
                    e.doc.set_attr(dom_id, name, value);
                }
                session.frame();
                Ok(json!({}))
            }
            "DOM.removeAttribute" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("DOM.removeAttribute requires string 'name'".into()))?;
                {
                    let mut e = session.engine.borrow_mut();
                    let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                    if e.doc.element(dom_id).is_none() {
                        return Err(invalid(format!("node {node_id} is not an element")));
                    }
                    e.doc.remove_attr(dom_id, name);
                }
                session.frame();
                Ok(json!({}))
            }
            "DOM.focus" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let dom_id = {
                    let e = session.engine.borrow();
                    resolve_dom_id(&e, node_id).map_err(invalid)?
                };
                session.js.set_focus(Some(dom_id));
                session.frame();
                Ok(json!({}))
            }

            // ---- CSS ----
            "CSS.enable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.css_enabled = true;
                }
                Ok(json!({}))
            }
            "CSS.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.css_enabled = false;
                }
                Ok(json!({}))
            }
            "CSS.getComputedStyleForNode" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                session.engine.borrow_mut().ensure_layout();
                let e = session.engine.borrow();
                let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                let mut entries = Vec::new();
                for prop in COMPUTED_PROPS {
                    let val = e.computed_value(dom_id, prop);
                    if !val.is_empty() {
                        entries.push(json!({ "name": prop, "value": val }));
                    }
                }
                Ok(json!({ "computedStyle": entries }))
            }
            "CSS.getInlineStylesForNode" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let e = session.engine.borrow();
                let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                let Some(el) = e.doc.element(dom_id) else {
                    return Err(invalid(format!("node {node_id} is not an element")));
                };
                let css_text = e.doc.get_attr(dom_id, "style").unwrap_or("").to_string();
                let props: Vec<Value> = el
                    .inline_style
                    .iter()
                    .map(|d| json!({ "name": d.name, "value": d.value, "important": d.important }))
                    .collect();
                Ok(json!({ "inlineStyle": { "cssProperties": props, "cssText": css_text } }))
            }

            // ---- Page ----
            "Page.enable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.page_enabled = true;
                }
                Ok(json!({}))
            }
            "Page.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.page_enabled = false;
                }
                Ok(json!({}))
            }
            "Page.getLayoutMetrics" => {
                let e = session.engine.borrow();
                let (w, h) = e.viewport;
                let (sx, sy) = e
                    .doc
                    .document_element()
                    .map(|id| e.get_scroll(id))
                    .unwrap_or((0.0, 0.0));
                Ok(json!({
                    "layoutViewport": { "pageX": sx, "pageY": sy, "clientWidth": w, "clientHeight": h },
                    "cssLayoutViewport": { "pageX": sx, "pageY": sy, "clientWidth": w, "clientHeight": h },
                    "visualViewport": { "offsetX": 0.0, "offsetY": 0.0, "pageX": sx, "pageY": sy, "clientWidth": w, "clientHeight": h, "scale": e.scale },
                    "cssContentSize": { "x": 0.0, "y": 0.0, "width": w, "height": h },
                }))
            }
            "Page.captureScreenshot" => {
                let format = params.get("format").and_then(Value::as_str).unwrap_or("png");
                if format != "png" {
                    return Err(invalid(format!("unsupported screenshot format '{format}' (supported: 'png')")));
                }
                let png = capture_png(session).map_err(runtime_err)?;
                Ok(json!({ "data": base64_encode(&png) }))
            }

            // ---- Input ----
            "Input.dispatchMouseEvent" => {
                let kind = params
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Input.dispatchMouseEvent requires string 'type'".into()))?;
                let x = params.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let y = params.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let button = match params.get("button").and_then(Value::as_str) {
                    Some("middle") => 1,
                    Some("right") => 2,
                    Some("back") => 3,
                    Some("forward") => 4,
                    _ => 0,
                };
                match kind {
                    "mouseMoved" => session.pointer_move(x, y),
                    "mousePressed" => {
                        session.pointer_move(x, y);
                        session.pointer_down(x, y, button);
                    }
                    "mouseReleased" => {
                        session.pointer_move(x, y);
                        session.pointer_up(x, y, button);
                    }
                    "mouseWheel" => {
                        let dx = params.get("deltaX").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        let dy = params.get("deltaY").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        session.wheel(x, y, dx, dy);
                    }
                    other => return Err(invalid(format!("unsupported mouse event type '{other}'"))),
                }
                session.frame();
                Ok(json!({}))
            }
            "Input.dispatchKeyEvent" => {
                let kind = params
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Input.dispatchKeyEvent requires string 'type'".into()))?;
                let mask = params.get("modifiers").and_then(Value::as_u64).unwrap_or(0);
                let mods = Mods {
                    alt: mask & 1 != 0,
                    ctrl: mask & 2 != 0,
                    meta: mask & 4 != 0,
                    shift: mask & 8 != 0,
                };
                let key = params.get("key").and_then(Value::as_str).unwrap_or("").to_string();
                let code = params.get("code").and_then(Value::as_str).unwrap_or(&key).to_string();
                let text = params.get("text").and_then(Value::as_str).map(str::to_string);
                let repeat = params.get("autoRepeat").and_then(Value::as_bool).unwrap_or(false);
                match kind {
                    "keyDown" | "rawKeyDown" => session.key_down(KeyInput { key, code, text, repeat, mods }),
                    "keyUp" => session.key_up(KeyInput { key, code, text, repeat, mods }),
                    "char" => {
                        if let Some(t) = text.as_deref() {
                            session.text_commit(t);
                        } else if !key.is_empty() {
                            session.text_commit(&key);
                        }
                    }
                    other => return Err(invalid(format!("unsupported key event type '{other}'"))),
                }
                session.frame();
                Ok(json!({}))
            }
            "Input.insertText" => {
                let text = params
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Input.insertText requires string 'text'".into()))?;
                session.text_commit(text);
                session.frame();
                Ok(json!({}))
            }

            // ---- Overlay (bridge to devtools/overlay.js) ----
            "Overlay.enable" => {
                self.ensure_overlay(session).map_err(runtime_err)?;
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.overlay_enabled = true;
                }
                Ok(json!({}))
            }
            "Overlay.disable" => {
                if let Some(c) = self.clients.get_mut(&client_id) {
                    c.overlay_enabled = false;
                }
                Ok(json!({}))
            }
            "Overlay.highlightNode" => {
                let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                let selector = {
                    let e = session.engine.borrow();
                    let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                    css_path_for_node(&e, dom_id).ok_or_else(|| invalid(format!("node {node_id} cannot be highlighted")))?
                };
                self.select_in_overlay(session, &selector).map_err(runtime_err)?;
                Ok(json!({}))
            }
            "Overlay.hideHighlight" => {
                let _ = session.js.eval("typeof __rendrixDevtools === 'object' && __rendrixDevtools.close()");
                session.frame();
                Ok(json!({}))
            }

            // ---- Rendrix extensions ----
            "Rendrix.getSnapshot" => Ok(inspector::snapshot(session)),
            "Rendrix.getStats" => Ok(compact_stats(session)),
            // Frames are measured from the first call on; `{"measure": false}` stops it.
            "Rendrix.getGraphics" => {
                let graphics = inspector::graphics(session);
                session.measure_gpu = params.get("measure").and_then(Value::as_bool).unwrap_or(true);
                Ok(graphics)
            }
            "Rendrix.overlay.open" => {
                let d = self.ensure_overlay(session).map_err(runtime_err)?;
                session.js.eval("__rendrixDevtools.open()").map_err(|e| runtime_err(e.to_string()))?;
                d.refresh(session).map_err(runtime_err)?;
                session.frame();
                Ok(overlay_state(session))
            }
            "Rendrix.overlay.close" => {
                let _ = session.js.eval("typeof __rendrixDevtools === 'object' && __rendrixDevtools.close()");
                session.frame();
                Ok(overlay_state(session))
            }
            "Rendrix.overlay.toggle" => {
                let d = self.ensure_overlay(session).map_err(runtime_err)?;
                session.js.eval("__rendrixDevtools.toggle()").map_err(|e| runtime_err(e.to_string()))?;
                d.refresh(session).map_err(runtime_err)?;
                session.frame();
                Ok(overlay_state(session))
            }
            "Rendrix.overlay.select" => {
                let selector = if let Some(s) = params.get("selector").and_then(Value::as_str) {
                    s.to_string()
                } else {
                    let node_id = parse_cdp_node_id(params, "nodeId").map_err(invalid)?;
                    let e = session.engine.borrow();
                    let dom_id = resolve_dom_id(&e, node_id).map_err(invalid)?;
                    css_path_for_node(&e, dom_id).ok_or_else(|| invalid(format!("node {node_id} cannot be selected")))?
                };
                self.select_in_overlay(session, &selector).map_err(runtime_err)?;
                Ok(overlay_state(session))
            }
            "Rendrix.overlay.state" => Ok(overlay_state(session)),
            "Rendrix.reload" => {
                let obj = params
                    .get("modules")
                    .and_then(Value::as_object)
                    .ok_or_else(|| invalid("Rendrix.reload requires object 'modules'".into()))?;
                let mut modules = BTreeMap::new();
                for (k, v) in obj {
                    let src = v
                        .as_str()
                        .ok_or_else(|| invalid(format!("Rendrix.reload module '{k}' must be a string")))?;
                    modules.insert(k.clone(), src.to_string());
                }
                let ran = hot_reload::apply_module_update(session, modules).map_err(runtime_err)?;
                Ok(json!({ "applied": ran }))
            }
            "Rendrix.close" => {
                outcome.close_requested = true;
                Ok(json!({ "ok": true }))
            }
            "Rendrix.getResourceStats" => Ok(session.js.host.borrow().resource_stats_json()),
            "Rendrix.getMemoryStats" => Ok(serde_json::from_str::<Value>(&session.js.memory_stats_json()).unwrap_or(Value::Null)),
            "Rendrix.getPermissions" => Ok(session.js.host.borrow().permissions.to_json()),
            "Rendrix.getNetworkLog" => {
                #[cfg(not(target_arch = "wasm32"))]
                { Ok(session.js.host.borrow().net_state.network_log()) }
                #[cfg(target_arch = "wasm32")]
                { Ok(json!({})) }
            }
            "Rendrix.getQueryLog" => {
                #[cfg(not(target_arch = "wasm32"))]
                { Ok(session.js.host.borrow().db_state.query_log()) }
                #[cfg(target_arch = "wasm32")]
                { Ok(json!({})) }
            }
            "Rendrix.getDiagnosticsReport" => {
                let host = session.js.host.borrow();
                #[cfg(not(target_arch = "wasm32"))]
                let (net, db) = (host.net_state.network_log(), host.db_state.query_log());
                #[cfg(target_arch = "wasm32")]
                let (net, db) = (json!({}), json!({}));
                let res = host.resource_stats_json();
                let perms = host.permissions.to_json();
                drop(host);
                Ok(json!({
                    "snapshot": inspector::snapshot(session),
                    "memory": serde_json::from_str::<Value>(&session.js.memory_stats_json()).unwrap_or(Value::Null),
                    "resources": res,
                    "permissions": perms,
                    "network": net,
                    "database": db,
                }))
            }

            other => Err((-32601, format!("Method not found: {other}"))),
        }
    }

    fn select_in_overlay(&mut self, session: &mut Session, selector: &str) -> Result<(), String> {
        let d = self.ensure_overlay(session)?;
        let sel_json = serde_json::to_string(selector).map_err(|e| e.to_string())?;
        let script = format!(
            "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; __rendrixDevtools.select(el); return true; }})()"
        );
        match session.js.eval(&script).map_err(|e| e.to_string())? {
            Val::Bool(true) => {
                d.refresh(session)?;
                session.frame();
                Ok(())
            }
            _ => Err(format!("no element matches '{selector}'")),
        }
    }
}

impl Drop for DevtoolsServer {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        for client in self.clients.values() {
            let _ = client.tx.send(WsOut::Close);
        }
        if let Some(h) = self.listener_thread.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

/// Encode RGBA8 pixels into an in-memory PNG buffer.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

// ----- CDP JSON helpers ------------------------------------------------------------------------

fn cdp_id(id: NodeId) -> u32 {
    id + 1
}

fn parse_cdp_node_id(params: &Value, key: &str) -> Result<u64, String> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .filter(|&n| n >= 1)
        .ok_or_else(|| format!("requires positive integer '{key}'"))
}

fn resolve_dom_id(engine: &rendrix_core::Engine, cdp_node_id: u64) -> Result<NodeId, String> {
    if cdp_node_id == 0 || cdp_node_id > u32::MAX as u64 {
        return Err(format!("invalid nodeId {cdp_node_id}"));
    }
    let id = (cdp_node_id - 1) as NodeId;
    if !engine.doc.is_alive(id) {
        return Err(format!("nodeId {cdp_node_id} not found"));
    }
    Ok(id)
}

fn serialize_node(engine: &rendrix_core::Engine, id: NodeId, depth: i64, budget: &mut usize) -> Value {
    let node = engine.doc.node(id);
    let cid = cdp_id(id);
    let child_ids: Vec<NodeId> = engine.doc.children(id).collect();
    let (node_type, node_name, local_name, node_value, attrs) = match &node.kind {
        NodeKind::Document => (9, "#document".to_string(), String::new(), String::new(), None),
        NodeKind::Fragment => (11, "#document-fragment".to_string(), String::new(), String::new(), None),
        NodeKind::Text(t) => (3, "#text".to_string(), String::new(), t.clone(), None),
        NodeKind::Comment(t) => (8, "#comment".to_string(), String::new(), t.clone(), None),
        NodeKind::Element(el) => {
            let mut flat = Vec::with_capacity(el.attrs.len() * 2);
            for (k, v) in &el.attrs {
                flat.push(k.clone());
                flat.push(v.clone());
            }
            (1, el.tag.to_ascii_uppercase(), el.tag.clone(), String::new(), Some(flat))
        }
        NodeKind::Free => (0, "#free".to_string(), String::new(), String::new(), None),
    };
    let mut obj = json!({
        "nodeId": cid,
        "backendNodeId": cid,
        "nodeType": node_type,
        "nodeName": node_name,
        "localName": local_name,
        "nodeValue": node_value,
        "childNodeCount": child_ids.len(),
    });
    if let Some(a) = attrs {
        obj["attributes"] = json!(a);
    }
    if depth != 0 && !child_ids.is_empty() && *budget > 0 {
        let next_depth = if depth < 0 { -1 } else { depth - 1 };
        let mut children = Vec::new();
        for ch in child_ids {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            children.push(serialize_node(engine, ch, next_depth, budget));
        }
        obj["children"] = Value::Array(children);
    }
    obj
}

fn parse_px(s: &str) -> f32 {
    s.trim().strip_suffix("px").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0)
}

fn rect_quad(x: f32, y: f32, w: f32, h: f32) -> [f32; 8] {
    let w = w.max(0.0);
    let h = h.max(0.0);
    [x, y, x + w, y, x + w, y + h, x, y + h]
}

fn build_box_model(engine: &rendrix_core::Engine, id: NodeId) -> Option<Value> {
    let rect = engine.element_rect(id)?;
    let (border, padding) = engine.box_insets(id).unwrap_or(([0.0; 4], [0.0; 4]));
    let margin = [
        parse_px(&engine.computed_value(id, "margin-top")),
        parse_px(&engine.computed_value(id, "margin-right")),
        parse_px(&engine.computed_value(id, "margin-bottom")),
        parse_px(&engine.computed_value(id, "margin-left")),
    ];
    let bx = rect[0];
    let by = rect[1];
    let bw = rect[2];
    let bh = rect[3];
    let px = bx + border[3];
    let py = by + border[0];
    let pw = (bw - border[1] - border[3]).max(0.0);
    let ph = (bh - border[0] - border[2]).max(0.0);
    let cx = px + padding[3];
    let cy = py + padding[0];
    let cw = (pw - padding[1] - padding[3]).max(0.0);
    let ch = (ph - padding[0] - padding[2]).max(0.0);
    let mx = bx - margin[3];
    let my = by - margin[0];
    let mw = bw + margin[1] + margin[3];
    let mh = bh + margin[0] + margin[2];
    Some(json!({
        "content": rect_quad(cx, cy, cw, ch),
        "padding": rect_quad(px, py, pw, ph),
        "border": rect_quad(bx, by, bw, bh),
        "margin": rect_quad(mx, my, mw, mh),
        "width": bw,
        "height": bh,
    }))
}

fn css_path_for_node(engine: &rendrix_core::Engine, id: NodeId) -> Option<String> {
    let doc = &engine.doc;
    doc.element(id)?;
    let mut parts = Vec::new();
    let mut cur = Some(id);
    while let Some(n) = cur {
        let Some(el) = doc.element(n) else { break };
        if let Some(id_attr) = el.id.as_deref().filter(|s| !s.is_empty()) {
            let escaped = id_attr.replace('\\', "\\\\").replace('"', "\\\"");
            parts.push(format!("[id=\"{escaped}\"]"));
            break;
        }
        let parent = doc.parent(n);
        let mut idx = 1usize;
        if let Some(p) = parent {
            for sib in doc.child_elements(p) {
                if sib == n {
                    break;
                }
                idx += 1;
            }
            if doc.element(p).is_some() {
                parts.push(format!("{}:nth-child({idx})", el.tag));
            } else {
                parts.push(el.tag.clone());
            }
        } else {
            parts.push(el.tag.clone());
        }
        cur = parent;
    }
    parts.reverse();
    (!parts.is_empty()).then(|| parts.join(" > "))
}

fn eval_cdp(session: &mut Session, expr: &str, return_by_value: bool) -> Value {
    let expr_json = match serde_json::to_string(expr) {
        Ok(s) => s,
        Err(e) => {
            return json!({
                "result": { "type": "object", "subtype": "error", "description": e.to_string() },
                "exceptionDetails": { "exceptionId": 1, "text": e.to_string(), "lineNumber": 0, "columnNumber": 0 },
            });
        }
    };
    let wrapped = format!(
        "(() => {{\
            const __v = (0, eval)({expr_json});\
            const __t = typeof __v;\
            if (__v === undefined) return JSON.stringify({{ type: 'undefined' }});\
            if (__v === null) return JSON.stringify({{ type: 'object', subtype: 'null', value: null }});\
            if (__t === 'boolean' || __t === 'string') return JSON.stringify({{ type: __t, value: __v }});\
            if (__t === 'number') {{\
                if (Number.isNaN(__v)) return JSON.stringify({{ type: 'number', unserializableValue: 'NaN', description: 'NaN' }});\
                if (__v === Infinity) return JSON.stringify({{ type: 'number', unserializableValue: 'Infinity', description: 'Infinity' }});\
                if (__v === -Infinity) return JSON.stringify({{ type: 'number', unserializableValue: '-Infinity', description: '-Infinity' }});\
                if (Object.is(__v, -0)) return JSON.stringify({{ type: 'number', unserializableValue: '-0', description: '-0' }});\
                return JSON.stringify({{ type: 'number', value: __v, description: String(__v) }});\
            }}\
            if (__t === 'bigint') return JSON.stringify({{ type: 'bigint', unserializableValue: String(__v) + 'n', description: String(__v) + 'n' }});\
            if (__t === 'function') return JSON.stringify({{ type: 'function', description: String(__v) }});\
            if (__t === 'symbol') return JSON.stringify({{ type: 'symbol', description: String(__v) }});\
            if (__v instanceof Promise) return JSON.stringify({{ type: 'object', subtype: 'promise', className: 'Promise', description: 'Promise' }});\
            if ({}) {{\
                try {{\
                    const __j = JSON.stringify(__v);\
                    if (__j !== undefined) return JSON.stringify({{ type: 'object', value: JSON.parse(__j) }});\
                }} catch (_e) {{}}\
            }}\
            return JSON.stringify({{ type: 'object', description: String(__v) }});\
        }})()",
        if return_by_value { "true" } else { "false" }
    );
    match session.js.eval(&wrapped) {
        Ok(Val::Str(json_text)) => match serde_json::from_str::<Value>(&json_text) {
            Ok(obj) => json!({ "result": obj }),
            Err(e) => json!({ "result": { "type": "string", "value": json_text, "description": e.to_string() } }),
        },
        Ok(other) => json!({ "result": { "type": "string", "description": format!("{other:?}") } }),
        Err(e) => {
            let desc = e.to_string();
            json!({
                "result": { "type": "object", "subtype": "error", "className": "Error", "description": desc },
                "exceptionDetails": {
                    "exceptionId": 1,
                    "text": "Uncaught",
                    "lineNumber": 0,
                    "columnNumber": 0,
                    "exception": { "type": "object", "subtype": "error", "className": "Error", "description": desc },
                },
            })
        }
    }
}

fn console_event(level: &str, msg: &str) -> Value {
    let cdp_type = match level {
        "warn" => "warning",
        "error" | "info" | "debug" | "log" | "warning" | "trace" => level,
        _ => "log",
    };
    json!({
        "method": "Runtime.consoleAPICalled",
        "params": {
            "type": cdp_type,
            "args": [{ "type": "string", "value": msg }],
            "executionContextId": 1,
            "timestamp": 0,
        },
    })
}

fn log_event(level: &str, msg: &str) -> Value {
    let severity = if level == "error" { "error" } else { "warning" };
    json!({
        "method": "Log.entryAdded",
        "params": {
            "entry": {
                "source": "javascript",
                "level": severity,
                "text": msg,
                "timestamp": 0,
            },
        },
    })
}

fn compact_stats(session: &Session) -> Value {
    let e = session.engine.borrow();
    let s = &e.stats;
    let tick = session.js.tick_info();
    let (vw, vh) = e.viewport;
    json!({
        "app": session.bundle_name,
        "viewport": { "width": vw, "height": vh, "scale": e.scale, "dark": e.dark },
        "stats": {
            "frames": s.frames,
            "restyles": s.restyles,
            "layouts": s.layouts,
            "full_restyles": s.full_restyles,
            "last_style_micros": s.last_style_micros,
            "last_layout_micros": s.last_layout_micros,
            "last_paint_micros": s.last_paint_micros,
            "shape_count": s.shape_count,
            "cache_hits": s.cache_hits,
            "cache_len": s.cache_len,
        },
        "display_items": e.display_list().items.len(),
        "node_count": e.doc.node_count(),
        "js": {
            "engine": session.js.engine_name(),
            "memory_bytes": session.js.memory_usage(),
            "wants_frame": tick.wants_frame,
            "next_timer_ms": tick.next_timer_ms,
            "pending_io": tick.pending_io,
        },
    })
}

fn overlay_state(session: &mut Session) -> Value {
    match session.js.eval("typeof __rendrixDevtools === 'object' ? JSON.stringify(__rendrixDevtools.state()) : '{\"installed\":false}'") {
        Ok(Val::Str(s)) => serde_json::from_str(&s).unwrap_or_else(|_| json!({ "installed": false })),
        _ => json!({ "installed": false }),
    }
}

// ----- HTTP discovery + RFC 6455 WebSocket transport -------------------------------------------

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    // The listener owns all connection threads, including clients that have
    // only sent part of an HTTP handshake and never reached the session pump.
    let mut connections: Vec<(TcpStream, JoinHandle<()>)> = Vec::new();
    while !shared.shutdown.load(Ordering::Acquire) {
        connections.retain(|(_, handle)| !handle.is_finished());
        let Ok((stream, _)) = listener.accept() else {
            thread::park_timeout(Duration::from_millis(10));
            continue;
        };
        let Ok(socket) = stream.try_clone() else { continue };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_nodelay(true);
        let shared = shared.clone();
        if let Ok(handle) = thread::Builder::new()
            .name("rendrix-devtools-conn".into())
            .spawn(move || handle_connection(stream, shared))
        {
            connections.push((socket, handle));
        }
    }
    for (socket, _) in &connections {
        let _ = socket.shutdown(Shutdown::Both);
    }
    for (_, handle) in connections {
        let _ = handle.join();
    }
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    let bare = if let Some(rest) = trimmed.strip_prefix('[') {
        match rest.split_once(']') {
            Some((addr, after)) if after.is_empty() || after.starts_with(':') => addr,
            _ => return false,
        }
    } else if let Some((h, port)) = trimmed.rsplit_once(':') {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            h
        } else {
            return false;
        }
    } else {
        trimmed.as_str()
    };
    matches!(bare, "127.0.0.1" | "localhost" | "::1")
}

fn is_allowed_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    for prefix in [
        "http://127.0.0.1",
        "http://localhost",
        "http://[::1]",
        "devtools://",
        "rendrix://",
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if prefix.ends_with("://") || rest.is_empty() || rest.starts_with(':') || rest.starts_with('/') {
                return true;
            }
        }
    }
    false
}

fn handle_connection(mut stream: TcpStream, shared: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Some((path, headers)) = read_http_request(&mut stream) else {
        return;
    };
    if let Some(host) = headers.get("host") {
        if !is_loopback_host(host) {
            write_http(&mut stream, "403 Forbidden", "text/plain", b"loopback Host required");
            return;
        }
    }
    let clean_path = path.split('?').next().unwrap_or("/");
    let is_upgrade = headers
        .get("upgrade")
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    if is_upgrade {
        if !matches!(clean_path, "/devtools/page/1" | "/devtools/browser" | "/") {
            write_http(&mut stream, "404 Not Found", "text/plain", b"unknown devtools endpoint");
            return;
        }
        if let Some(origin) = headers.get("origin") {
            if !is_allowed_origin(origin) {
                write_http(&mut stream, "403 Forbidden", "text/plain", b"origin rejected");
                return;
            }
        }
        let conn_ok = headers
            .get("connection")
            .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade")));
        let version_ok = headers.get("sec-websocket-version").is_some_and(|v| v.trim() == "13");
        let Some(ws_key) = headers.get("sec-websocket-key") else {
            write_http(&mut stream, "400 Bad Request", "text/plain", b"missing Sec-WebSocket-Key");
            return;
        };
        if !conn_ok || !version_ok {
            write_http(&mut stream, "400 Bad Request", "text/plain", b"invalid WebSocket upgrade");
            return;
        }
        if shared.active_clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            shared.active_clients.fetch_sub(1, Ordering::SeqCst);
            write_http(&mut stream, "503 Service Unavailable", "text/plain", b"too many devtools clients");
            return;
        }
        let accept = ws_accept_key(ws_key.trim());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if stream.write_all(resp.as_bytes()).is_err() {
            shared.active_clients.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        run_ws_client(stream, shared);
        return;
    }

    let ws_url = format!("ws://127.0.0.1:{}/devtools/page/1", shared.port);
    match clean_path {
        "/json/version" => {
            let body = json!({
                "Browser": format!("Rendrix/{}", env!("CARGO_PKG_VERSION")),
                "Protocol-Version": PROTOCOL_VERSION,
                "User-Agent": format!("Rendrix/{}", env!("CARGO_PKG_VERSION")),
                "webSocketDebuggerUrl": ws_url,
            })
            .to_string();
            write_http(&mut stream, "200 OK", "application/json", body.as_bytes());
        }
        "/json" | "/json/list" => {
            let body = json!([{
                "id": "1",
                "type": "page",
                "title": shared.app_title,
                "description": shared.app_name,
                "url": "rendrix://app",
                "webSocketDebuggerUrl": ws_url,
            }])
            .to_string();
            write_http(&mut stream, "200 OK", "application/json", body.as_bytes());
        }
        _ => {
            write_http(&mut stream, "404 Not Found", "text/plain", b"not found");
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, HashMap<String, String>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    while buf.len() < MAX_HTTP_HEADERS {
        if stream.read_exact(&mut byte).is_err() {
            return None;
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !buf.ends_with(b"\r\n\r\n") {
        return None;
    }
    let text = std::str::from_utf8(&buf).ok()?;
    let mut lines = text.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?;
    let path = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") {
        write_http(stream, "405 Method Not Allowed", "text/plain", b"GET only");
        return None;
    }
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Some((path.to_string(), headers))
}

fn write_http(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn ws_accept_key(key: &str) -> String {
    let mut input = Vec::with_capacity(key.len() + WS_GUID.len());
    input.extend_from_slice(key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1_digest(&input))
}

fn run_ws_client(mut reader: TcpStream, shared: Arc<Shared>) {
    let client_id = shared.next_client_id.fetch_add(1, Ordering::Relaxed);
    let Ok(mut writer) = reader.try_clone() else {
        shared.active_clients.fetch_sub(1, Ordering::SeqCst);
        return;
    };
    let _ = reader.set_read_timeout(Some(Duration::from_millis(200)));
    let (out_tx, out_rx) = mpsc::channel::<WsOut>();
    if shared.events.send(ServerEvent::Connected { id: client_id, tx: out_tx.clone() }).is_err() {
        shared.active_clients.fetch_sub(1, Ordering::SeqCst);
        return;
    }

    let writer_thread = thread::Builder::new()
        .name("rendrix-devtools-tx".into())
        .spawn(move || {
            while let Ok(msg) = out_rx.recv() {
                match msg {
                    WsOut::Text(text) => {
                        if write_ws_frame(&mut writer, 0x1, text.as_bytes()).is_err() {
                            break;
                        }
                    }
                    WsOut::Pong(body) => {
                        if write_ws_frame(&mut writer, 0xA, &body).is_err() {
                            break;
                        }
                    }
                    WsOut::Close => {
                        let _ = write_ws_frame(&mut writer, 0x8, &[]);
                        let _ = writer.shutdown(Shutdown::Both);
                        break;
                    }
                }
            }
        })
        .ok();

    let (pong_tx, mut frag_buf, mut in_frag) = (out_tx.clone(), Vec::<u8>::new(), false);
    while !shared.shutdown.load(Ordering::SeqCst) {
        match read_ws_frame(&mut reader) {
            WsRead::Frame { fin, opcode, payload } => match opcode {
                0x1 => {
                    if in_frag {
                        break;
                    }
                    if fin {
                        if let Ok(text) = String::from_utf8(payload) {
                            if shared.events.send(ServerEvent::Message { id: client_id, text }).is_err() {
                                break;
                            }
                        } else {
                            break;
                        }
                    } else {
                        frag_buf = payload;
                        in_frag = true;
                    }
                }
                0x0 => {
                    if !in_frag || frag_buf.len() + payload.len() > MAX_WS_MESSAGE {
                        break;
                    }
                    frag_buf.extend_from_slice(&payload);
                    if fin {
                        in_frag = false;
                        if let Ok(text) = String::from_utf8(std::mem::take(&mut frag_buf)) {
                            if shared.events.send(ServerEvent::Message { id: client_id, text }).is_err() {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                0x8 => {
                    let _ = pong_tx.send(WsOut::Close);
                    break;
                }
                0x9 => {
                    let body = if payload.len() > 125 { payload[..125].to_vec() } else { payload };
                    let _ = pong_tx.send(WsOut::Pong(body));
                }
                0xA => {}
                _ => {
                    // Reject unsupported opcodes (e.g. binary) cleanly.
                    let _ = pong_tx.send(WsOut::Close);
                    break;
                }
            },
            WsRead::Timeout => continue,
            WsRead::Closed => break,
        }
    }

    let _ = out_tx.send(WsOut::Close);
    if let Some(h) = writer_thread {
        let _ = h.join();
    }
    let _ = shared.events.send(ServerEvent::Disconnected { id: client_id });
    shared.active_clients.fetch_sub(1, Ordering::SeqCst);
}

enum WsRead {
    Frame { fin: bool, opcode: u8, payload: Vec<u8> },
    Timeout,
    Closed,
}

fn read_exact_or_timeout(stream: &mut TcpStream, buf: &mut [u8], allow_timeout: bool) -> Result<(), bool> {
    let mut off = 0;
    while off < buf.len() {
        match stream.read(&mut buf[off..]) {
            Ok(0) => return Err(false),
            Ok(n) => off += n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if allow_timeout && off == 0 {
                    return Err(true);
                }
                continue;
            }
            Err(_) => return Err(false),
        }
    }
    Ok(())
}

fn read_ws_frame(stream: &mut TcpStream) -> WsRead {
    let mut hdr = [0u8; 2];
    match read_exact_or_timeout(stream, &mut hdr, true) {
        Ok(()) => {}
        Err(true) => return WsRead::Timeout,
        Err(false) => return WsRead::Closed,
    }
    let fin = hdr[0] & 0x80 != 0;
    let opcode = hdr[0] & 0x0f;
    let masked = hdr[1] & 0x80 != 0;
    if !masked {
        // RFC 6455 §5.1: client-to-server frames MUST be masked.
        return WsRead::Closed;
    }
    let len = match hdr[1] & 0x7f {
        n @ 0..=125 => n as usize,
        126 => {
            let mut ext = [0u8; 2];
            if read_exact_or_timeout(stream, &mut ext, false).is_err() {
                return WsRead::Closed;
            }
            u16::from_be_bytes(ext) as usize
        }
        _ => {
            let mut ext = [0u8; 8];
            if read_exact_or_timeout(stream, &mut ext, false).is_err() {
                return WsRead::Closed;
            }
            let n = u64::from_be_bytes(ext);
            if n > MAX_WS_MESSAGE as u64 {
                return WsRead::Closed;
            }
            n as usize
        }
    };
    if len > MAX_WS_MESSAGE {
        return WsRead::Closed;
    }
    let mut mask = [0u8; 4];
    if read_exact_or_timeout(stream, &mut mask, false).is_err() {
        return WsRead::Closed;
    }
    let mut payload = vec![0u8; len];
    if len > 0 && read_exact_or_timeout(stream, &mut payload, false).is_err() {
        return WsRead::Closed;
    }
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    WsRead::Frame { fin, opcode, payload }
}

fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut hdr = Vec::with_capacity(10);
    hdr.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        hdr.push(len as u8);
    } else if len <= u16::MAX as usize {
        hdr.push(126);
        hdr.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        hdr.push(127);
        hdr.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&hdr)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}
