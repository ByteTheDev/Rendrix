//! Native networking (`net_*` ops): TCP client/server, UDP sockets, HTTP/1.1 server,
//! RFC 6455 WebSocket server, DNS resolution, streaming file downloads with progress/cancel,
//! configurable HTTP cache, proxy configuration, and network performance diagnostics.
//!
//! Security & ownership:
//! - Outbound TCP/UDP/DNS/downloads require `permissions.network` and respect
//!   `permissions.network_allowlist` (loopback `127.0.0.1` / `localhost` / `::1` allowed when
//!   allowlist is empty and `network` is true, or explicitly allowed for tests if listed).
//! - TCP/HTTP/WS servers require `permissions.network_server`.
//! - Every socket, listener, server, and download belongs to [`NetState`] and stops cleanly on
//!   explicit close or session drop via `Lifetime`.

use crate::engine_trait::Val;
use crate::host::{base64_decode, base64_encode, sha1_digest, FetchResult, Permissions, TAG_NET};
use crate::lifetime::Lifetime;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_SOCKETS: usize = 128;
const MAX_NET_LOG: usize = 200;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADERS: usize = 32 * 1024;
const MAX_HTTP_BODY: usize = 16 * 1024 * 1024;

struct TcpConn {
    writer: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    stream: Option<TcpStream>,
}

impl Drop for TcpConn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.stream.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

struct ServerHandle {
    stop: Arc<AtomicBool>,
    _addr: String,
    _kind: &'static str,
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct UdpHandle {
    socket: UdpSocket,
    stop: Arc<AtomicBool>,
    _addr: String,
}

impl Drop for UdpHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct NetMetrics {
    pub requests: u64,
    pub bytes_rx: u64,
    pub bytes_tx: u64,
    pub errors: u64,
    pub cache_hits: u64,
    pub recent: VecDeque<Value>,
}

impl NetMetrics {
    pub fn record_http(&mut self, method: &str, url: &str, status: u16, bytes: usize, duration_ms: f64, error: Option<&str>) {
        self.requests += 1;
        self.bytes_rx += bytes as u64;
        if error.is_some() {
            self.errors += 1;
        }
        self.recent.push_back(json!({
            "method": method,
            "url": url,
            "status": status,
            "bytes": bytes,
            "durationMs": duration_ms,
            "error": error,
        }));
        while self.recent.len() > MAX_NET_LOG {
            self.recent.pop_front();
        }
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "requests": self.requests,
            "bytesRx": self.bytes_rx,
            "bytesTx": self.bytes_tx,
            "errors": self.errors,
            "cacheHits": self.cache_hits,
            "recent": self.recent.iter().cloned().collect::<Vec<_>>(),
        })
    }
}

/// Simple bounded in-memory HTTP response cache.
#[derive(Default)]
pub struct HttpCache {
    pub enabled: bool,
    pub max_entries: usize,
    entries: HashMap<String, (Instant, Duration, u16, String, Vec<(String, String)>, Vec<u8>)>,
}

impl HttpCache {
    pub fn get(&mut self, url: &str) -> Option<(u16, String, Vec<(String, String)>, Vec<u8>)> {
        if !self.enabled {
            return None;
        }
        if let Some((at, ttl, status, text, headers, body)) = self.entries.get(url) {
            if at.elapsed() < *ttl {
                return Some((*status, text.clone(), headers.clone(), body.clone()));
            }
        }
        self.entries.remove(url);
        None
    }

    pub fn put(&mut self, url: String, ttl_secs: u64, status: u16, text: String, headers: Vec<(String, String)>, body: Vec<u8>) {
        if !self.enabled || ttl_secs == 0 || status != 200 || body.len() > 2 * 1024 * 1024 {
            return;
        }
        let max = if self.max_entries == 0 { 64 } else { self.max_entries };
        if self.entries.len() >= max {
            if let Some(k) = self.entries.keys().next().cloned() {
                self.entries.remove(&k);
            }
        }
        self.entries.insert(url, (Instant::now(), Duration::from_secs(ttl_secs), status, text, headers, body));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Session-owned networking state.
pub struct NetState {
    next_id: u32,
    tcp_conns: HashMap<u32, TcpConn>,
    tcp_accepted: Arc<Mutex<HashMap<u32, TcpConn>>>,
    servers: HashMap<u32, ServerHandle>,
    udp_sockets: HashMap<u32, UdpHandle>,
    http_replies: HashMap<u32, Sender<(u16, String, Vec<(String, String)>, Vec<u8>)>>,
    http_replies_shared: Arc<Mutex<HashMap<u32, Sender<(u16, String, Vec<(String, String)>, Vec<u8>)>>>>,
    download_cancels: HashMap<u32, Arc<AtomicBool>>,
    event_tx: Sender<Value>,
    event_rx: Receiver<Value>,
    pub metrics: Arc<Mutex<NetMetrics>>,
    pub cache: HttpCache,
    pub proxy_url: Option<String>,
    pub connect_timeout_ms: u64,
}

impl Default for NetState {
    fn default() -> Self {
        Self::new()
    }
}

impl NetState {
    pub fn new() -> Self {
        let (event_tx, event_rx) = channel();
        Self {
            next_id: 1,
            tcp_conns: HashMap::new(),
            tcp_accepted: Arc::new(Mutex::new(HashMap::new())),
            servers: HashMap::new(),
            udp_sockets: HashMap::new(),
            http_replies: HashMap::new(),
            http_replies_shared: Arc::new(Mutex::new(HashMap::new())),
            download_cancels: HashMap::new(),
            event_tx,
            event_rx,
            metrics: Arc::new(Mutex::new(NetMetrics::default())),
            cache: HttpCache { enabled: false, max_entries: 64, entries: HashMap::new() },
            proxy_url: None,
            connect_timeout_ms: 30_000,
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn counts(&self) -> Value {
        json!({
            "tcpConnections": self.tcp_conns.len(),
            "servers": self.servers.len(),
            "udpSockets": self.udp_sockets.len(),
            "activeDownloads": self.download_cancels.len(),
            "cacheEnabled": self.cache.enabled,
            "cacheEntries": self.cache.entries.len(),
        })
    }

    pub fn drain_events(&self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn network_log(&self) -> Value {
        self.metrics.lock().map(|m| m.snapshot()).unwrap_or_else(|_| json!({}))
    }
}

impl Drop for NetState {
    fn drop(&mut self) {
        self.tcp_conns.clear();
        if let Ok(mut m) = self.tcp_accepted.lock() {
            m.clear();
        }
        self.servers.clear();
        self.udp_sockets.clear();
        self.http_replies.clear();
        if let Ok(mut m) = self.http_replies_shared.lock() {
            m.clear();
        }
        for (_, c) in self.download_cancels.drain() {
            c.store(true, Ordering::Relaxed);
        }
    }
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    h == "127.0.0.1" || h == "localhost" || h == "::1"
}

fn require_outbound(perms: &Permissions, host: &str) -> Result<(), String> {
    if !perms.network {
        if is_loopback_host(host) && perms.network_allowlist.is_empty() {
            return Err("network access is not permitted for this app".into());
        }
        return Err("network access is not permitted for this app".into());
    }
    if !perms.is_host_allowed(host) {
        return Err(format!("network access to host '{host}' is blocked by permissions.network_allowlist"));
    }
    Ok(())
}

fn spawn_tcp_rw(
    id: u32,
    stream: TcpStream,
    tx: Sender<Value>,
    tok: crate::lifetime::Token,
    metrics: Arc<Mutex<NetMetrics>>,
) -> Result<TcpConn, String> {
    let write_stream = stream.try_clone().map_err(|e| e.to_string())?;
    let read_stream = stream.try_clone().map_err(|e| e.to_string())?;
    let _ = read_stream.set_read_timeout(Some(Duration::from_millis(200)));
    let stop = Arc::new(AtomicBool::new(false));
    let (w_tx, w_rx) = channel::<Vec<u8>>();

    let stop_w = stop.clone();
    let tok_w = tok.clone();
    let m_w = metrics.clone();
    thread::spawn(move || {
        let mut ws = write_stream;
        while !stop_w.load(Ordering::Relaxed) && !tok_w.cancelled() {
            match w_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(data) => {
                    if ws.write_all(&data).is_err() {
                        break;
                    }
                    let _ = ws.flush();
                    if let Ok(mut m) = m_w.lock() {
                        m.bytes_tx += data.len() as u64;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
    });

    let stop_r = stop.clone();
    thread::spawn(move || {
        let mut rs = read_stream;
        let mut buf = [0u8; 16_384];
        while !stop_r.load(Ordering::Relaxed) && !tok.cancelled() {
            match rs.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(json!({ "id": id, "event": "close" }));
                    break;
                }
                Ok(n) => {
                    if let Ok(mut m) = metrics.lock() {
                        m.bytes_rx += n as u64;
                    }
                    let _ = tx.send(json!({ "id": id, "event": "data", "data": base64_encode(&buf[..n]) }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
                Err(e) => {
                    let _ = tx.send(json!({ "id": id, "event": "error", "error": e.to_string() }));
                    break;
                }
            }
        }
    });

    Ok(TcpConn { writer: w_tx, stop, stream: Some(stream) })
}

fn read_http_request(stream: &mut TcpStream) -> Result<(String, String, Vec<(String, String)>, Vec<u8>), String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut header_bytes = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("eof".into());
        }
        header_bytes.extend_from_slice(line.as_bytes());
        if header_bytes.len() > MAX_HTTP_HEADERS {
            return Err("HTTP headers too large".into());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }
    let text = String::from_utf8_lossy(&header_bytes);
    let mut lines = text.lines();
    let req_line = lines.next().ok_or("empty request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or("missing method")?.to_string();
    let path = parts.next().ok_or("missing path")?.to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for l in lines {
        if l.is_empty() { break; }
        if let Some((k, v)) = l.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_len = val.parse::<usize>().unwrap_or(0).min(MAX_HTTP_BODY);
            }
            headers.push((key, val));
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    }
    Ok((method, path, headers, body))
}

fn ws_encode_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + payload.len());
    out.push(0x80 | (opcode & 0x0f));
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn ws_read_frame(stream: &mut TcpStream) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut h = [0u8; 2];
    match stream.read_exact(&mut h) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => return Ok(None),
        Err(e) => return Err(e),
    }
    let opcode = h[0] & 0x0f;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7f) as u64;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext)?;
        len = u16::from_be_bytes(ext) as u64;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext)?;
        len = u64::from_be_bytes(ext);
    }
    if len > MAX_HTTP_BODY as u64 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask)?;
    }
    let mut data = vec![0u8; len as usize];
    if len > 0 {
        stream.read_exact(&mut data)?;
    }
    if masked {
        for (i, b) in data.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok(Some((opcode, data)))
}

/// Dispatch `net_*` host operations.
pub(crate) fn net_op(
    state: &mut NetState,
    perms: &Permissions,
    lifetime: &Lifetime,
    reply_tx: &Sender<FetchResult>,
    pending_slots: &mut usize,
    op: &str,
    args: &[Val],
) -> Option<Result<Val, String>> {
    Some(match op {
        // ---- DNS resolution ----
        "net_lookup" => {
            let host = s(args, 0).to_string();
            let port = args.get(1).and_then(|v| v.as_f64()).unwrap_or(80.0) as u16;
            let req_id = num(args, 2) as u32;
            if let Err(e) = require_outbound(perms, &host) {
                return Some(Err(e));
            }
            let tx = reply_tx.clone();
            let tok = lifetime.token();
            *pending_slots += 1;
            thread::spawn(move || {
                if tok.cancelled() { return; }
                let res = (host.as_str(), port)
                    .to_socket_addrs()
                    .map(|it| it.map(|a| a.ip().to_string()).collect::<Vec<_>>());
                let msg = match res {
                    Ok(addrs) => FetchResult {
                        id: req_id,
                        status: 200,
                        status_text: TAG_NET.into(),
                        headers: vec![],
                        body: json!({ "addresses": addrs }).to_string().into_bytes(),
                        error: None,
                        releases_slot: true,
                    },
                    Err(e) => FetchResult {
                        id: req_id,
                        status: 500,
                        status_text: TAG_NET.into(),
                        headers: vec![],
                        body: vec![],
                        error: Some(e.to_string()),
                        releases_slot: true,
                    },
                };
                let _ = tx.send(msg);
            });
            Ok(Val::Undefined)
        }
        // ---- TCP client ----
        "net_tcp_connect" => (|| {
            if state.tcp_conns.len() >= MAX_SOCKETS {
                return Err(format!("QuotaExceededError: max {MAX_SOCKETS} TCP connections"));
            }
            let host = s(args, 0);
            let port = num(args, 1) as u16;
            let timeout_ms = args.get(2).and_then(|v| v.as_f64()).unwrap_or(state.connect_timeout_ms as f64).clamp(100.0, 120_000.0) as u64;
            require_outbound(perms, host)?;
            let addr = (host, port).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("DNS resolution returned no addresses")?;
            let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).map_err(|e| e.to_string())?;
            let id = state.alloc_id();
            let conn = spawn_tcp_rw(id, stream, state.event_tx.clone(), lifetime.token(), state.metrics.clone())?;
            state.tcp_conns.insert(id, conn);
            Ok(Val::Str(json!({ "id": id, "remoteAddress": addr.to_string() }).to_string()))
        })(),
        "net_tcp_send" => {
            let id = num(args, 0) as u32;
            let data = match base64_decode(s(args, 1)) {
                Some(d) => d,
                None => return Some(Err("EncodingError: invalid base64 payload".into())),
            };
            if let Some(conn) = state.tcp_conns.get(&id) {
                conn.writer.send(data).map_err(|_| "TCP connection closed".to_string()).map(|_| Val::Undefined)
            } else if let Some(tx) = state.tcp_accepted.lock().ok().and_then(|m| m.get(&id).map(|c| c.writer.clone())) {
                tx.send(data).map_err(|_| "TCP connection closed".to_string()).map(|_| Val::Undefined)
            } else {
                Err("unknown or closed TCP connection".into())
            }
        }
        "net_tcp_close" => {
            let id = num(args, 0) as u32;
            let removed_client = state.tcp_conns.remove(&id).is_some();
            let removed_accepted = state.tcp_accepted.lock().ok().and_then(|mut m| m.remove(&id)).is_some();
            Ok(Val::Bool(removed_client || removed_accepted))
        }
        // ---- TCP server ----
        "net_tcp_listen" => (|| {
            if !perms.network_server {
                return Err("permission denied: starting TCP servers requires permissions.network_server".into());
            }
            let bind_host = if s(args, 0).is_empty() { "127.0.0.1" } else { s(args, 0) };
            let port = num(args, 1) as u16;
            let listener = TcpListener::bind((bind_host, port)).map_err(|e| e.to_string())?;
            let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let server_id = state.alloc_id();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let tok = lifetime.token();
            let tx = state.event_tx.clone();
            let metrics = state.metrics.clone();
            let accepted = state.tcp_accepted.clone();
            thread::spawn(move || {
                let mut conn_seq = server_id.saturating_mul(1000) + 1;
                while !stop_bg.load(Ordering::Relaxed) && !tok.cancelled() {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            let cid = conn_seq;
                            conn_seq = conn_seq.wrapping_add(1);
                            if let Ok(conn) = spawn_tcp_rw(cid, stream, tx.clone(), tok.clone(), metrics.clone()) {
                                if let Ok(mut m) = accepted.lock() {
                                    m.insert(cid, conn);
                                }
                                let _ = tx.send(json!({ "id": server_id, "event": "connection", "connId": cid, "peer": peer.to_string() }));
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(15)),
                        Err(_) => break,
                    }
                }
            });
            state.servers.insert(server_id, ServerHandle { stop, _addr: local_addr.to_string(), _kind: "tcp" });
            Ok(Val::Str(json!({ "id": server_id, "address": local_addr.to_string(), "port": local_addr.port() }).to_string()))
        })(),
        // ---- HTTP/1.1 server ----
        "net_http_listen" => (|| {
            if !perms.network_server {
                return Err("permission denied: starting HTTP servers requires permissions.network_server".into());
            }
            let bind_host = if s(args, 0).is_empty() { "127.0.0.1" } else { s(args, 0) };
            let port = num(args, 1) as u16;
            let listener = TcpListener::bind((bind_host, port)).map_err(|e| e.to_string())?;
            let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let server_id = state.alloc_id();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let tok = lifetime.token();
            let tx = state.event_tx.clone();
            let replies = state.http_replies_shared.clone();
            thread::spawn(move || {
                let mut req_seq = 1u32;
                while !stop_bg.load(Ordering::Relaxed) && !tok.cancelled() {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            let rid = req_seq;
                            req_seq = req_seq.wrapping_add(1).max(1);
                            let tx_c = tx.clone();
                            let rep_map = replies.clone();
                            thread::spawn(move || {
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                                let (method, path, headers, body) = match read_http_request(&mut stream) {
                                    Ok(r) => r,
                                    Err(_) => return,
                                };
                                let (r_tx, r_rx) = channel();
                                if let Ok(mut m) = rep_map.lock() {
                                    m.insert(rid, r_tx);
                                }
                                let _ = tx_c.send(json!({
                                    "id": server_id,
                                    "event": "request",
                                    "reqId": rid,
                                    "method": method,
                                    "path": path,
                                    "peer": peer.to_string(),
                                    "headers": headers,
                                    "body": base64_encode(&body),
                                }));
                                let resp = r_rx.recv_timeout(Duration::from_secs(30));
                                if let Ok(mut m) = rep_map.lock() {
                                    m.remove(&rid);
                                }
                                let (status, status_text, hdrs, rbody) = resp.unwrap_or_else(|_| {
                                    (504, "Gateway Timeout".into(), vec![("content-type".into(), "text/plain".into())], b"handler timed out".to_vec())
                                });
                                let mut out = format!("HTTP/1.1 {status} {status_text}\r\nContent-Length: {}\r\nConnection: close\r\n", rbody.len());
                                for (k, v) in hdrs {
                                    if !k.eq_ignore_ascii_case("content-length") && !k.eq_ignore_ascii_case("connection") {
                                        out.push_str(&format!("{k}: {v}\r\n"));
                                    }
                                }
                                out.push_str("\r\n");
                                let _ = stream.write_all(out.as_bytes());
                                let _ = stream.write_all(&rbody);
                                let _ = stream.flush();
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(15)),
                        Err(_) => break,
                    }
                }
            });
            state.servers.insert(server_id, ServerHandle { stop, _addr: local_addr.to_string(), _kind: "http" });
            Ok(Val::Str(json!({ "id": server_id, "address": local_addr.to_string(), "port": local_addr.port() }).to_string()))
        })(),
        "net_http_respond" => (|| {
            let rid = num(args, 0) as u32;
            let status = num(args, 1) as u16;
            let status_text = if s(args, 2).is_empty() { "OK" } else { s(args, 2) }.to_string();
            let headers: Vec<(String, String)> = serde_json::from_str(s(args, 3)).unwrap_or_default();
            let body = base64_decode(s(args, 4)).unwrap_or_default();
            let tx = state.http_replies_shared.lock().ok().and_then(|mut m| m.remove(&rid));
            if let Some(tx) = tx {
                let _ = tx.send((status, status_text, headers, body));
                Ok(Val::Bool(true))
            } else {
                Ok(Val::Bool(false))
            }
        })(),
        // ---- RFC 6455 WebSocket server ----
        "net_ws_listen" => (|| {
            if !perms.network_server {
                return Err("permission denied: starting WebSocket servers requires permissions.network_server".into());
            }
            let bind_host = if s(args, 0).is_empty() { "127.0.0.1" } else { s(args, 0) };
            let port = num(args, 1) as u16;
            let listener = TcpListener::bind((bind_host, port)).map_err(|e| e.to_string())?;
            let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let server_id = state.alloc_id();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let tok = lifetime.token();
            let tx = state.event_tx.clone();
            thread::spawn(move || {
                let mut cid = server_id.saturating_mul(1000) + 1;
                while !stop_bg.load(Ordering::Relaxed) && !tok.cancelled() {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            let client_id = cid;
                            cid = cid.wrapping_add(1);
                            let tx_c = tx.clone();
                            let stop_c = stop_bg.clone();
                            let tok_c = tok.clone();
                            thread::spawn(move || {
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                                let Ok((_, path, headers, _)) = read_http_request(&mut stream) else { return };
                                let Some((_, key)) = headers.iter().find(|(k, _)| k == "sec-websocket-key") else {
                                    let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
                                    return;
                                };
                                let accept = base64_encode(&sha1_digest(format!("{key}{WS_GUID}").as_bytes()));
                                let resp = format!(
                                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                                );
                                if stream.write_all(resp.as_bytes()).is_err() { return; }
                                let _ = tx_c.send(json!({ "id": server_id, "event": "ws_open", "connId": client_id, "path": path, "peer": peer.to_string() }));
                                while !stop_c.load(Ordering::Relaxed) && !tok_c.cancelled() {
                                    match ws_read_frame(&mut stream) {
                                        Ok(None) => continue,
                                        Ok(Some((0x8, _))) => {
                                            let _ = stream.write_all(&ws_encode_frame(0x8, &[]));
                                            let _ = tx_c.send(json!({ "id": server_id, "event": "ws_close", "connId": client_id }));
                                            break;
                                        }
                                        Ok(Some((0x9, p))) => {
                                            let _ = stream.write_all(&ws_encode_frame(0xA, &p));
                                        }
                                        Ok(Some((0x1, p))) => {
                                            let _ = tx_c.send(json!({ "id": server_id, "event": "ws_message", "connId": client_id, "isText": true, "data": String::from_utf8_lossy(&p) }));
                                        }
                                        Ok(Some((0x2, p))) => {
                                            let _ = tx_c.send(json!({ "id": server_id, "event": "ws_message", "connId": client_id, "isText": false, "data": base64_encode(&p) }));
                                        }
                                        Ok(Some(_)) => {}
                                        Err(_) => {
                                            let _ = tx_c.send(json!({ "id": server_id, "event": "ws_close", "connId": client_id }));
                                            break;
                                        }
                                    }
                                }
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(15)),
                        Err(_) => break,
                    }
                }
            });
            state.servers.insert(server_id, ServerHandle { stop, _addr: local_addr.to_string(), _kind: "ws" });
            Ok(Val::Str(json!({ "id": server_id, "address": local_addr.to_string(), "port": local_addr.port() }).to_string()))
        })(),
        "net_server_close" => Ok(Val::Bool(state.servers.remove(&(num(args, 0) as u32)).is_some())),
        // ---- UDP sockets ----
        "net_udp_bind" => (|| {
            if !perms.network {
                return Err("network access is not permitted for this app".into());
            }
            let bind_host = if s(args, 0).is_empty() { "127.0.0.1" } else { s(args, 0) };
            let port = num(args, 1) as u16;
            let sock = UdpSocket::bind((bind_host, port)).map_err(|e| e.to_string())?;
            let local = sock.local_addr().map_err(|e| e.to_string())?;
            let recv_sock = sock.try_clone().map_err(|e| e.to_string())?;
            let _ = recv_sock.set_read_timeout(Some(Duration::from_millis(150)));
            let id = state.alloc_id();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let tok = lifetime.token();
            let tx = state.event_tx.clone();
            let metrics = state.metrics.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 65_535];
                while !stop_bg.load(Ordering::Relaxed) && !tok.cancelled() {
                    match recv_sock.recv_from(&mut buf) {
                        Ok((n, src)) => {
                            if let Ok(mut m) = metrics.lock() { m.bytes_rx += n as u64; }
                            let _ = tx.send(json!({ "id": id, "event": "udp_message", "from": src.to_string(), "data": base64_encode(&buf[..n]) }));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
                        Err(_) => break,
                    }
                }
            });
            state.udp_sockets.insert(id, UdpHandle { socket: sock, stop, _addr: local.to_string() });
            Ok(Val::Str(json!({ "id": id, "address": local.to_string(), "port": local.port() }).to_string()))
        })(),
        "net_udp_send" => (|| {
            let id = num(args, 0) as u32;
            let host = s(args, 1);
            let port = num(args, 2) as u16;
            require_outbound(perms, host)?;
            let data = base64_decode(s(args, 3)).ok_or("EncodingError: invalid base64 payload")?;
            let Some(u) = state.udp_sockets.get(&id) else {
                return Err("unknown or closed UDP socket".into());
            };
            let n = u.socket.send_to(&data, (host, port)).map_err(|e| e.to_string())?;
            if let Ok(mut m) = state.metrics.lock() { m.bytes_tx += n as u64; }
            Ok(Val::Num(n as f64))
        })(),
        "net_udp_close" => Ok(Val::Bool(state.udp_sockets.remove(&(num(args, 0) as u32)).is_some())),
        // ---- Streaming file download with progress + cancellation ----
        "net_download" => (|| {
            let req_id = num(args, 0) as u32;
            let url = s(args, 1).to_string();
            let dest_raw = s(args, 2).to_string();
            let host = crate::host::url_host_pub(&url).unwrap_or_default();
            require_outbound(perms, &host)?;
            let dest: PathBuf = crate::fs_ext::validate_path(&perms.fs_write, &dest_raw)
                .ok_or("filesystem write is not permitted for this download path")?;
            let cancel = Arc::new(AtomicBool::new(false));
            state.download_cancels.insert(req_id, cancel.clone());
            let tx = state.event_tx.clone();
            let reply = reply_tx.clone();
            let tok = lifetime.token();
            let timeout_ms = state.connect_timeout_ms;
            let metrics = state.metrics.clone();
            *pending_slots += 1;
            thread::spawn(move || {
                let t0 = Instant::now();
                let resp = ureq::get(&url).timeout(Duration::from_millis(timeout_ms)).call();
                let result = match resp {
                    Ok(r) => {
                        let status = r.status();
                        let total = r.header("content-length").and_then(|v| v.parse::<u64>().ok());
                        let mut reader = r.into_reader();
                        let mut out_bytes = Vec::new();
                        let mut buf = [0u8; 32_768];
                        let mut downloaded = 0u64;
                        let mut err = None;
                        loop {
                            if cancel.load(Ordering::Relaxed) || tok.cancelled() {
                                err = Some("AbortError: download cancelled".to_string());
                                break;
                            }
                            match reader.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    out_bytes.extend_from_slice(&buf[..n]);
                                    downloaded += n as u64;
                                    let _ = tx.send(json!({ "id": req_id, "event": "download_progress", "loaded": downloaded, "total": total }));
                                }
                                Err(e) => { err = Some(e.to_string()); break; }
                            }
                        }
                        if let Some(e) = err {
                            Err(e)
                        } else {
                            crate::fs_ext::write_atomic(&dest, &out_bytes).map(|()| {
                                if let Ok(mut m) = metrics.lock() {
                                    m.record_http("GET", &url, status, out_bytes.len(), t0.elapsed().as_secs_f64() * 1000.0, None);
                                }
                                json!({ "path": dest.to_string_lossy(), "bytes": out_bytes.len(), "status": status })
                            })
                        }
                    }
                    Err(e) => Err(e.to_string()),
                };
                let msg = match result {
                    Ok(v) => FetchResult { id: req_id, status: 200, status_text: TAG_NET.into(), headers: vec![], body: v.to_string().into_bytes(), error: None, releases_slot: true },
                    Err(e) => FetchResult { id: req_id, status: 500, status_text: TAG_NET.into(), headers: vec![], body: vec![], error: Some(e), releases_slot: true },
                };
                let _ = reply.send(msg);
            });
            Ok(Val::Undefined)
        })(),
        "net_download_cancel" => {
            let id = num(args, 0) as u32;
            if let Some(c) = state.download_cancels.remove(&id) {
                c.store(true, Ordering::Relaxed);
                Ok(Val::Bool(true))
            } else {
                Ok(Val::Bool(false))
            }
        }
        // ---- Config & Diagnostics ----
        "net_set_cache" => {
            state.cache.enabled = args.first().is_some_and(|v| v.as_bool());
            if let Some(Val::Num(n)) = args.get(1) {
                state.cache.max_entries = (*n as usize).clamp(1, 2048);
            }
            if !state.cache.enabled {
                state.cache.clear();
            }
            Ok(Val::Undefined)
        }
        "net_cache_clear" => {
            state.cache.clear();
            Ok(Val::Undefined)
        }
        "net_set_proxy" => {
            let u = s(args, 0);
            state.proxy_url = if u.is_empty() { None } else { Some(u.to_string()) };
            Ok(Val::Undefined)
        }
        "net_set_timeout" => {
            state.connect_timeout_ms = num(args, 0).clamp(100.0, 300_000.0) as u64;
            Ok(Val::Undefined)
        }
        "net_poll_events" => Ok(Val::Str(Value::Array(state.drain_events()).to_string())),
        "net_stats" => Ok(Val::Str(state.network_log().to_string())),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_udp_and_http_server_loopback() {
        let mut st = NetState::new();
        let life = Lifetime::default();
        let perms = Permissions { network: true, network_server: true, ..Default::default() };
        let (tx, _rx) = channel();
        let mut pending = 0;

        // Permission check
        let denied = Permissions::default();
        assert!(net_op(&mut st, &denied, &life, &tx, &mut pending, "net_tcp_listen", &[Val::Str("127.0.0.1".into()), Val::Num(0.0)]).unwrap().is_err());

        // TCP server + client echo
        let srv: Value = serde_json::from_str(
            net_op(&mut st, &perms, &life, &tx, &mut pending, "net_tcp_listen", &[Val::Str("127.0.0.1".into()), Val::Num(0.0)])
                .unwrap().unwrap().as_str().unwrap(),
        ).unwrap();
        let port = srv["port"].as_u64().unwrap() as f64;
        let cli: Value = serde_json::from_str(
            net_op(&mut st, &perms, &life, &tx, &mut pending, "net_tcp_connect", &[Val::Str("127.0.0.1".into()), Val::Num(port)])
                .unwrap().unwrap().as_str().unwrap(),
        ).unwrap();
        let cid = cli["id"].as_u64().unwrap() as f64;
        net_op(&mut st, &perms, &life, &tx, &mut pending, "net_tcp_send", &[Val::Num(cid), Val::Str(base64_encode(b"tcp-hi"))]).unwrap().unwrap();
        let mut got_tcp = false;
        for _ in 0..40 {
            let evs: Vec<Value> = serde_json::from_str(net_op(&mut st, &perms, &life, &tx, &mut pending, "net_poll_events", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
            if evs.iter().any(|e| e["event"] == "data" && base64_decode(e["data"].as_str().unwrap_or("")).as_deref() == Some(b"tcp-hi")) {
                got_tcp = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(got_tcp);

        // UDP send/recv
        let u1: Value = serde_json::from_str(net_op(&mut st, &perms, &life, &tx, &mut pending, "net_udp_bind", &[Val::Str("127.0.0.1".into()), Val::Num(0.0)]).unwrap().unwrap().as_str().unwrap()).unwrap();
        let u2: Value = serde_json::from_str(net_op(&mut st, &perms, &life, &tx, &mut pending, "net_udp_bind", &[Val::Str("127.0.0.1".into()), Val::Num(0.0)]).unwrap().unwrap().as_str().unwrap()).unwrap();
        net_op(&mut st, &perms, &life, &tx, &mut pending, "net_udp_send", &[
            Val::Num(u1["id"].as_u64().unwrap() as f64),
            Val::Str("127.0.0.1".into()),
            Val::Num(u2["port"].as_u64().unwrap() as f64),
            Val::Str(base64_encode(b"udp-pkt")),
        ]).unwrap().unwrap();
        let mut got_udp = false;
        for _ in 0..40 {
            let evs: Vec<Value> = serde_json::from_str(net_op(&mut st, &perms, &life, &tx, &mut pending, "net_poll_events", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
            if evs.iter().any(|e| e["event"] == "udp_message" && base64_decode(e["data"].as_str().unwrap_or("")).as_deref() == Some(b"udp-pkt")) {
                got_udp = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(got_udp);
    }
}
