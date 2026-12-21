//! Browser-backed WebSockets.
//!
//! The native transport needs one OS thread per socket, which the web target cannot have; the
//! browser's own `WebSocket` takes its place. The host keeps all the frame-loop bookkeeping (the
//! connect slot, the 16-messages-per-frame cap, event ordering), so this module only adapts the
//! browser's event sequence onto the host's: `open` → `message`… → `close` (or a single `error`).
//!
//! The browser sets `Origin` itself and refuses to let script override it, so the engine's
//! synthetic origin is ignored here — the page's origin is what the server sees.

use rendrix_js::host::{FetchResult, SocketBackend, TAG_WS_CLOSE, TAG_WS_ERROR, TAG_WS_MESSAGE, TAG_WS_OPEN};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

/// `WebSocket.readyState` values (the spec's numbers; script sees the same ones).
const CONNECTING: u16 = 0;
const OPEN: u16 = 1;

struct Socket {
    ws: web_sys::WebSocket,
    /// Cleared by the terminal event so a late callback becomes a no-op.
    live: Rc<Cell<bool>>,
    /// The browser keeps these; dropping them here would invalidate a handler mid-call, so they
    /// are freed by [`WebSockets::reap`] on a later frame.
    listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.live.set(false);
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
    }
}

#[derive(Default)]
pub struct WebSockets {
    sockets: RefCell<HashMap<u32, Socket>>,
    /// Sockets whose terminal event arrived and whose listeners are ready to be freed.
    reap: Rc<RefCell<Vec<u32>>>,
}

fn emit(events: &Sender<FetchResult>, id: u32, tag: &'static str, status_code: u16, body: Vec<u8>, releases_slot: bool) {
    let _ = events.send(FetchResult { id, status: status_code, status_text: tag.into(), headers: vec![], body, error: None, releases_slot });
}

impl WebSockets {
    pub fn new() -> Rc<WebSockets> {
        Rc::new(WebSockets::default())
    }

    /// Free the listeners of sockets that already reported their terminal event. Called once per
    /// frame, outside any browser callback, where dropping a `Closure` is safe.
    pub fn reap(&self) {
        let ids: Vec<u32> = std::mem::take(&mut *self.reap.borrow_mut());
        for id in ids {
            self.sockets.borrow_mut().remove(&id);
        }
    }
}

impl SocketBackend for WebSockets {
    fn connect(&self, id: u32, url: &str, protocols: &[String], _origin: Option<&str>, events: Sender<FetchResult>) {
        self.reap();
        let ws = if protocols.is_empty() {
            web_sys::WebSocket::new(url)
        } else {
            let list = js_sys::Array::new();
            for p in protocols {
                list.push(&JsValue::from_str(p));
            }
            web_sys::WebSocket::new_with_str_sequence(url, &list)
        };
        let ws = match ws {
            Ok(ws) => ws,
            Err(e) => {
                emit(&events, id, TAG_WS_ERROR, 1006, format!("invalid WebSocket URL: {}", err_text(&e)).into_bytes(), true);
                return;
            }
        };
        ws.set_binary_type(web_sys::BinaryType::Arraybuffer);
        let live = Rc::new(Cell::new(true));

        let open = {
            let (ws, events, live) = (ws.clone(), events.clone(), live.clone());
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
                if !live.get() {
                    return;
                }
                emit(&events, id, TAG_WS_OPEN, 0, ws.protocol().into_bytes(), false);
            })
        };
        let message = {
            let (events, live, reap) = (events.clone(), live.clone(), self.reap.clone());
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                if !live.get() {
                    return;
                }
                let Ok(e) = e.dyn_into::<web_sys::MessageEvent>() else { return };
                let data = e.data();
                if let Some(text) = data.as_string() {
                    emit(&events, id, TAG_WS_MESSAGE, 1, text.into_bytes(), false);
                } else if data.is_instance_of::<js_sys::ArrayBuffer>() {
                    let bytes = js_sys::Uint8Array::new(&data).to_vec();
                    emit(&events, id, TAG_WS_MESSAGE, 0, bytes, false);
                } else if let Ok(blob) = data.dyn_into::<web_sys::Blob>() {
                    // A Blob only appears if something changed `binaryType`; read it synchronously
                    // is impossible, so report it as an error rather than lose the frame silently.
                    let _ = blob;
                    emit(&events, id, TAG_WS_ERROR, 1006, b"binary messages must arrive as ArrayBuffer".to_vec(), true);
                    live.set(false);
                    reap.borrow_mut().push(id);
                }
            })
        };
        let close = {
            let (events, live, reap) = (events.clone(), live.clone(), self.reap.clone());
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                if !live.replace(false) {
                    return;
                }
                let (code, reason) = match e.dyn_into::<web_sys::CloseEvent>() {
                    Ok(c) => (c.code(), c.reason()),
                    Err(_) => (1006, String::new()),
                };
                emit(&events, id, TAG_WS_CLOSE, code, reason.into_bytes(), true);
                if !reap.borrow().contains(&id) {
                    reap.borrow_mut().push(id);
                }
            })
        };
        let error = {
            let (ws, events, live, reap) = (ws.clone(), events.clone(), live.clone(), self.reap.clone());
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
                // A connect failure is terminal (`error` then `close`); an error on an open socket
                // is followed by `close` too, so only speak here while still connecting.
                if !live.get() || ws.ready_state() != CONNECTING {
                    return;
                }
                live.set(false);
                emit(&events, id, TAG_WS_ERROR, 1006, b"WebSocket connect failed".to_vec(), true);
                if !reap.borrow().contains(&id) {
                    reap.borrow_mut().push(id);
                }
            })
        };

        ws.set_onopen(Some(open.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(close.as_ref().unchecked_ref()));
        ws.set_onerror(Some(error.as_ref().unchecked_ref()));
        self.sockets.borrow_mut().insert(id, Socket { ws, live, listeners: vec![open, message, close, error] });
    }

    fn send(&self, id: u32, data: &[u8], is_text: bool) -> Result<(), String> {
        let sockets = self.sockets.borrow();
        let socket = sockets.get(&id).ok_or_else(|| "WebSocket is closed".to_string())?;
        if socket.ws.ready_state() != OPEN {
            return Err("WebSocket is closed".to_string());
        }
        if is_text {
            match std::str::from_utf8(data) {
                Ok(t) => socket.ws.send_with_str(t),
                Err(_) => socket.ws.send_with_u8_array(data),
            }
        } else {
            socket.ws.send_with_u8_array(data)
        }
        .map_err(|e| format!("WebSocket send failed: {}", err_text(&e)))
    }

    fn close(&self, id: u32, code: u16, reason: &str) {
        // 1005/1006 are wire-only codes the browser refuses from script; the host passes 1005 for
        // "no code", which the browser spells as `close()` with no arguments.
        let code = if code == 1005 || code == 1006 { 1000 } else { code };
        if let Some(socket) = self.sockets.borrow().get(&id) {
            if socket.ws.ready_state() == OPEN || socket.ws.ready_state() == CONNECTING {
                let _ = socket.ws.close_with_code_and_reason(code, reason);
            }
        }
    }
}

fn err_text(e: &JsValue) -> String {
    js_sys::Reflect::get(e, &JsValue::from_str("message")).ok().and_then(|m| m.as_string()).unwrap_or_else(|| "invalid argument".to_string())
}
