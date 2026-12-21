//! Integration tests for the attachable CDP-subset devtools protocol (`devtools_protocol.rs`).

#![cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]

use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::devtools_protocol::{encode_png, DevtoolsServer};
use rendrix_runtime::session::{MemoryClipboard, Session};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{connect, Message};

fn test_bundle() -> AppBundle {
    let mut b = AppBundle::from_json(
        r#"{
            "format": "rendrix-app/1",
            "name": "proto-test",
            "title": "Proto Test",
            "width": 400,
            "height": 300,
            "html": "<html><head><style>body{margin:0} #box{width:120px;height:60px;margin:10px;border:2px solid rgb(0,0,0);padding:6px;background:rgb(255,0,0);color:rgb(255,255,255)} #btn{width:100px;height:40px}</style></head><body><div id='box' style='color: rgb(1, 2, 3)' data-k='v'>hello</div><button id='btn'>count=0</button><input id='inp'><script type='module' src='main.js'></script></body></html>",
            "modules": {
                "main.js": "console.log('boot-log');\nconsole.warn('boot-warn');\nconsole.error('boot-err');\nlet n = 0;\ndocument.getElementById('btn').addEventListener('click', () => { n++; document.getElementById('btn').textContent = 'count=' + n; });\n"
            },
            "sourceMaps": {
                "main.js": {
                    "version": 3,
                    "sources": ["src/main.ts"],
                    "mappings": "AAAA"
                }
            }
        }"#,
    )
    .unwrap();
    b.source_maps.insert(
        "main.js".into(),
        json!({ "version": 3, "sources": ["src/main.ts"], "names": [], "mappings": "AAAA" }),
    );
    b
}

fn spawn_session_server(bundle: AppBundle) -> (u16, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let server = DevtoolsServer::start(0, &bundle.name, &bundle.window_title()).unwrap();
    let port = server.port();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let handle = thread::spawn(move || {
        let mut server = server;
        let mut session = Session::new_in_memory(&bundle, Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).unwrap();
        session.js.host.borrow_mut().echo_console = false;
        session.frame();
        while !thread_stop.load(Ordering::SeqCst) {
            let out = server.poll(&mut session, &mut |_s| {
                // Minimal 2x2 RGBA PNG proving the base64 capture path works without requiring a GPU in unit CI.
                let px = [255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
                encode_png(&px, 2, 2)
            });
            if out.close_requested {
                break;
            }
            session.frame();
            thread::sleep(Duration::from_millis(5));
        }
    });
    (port, stop, handle)
}

fn http_raw(port: u16, req: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

fn http_body(resp: &str) -> &str {
    resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
}

struct Client {
    ws: tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: Vec<Value>,
}

impl Client {
    fn connect(port: u16) -> Self {
        let url = format!("ws://127.0.0.1:{port}/devtools/page/1");
        let (mut ws, _) = connect(url).expect("ws connect");
        match ws.get_mut() {
            tungstenite::stream::MaybeTlsStream::Plain(s) => {
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            }
            _ => unreachable!(),
        }
        Self { ws, next_id: 1, events: Vec::new() }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws.send(Message::Text(msg.into())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match self.ws.read().unwrap() {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v.get("id").and_then(Value::as_u64) == Some(id) {
                        return v;
                    }
                    self.events.push(v);
                }
                Message::Ping(p) => {
                    self.ws.send(Message::Pong(p)).unwrap();
                }
                Message::Close(_) => panic!("connection closed waiting for {method}"),
                _ => {}
            }
        }
        panic!("timed out waiting for response to {method}");
    }

    fn wait_for_event(&mut self, method: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(pos) = self.events.iter().position(|e| e["method"] == method) {
                return self.events.remove(pos);
            }
            match self.ws.read() {
                Ok(Message::Text(t)) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["method"] == method {
                        return v;
                    }
                    self.events.push(v);
                }
                Ok(_) => {}
                Err(e) => panic!("error waiting for event {method}: {e}"),
            }
        }
        panic!("timed out waiting for event {method}");
    }

    fn send_raw_text(&mut self, raw: &str) -> Value {
        self.ws.send(Message::Text(raw.to_string().into())).unwrap();
        loop {
            if let Message::Text(t) = self.ws.read().unwrap() {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v.get("id").is_some() {
                    return v;
                }
                self.events.push(v);
            }
        }
    }
}

#[test]
fn discovery_and_security_guards() {
    let (port, stop, handle) = spawn_session_server(test_bundle());

    let ver = http_raw(port, &format!("GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
    assert!(ver.starts_with("HTTP/1.1 200 OK"), "{ver}");
    let vj: Value = serde_json::from_str(http_body(&ver)).unwrap();
    assert_eq!(vj["Protocol-Version"], "1.3");
    assert_eq!(vj["webSocketDebuggerUrl"], format!("ws://127.0.0.1:{port}/devtools/page/1"));

    let list = http_raw(port, &format!("GET /json/list HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"));
    assert!(list.starts_with("HTTP/1.1 200 OK"), "{list}");
    let lj: Value = serde_json::from_str(http_body(&list)).unwrap();
    assert_eq!(lj[0]["title"], "Proto Test");
    assert_eq!(lj[0]["type"], "page");

    // Non-loopback Host header rejected (DNS rebinding guard)
    let bad_host = http_raw(port, "GET /json/list HTTP/1.1\r\nHost: evil.example\r\n\r\n");
    assert!(bad_host.starts_with("HTTP/1.1 403 Forbidden"), "{bad_host}");

    // Cross-origin WebSocket upgrade rejected
    let bad_origin = http_raw(
        port,
        &format!(
            "GET /devtools/page/1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        ),
    );
    assert!(bad_origin.starts_with("HTTP/1.1 403 Forbidden"), "{bad_origin}");

    // Subdomain spoofing rejected
    let spoof = http_raw(
        port,
        &format!(
            "GET /devtools/page/1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost.evil.com\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        ),
    );
    assert!(spoof.starts_with("HTTP/1.1 403 Forbidden"), "{spoof}");

    // Unknown WS path rejected
    let bad_path = http_raw(
        port,
        &format!(
            "GET /nope HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        ),
    );
    assert!(bad_path.starts_with("HTTP/1.1 404 Not Found"), "{bad_path}");

    // Loopback Origin accepted
    let good_origin = http_raw(
        port,
        &format!(
            "GET /devtools/page/1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:9999\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        ),
    );
    assert!(good_origin.starts_with("HTTP/1.1 101 Switching Protocols"), "{good_origin}");

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
}

#[test]
fn cdp_runtime_dom_css_input_page_overlay_and_rendrix_extensions() {
    let (port, stop, handle) = spawn_session_server(test_bundle());
    let mut c = Client::connect(port);

    // Runtime.enable replays startup console entries; Log.enable replays warn/error.
    assert_eq!(c.call("Runtime.enable", json!({}))["result"], json!({}));
    let texts: Vec<&str> = c
        .events
        .iter()
        .filter(|e| e["method"] == "Runtime.consoleAPICalled")
        .filter_map(|e| e["params"]["args"][0]["value"].as_str())
        .collect();
    assert!(texts.iter().any(|t| t.contains("boot-log")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("boot-warn")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("boot-err")), "{texts:?}");
    c.events.clear();

    assert_eq!(c.call("Log.enable", json!({}))["result"], json!({}));
    assert!(c.events.iter().any(|e| e["method"] == "Log.entryAdded" && e["params"]["entry"]["level"] == "error"));
    c.events.clear();

    // Runtime.evaluate: typed values, special numbers, exceptions
    let r = c.call("Runtime.evaluate", json!({ "expression": "({ a: 1, b: [true, 'x'] })" }));
    assert_eq!(r["result"]["result"]["value"], json!({ "a": 1, "b": [true, "x"] }));
    let u = c.call("Runtime.evaluate", json!({ "expression": "undefined" }));
    assert_eq!(u["result"]["result"]["type"], "undefined");
    let nan = c.call("Runtime.evaluate", json!({ "expression": "NaN" }));
    assert_eq!(nan["result"]["result"]["unserializableValue"], "NaN");
    let err = c.call("Runtime.evaluate", json!({ "expression": "(() => { throw new Error('kaboom'); })()" }));
    assert!(err["result"]["exceptionDetails"].is_object(), "{err}");
    assert!(err["result"]["result"]["description"].as_str().unwrap().contains("kaboom"));

    // Live console streaming works across console ring draining (> 2000 pushes).
    c.call("Runtime.evaluate", json!({ "expression": "for (let i = 0; i < 2050; i++) console.log('spam-' + i); console.log('after-drain');" }));
    let mut saw_after = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !saw_after {
        if c.events.iter().any(|e| e["method"] == "Runtime.consoleAPICalled" && e["params"]["args"][0]["value"] == "after-drain") {
            saw_after = true;
            break;
        }
        let ev = c.wait_for_event("Runtime.consoleAPICalled");
        if ev["params"]["args"][0]["value"] == "after-drain" {
            saw_after = true;
        }
    }
    assert!(saw_after, "console streaming must survive ring draining");
    c.events.clear();

    // DOM domain
    c.call("DOM.enable", json!({}));
    let doc = c.call("DOM.getDocument", json!({ "depth": -1 }));
    assert_eq!(doc["result"]["root"]["nodeType"], 9);
    let box_id = c.call("DOM.querySelector", json!({ "selector": "#box" }))["result"]["nodeId"].as_u64().unwrap();
    assert!(box_id >= 1);
    let all_ids = c.call("DOM.querySelectorAll", json!({ "selector": "div, button" }))["result"]["nodeIds"].as_array().unwrap().len();
    assert_eq!(all_ids, 2);
    let desc = c.call("DOM.describeNode", json!({ "nodeId": box_id, "depth": 0 }));
    assert_eq!(desc["result"]["node"]["localName"], "div");
    let outer = c.call("DOM.getOuterHTML", json!({ "nodeId": box_id }))["result"]["outerHTML"].as_str().unwrap().to_string();
    assert!(outer.contains("hello"), "{outer}");

    // Box model quads (margin=10, border=2, padding=6, width=120, height=60)
    let bm = c.call("DOM.getBoxModel", json!({ "nodeId": box_id }))["result"]["model"].clone();
    assert_eq!(bm["border"][0], 10.0, "{bm}");
    assert_eq!(bm["border"][1], 10.0, "{bm}");
    assert_eq!(bm["margin"][0], 0.0, "{bm}");
    assert_eq!(bm["margin"][1], 0.0, "{bm}");
    assert_eq!(bm["padding"][0], 12.0, "{bm}");
    assert_eq!(bm["content"][0], 18.0, "{bm}");

    // Hit test
    let hit = c.call("DOM.getNodeForLocation", json!({ "x": 30, "y": 30 }))["result"]["nodeId"].as_u64().unwrap();
    assert_eq!(hit, box_id);

    // Attribute mutation + DOM.documentUpdated event
    c.events.clear();
    c.call("DOM.setAttributeValue", json!({ "nodeId": box_id, "name": "data-k", "value": "updated" }));
    assert_eq!(c.call("Runtime.evaluate", json!({ "expression": "document.getElementById('box').getAttribute('data-k')" }))["result"]["result"]["value"], "updated");
    assert_eq!(c.wait_for_event("DOM.documentUpdated")["method"], "DOM.documentUpdated");
    c.call("DOM.removeAttribute", json!({ "nodeId": box_id, "name": "data-k" }));
    assert_eq!(c.call("Runtime.evaluate", json!({ "expression": "document.getElementById('box').hasAttribute('data-k')" }))["result"]["result"]["value"], false);

    // CSS domain
    let comp = c.call("CSS.getComputedStyleForNode", json!({ "nodeId": box_id }))["result"]["computedStyle"].clone();
    assert!(comp.as_array().unwrap().iter().any(|p| p["name"] == "display" && p["value"] == "block"), "{comp}");
    assert!(comp.as_array().unwrap().iter().any(|p| p["name"] == "color" && p["value"] == "rgb(1, 2, 3)"), "{comp}");
    let inline = c.call("CSS.getInlineStylesForNode", json!({ "nodeId": box_id }))["result"]["inlineStyle"].clone();
    assert!(inline["cssProperties"].as_array().unwrap().iter().any(|p| p["name"] == "color"));

    // Input domain: click button and type into focused input
    let btn_id = c.call("DOM.querySelector", json!({ "selector": "#btn" }))["result"]["nodeId"].as_u64().unwrap();
    let btn_box = c.call("DOM.getBoxModel", json!({ "nodeId": btn_id }))["result"]["model"]["border"].clone();
    let bx = (btn_box[0].as_f64().unwrap() + btn_box[2].as_f64().unwrap()) / 2.0;
    let by = (btn_box[1].as_f64().unwrap() + btn_box[5].as_f64().unwrap()) / 2.0;
    c.call("Input.dispatchMouseEvent", json!({ "type": "mousePressed", "x": bx, "y": by, "button": "left" }));
    c.call("Input.dispatchMouseEvent", json!({ "type": "mouseReleased", "x": bx, "y": by, "button": "left" }));
    assert_eq!(c.call("Runtime.evaluate", json!({ "expression": "document.getElementById('btn').textContent" }))["result"]["result"]["value"], "count=1");

    let inp_id = c.call("DOM.querySelector", json!({ "selector": "#inp" }))["result"]["nodeId"].as_u64().unwrap();
    c.call("DOM.focus", json!({ "nodeId": inp_id }));
    c.call("Input.insertText", json!({ "text": "hi!" }));
    c.call("Input.dispatchKeyEvent", json!({ "type": "keyDown", "key": "a", "code": "KeyA", "text": "a" }));
    c.call("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": "a", "code": "KeyA" }));
    assert_eq!(c.call("Runtime.evaluate", json!({ "expression": "document.getElementById('inp').value" }))["result"]["result"]["value"], "hi!a");

    // Page domain
    let metrics = c.call("Page.getLayoutMetrics", json!({}))["result"].clone();
    assert_eq!(metrics["layoutViewport"]["clientWidth"], 400.0);
    let shot_b64 = c.call("Page.captureScreenshot", json!({}))["result"]["data"].as_str().unwrap().to_string();
    let png = rendrix_js::host::base64_decode(&shot_b64).unwrap();
    assert_eq!(&png[..4], b"\x89PNG");

    // Overlay + Rendrix extensions
    let snap = c.call("Rendrix.getSnapshot", json!({}))["result"].clone();
    assert_eq!(snap["app"], "proto-test");
    assert!(snap["stats"]["frames"].as_u64().unwrap() >= 1);
    let stats = c.call("Rendrix.getStats", json!({}))["result"].clone();
    assert_eq!(stats["js"]["engine"], "quickjs");
    c.call("Overlay.enable", json!({}));
    c.call("Overlay.highlightNode", json!({ "nodeId": box_id }));
    let ov = c.call("Rendrix.overlay.state", json!({}))["result"].clone();
    assert_eq!(ov["visible"], true);
    assert!(ov["selected"].as_str().unwrap().contains("div#box"), "{ov}");
    c.call("Overlay.hideHighlight", json!({}));
    assert_eq!(c.call("Rendrix.overlay.state", json!({}))["result"]["visible"], false);

    // Hot reload over protocol
    let reloaded = c.call("Rendrix.reload", json!({
        "modules": {
            "main.js": "document.getElementById('box').setAttribute('data-reloaded', 'yes');"
        }
    }));
    assert!(reloaded["result"]["applied"].is_array(), "{reloaded}");
    assert_eq!(c.call("Runtime.evaluate", json!({ "expression": "document.getElementById('box').getAttribute('data-reloaded')" }))["result"]["result"]["value"], "yes");

    // Error handling
    assert_eq!(c.send_raw_text("{bad json")["error"]["code"], -32700);
    assert_eq!(c.call("Nope.missing", json!({}))["error"]["code"], -32601);
    assert_eq!(c.call("DOM.getOuterHTML", json!({ "nodeId": 999999 }))["error"]["code"], -32602);

    // Ping/Pong + large (> 70 KiB) message framing
    c.ws.send(Message::Ping(vec![1, 2, 3].into())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut got_pong = false;
    while Instant::now() < deadline && !got_pong {
        if let Message::Pong(p) = c.ws.read().unwrap() {
            assert_eq!(p.as_ref(), &[1, 2, 3]);
            got_pong = true;
        }
    }
    assert!(got_pong, "server must answer WebSocket ping with pong");

    let big = "a".repeat(70_000);
    let big_res = c.call("Runtime.evaluate", json!({ "expression": json!(big).to_string() }));
    assert_eq!(big_res["result"]["result"]["value"].as_str().unwrap().len(), 70_000);

    // Clean close request
    let close_res = c.call("Rendrix.close", json!({}));
    assert_eq!(close_res["result"]["ok"], true);
    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
}

#[test]
fn graphics_are_measured_only_while_someone_asks() {
    if rendrix_gfx::GpuContext::headless().is_err() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let app = thread::spawn(move || {
        let mut h = rendrix_runtime::headless::Headless::new(&test_bundle(), (200, 200), 1.0).unwrap();
        tx.send(h.enable_devtools_server(0).unwrap()).unwrap();
        h.serve_devtools();
    });
    let mut c = Client::connect(rx.recv().unwrap());
    let g = c.call("Rendrix.getGraphics", json!({}))["result"].clone();
    assert!(g["adapter"]["backend"].is_string() && g["memory"]["budget"].as_u64().unwrap() > 0, "{g}");
    assert!(g["frame"].is_null(), "nothing is measured before somebody asks");
    c.call("Page.captureScreenshot", json!({}));
    let g = c.call("Rendrix.getGraphics", json!({ "measure": false }))["result"].clone();
    assert!(g["frame"]["draws"].as_u64().unwrap() >= 1 && g["frame"]["passes"].as_u64().unwrap() >= 1, "{g}");
    c.call("Page.captureScreenshot", json!({}));
    assert!(c.call("Rendrix.getGraphics", json!({ "measure": false }))["result"]["frame"].is_null());
    c.call("Rendrix.close", json!({}));
    app.join().unwrap();
}

#[test]
fn fragmented_websocket_text_frame_reassembles() {
    let (port, stop, handle) = spawn_session_server(test_bundle());
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let req = format!(
        "GET /devtools/page/1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut hdr = Vec::new();
    let mut b = [0u8; 1];
    while !hdr.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).unwrap();
        hdr.push(b[0]);
    }
    assert!(String::from_utf8_lossy(&hdr).starts_with("HTTP/1.1 101"));

    let write_masked = |stream: &mut TcpStream, first_byte: u8, payload: &[u8]| {
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        stream.write_all(&[first_byte, 0x80 | (payload.len() as u8)]).unwrap();
        stream.write_all(&mask).unwrap();
        let masked: Vec<u8> = payload.iter().enumerate().map(|(i, v)| v ^ mask[i & 3]).collect();
        stream.write_all(&masked).unwrap();
    };
    let full = r#"{"id":7,"method":"Rendrix.getStats"}"#;
    let (p1, p2) = full.split_at(12);
    write_masked(&mut s, 0x01, p1.as_bytes()); // Text, FIN=0
    write_masked(&mut s, 0x80, p2.as_bytes()); // Continuation, FIN=1

    let mut frame_hdr = [0u8; 2];
    s.read_exact(&mut frame_hdr).unwrap();
    let len = match frame_hdr[1] & 0x7f {
        126 => {
            let mut ext = [0u8; 2];
            s.read_exact(&mut ext).unwrap();
            u16::from_be_bytes(ext) as usize
        }
        n => n as usize,
    };
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["id"], 7);
    assert_eq!(v["result"]["app"], "proto-test");

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
}

#[test]
fn server_drop_disconnects_unpolled_clients_and_partial_frames() {
    let server = DevtoolsServer::start(0, "test", "test").unwrap();
    let mut http = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    http.write_all(b"GET /json HTTP/1.1\r\n").unwrap();
    http.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut client = Client::connect(server.port());
    let tungstenite::stream::MaybeTlsStream::Plain(ws) = client.ws.get_mut() else {
        unreachable!()
    };
    ws.write_all(&[0x81, 0x85, 1]).unwrap();
    drop(server);
    for stream in [&mut http, ws] {
        let mut buf = Vec::new();
        if let Err(e) = stream.read_to_end(&mut buf) {
            assert!(!matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ));
        }
    }
}
