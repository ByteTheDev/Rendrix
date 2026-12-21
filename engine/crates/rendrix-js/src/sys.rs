//! Native System APIs (`sys_*` ops): OS info, CPU, memory, disk, battery, network status,
//! monitors, theme, environment variables, process spawning/streaming, local IPC, single-instance
//! locking, startup registration, deep links, and file associations.
//!
//! Security:
//! - Environment reads/writes require `permissions.env_read` / `permissions.env_write`.
//! - Process spawning requires `permissions.process` (and respects `process_allowlist`).
//! - Disk queries require `permissions.fs_read` containment.
//! - Startup/deep-link/file-association registration requires `permissions.background_service`.
//! - All spawned processes, IPC sockets, and lockfiles belong to [`SysState`] and are cleaned up
//!   deterministically on session drop.

use crate::engine_trait::Val;
use crate::host::Permissions;
use crate::lifetime::Lifetime;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_PROCESSES: usize = 32;

struct ProcEntry {
    child: Child,
    stdin: Option<ChildStdin>,
    program: String,
    exited: bool,
    exit_code: Option<i32>,
}

struct IpcConn {
    writer: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

/// Session-owned system API state.
pub struct SysState {
    next_id: u32,
    procs: HashMap<u32, ProcEntry>,
    proc_tx: Sender<Value>,
    proc_rx: Receiver<Value>,
    ipc_conns: HashMap<u32, IpcConn>,
    ipc_tx: Sender<Value>,
    ipc_rx: Receiver<Value>,
    ipc_stops: HashMap<u32, Arc<AtomicBool>>,
    instance_lock: Option<File>,
    last_cpu_sample: Option<(u64, u64)>,
    pub monitors_json: String,
    pub theme: String,
    pub deep_links: Vec<String>,
    pub keep_awake: bool,
}

impl Default for SysState {
    fn default() -> Self {
        Self::new()
    }
}

impl SysState {
    pub fn new() -> Self {
        let (proc_tx, proc_rx) = channel();
        let (ipc_tx, ipc_rx) = channel();
        let deep_links = std::env::var("RENDRIX_DEEP_LINK").ok().filter(|s| !s.is_empty()).into_iter().collect();
        Self {
            next_id: 1,
            procs: HashMap::new(),
            proc_tx,
            proc_rx,
            ipc_conns: HashMap::new(),
            ipc_tx,
            ipc_rx,
            ipc_stops: HashMap::new(),
            instance_lock: None,
            last_cpu_sample: read_linux_cpu_totals(),
            monitors_json: "[]".to_string(),
            theme: detect_theme(),
            deep_links,
            keep_awake: false,
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn counts(&self) -> Value {
        json!({
            "processes": self.procs.values().filter(|p| !p.exited).count(),
            "ipcConnections": self.ipc_conns.len(),
            "ipcListeners": self.ipc_stops.len(),
            "instanceLocked": self.instance_lock.is_some(),
        })
    }

    pub fn list_processes(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        for (id, p) in &mut self.procs {
            if !p.exited {
                if let Ok(Some(status)) = p.child.try_wait() {
                    p.exited = true;
                    p.exit_code = status.code();
                }
            }
            out.push(json!({ "id": id, "pid": p.child.id(), "program": p.program, "exited": p.exited, "exitCode": p.exit_code }));
        }
        out
    }

    fn reap_and_poll_procs(&mut self) -> Vec<Value> {
        let mut events = Vec::new();
        while let Ok(ev) = self.proc_rx.try_recv() {
            events.push(ev);
        }
        let ids: Vec<u32> = self.procs.keys().copied().collect();
        for id in ids {
            if let Some(p) = self.procs.get_mut(&id) {
                if !p.exited {
                    if let Ok(Some(status)) = p.child.try_wait() {
                        p.exited = true;
                        p.exit_code = status.code();
                        p.stdin = None;
                        events.push(json!({ "id": id, "event": "exit", "code": status.code() }));
                    }
                }
            }
        }
        events
    }
}

impl Drop for SysState {
    fn drop(&mut self) {
        for (_, mut p) in self.procs.drain() {
            if !p.exited {
                let _ = p.child.kill();
                let _ = p.child.wait();
            }
        }
        for (_, c) in self.ipc_conns.drain() {
            c.stop.store(true, Ordering::Relaxed);
        }
        for (_, s) in self.ipc_stops.drain() {
            s.store(true, Ordering::Relaxed);
        }
        if let Some(f) = self.instance_lock.take() {
            let _ = f.unlock();
        }
    }
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn detect_theme() -> String {
    if let Ok(v) = std::env::var("RENDRIX_THEME") {
        let l = v.to_ascii_lowercase();
        if l == "dark" || l == "light" {
            return l;
        }
    }
    if let Ok(gtk) = std::env::var("GTK_THEME") {
        if gtk.to_ascii_lowercase().contains("dark") {
            return "dark".into();
        }
    }
    "unknown".into()
}

fn read_linux_cpu_totals() -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let text = fs::read_to_string("/proc/stat").ok()?;
        let line = text.lines().next()?;
        let nums: Vec<u64> = line.split_whitespace().skip(1).filter_map(|t| t.parse().ok()).collect();
        if nums.len() >= 4 {
            let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
            let total: u64 = nums.iter().sum();
            return Some((idle, total));
        }
    }
    None
}

fn os_info(theme: &str) -> Value {
    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok());
    let hostname = fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok());
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|s| s.trim().to_string());
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
    let endian = if cfg!(target_endian = "little") { "LE" } else { "BE" };
    json!({
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "family": std::env::consts::FAMILY,
        "kernelVersion": kernel,
        "hostname": hostname,
        "homeDir": home,
        "tempDir": std::env::temp_dir().to_string_lossy(),
        "pid": std::process::id(),
        "endianness": endian,
        "uptimeSeconds": uptime,
        "theme": theme,
        "nowMs": SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0),
    })
}

fn cpu_info(state: &mut SysState) -> Value {
    let cores = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut model: Option<String> = None;
    let mut mhz: Option<f64> = None;
    #[cfg(target_os = "linux")]
    if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if model.is_none() && (line.starts_with("model name") || line.starts_with("Hardware")) {
                model = line.split_once(':').map(|(_, v)| v.trim().to_string());
            }
            if mhz.is_none() && line.starts_with("cpu MHz") {
                mhz = line.split_once(':').and_then(|(_, v)| v.trim().parse::<f64>().ok());
            }
            if model.is_some() && mhz.is_some() { break; }
        }
    }
    let load_avg: Option<Vec<f64>> = fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|t| t.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect());
    let utilization = match (state.last_cpu_sample, read_linux_cpu_totals()) {
        (Some((p_idle, p_total)), Some((c_idle, c_total))) if c_total > p_total => {
            state.last_cpu_sample = Some((c_idle, c_total));
            let dt = (c_total - p_total) as f64;
            let di = c_idle.saturating_sub(p_idle) as f64;
            Some(((dt - di) / dt * 100.0).clamp(0.0, 100.0))
        }
        (_, cur) => {
            state.last_cpu_sample = cur;
            None
        }
    };
    json!({
        "cores": cores,
        "model": model,
        "frequencyMHz": mhz,
        "loadAverage": load_avg,
        "utilizationPercent": utilization,
    })
}

fn memory_info() -> Value {
    let mut total: Option<u64> = None;
    let mut free: Option<u64> = None;
    let mut avail: Option<u64> = None;
    let mut swap_total: Option<u64> = None;
    let mut swap_free: Option<u64> = None;
    let mut rss: Option<u64> = None;
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = fs::read_to_string("/proc/meminfo") {
            let parse_kb = |line: &str| line.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok()).map(|k| k * 1024);
            for line in text.lines() {
                if line.starts_with("MemTotal:") { total = parse_kb(line); }
                else if line.starts_with("MemFree:") { free = parse_kb(line); }
                else if line.starts_with("MemAvailable:") { avail = parse_kb(line); }
                else if line.starts_with("SwapTotal:") { swap_total = parse_kb(line); }
                else if line.starts_with("SwapFree:") { swap_free = parse_kb(line); }
            }
        }
        if let Ok(text) = fs::read_to_string("/proc/self/status") {
            for line in text.lines() {
                if line.starts_with("VmRSS:") {
                    rss = line.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok()).map(|k| k * 1024);
                    break;
                }
            }
        }
    }
    let used = match (total, avail.or(free)) {
        (Some(t), Some(a)) => Some(t.saturating_sub(a)),
        _ => None,
    };
    json!({
        "totalBytes": total,
        "freeBytes": free,
        "availableBytes": avail,
        "usedBytes": used,
        "swapTotalBytes": swap_total,
        "swapFreeBytes": swap_free,
        "processRssBytes": rss,
    })
}

fn battery_info() -> Value {
    #[cfg(target_os = "linux")]
    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let p = entry.path();
            let kind = fs::read_to_string(p.join("type")).unwrap_or_default();
            if kind.trim().eq_ignore_ascii_case("battery") {
                let pct = fs::read_to_string(p.join("capacity")).ok().and_then(|s| s.trim().parse::<f64>().ok());
                let status = fs::read_to_string(p.join("status")).unwrap_or_default().trim().to_string();
                let charging = status.eq_ignore_ascii_case("charging") || status.eq_ignore_ascii_case("full");
                return json!({ "present": true, "percent": pct, "charging": charging, "status": status });
            }
        }
    }
    json!({ "present": false, "percent": null, "charging": null, "status": "unknown" })
}

fn network_info() -> Value {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut interfaces: Vec<Value> = Vec::new();
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut any_non_loopback_up = false;
    #[cfg(target_os = "linux")]
    if let Ok(entries) = fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let p = entry.path();
            let state = fs::read_to_string(p.join("operstate")).unwrap_or_default().trim().to_string();
            let is_loopback = name == "lo";
            let up = state == "up" || (is_loopback && state == "unknown");
            if up && !is_loopback {
                any_non_loopback_up = true;
            }
            let rx = fs::read_to_string(p.join("statistics/rx_bytes")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
            let tx = fs::read_to_string(p.join("statistics/tx_bytes")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
            interfaces.push(json!({ "name": name, "state": state, "loopback": is_loopback, "rxBytes": rx, "txBytes": tx }));
        }
    }
    interfaces.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json!({
        "online": any_non_loopback_up,
        "interfaces": interfaces,
    })
}

fn disk_info(path: &Path) -> Result<Value, String> {
    #[cfg(unix)]
    {
        let out = Command::new("df").arg("-Pk").arg(path).output().map_err(|e| format!("df failed: {e}"))?;
        if !out.status.success() {
            return Err(format!("df exited with {}", out.status));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().nth(1).ok_or("unexpected df output")?;
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6 {
            let total = cols[1].parse::<u64>().unwrap_or(0) * 1024;
            let used = cols[2].parse::<u64>().unwrap_or(0) * 1024;
            let avail = cols[3].parse::<u64>().unwrap_or(0) * 1024;
            return Ok(json!({
                "filesystem": cols[0],
                "totalBytes": total,
                "usedBytes": used,
                "availableBytes": avail,
                "mountPoint": cols[5],
            }));
        }
        Err("could not parse df output".into())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("NotSupportedError: disk capacity query is not implemented on this platform".into())
    }
}

fn env_allowed(list: &[String], name: &str) -> bool {
    list.iter().any(|k| k == "*" || k == name)
}

fn process_allowed(perms: &Permissions, program: &str) -> bool {
    if !perms.process {
        return false;
    }
    if perms.process_allowlist.is_empty() {
        return true;
    }
    let leaf = Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program);
    perms.process_allowlist.iter().any(|p| p == "*" || p == program || p == leaf)
}

fn sanitize_id(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    if s.is_empty() { "app".into() } else { s }
}

/// Dispatch `sys_*` host operations.
pub(crate) fn sys_op(
    state: &mut SysState,
    perms: &Permissions,
    lifetime: &Lifetime,
    app_name: &str,
    op: &str,
    args: &[Val],
) -> Option<Result<Val, String>> {
    Some(match op {
        "sys_info" => Ok(Val::Str(os_info(&state.theme).to_string())),
        "sys_cpu" => Ok(Val::Str(cpu_info(state).to_string())),
        "sys_memory" => Ok(Val::Str(memory_info().to_string())),
        "sys_battery" => Ok(Val::Str(battery_info().to_string())),
        "sys_network" => Ok(Val::Str(network_info().to_string())),
        "sys_uptime" => {
            let uptime = fs::read_to_string("/proc/uptime")
                .ok()
                .and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok())
                .unwrap_or(0.0);
            Ok(Val::Num(uptime))
        }
        "sys_theme" => Ok(Val::Str(state.theme.clone())),
        "sys_monitors" => Ok(Val::Str(state.monitors_json.clone())),
        "sys_idle_ms" => Ok(Val::Null),
        "sys_keep_awake" => {
            state.keep_awake = args.first().is_some_and(|v| v.as_bool());
            Ok(Val::Bool(state.keep_awake))
        }
        "sys_disk" => {
            let raw = s(args, 0);
            let Some(p) = crate::fs_ext::validate_path(&perms.fs_read, raw) else {
                return Some(Err("filesystem read is not permitted for this path".into()));
            };
            disk_info(&p).map(|v| Val::Str(v.to_string()))
        }
        // ---- Environment variables (permission-gated) ----
        "sys_env_get" => {
            let k = s(args, 0);
            if !env_allowed(&perms.env_read, k) {
                return Some(Err(format!("permission denied: reading env var '{k}' requires permissions.env_read")));
            }
            Ok(std::env::var(k).map(Val::Str).unwrap_or(Val::Null))
        }
        "sys_env_set" => {
            let k = s(args, 0);
            if !env_allowed(&perms.env_write, k) {
                return Some(Err(format!("permission denied: writing env var '{k}' requires permissions.env_write")));
            }
            if k.is_empty() || k.contains('=') || k.contains('\0') {
                return Some(Err("invalid environment variable name".into()));
            }
            std::env::set_var(k, s(args, 1));
            Ok(Val::Undefined)
        }
        "sys_env_delete" => {
            let k = s(args, 0);
            if !env_allowed(&perms.env_write, k) {
                return Some(Err(format!("permission denied: deleting env var '{k}' requires permissions.env_write")));
            }
            std::env::remove_var(k);
            Ok(Val::Undefined)
        }
        "sys_env_list" => {
            if perms.env_read.is_empty() {
                return Some(Err("permission denied: listing env vars requires permissions.env_read".into()));
            }
            let mut map = serde_json::Map::new();
            for (k, v) in std::env::vars() {
                if env_allowed(&perms.env_read, &k) {
                    map.insert(k, Value::String(v));
                }
            }
            Ok(Val::Str(Value::Object(map).to_string()))
        }
        // ---- Process spawning & streaming (strictly permission-gated, NO shell) ----
        "sys_process_spawn" => (|| {
            let program = s(args, 0);
            if !process_allowed(perms, program) {
                return Err(format!("permission denied: spawning '{program}' requires permissions.process"));
            }
            if state.procs.values().filter(|p| !p.exited).count() >= MAX_PROCESSES {
                return Err(format!("QuotaExceededError: max {MAX_PROCESSES} active child processes"));
            }
            let proc_args: Vec<String> = match args.get(1) {
                Some(Val::Str(j)) if !j.is_empty() => serde_json::from_str(j).map_err(|e| format!("invalid args JSON: {e}"))?,
                _ => Vec::new(),
            };
            let mut cmd = Command::new(program);
            cmd.args(&proc_args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            if let Some(Val::Str(cwd)) = args.get(2) {
                if !cwd.is_empty() {
                    let valid = crate::fs_ext::validate_path(&perms.fs_read, cwd)
                        .ok_or("permission denied: process cwd is outside permissions.fs_read")?;
                    cmd.current_dir(valid);
                }
            }
            if let Some(Val::Str(env_json)) = args.get(3) {
                if !env_json.is_empty() {
                    let map: HashMap<String, String> = serde_json::from_str(env_json).map_err(|e| format!("invalid env JSON: {e}"))?;
                    for (k, v) in map {
                        cmd.env(k, v);
                    }
                }
            }
            let mut child = cmd.spawn().map_err(|e| format!("failed to spawn '{program}': {e}"))?;
            let pid = child.id();
            let id = state.alloc_id();
            let stdin = child.stdin.take();
            if let Some(stdout) = child.stdout.take() {
                let tx = state.proc_tx.clone();
                let tok = lifetime.token();
                thread::spawn(move || {
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        if tok.cancelled() { break; }
                        let _ = tx.send(json!({ "id": id, "event": "stdout", "data": format!("{line}\n") }));
                    }
                });
            }
            if let Some(stderr) = child.stderr.take() {
                let tx = state.proc_tx.clone();
                let tok = lifetime.token();
                thread::spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if tok.cancelled() { break; }
                        let _ = tx.send(json!({ "id": id, "event": "stderr", "data": format!("{line}\n") }));
                    }
                });
            }
            state.procs.insert(id, ProcEntry { child, stdin, program: program.to_string(), exited: false, exit_code: None });
            Ok(Val::Str(json!({ "id": id, "pid": pid }).to_string()))
        })(),
        "sys_process_stdin" => {
            let id = num(args, 0) as u32;
            let Some(p) = state.procs.get_mut(&id) else {
                return Some(Err("unknown process handle".into()));
            };
            let Some(stdin) = p.stdin.as_mut() else {
                return Some(Err("process stdin is closed".into()));
            };
            stdin.write_all(s(args, 1).as_bytes()).and_then(|_| stdin.flush()).map_err(|e| e.to_string()).map(|_| Val::Undefined)
        }
        "sys_process_kill" => {
            let id = num(args, 0) as u32;
            let Some(p) = state.procs.get_mut(&id) else {
                return Some(Ok(Val::Bool(false)));
            };
            if p.exited {
                return Some(Ok(Val::Bool(false)));
            }
            let _ = p.child.kill();
            let status = p.child.wait().ok();
            p.exited = true;
            p.exit_code = status.and_then(|s| s.code());
            p.stdin = None;
            Ok(Val::Bool(true))
        }
        "sys_process_poll" => Ok(Val::Str(Value::Array(state.reap_and_poll_procs()).to_string())),
        "sys_process_list" => Ok(Val::Str(Value::Array(state.list_processes()).to_string())),
        // ---- Local IPC (Unix domain socket on Unix) ----
        "sys_ipc_listen" => ipc_listen(state, lifetime, s(args, 0)),
        "sys_ipc_connect" => ipc_connect(state, lifetime, s(args, 0)),
        "sys_ipc_send" => {
            let id = num(args, 0) as u32;
            if let Some(conn) = state.ipc_conns.get(&id) {
                let mut line = s(args, 1).as_bytes().to_vec();
                line.push(b'\n');
                conn.writer.send(line).map_err(|_| "IPC connection closed".to_string()).map(|_| Val::Undefined)
            } else {
                Err("unknown IPC connection id".into())
            }
        }
        "sys_ipc_poll" => {
            let mut events = Vec::new();
            while let Ok(ev) = state.ipc_rx.try_recv() {
                events.push(ev);
            }
            Ok(Val::Str(Value::Array(events).to_string()))
        }
        "sys_ipc_close" => {
            let id = num(args, 0) as u32;
            if let Some(c) = state.ipc_conns.remove(&id) {
                c.stop.store(true, Ordering::Relaxed);
                return Some(Ok(Val::Bool(true)));
            }
            if let Some(s) = state.ipc_stops.remove(&id) {
                s.store(true, Ordering::Relaxed);
                return Some(Ok(Val::Bool(true)));
            }
            Ok(Val::Bool(false))
        }
        // ---- Single-instance lock ----
        "sys_single_instance_lock" => {
            if state.instance_lock.is_some() {
                return Some(Ok(Val::Bool(true)));
            }
            let lock_name = if s(args, 0).is_empty() { sanitize_id(app_name) } else { sanitize_id(s(args, 0)) };
            let path = std::env::temp_dir().join(format!("rendrix-instance-{lock_name}.lock"));
            let file = match OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path) {
                Ok(f) => f,
                Err(e) => return Some(Err(format!("cannot open instance lock {}: {e}", path.display()))),
            };
            match file.try_lock() {
                Ok(()) => {
                    state.instance_lock = Some(file);
                    Ok(Val::Bool(true))
                }
                Err(_) => Ok(Val::Bool(false)),
            }
        }
        // ---- Startup registration / deep link / file association ----
        "sys_deep_link_poll" => {
            let links = std::mem::take(&mut state.deep_links);
            Ok(Val::Str(serde_json::to_string(&links).unwrap_or_else(|_| "[]".into())))
        }
        "sys_startup_set" => {
            if !perms.background_service {
                return Some(Err("permission denied: startup registration requires permissions.background_service".into()));
            }
            let enabled = args.first().is_some_and(|v| v.as_bool());
            set_autostart(app_name, enabled).map(|()| Val::Bool(enabled))
        }
        "sys_startup_status" => Ok(Val::Bool(autostart_path(app_name).is_some_and(|p| p.exists()))),
        "sys_register_protocol" => {
            if !perms.background_service {
                return Some(Err("permission denied: protocol registration requires permissions.background_service".into()));
            }
            let scheme = s(args, 0);
            if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
                return Some(Err("invalid URL scheme".into()));
            }
            register_desktop_handler(app_name, Some(scheme), None).map(|p| Val::Str(p))
        }
        "sys_register_file_assoc" => {
            if !perms.background_service {
                return Some(Err("permission denied: file association registration requires permissions.background_service".into()));
            }
            let mime = s(args, 0);
            if mime.is_empty() || !mime.contains('/') || mime.contains('\n') {
                return Some(Err("invalid MIME type".into()));
            }
            register_desktop_handler(app_name, None, Some(mime)).map(|p| Val::Str(p))
        }
        _ => return None,
    })
}

fn autostart_path(app_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let cfg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        return Some(cfg.join("autostart").join(format!("{}.desktop", sanitize_id(app_name))));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app_name;
        None
    }
}

fn set_autostart(app_name: &str, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let path = autostart_path(app_name).ok_or("cannot determine XDG autostart directory")?;
        if !enabled {
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let content = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec=\"{}\"\nX-GNOME-Autostart-enabled=true\n",
            sanitize_id(app_name),
            exe.display()
        );
        fs::write(&path, content).map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app_name, enabled);
        Err("NotSupportedError: startup registration is currently implemented for Linux XDG autostart only".into())
    }
}

fn register_desktop_handler(app_name: &str, scheme: Option<&str>, mime: Option<&str>) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or("cannot determine XDG data directory")?;
        let apps = data.join("applications");
        fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let desktop_mime = match (scheme, mime) {
            (Some(sc), _) => format!("x-scheme-handler/{sc};"),
            (_, Some(m)) => format!("{m};"),
            _ => String::new(),
        };
        let suffix = scheme.unwrap_or_else(|| mime.unwrap_or("handler")).replace('/', "-");
        let path = apps.join(format!("{}-{}.desktop", sanitize_id(app_name), sanitize_id(&suffix)));
        let content = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec=\"{}\" %u\nMimeType={desktop_mime}\nNoDisplay=true\n",
            sanitize_id(app_name),
            exe.display()
        );
        fs::write(&path, content).map_err(|e| e.to_string())?;
        return Ok(path.to_string_lossy().into_owned());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app_name, scheme, mime);
        Err("NotSupportedError: desktop handler registration is currently implemented for Linux XDG only".into())
    }
}

#[cfg(unix)]
fn ipc_socket_path(channel_name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rendrix-ipc-{}.sock", sanitize_id(channel_name)))
}

#[cfg(unix)]
fn ipc_listen(state: &mut SysState, lifetime: &Lifetime, name: &str) -> Result<Val, String> {
    use std::os::unix::net::UnixListener;
    let path = ipc_socket_path(name);
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("IPC bind failed: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let id = state.alloc_id();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let tok = lifetime.token();
    let tx = state.ipc_tx.clone();
    let path_cleanup = path.clone();
    thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) && !tok.cancelled() {
            match listener.accept() {
                Ok((stream, _)) => {
                    let tx_c = tx.clone();
                    let stop_c = stop_bg.clone();
                    let tok_c = tok.clone();
                    thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        while !stop_c.load(Ordering::Relaxed) && !tok_c.cancelled() {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) => break,
                                Ok(_) => {
                                    let _ = tx_c.send(json!({ "id": id, "event": "message", "data": line.trim_end_matches(&['\r', '\n'][..]) }));
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
                                Err(_) => break,
                            }
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
        let _ = fs::remove_file(&path_cleanup);
    });
    state.ipc_stops.insert(id, stop);
    Ok(Val::Str(json!({ "id": id, "path": path.to_string_lossy() }).to_string()))
}

#[cfg(unix)]
fn ipc_connect(state: &mut SysState, lifetime: &Lifetime, name: &str) -> Result<Val, String> {
    use std::os::unix::net::UnixStream;
    let path = ipc_socket_path(name);
    let stream = UnixStream::connect(&path).map_err(|e| format!("IPC connect failed: {e}"))?;
    let mut read_stream = stream.try_clone().map_err(|e| e.to_string())?;
    let mut write_stream = stream;
    let id = state.alloc_id();
    let stop = Arc::new(AtomicBool::new(false));
    let (w_tx, w_rx) = channel::<Vec<u8>>();
    let stop_w = stop.clone();
    let tok_w = lifetime.token();
    thread::spawn(move || {
        while !stop_w.load(Ordering::Relaxed) && !tok_w.cancelled() {
            match w_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(data) => {
                    if write_stream.write_all(&data).is_err() { break; }
                    let _ = write_stream.flush();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
    });
    let stop_r = stop.clone();
    let tok_r = lifetime.token();
    let tx = state.ipc_tx.clone();
    thread::spawn(move || {
        let _ = read_stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut buf = [0u8; 4096];
        while !stop_r.load(Ordering::Relaxed) && !tok_r.cancelled() {
            match read_stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let _ = tx.send(json!({ "id": id, "event": "message", "data": text }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
                Err(_) => break,
            }
        }
    });
    state.ipc_conns.insert(id, IpcConn { writer: w_tx, stop });
    Ok(Val::Num(id as f64))
}

#[cfg(not(unix))]
fn ipc_listen(_state: &mut SysState, _lifetime: &Lifetime, _name: &str) -> Result<Val, String> {
    Err("NotSupportedError: Unix domain socket IPC is not supported on this platform yet".into())
}

#[cfg(not(unix))]
fn ipc_connect(_state: &mut SysState, _lifetime: &Lifetime, _name: &str) -> Result<Val, String> {
    Err("NotSupportedError: Unix domain socket IPC is not supported on this platform yet".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sys_info_cpu_mem_and_permissions() {
        let mut st = SysState::new();
        let life = Lifetime::default();
        let perms = Permissions::default();
        let info: Value = serde_json::from_str(sys_op(&mut st, &perms, &life, "test-app", "sys_info", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
        assert!(info["platform"].is_string());
        let cpu: Value = serde_json::from_str(sys_op(&mut st, &perms, &life, "test-app", "sys_cpu", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
        assert!(cpu["cores"].as_u64().unwrap() >= 1);
        let mem: Value = serde_json::from_str(sys_op(&mut st, &perms, &life, "test-app", "sys_memory", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
        assert!(mem.is_object());
        // Denied without permissions
        assert!(sys_op(&mut st, &perms, &life, "test-app", "sys_env_get", &[Val::Str("PATH".into())]).unwrap().is_err());
        assert!(sys_op(&mut st, &perms, &life, "test-app", "sys_process_spawn", &[Val::Str("echo".into())]).unwrap().is_err());
    }

    #[test]
    fn process_spawn_stream_and_single_instance_lock() {
        let mut st = SysState::new();
        let life = Lifetime::default();
        let perms = Permissions { process: true, process_allowlist: vec!["echo".into()], ..Default::default() };
        let res: Value = serde_json::from_str(
            sys_op(&mut st, &perms, &life, "test-app", "sys_process_spawn", &[Val::Str("echo".into()), Val::Str(r#"["hello-rendrix"]"#.into())])
                .unwrap().unwrap().as_str().unwrap(),
        ).unwrap();
        assert!(res["pid"].as_u64().unwrap() > 0);
        assert!(sys_op(&mut st, &perms, &life, "test-app", "sys_process_spawn", &[Val::Str("ls".into())]).unwrap().is_err());

        let mut got = String::new();
        for _ in 0..40 {
            let evs: Vec<Value> = serde_json::from_str(sys_op(&mut st, &perms, &life, "test-app", "sys_process_poll", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
            for e in evs {
                if e["event"] == "stdout" { got.push_str(e["data"].as_str().unwrap_or("")); }
            }
            if got.contains("hello-rendrix") { break; }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(got.contains("hello-rendrix"), "stdout was: {got:?}");

        let lock_id = format!("rendrix-test-lock-{}", std::process::id());
        assert_eq!(sys_op(&mut st, &perms, &life, "test-app", "sys_single_instance_lock", &[Val::Str(lock_id.clone())]).unwrap().unwrap(), Val::Bool(true));
        let mut st2 = SysState::new();
        assert_eq!(sys_op(&mut st2, &perms, &life, "test-app", "sys_single_instance_lock", &[Val::Str(lock_id)]).unwrap().unwrap(), Val::Bool(false));
    }

    #[cfg(unix)]
    #[test]
    fn unix_ipc_roundtrip() {
        let mut server = SysState::new();
        let mut client = SysState::new();
        let life = Lifetime::default();
        let perms = Permissions::default();
        let ch = format!("rendrix-test-ipc-{}", std::process::id());
        let _ = sys_op(&mut server, &perms, &life, "app", "sys_ipc_listen", &[Val::Str(ch.clone())]).unwrap().unwrap();
        thread::sleep(Duration::from_millis(40));
        let cid = sys_op(&mut client, &perms, &life, "app", "sys_ipc_connect", &[Val::Str(ch)]).unwrap().unwrap();
        sys_op(&mut client, &perms, &life, "app", "sys_ipc_send", &[cid, Val::Str("ping-ipc".into())]).unwrap().unwrap();
        let mut received = false;
        for _ in 0..30 {
            let evs: Vec<Value> = serde_json::from_str(sys_op(&mut server, &perms, &life, "app", "sys_ipc_poll", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
            if evs.iter().any(|e| e["data"] == "ping-ipc") { received = true; break; }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(received);
    }
}
