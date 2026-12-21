//! End-to-end integration tests for Rendrix Native Platform Expansion APIs
//! (Phases 1–13): Web Platform APIs, full SubtleCrypto, Streams, CompressionStream,
//! extended FS, System APIs, async SQLite, KV/IndexedDB, Networking, Security/Permissions,
//! Mobile capability reporting, Desktop WindowCommands, and DevTools Diagnostics.

use rendrix_js::WindowCommand;
use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::devtools_protocol::{encode_png, DevtoolsServer};
use rendrix_runtime::inspector;
use rendrix_runtime::session::{MemoryClipboard, Session};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{connect, Message};

fn make_bundle(main_js: &str, perms_json: &str) -> AppBundle {
    let raw = format!(
        r#"{{"format":"rendrix-app/1","name":"expansion-it","html":"<html><body><script type=module src=main.js></script></body></html>","width":400,"height":300,"permissions":{perms_json}}}"#
    );
    let mut b = AppBundle::from_json(&raw).unwrap();
    b.modules.insert("main.js".into(), main_js.to_string());
    b
}

fn new_session(main_js: &str, perms_json: &str) -> Session {
    let mut s = Session::new_in_memory(&make_bundle(main_js, perms_json), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).expect("session");
    s.js.host.borrow_mut().echo_console = false;
    s.frame();
    s
}

fn eval_json(s: &mut Session, expr: &str) -> Value {
    let out = s
        .js
        .eval(&format!("(()=>JSON.stringify({expr}))()"))
        .unwrap_or_else(|e| panic!("eval failed for {expr}: {e}"));
    match out {
        rendrix_js::Val::Str(text) => serde_json::from_str(&text).unwrap_or_else(|e| panic!("bad json {text}: {e}")),
        other => panic!("unexpected eval result for {expr}: {other:?}"),
    }
}

fn wait_until(s: &mut Session, expr: &str, max_ms: u64) -> Value {
    let deadline = Instant::now() + Duration::from_millis(max_ms);
    loop {
        s.frame();
        let v = eval_json(s, expr);
        if !v.is_null() && v != json!(false) && v != json!("pending") {
            return v;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {expr}; last value={v}, errors={:?}", s.js.take_errors());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn web_platform_streams_compression_channels_urlpattern_and_crypto() {
    let js = r#"
        import { store, features, security } from 'rendrix';
        globalThis.res = 'pending';
        (async () => {
            // 1. Named store export fix + features
            if (typeof store.quota !== 'number' || !features.has('subtleCrypto') || features.has('wasm')) {
                throw new Error('store or features mismatch');
            }
            // 2. Streams + CompressionStream / DecompressionStream
            const input = new TextEncoder().encode('rendrix-stream-payload-'.repeat(40));
            const cs = new CompressionStream('gzip');
            const ds = new DecompressionStream('gzip');
            const src = new ReadableStream({ start(c) { c.enqueue(input); c.close(); } });
            const reader = src.pipeThrough(cs).pipeThrough(ds).getReader();
            const outParts = [];
            while (true) {
                const { value, done } = await reader.read();
                if (done) break;
                outParts.push(value);
            }
            const total = outParts.reduce((n, p) => n + p.byteLength, 0);
            const merged = new Uint8Array(total);
            let off = 0;
            for (const p of outParts) { merged.set(p, off); off += p.byteLength; }
            const roundtrip = new TextDecoder().decode(merged);
            if (roundtrip !== new TextDecoder().decode(input)) throw new Error('gzip stream mismatch');
            // 3. MessageChannel & BroadcastChannel
            const mc = new MessageChannel();
            const mcGot = await new Promise(r => { mc.port2.onmessage = e => r(e.data); mc.port1.postMessage({ ok: 42 }); });
            const bc1 = new BroadcastChannel('it-chan');
            const bc2 = new BroadcastChannel('it-chan');
            const bcGot = await new Promise(r => { bc2.onmessage = e => r(e.data); bc1.postMessage('hello-bc'); });
            bc1.close(); bc2.close();
            // 4. URLPattern
            const pat = new URLPattern({ pathname: '/users/:id' });
            const m = pat.exec('https://rendrix.dev/users/99');
            // 5. PerformanceObserver
            let obsSeen = 0;
            const po = new PerformanceObserver(list => { obsSeen += list.getEntries().length; });
            po.observe({ entryTypes: ['mark', 'measure'] });
            performance.mark('a');
            performance.mark('b');
            performance.measure('ab', 'a', 'b');
            await Promise.resolve();
            po.disconnect();
            // 6. Full SubtleCrypto (AES-GCM, Ed25519, PBKDF2, bulk getRandomValues)
            const rand = new Uint8Array(128);
            crypto.getRandomValues(rand);
            const aesKey = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
            const iv = crypto.getRandomValues(new Uint8Array(12));
            const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, aesKey, new TextEncoder().encode('secret-msg'));
            const pt = new TextDecoder().decode(await crypto.subtle.decrypt({ name: 'AES-GCM', iv }, aesKey, ct));
            const ed = await crypto.subtle.generateKey({ name: 'Ed25519' }, true, ['sign', 'verify']);
            const msg = new TextEncoder().encode('signed-payload');
            const sig = await crypto.subtle.sign({ name: 'Ed25519' }, ed.privateKey, msg);
            const valid = await crypto.subtle.verify({ name: 'Ed25519' }, ed.publicKey, sig, msg);
            const rawPub = await crypto.subtle.exportKey('raw', ed.publicKey);
            const secOk = security.verifyEd25519(rawPub, msg, sig);
            // 7. structuredClone enhancements
            const clonedUrl = structuredClone(new URL('https://example.com/x'));
            const crc = security.crc32(new TextEncoder().encode('123456789'));
            globalThis.res = { mcGot: mcGot.ok, bcGot, userId: m.pathname.groups.id, obsSeen, pt, valid, secOk, clonedHref: clonedUrl.href, crc };
        })().catch(e => { globalThis.res = { err: String(e) }; });
    "#;
    let mut s = new_session(js, "{}");
    let v = wait_until(&mut s, "globalThis.res", 5000);
    assert_eq!(v["mcGot"], 42, "{v}");
    assert_eq!(v["bcGot"], "hello-bc", "{v}");
    assert_eq!(v["userId"], "99", "{v}");
    assert!(v["obsSeen"].as_u64().unwrap() >= 3, "{v}");
    assert_eq!(v["pt"], "secret-msg", "{v}");
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(v["secOk"], true, "{v}");
    assert_eq!(v["clonedHref"], "https://example.com/x", "{v}");
    assert_eq!(v["crc"], 0xcbf4_3926u32, "{v}");
}

#[test]
fn fs_sys_db_kv_idb_permissions_and_window_commands() {
    let dir: PathBuf = std::env::temp_dir().join(format!("rendrix-expansion-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dstr = dir.to_string_lossy().replace('\\', "/");
    let perms = json!({
        "fs_read": [dstr],
        "fs_write": [dstr],
        "network": true,
        "network_allowlist": ["127.0.0.1"],
        "network_server": true,
    })
    .to_string();
    let js = format!(
        r#"
        import {{ fs, sys, env, process, db, kv, preferences, mobile, window as rwin, permissions }} from 'rendrix';
        globalThis.out = 'pending';
        (async () => {{
            const root = {root:?};
            // FS expansion
            await fs.mkdir(root + '/sub', {{ recursive: true }});
            await fs.writeFileAtomic(root + '/sub/a.txt', 'hello-atomic');
            const st = await fs.stat(root + '/sub/a.txt');
            const sum = await fs.checksum(root + '/sub/a.txt', 'sha-256');
            const zipCount = await fs.zipCreate(root + '/sub', root + '/sub.zip');
            await fs.zipExtract(root + '/sub.zip', root + '/out');
            const unzipped = await fs.readTextFile(root + '/out/a.txt');
            const mm = await fs.openMmap(root + '/sub/a.txt');
            const mmTxt = new TextDecoder().decode(mm.read(0, mm.size));
            mm.close();
            // Sys APIs
            const info = sys.info();
            const cpu = sys.cpu();
            let envDenied = false;
            try {{ env.get('PATH'); }} catch (_) {{ envDenied = true; }}
            let procDenied = false;
            try {{ process.spawn('echo', ['hi']); }} catch (_) {{ procDenied = true; }}
            // Async SQLite + migrations + transaction
            const conn = await db.open(':memory:');
            await conn.migrate([{{ version: 1, name: 'init', sql: 'CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT);' }}]);
            await conn.transaction(async c => {{
                await c.run('INSERT INTO notes (text) VALUES (?1)', ['alpha']);
                await c.run('INSERT INTO notes (text) VALUES (?1)', ['beta']);
            }});
            const rows = await conn.all('SELECT text FROM notes ORDER BY id');
            conn.close();
            // KV + Preferences + IndexedDB
            kv.set('k1', 'v1');
            preferences.set('theme', 'dark');
            const idbReq = indexedDB.open('appdb', 1);
            idbReq.onupgradeneeded = e => e.target.result.createObjectStore('items');
            const idbVal = await new Promise(res => {{
                idbReq.onsuccess = e => {{
                    const d = e.target.result;
                    const tx = d.transaction(['items'], 'readwrite');
                    tx.objectStore('items').put({{ name: 'widget' }}, 'w1');
                    const g = tx.objectStore('items').get('w1');
                    g.onsuccess = ev => res(ev.target.result);
                }};
            }});
            // Mobile truthful capability report
            const mob = mobile.capabilities();
            // Network allowlist check (example.com blocked)
            let hostBlocked = false;
            try {{ await fetch('https://example.com'); }} catch (_) {{ hostBlocked = true; }}
            // Window command forwarding
            rwin.setAlwaysOnTop(true);
            rwin.setMinSize(320, 240);
            // Permission revocation
            const revoked = permissions.revoke('network');
            globalThis.out = {{
                stSize: st.size, sumLen: sum.length, zipCount, unzipped, mmTxt,
                hasPlatform: typeof info.platform === 'string', cores: cpu.cores,
                envDenied, procDenied, rows: rows.map(r => r.text),
                kvVal: kv.get('k1'), pref: preferences.get('theme'), idbName: idbVal.name,
                mobExp: mob.experimental, mobHaptics: mob.capabilities.haptics,
                hostBlocked, revoked, netNow: permissions.manifest().network,
            }};
        }})().catch(e => {{ globalThis.out = {{ err: String(e) }}; }});
        "#,
        root = dstr
    );
    let mut s = new_session(&js, &perms);
    let v = wait_until(&mut s, "globalThis.out", 5000);
    assert_eq!(v["unzipped"], "hello-atomic", "{v}");
    assert_eq!(v["mmTxt"], "hello-atomic", "{v}");
    assert_eq!(v["sumLen"], 64, "{v}");
    assert_eq!(v["envDenied"], true, "{v}");
    assert_eq!(v["procDenied"], true, "{v}");
    assert_eq!(v["rows"], json!(["alpha", "beta"]), "{v}");
    assert_eq!(v["kvVal"], "v1", "{v}");
    assert_eq!(v["pref"], "dark", "{v}");
    assert_eq!(v["idbName"], "widget", "{v}");
    assert_eq!(v["mobExp"], true, "{v}");
    assert_eq!(v["mobHaptics"], false, "{v}");
    assert_eq!(v["hostBlocked"], true, "{v}");
    assert_eq!(v["revoked"], true, "{v}");
    assert_eq!(v["netNow"], false, "{v}");

    let frame = s.frame();
    let _ = frame;
    let _ = fs::remove_dir_all(&dir);
    let _ = WindowCommand::Minimize;
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn devtools_exposes_diagnostics_resources_memory_and_permissions() {
    let bundle = make_bundle("console.log('diag-ready');", r#"{"network":true,"network_allowlist":["127.0.0.1"]}"#);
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
            let out = server.poll(&mut session, &mut |_s| encode_png(&[0, 0, 0, 255], 1, 1));
            if out.close_requested { break; }
            session.frame();
            thread::sleep(Duration::from_millis(5));
        }
    });

    let (mut ws, _) = connect(format!("ws://127.0.0.1:{port}/devtools/page/1")).unwrap();
    ws.send(Message::Text(json!({ "id": 1, "method": "Rendrix.getDiagnosticsReport" }).to_string().into())).unwrap();
    let reply = loop {
        match ws.read().unwrap() {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["id"] == 1 { break v; }
            }
            _ => {}
        }
    };
    let report = &reply["result"];
    assert!(report["resources"]["cryptoKeys"].is_number(), "{report}");
    assert_eq!(report["permissions"]["network"], true, "{report}");
    assert_eq!(report["permissions"]["network_allowlist"], json!(["127.0.0.1"]), "{report}");
    assert!(report["memory"]["memoryUsedSize"].is_number(), "{report}");

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = inspector::MAX_NODES;
}
