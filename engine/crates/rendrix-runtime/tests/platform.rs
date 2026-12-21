//! SA4 application-platform integration tests: dialogs, drag-drop, WebSocket, FormData,
//! multi-window isolation, the accessibility snapshot, and the update client.
//!
//! Session-level tests need no GPU. Tests that present pixels (`Headless`) skip gracefully when
//! no adapter is available, following the existing `gpu_pixels_reflect_interaction` pattern.

use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::headless::Headless;
use rendrix_runtime::session::{MemoryClipboard, Session};
use std::time::Duration;

fn bundle(html: &str, main_js: &str) -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"it","html":"","width":400,"height":300}"#).unwrap();
    b.html = html.to_string();
    b.modules.insert("main.js".into(), main_js.to_string());
    b
}

fn session(html: &str, js: &str) -> Session {
    let mut s = Session::new(&bundle(html, js), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).expect("session");
    s.js.host.borrow_mut().echo_console = false;
    s.frame();
    s
}

fn eval(s: &mut Session, expr: &str) -> String {
    match s.js.eval(&format!("(()=>{{ const v = ({expr}); return typeof v === 'string' ? v : JSON.stringify(v); }})()")) {
        Ok(rendrix_js::Val::Str(v)) => v,
        other => panic!("eval({expr}) -> {other:?}"),
    }
}

fn pump(s: &mut Session, frames: usize) {
    for _ in 0..frames {
        s.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Minimal blocking HTTP server for update/cookie tests: answers each connection from `respond`.
fn http_server(respond: impl Fn(&str) -> (Vec<u8>, Vec<u8>) + Send + 'static) -> (u16, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let (head, body) = respond(&req);
            let mut out = head;
            out.extend_from_slice(&body);
            let _ = stream.write_all(&out);
            let _ = stream.flush();
        }
    });
    (port, handle)
}

#[test]
fn dialogs_resolve_from_the_mock_without_os_ui() {
    let mut s = session("<html><body></body></html>", "globalThis.picked = 'none'; globalThis.saved = 'none';");
    s.js.host.borrow_mut().set_dialog_mock(Some(Some(vec!["/tmp/a.txt".to_string(), "/tmp/b.txt".to_string()])));
    s.js.run_script("t", "rendrix.dialog.showOpenDialog({ multiple: true }).then(v => { globalThis.picked = v; });").unwrap();
    s.js.host.borrow_mut().set_dialog_mock(Some(None));
    s.js.run_script("t", "rendrix.dialog.showSaveDialog({}).then(v => { globalThis.saved = v; });").unwrap();
    pump(&mut s, 20);
    assert_eq!(eval(&mut s, "picked"), r#"["/tmp/a.txt","/tmp/b.txt"]"#);
    assert_eq!(eval(&mut s, "saved"), "null");
}

#[test]
fn file_drop_delivers_drag_events_with_paths() {
    let html = "<html><body><div id=zone style='width:200px;height:100px'></div><script type=module src=main.js></script></body></html>";
    let js = "globalThis.log = []; const z = document.getElementById('zone');
        for (const t of ['dragenter','dragover','drop']) z.addEventListener(t, e => log.push([t, e.dataTransfer.files.length, e.dataTransfer.files[0] && e.dataTransfer.files[0].name, e.dataTransfer.files[0] && e.dataTransfer.files[0].path]));";
    let Ok(mut h) = Headless::new(&bundle(html, js), (400, 300), 1.0) else { eprintln!("no GPU, skipping"); return };
    h.session.js.host.borrow_mut().echo_console = false;
    h.settle(Duration::from_secs(1));
    h.drop_files(100.0, 50.0, &["/tmp/report.csv"]);
    h.settle(Duration::from_secs(1));
    let log = h.eval("log").unwrap();
    assert!(log.contains("drop") && log.contains("report.csv") && log.contains("/tmp/report.csv"), "{log}");
}

#[test]
fn form_data_encodes_multipart_and_sets_content_type() {
    let mut s = session("<html><body></body></html>", "");
    s.js.run_script(
        "t",
        "const fd = new FormData(); fd.append('title', 'hi'); fd.append('n', 7);
         fd.append('file', new File(['abc'], 'a.txt', { type: 'text/plain' }));
         const req = new Request('data:x', { method: 'POST', body: fd });
         globalThis.ct = req.headers.get('content-type');
         req.text().then(t => { globalThis.body = t; });",
    )
    .unwrap();
    pump(&mut s, 10);
    let ct = eval(&mut s, "ct");
    assert!(ct.starts_with("multipart/form-data; boundary=----RendrixFormBoundary"), "{ct}");
    let body = eval(&mut s, "body");
    assert!(body.contains("name=\"title\"") && body.contains("hi"), "{body}");
    assert!(body.contains("name=\"n\"") && body.contains("7"), "{body}");
    assert!(body.contains("name=\"file\"; filename=\"a.txt\"") && body.contains("Content-Type: text/plain") && body.contains("abc"), "{body}");
}

#[test]
fn websocket_full_lifecycle_against_a_local_echo_server() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        // Select the client's subprotocol (if any) so the handshake completes.
        let mut ws = tungstenite::accept_hdr(stream, |req: &tungstenite::handshake::server::Request, mut res: tungstenite::handshake::server::Response| {
            if let Some(p) = req.headers().get("Sec-WebSocket-Protocol") {
                res.headers_mut().insert("Sec-WebSocket-Protocol", p.clone());
            }
            Ok(res)
        })
        .unwrap();
        loop {
            match ws.read() {
                Ok(tungstenite::Message::Text(t)) => {
                    if ws.send(tungstenite::Message::Text(t)).is_err() {
                        break;
                    }
                }
                Ok(tungstenite::Message::Binary(b)) => {
                    if ws.send(tungstenite::Message::Binary(b)).is_err() {
                        break;
                    }
                }
                Ok(tungstenite::Message::Close(_)) => break,
                Err(_) => break,
                _ => {}
            }
        }
    });
    let mut s = session("<html><body></body></html>", "");
    s.js
        .run_script(
            "t",
            &format!(
                "globalThis.log = []; const ws = new WebSocket('ws://127.0.0.1:{port}/', ['echo']);
                 globalThis.ws = ws; globalThis.ready0 = ws.readyState;
                 ws.onopen = () => {{ log.push('open:' + ws.protocol); ws.send('ping'); ws.send(new Uint8Array([1,2,3])); }};
                 ws.onmessage = e => log.push('msg:' + (typeof e.data === 'string' ? e.data : 'bin' + e.data.byteLength));
                 ws.onerror = () => log.push('error'); ws.onclose = e => log.push('close:' + e.code + ':' + e.wasClean);"
            ),
        )
        .unwrap();
    assert_eq!(eval(&mut s, "ready0"), "0");
    pump(&mut s, 120);
    let log = eval(&mut s, "log");
    assert!(log.contains("open:"), "{log}");
    assert!(log.contains("msg:ping"), "{log}");
    assert!(log.contains("msg:bin3"), "{log}");
    s.js.run_script("t", "ws.close(1000, 'done');").unwrap();
    pump(&mut s, 60);
    let log = eval(&mut s, "log");
    assert!(log.contains("close:1000:true"), "{log}");
    assert_eq!(eval(&mut s, "ws.readyState"), "3");
}

#[test]
fn websocket_close_codes_are_validated() {
    // Deterministic handshake failure: a plain HTTP server answers the WS upgrade with 200 OK,
    // so the client handshake fails fast regardless of TCP refused/blackhole timing.
    let (port, _server) = http_server(|_| {
        let body = "not a websocket";
        (format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes(), body.as_bytes().to_vec())
    });
    let mut s = session("<html><body></body></html>", "");
    s.js
        .run_script(
            "t",
            &format!("globalThis.log = []; globalThis.ws = new WebSocket('ws://127.0.0.1:{port}/'); ws.onerror = () => log.push('error'); ws.onclose = e => log.push('close:' + e.code + ':' + e.wasClean);"),
        )
        .unwrap();
    pump(&mut s, 150);
    let log = eval(&mut s, "log");
    assert!(log.contains("error") && log.contains("close:1006:false"), "{log}");
    assert_eq!(eval(&mut s, "ws.readyState"), "3");
    assert!(log.contains("error") && log.contains("close:1006:false"), "{log}");
    assert_eq!(eval(&mut s, "ws.readyState"), "3");
    // Close-code validation happens while CONNECTING (synchronous script: no events interleave).
    s.js.run_script("t", &format!("globalThis.w2 = new WebSocket('ws://127.0.0.1:{port}/');")).unwrap();
    s.js
        .run_script(
            "t",
            "globalThis.codeErrs = [];
             for (const code of [1006, 2000]) { try { w2.close(code); codeErrs.push('none'); } catch (e) { codeErrs.push(e.name); } }
             try { w2.close(1000, 'x'.repeat(124)); codeErrs.push('none'); } catch (e) { codeErrs.push(e.name); }
             w2.close(1000, 'bye');",
        )
        .unwrap();
    assert_eq!(eval(&mut s, "codeErrs"), r#"["InvalidAccessError","InvalidAccessError","SyntaxError"]"#);
    assert_eq!(eval(&mut s, "w2.readyState"), "2");
}

#[test]
fn multi_window_sessions_are_isolated_and_requests_queue() {
    let html = "<html><body><script type=module src=main.js></script></body></html>";
    let js = "globalThis.n = (globalThis.n || 0) + 1;";
    let b = bundle(html, js);
    let mut a = session(html, js);
    let mut c = Session::new(&b, Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).unwrap();
    c.js.host.borrow_mut().echo_console = false;
    c.frame();
    // Each window boots its own JS context: exactly one top-level evaluation each.
    assert_eq!(eval(&mut a, "n"), "1");
    assert_eq!(eval(&mut c, "n"), "1");
    // `window.open` never blocks: it queues a request and returns a live handle.
    a.js.run_script("t", "globalThis.child = window.open('', '_blank', 'width=800,height=600');").unwrap();
    a.frame();
    assert_eq!(eval(&mut a, "[typeof child, child.closed]"), r#"["object",false]"#);
    assert_eq!(a.js.host.borrow().window_open_requests.len(), 1);
    let req = a.js.host.borrow().window_open_requests[0].clone();
    assert_eq!((req.target.as_str(), req.features.as_str()), ("_blank", "width=800,height=600"));
    a.js.run_script("t", "child.close();").unwrap();
    a.frame();
    assert_eq!(eval(&mut a, "child.closed"), "true");
    assert_eq!(a.js.host.borrow().window_close_requests, vec![1]);
}

#[test]
fn a11y_snapshot_lists_roles_names_and_focus() {
    let mut s = session(
        "<html><body><h1>Title</h1><label for=name>Your name</label><input id=name type=text><button id=go>Go</button></body></html>",
        "document.getElementById('go').focus();",
    );
    pump(&mut s, 5);
    let json: serde_json::Value = {
        use rendrix_js::Host;
        let out = s.js.host.borrow_mut().call("a11y_snapshot", &[]).unwrap();
        match out {
            rendrix_js::Val::Str(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("snapshot -> {other:?}"),
        }
    };
    let items = json.as_array().unwrap();
    let has = |role: &str, name: &str| items.iter().any(|n| n["role"] == role && (name.is_empty() || n["name"] == name));
    assert!(has("Window", ""), "{json}");
    assert!(has("Heading", "Title"), "{json}");
    assert!(has("TextInput", "Your name"), "{json}");
    assert!(has("Button", "Go"), "{json}");
}

#[test]
fn update_check_reports_availability_from_a_manifest() {
    let (port, _server) = http_server(|req| {
        let path = req.lines().next().unwrap_or("");
        let manifest = if path.contains("/new") { r#"{"version":"9.9","url":"https://x/app","sha256":"abc"}"# } else { r#"{"version":"0.0.0","url":"https://x/app","sha256":"abc"}"# };
        (format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n", manifest.len()).into_bytes(), manifest.as_bytes().to_vec())
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    s.js
        .run_script(
            "t",
            &format!(
                "rendrix.update.check('http://127.0.0.1:{port}/new', '1.0.0').then(m => {{ globalThis.found = m; }});
                 rendrix.update.check('http://127.0.0.1:{port}/same', '1.0.0').then(m => {{ globalThis.same = m; }});"
            ),
        )
        .unwrap();
    pump(&mut s, 120);
    assert_eq!(eval(&mut s, "[found.updateAvailable, found.version]"), r#"[true,"9.9"]"#);
    assert_eq!(eval(&mut s, "[same.updateAvailable, same.version]"), r#"[false,"0.0.0"]"#);
}

#[test]
fn update_download_verifies_the_hash_before_staging() {
    let payload = b"fake-artifact-bytes".to_vec();
    let (port, _server) = http_server(move |_| {
        (format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len()).into_bytes(), payload.clone())
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    // Wrong hash: the promise rejects with a mismatch error, nothing staged.
    s.js
        .run_script("t", &format!("rendrix.update.download('http://127.0.0.1:{port}/x', 'deadbeef').then(m => {{ globalThis.bad = m; }}, e => {{ globalThis.bad = String(e); }});"))
        .unwrap();
    pump(&mut s, 120);
    let bad = eval(&mut s, "bad");
    assert!(bad.contains("SHA-256 mismatch"), "{bad}");
    // Empty hash (development flow): staged to disk with bytes intact.
    s.js
        .run_script("t", &format!("rendrix.update.download('http://127.0.0.1:{port}/x', '').then(m => {{ globalThis.good = m; }});"))
        .unwrap();
    pump(&mut s, 120);
    let staged = eval(&mut s, "good.downloaded");
    let bytes = std::fs::read(&staged).unwrap();
    assert_eq!(bytes, b"fake-artifact-bytes");
    std::fs::remove_file(&staged).ok();
}

/// One-request HTTP server that records the whole request (headers + its `Content-Length` body)
/// before answering; the receiver yields the request text.
fn record_server(respond: impl Fn(&str) -> (String, Vec<u8>) + Send + 'static) -> (u16, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let Ok((mut stream, _)) = listener.accept() else { return };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut want: Option<usize> = None;
        loop {
            let read = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(k) => k,
            };
            buf.extend_from_slice(&chunk[..read]);
            if want.is_none() {
                if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.trim().strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    want = Some(head_end + 4 + len);
                }
            }
            if want.is_some_and(|w| buf.len() >= w) {
                break;
            }
        }
        let request = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = respond(&request);
        let mut out = head.into_bytes();
        out.extend_from_slice(&body);
        let _ = stream.write_all(&out);
        let _ = stream.flush();
        let _ = tx.send(request);
    });
    (port, rx)
}

#[test]
fn xmlhttprequest_runs_the_full_data_flow_against_a_local_server() {
    let payload = b"hello".to_vec();
    let (port, requests) = record_server(move |_| {
        (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nX-Echo: yes\r\nSet-Cookie: jar=1\r\nConnection: close\r\n\r\n",
                payload.len()
            ),
            payload.clone(),
        )
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    s.js
        .run_script(
            "t",
            &format!(
                "globalThis.log = [];
                 const x = new XMLHttpRequest();
                 globalThis.initial = [x.readyState, x.status, x.statusText, x.responseText];
                 x.onreadystatechange = () => log.push('rs' + x.readyState);
                 for (const t of ['loadstart', 'progress', 'load', 'loadend']) x.addEventListener(t, () => log.push(t));
                 x.open('POST', 'http://127.0.0.1:{port}/echo');
                 globalThis.afterOpen = x.readyState;
                 x.setRequestHeader('X-Token', 'abc');
                 x.setRequestHeader('x-token', 'def');
                 x.setRequestHeader('Cookie', 'forged=1');
                 x.responseType = 'text';
                 x.send('body-bytes');
                 globalThis.afterSend = x.readyState;
                 x.onload = () => {{
                   globalThis.result = [x.readyState, x.status, x.statusText, x.responseText,
                     x.getResponseHeader('X-ECHO'), x.getResponseHeader('missing'),
                     x.getAllResponseHeaders().indexOf('x-echo: yes') > 0, x.responseURL.endsWith('/echo'), x.responseXML];
                 }};"
            ),
        )
        .unwrap();
    pump(&mut s, 200);
    assert_eq!(eval(&mut s, "initial"), r#"[0,0,"",""]"#);
    assert_eq!(eval(&mut s, "afterOpen"), "1");
    assert_eq!(eval(&mut s, "afterSend"), "1");
    assert_eq!(eval(&mut s, "result"), r#"[4,200,"OK","hello","yes",null,true,true,null]"#);
    let log = eval(&mut s, "log.join('|')");
    let order: Vec<usize> = ["rs1", "loadstart", "rs2", "rs3", "progress", "rs4", "load", "loadend"]
        .iter()
        .map(|t| log.split('|').position(|l| l == *t).unwrap_or_else(|| panic!("'{t}' missing from {log}")))
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "readyState/event order is wrong: {log}");

    // What actually reached the server: method, combined header, default content type, body.
    let request = requests.recv_timeout(Duration::from_secs(5)).expect("the server saw the request");
    assert!(request.starts_with("POST /echo "), "{request}");
    let lower = request.to_ascii_lowercase();
    assert!(lower.contains("x-token: abc, def"), "{request}");
    assert!(lower.contains("content-type: text/plain;charset=utf-8"), "{request}");
    assert!(!lower.contains("forged=1"), "a forbidden request header must be dropped: {request}");
    assert!(request.ends_with("body-bytes"), "{request}");
}

#[test]
fn xmlhttprequest_response_types() {
    // Several requests in a row, so this server answers every connection rather than one.
    let (port, _server) = http_server(|_| {
        let json = br#"{"items":[1,2,3],"ok":true}"#.to_vec();
        (format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", json.len()).into_bytes(), json)
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    s.js
        .run_script(
            "t",
            &format!(
                "globalThis.out = {{}};
                 const withType = (type) => new Promise(res => {{
                   const x = new XMLHttpRequest();
                   x.open('GET', 'http://127.0.0.1:{port}/data');
                   x.responseType = type;
                   x.onload = () => res(x);
                   x.onerror = () => res(x);
                   x.send();
                 }});
                 (async () => {{
                   const text = await withType('');       out.text = text.responseText.slice(0, 20);
                   const json = await withType('json');   out.json = [json.response.ok, json.response.items.length, json.response.items[2]];
                   const buf = await withType('arraybuffer');
                   out.buffer = [buf.response instanceof ArrayBuffer, new Uint8Array(buf.response)[0], new TextDecoder().decode(buf.response.slice(0, 7))];
                   const blob = await withType('blob');
                   out.blob = [blob.response.size, blob.response.type];
                   const bad = await withType('json');
                   out.badJson = 'done';
                   const rd = new XMLHttpRequest();
                   rd.open('GET', 'data:application/json,not json');
                   rd.responseType = 'json'; rd.send();
                   rd.onload = () => {{ out.parseError = rd.response; out.done2 = true; }};
                 }})();"
            ),
        )
        .unwrap();
    pump(&mut s, 300);
    assert_eq!(eval(&mut s, "out.text"), r#"{"items":[1,2,3],"ok"#);
    assert_eq!(eval(&mut s, "out.json"), "[true,3,3]");
    assert_eq!(eval(&mut s, "out.buffer"), r#"[true,123,"{\"items"]"#);
    assert_eq!(eval(&mut s, "out.blob[1] + ':' + (out.blob[0] > 20)"), "application/json:true");
    assert_eq!(eval(&mut s, "out.parseError"), "null");
    // `responseText` is only readable for text responses.
    assert_eq!(eval(&mut s, "(() => { const x = new XMLHttpRequest(); x.open('GET', 'data:text/plain,x'); x.responseType = 'blob'; try { x.responseText; return 'no'; } catch (e) { return e.name; } })()"), "InvalidStateError");
}

#[test]
fn xmlhttprequest_abort_timeout_and_the_network_permission() {
    // A server that never answers in time: 250 ms is far past this test's abort and timeout.
    let (port, _requests) = record_server(|_| {
        std::thread::sleep(Duration::from_millis(250));
        ("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_string(), Vec::new())
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    s.js
        .run_script(
            "t",
            &format!(
                "globalThis.log = [];
                 const a = new XMLHttpRequest();
                 a.open('GET', 'http://127.0.0.1:{port}/slow');
                 a.onloadstart = () => log.push('a:start');
                 a.onabort = () => log.push('a:abort:' + a.readyState + ':' + a.status);
                 a.onloadend = () => log.push('a:end');
                 a.onload = () => log.push('a:load');
                 a.send();
                 setTimeout(() => a.abort(), 20);
                 globalThis.afterAbort = null;
                 const t = new XMLHttpRequest();
                 t.open('GET', 'http://127.0.0.1:{port}/slow');
                 t.timeout = 25;
                 t.ontimeout = () => log.push('t:timeout:' + t.readyState + ':' + t.status);
                 t.onload = () => log.push('t:load');
                 t.onreadystatechange = () => log.push('t:rs' + t.readyState);
                 t.send();
                 globalThis.timedOut = () => log.push('t:end');"
            ),
        )
        .unwrap();
    pump(&mut s, 400);
    let log = eval(&mut s, "log");
    assert!(log.contains("a:start"), "{log}");
    assert!(log.contains("a:abort:4:0"), "{log}");
    assert!(!log.contains("a:load"), "an aborted request must not load: {log}");
    assert!(log.contains("t:timeout:4:0"), "{log}");
    assert!(!log.contains("t:load"), "a timed-out request must not load: {log}");
    assert_eq!(eval(&mut s, "(() => { const x = new XMLHttpRequest(); x.open('GET', 'data:text/plain,x'); x.send(); x.abort(); return x.readyState; })()"), "0");

    // Same permission gate as fetch: with `permissions.network` off, no request leaves the machine.
    let mut s = session("<html><body></body></html>", "");
    s.js
        .run_script(
            "t",
            &format!(
                "globalThis.out = [];
                 const x = new XMLHttpRequest();
                 x.open('GET', 'http://127.0.0.1:{port}/blocked');
                 x.onerror = () => out.push('error:' + x.readyState + ':' + x.status + ':' + x.responseText);
                 x.send();
                 fetch('http://127.0.0.1:{port}/blocked').then(() => out.push('fetch:ok'), e => out.push('fetch:rejected'));"
            ),
        )
        .unwrap();
    pump(&mut s, 120);
    assert_eq!(eval(&mut s, "out.includes('error:4:0:')"), "true");
    assert_eq!(eval(&mut s, "out.includes('fetch:rejected')"), "true");
}

#[test]
fn session_cookie_jar_round_trip() {
    let (port, _server) = http_server(|req| {
        let cookie = req.lines().find(|l| l.to_ascii_lowercase().starts_with("cookie:")).unwrap_or("no-cookie").to_string();
        let body = if cookie == "no-cookie" { "no-cookie:first".to_string() } else { format!("{cookie}:second") };
        let mut head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
        if cookie == "no-cookie" {
            head.push_str("Set-Cookie: session=abc123; Path=/\r\n");
        }
        (format!("{head}\r\n").into_bytes(), body.into_bytes())
    });
    let mut s = session("<html><body></body></html>", "");
    s.js.host.borrow_mut().permissions.network = true;
    s.js
        .run_script(
            "t",
            &format!(
                "fetch('http://127.0.0.1:{port}/a').then(r => r.text()).then(t => {{ globalThis.first = t; return fetch('http://127.0.0.1:{port}/b').then(r => r.text()); }}).then(t => {{ globalThis.second = t; }});"
            ),
        )
        .unwrap();
    pump(&mut s, 120);
    assert_eq!(eval(&mut s, "first"), "no-cookie:first");
    assert!(eval(&mut s, "second").contains("session=abc123"), "{}", eval(&mut s, "second"));
}

#[test]
fn concurrent_window_sessions_release_contexts_and_scene_snapshots() {
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || {
                let b = bundle(
                    "<button id=b>focus</button><canvas id=c width=16 height=16></canvas>",
                    "",
                );
                for cycle in 0..10 {
                    let mut s = Session::new_in_memory(
                        &b,
                        Box::new(MemoryClipboard::default()),
                        (80., 80., 1.),
                    )
                    .unwrap();
                    let marker = thread * 10 + cycle;
                    s.js.run_script(
                        "setup",
                        &format!(
                            r#"
                        globalThis.marker = {marker};
                        const button = document.getElementById('b');
                        button.addEventListener('click', () => marker++);
                        button.focus();
                        button.click();
                        setTimeout(() => marker += 100, 0);
                        setInterval(() => marker++, 60000);
                        RendrixScene.createScene('c', Rendrix3D.createBoxScene({{}}));
                    "#
                        ),
                    )
                    .unwrap();
                    s.frame();
                    assert_eq!(eval(&mut s, "marker"), (marker + 101).to_string());
                    assert_eq!(eval(&mut s, "document.activeElement.id"), "b");
                    let engine = std::rc::Rc::downgrade(&s.engine);
                    let host = std::rc::Rc::downgrade(&s.js.host);
                    let scenes = std::sync::Arc::downgrade(
                        s.engine.borrow().display_list().scenes.as_ref().unwrap(),
                    );
                    drop(s);
                    assert!(host.upgrade().is_none() && engine.upgrade().is_none());
                    assert!(scenes.upgrade().is_none());
                }
            });
        }
    });
}

#[test]
fn repeated_secondary_windows_cannot_replace_primary_scene() {
    let b = bundle(
        "<style>body{margin:0}canvas{display:block;width:64px;height:64px}</style><canvas id=c data-3d width=64 height=64></canvas>",
        "",
    );
    if rendrix_gfx::GpuContext::headless().is_err() {
        return;
    }
    let mut primary = Headless::new(&b, (64, 64), 1.).unwrap();
    primary
        .session
        .js
        .run_script(
            "primary",
            "RendrixScene.createScene('c', Rendrix3D.createBoxScene({color:[1,0,0,1]}));",
        )
        .unwrap();
    let red = primary.screenshot().pixel(32, 32);
    assert!(red[0] > red[2]);
    for _ in 0..3 {
        let mut child = primary.open_secondary(&b).unwrap();
        child
            .session
            .js
            .run_script(
                "child",
                "RendrixScene.createScene('c', Rendrix3D.createBoxScene({color:[0,0,1,1]}));",
            )
            .unwrap();
        let blue = child.screenshot().pixel(32, 32);
        assert!(blue[2] > blue[0]);
        assert_eq!(primary.screenshot().pixel(32, 32), red);
        drop(child);
        assert_eq!(primary.screenshot().pixel(32, 32), red);
    }
}
