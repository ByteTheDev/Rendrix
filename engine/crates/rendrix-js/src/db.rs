//! Native asynchronous SQLite API, migrations, query cancellation, diagnostics, KV/preferences,
//! authenticated encrypted records, and OS keychain bridge (`db_*` ops).
//!
//! Every SQLite connection runs on its own background OS thread so queries never block the
//! JavaScript event loop or rendering. Each connection exposes a `rusqlite::InterruptHandle` so
//! running queries can be cancelled immediately. Completions travel over the shared
//! `FetchResult` channel tagged with [`crate::host::TAG_DB`] so promises resolve on the next frame
//! with zero polling overhead.

use crate::crypto_ext::{derive_key_pbkdf2, open_bytes, seal_bytes};
use crate::engine_trait::Val;
use crate::host::{base64_decode, base64_encode, FetchResult, Permissions, TAG_DB};
use crate::lifetime::Lifetime;
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{Connection, InterruptHandle};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_CONNECTIONS: usize = 32;
const MAX_QUERY_LOG: usize = 200;

enum DbCmd {
    Execute {
        req_id: u32,
        sql: String,
        params: Vec<SqlParam>,
        mode: QueryMode,
    },
    Prepare {
        req_id: u32,
        stmt_id: u32,
        sql: String,
    },
    ExecStmt {
        req_id: u32,
        stmt_id: u32,
        params: Vec<SqlParam>,
        mode: QueryMode,
    },
    FinalizeStmt {
        stmt_id: u32,
    },
    Migrate {
        req_id: u32,
        migrations: Vec<(i64, String, String)>,
    },
    Backup {
        req_id: u32,
        dest: PathBuf,
    },
    Close,
}

#[derive(Clone)]
enum QueryMode {
    Run,
    Get,
    All,
    Batch,
}

#[derive(Clone)]
enum SqlParam {
    Pos(SqlValue),
    Named(String, SqlValue),
}

struct ConnHandle {
    tx: Sender<DbCmd>,
    interrupt: Option<InterruptHandle>,
    path: String,
}

impl Drop for ConnHandle {
    fn drop(&mut self) {
        if let Some(ih) = &self.interrupt {
            ih.interrupt();
        }
        let _ = self.tx.send(DbCmd::Close);
    }
}

/// Shared performance counters and bounded recent-query ring buffer (surfaced by DevTools).
#[derive(Default)]
pub struct DbMetrics {
    pub query_count: u64,
    pub error_count: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub recent: VecDeque<Value>,
}

impl DbMetrics {
    fn record(&mut self, sql: &str, micros: u64, rows: usize, err: Option<&str>) {
        self.query_count += 1;
        if err.is_some() {
            self.error_count += 1;
        }
        self.total_us += micros;
        if micros > self.max_us {
            self.max_us = micros;
        }
        let snippet: String = sql.chars().take(160).collect();
        self.recent.push_back(json!({
            "sql": snippet,
            "durationMs": micros as f64 / 1000.0,
            "rows": rows,
            "error": err,
        }));
        while self.recent.len() > MAX_QUERY_LOG {
            self.recent.pop_front();
        }
    }

    pub fn snapshot(&self) -> Value {
        let avg_ms = if self.query_count > 0 {
            (self.total_us as f64 / self.query_count as f64) / 1000.0
        } else {
            0.0
        };
        json!({
            "queryCount": self.query_count,
            "errorCount": self.error_count,
            "totalMs": self.total_us as f64 / 1000.0,
            "avgMs": avg_ms,
            "maxMs": self.max_us as f64 / 1000.0,
            "recent": self.recent.iter().cloned().collect::<Vec<_>>(),
        })
    }
}

/// Session-owned database manager.
pub struct DbState {
    next_conn_id: u32,
    next_stmt_id: u32,
    conns: HashMap<u32, ConnHandle>,
    pub metrics: Arc<Mutex<DbMetrics>>,
    /// Session-local KV & preferences fallback (used when durable dir unavailable or in-memory).
    kv_mem: HashMap<String, String>,
    kv_conn: Option<Connection>,
}

impl Default for DbState {
    fn default() -> Self {
        Self::new(None)
    }
}

impl DbState {
    pub fn new(app_dir: Option<&Path>) -> Self {
        let kv_conn = app_dir.and_then(|dir| {
            let _ = std::fs::create_dir_all(dir);
            let conn = Connection::open(dir.join("rendrix_kv.db")).ok()?;
            let _ = conn.busy_timeout(Duration::from_secs(3));
            let _ = conn.execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_ms INTEGER NOT NULL) STRICT;
                 CREATE TABLE IF NOT EXISTS idb_records (db TEXT NOT NULL, store TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (db, store, key)) STRICT;",
            );
            Some(conn)
        });
        Self {
            next_conn_id: 1,
            next_stmt_id: 1,
            conns: HashMap::new(),
            metrics: Arc::new(Mutex::new(DbMetrics::default())),
            kv_mem: HashMap::new(),
            kv_conn,
        }
    }

    pub fn counts(&self) -> Value {
        json!({
            "connections": self.conns.len(),
            "metrics": self.metrics.lock().map(|m| json!({
                "queryCount": m.query_count,
                "errorCount": m.error_count,
                "avgMs": if m.query_count > 0 { (m.total_us as f64 / m.query_count as f64) / 1000.0 } else { 0.0 },
            })).unwrap_or(json!({})),
        })
    }

    pub fn query_log(&self) -> Value {
        self.metrics.lock().map(|m| m.snapshot()).unwrap_or_else(|_| json!({}))
    }
}

impl Drop for DbState {
    fn drop(&mut self) {
        self.conns.clear();
    }
}

fn json_to_sql(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Object(map) => {
            if let Some(b64) = map.get("__blob").and_then(|x| x.as_str()) {
                if let Some(bytes) = base64_decode(b64) {
                    return SqlValue::Blob(bytes);
                }
            }
            SqlValue::Text(v.to_string())
        }
        Value::Array(_) => SqlValue::Text(v.to_string()),
    }
}

fn sql_to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => json!({ "__blob": base64_encode(b) }),
    }
}

fn parse_params(raw: &str) -> Result<Vec<SqlParam>, String> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("SyntaxError: invalid SQL params JSON: {e}"))?;
    match val {
        Value::Array(arr) => Ok(arr.iter().map(|x| SqlParam::Pos(json_to_sql(x))).collect()),
        Value::Object(obj) => Ok(obj
            .iter()
            .map(|(k, v)| {
                let name = if k.starts_with(':') || k.starts_with('@') || k.starts_with('$') {
                    k.clone()
                } else {
                    format!(":{k}")
                };
                SqlParam::Named(name, json_to_sql(v))
            })
            .collect()),
        Value::Null => Ok(Vec::new()),
        _ => Err("TypeError: SQL params must be an array or object".into()),
    }
}

fn exec_sql(conn: &Connection, sql: &str, params: &[SqlParam], mode: QueryMode) -> Result<(Value, usize), String> {
    if matches!(mode, QueryMode::Batch) {
        conn.execute_batch(sql).map_err(|e| e.to_string())?;
        return Ok((json!({ "ok": true }), 0));
    }
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();

    let bind_and_run = |stmt: &mut rusqlite::Statement<'_>| -> Result<(Value, usize), String> {
        let is_named = params.iter().any(|p| matches!(p, SqlParam::Named(_, _)));
        if is_named {
            for p in params {
                if let SqlParam::Named(name, val) = p {
                    if let Some(idx) = stmt.parameter_index(name).map_err(|e| e.to_string())? {
                        stmt.raw_bind_parameter(idx, val).map_err(|e| e.to_string())?;
                    }
                }
            }
        } else {
            for (i, p) in params.iter().enumerate() {
                if let SqlParam::Pos(val) = p {
                    stmt.raw_bind_parameter(i + 1, val).map_err(|e| e.to_string())?;
                }
            }
        }
        match mode {
            QueryMode::Run => {
                // Step once for non-query statements; fallback to raw_execute when no rows.
                let mut rows = stmt.raw_query();
                let mut count = 0usize;
                while let Some(_) = rows.next().map_err(|e| e.to_string())? {
                    count += 1;
                }
                drop(rows);
                let changes = conn.changes();
                let last_id = conn.last_insert_rowid();
                Ok((json!({ "changes": changes, "lastInsertRowId": last_id, "rows": count }), changes as usize))
            }
            QueryMode::Get => {
                let mut rows = stmt.raw_query();
                if let Some(row) = rows.next().map_err(|e| e.to_string())? {
                    let mut obj = Map::with_capacity(col_names.len());
                    for (idx, name) in col_names.iter().enumerate() {
                        obj.insert(name.clone(), sql_to_json(row.get_ref(idx).map_err(|e| e.to_string())?));
                    }
                    Ok((Value::Object(obj), 1))
                } else {
                    Ok((Value::Null, 0))
                }
            }
            QueryMode::All => {
                let mut rows = stmt.raw_query();
                let mut out = Vec::new();
                while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                    let mut obj = Map::with_capacity(col_names.len());
                    for (idx, name) in col_names.iter().enumerate() {
                        obj.insert(name.clone(), sql_to_json(row.get_ref(idx).map_err(|e| e.to_string())?));
                    }
                    out.push(Value::Object(obj));
                }
                let n = out.len();
                Ok((Value::Array(out), n))
            }
            QueryMode::Batch => unreachable!(),
        }
    };
    bind_and_run(&mut stmt)
}

fn send_reply(tx: &Sender<FetchResult>, req_id: u32, res: Result<Value, String>) {
    let msg = match res {
        Ok(val) => FetchResult {
            id: req_id,
            status: 200,
            status_text: TAG_DB.to_string(),
            headers: Vec::new(),
            body: val.to_string().into_bytes(),
            error: None,
            releases_slot: true,
        },
        Err(e) => FetchResult {
            id: req_id,
            status: 500,
            status_text: TAG_DB.to_string(),
            headers: Vec::new(),
            body: Vec::new(),
            error: Some(e),
            releases_slot: true,
        },
    };
    let _ = tx.send(msg);
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn parse_mode(raw: &str) -> QueryMode {
    match raw {
        "get" => QueryMode::Get,
        "all" => QueryMode::All,
        "batch" => QueryMode::Batch,
        _ => QueryMode::Run,
    }
}

/// Dispatch `db_*`, `kv_*`, `idb_*`, and `keychain_*` host operations.
pub(crate) fn db_op(
    state: &mut DbState,
    perms: &Permissions,
    lifetime: &Lifetime,
    reply_tx: &Sender<FetchResult>,
    pending_slots: &mut usize,
    app_name: &str,
    op: &str,
    args: &[Val],
) -> Option<Result<Val, String>> {
    Some(match op {
        "db_open" => (|| {
            if state.conns.len() >= MAX_CONNECTIONS {
                return Err(format!("QuotaExceededError: max {MAX_CONNECTIONS} open SQLite connections"));
            }
            let raw_path = s(args, 0);
            let is_mem = raw_path == ":memory:" || raw_path.is_empty();
            let resolved = if is_mem {
                None
            } else {
                if !perms.db {
                    return Err("permission denied: opening filesystem SQLite databases requires permissions.db".into());
                }
                let p = crate::fs_ext::validate_path(&perms.fs_write, raw_path)
                    .or_else(|| crate::fs_ext::validate_path(&perms.fs_read, raw_path))
                    .ok_or("permission denied: SQLite database path is outside allowed fs directories")?;
                Some(p)
            };
            let (cmd_tx, cmd_rx) = channel::<DbCmd>();
            let (init_tx, init_rx) = channel::<Result<InterruptHandle, String>>();
            let metrics = state.metrics.clone();
            let out_tx = reply_tx.clone();
            let tok = lifetime.token();
            let display_path = resolved.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| ":memory:".into());

            thread::spawn(move || {
                let conn = match &resolved {
                    None => Connection::open_in_memory(),
                    Some(p) => {
                        if let Some(parent) = p.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        Connection::open(p)
                    }
                };
                let conn = match conn {
                    Ok(c) => {
                        let _ = c.busy_timeout(Duration::from_secs(5));
                        if resolved.is_some() {
                            let _ = c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;");
                        } else {
                            let _ = c.execute_batch("PRAGMA foreign_keys=ON;");
                        }
                        c
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let _ = init_tx.send(Ok(conn.get_interrupt_handle()));
                let mut prepared: HashMap<u32, String> = HashMap::new();
                while let Ok(cmd) = cmd_rx.recv() {
                    if tok.cancelled() { break; }
                    match cmd {
                        DbCmd::Close => break,
                        DbCmd::Execute { req_id, sql, params, mode } => {
                            let t0 = Instant::now();
                            let res = exec_sql(&conn, &sql, &params, mode);
                            let micros = t0.elapsed().as_micros() as u64;
                            match res {
                                Ok((val, rows)) => {
                                    if let Ok(mut m) = metrics.lock() { m.record(&sql, micros, rows, None); }
                                    send_reply(&out_tx, req_id, Ok(val));
                                }
                                Err(e) => {
                                    if let Ok(mut m) = metrics.lock() { m.record(&sql, micros, 0, Some(&e)); }
                                    send_reply(&out_tx, req_id, Err(e));
                                }
                            }
                        }
                        DbCmd::Prepare { req_id, stmt_id, sql } => {
                            match conn.prepare(&sql) {
                                Ok(_) => {
                                    prepared.insert(stmt_id, sql);
                                    send_reply(&out_tx, req_id, Ok(json!({ "id": stmt_id })));
                                }
                                Err(e) => send_reply(&out_tx, req_id, Err(e.to_string())),
                            }
                        }
                        DbCmd::ExecStmt { req_id, stmt_id, params, mode } => {
                            let Some(sql) = prepared.get(&stmt_id).cloned() else {
                                send_reply(&out_tx, req_id, Err("unknown or finalized statement id".into()));
                                continue;
                            };
                            let t0 = Instant::now();
                            let res = exec_sql(&conn, &sql, &params, mode);
                            let micros = t0.elapsed().as_micros() as u64;
                            match res {
                                Ok((val, rows)) => {
                                    if let Ok(mut m) = metrics.lock() { m.record(&sql, micros, rows, None); }
                                    send_reply(&out_tx, req_id, Ok(val));
                                }
                                Err(e) => {
                                    if let Ok(mut m) = metrics.lock() { m.record(&sql, micros, 0, Some(&e)); }
                                    send_reply(&out_tx, req_id, Err(e));
                                }
                            }
                        }
                        DbCmd::FinalizeStmt { stmt_id } => {
                            prepared.remove(&stmt_id);
                        }
                        DbCmd::Migrate { req_id, migrations } => {
                            let res = (|| -> Result<Value, String> {
                                conn.execute_batch(
                                    "CREATE TABLE IF NOT EXISTS _rendrix_migrations (version INTEGER PRIMARY KEY NOT NULL, name TEXT NOT NULL, applied_ms INTEGER NOT NULL) STRICT;",
                                ).map_err(|e| e.to_string())?;
                                let mut applied = Vec::new();
                                for (ver, name, sql) in migrations {
                                    let exists: bool = conn
                                        .query_row("SELECT 1 FROM _rendrix_migrations WHERE version = ?1", [ver], |_| Ok(true))
                                        .unwrap_or(false);
                                    if exists { continue; }
                                    conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| e.to_string())?;
                                    if let Err(e) = conn.execute_batch(&sql) {
                                        let _ = conn.execute_batch("ROLLBACK;");
                                        return Err(format!("migration {ver} ({name}) failed: {e}"));
                                    }
                                    if let Err(e) = conn.execute(
                                        "INSERT INTO _rendrix_migrations (version, name, applied_ms) VALUES (?1, ?2, ?3)",
                                        rusqlite::params![ver, name, now_ms()],
                                    ) {
                                        let _ = conn.execute_batch("ROLLBACK;");
                                        return Err(e.to_string());
                                    }
                                    conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
                                    applied.push(json!({ "version": ver, "name": name }));
                                }
                                Ok(json!({ "applied": applied }))
                            })();
                            send_reply(&out_tx, req_id, res);
                        }
                        DbCmd::Backup { req_id, dest } => {
                            let escaped = dest.to_string_lossy().replace('\'', "''");
                            let res = conn
                                .execute_batch(&format!("VACUUM INTO '{escaped}'"))
                                .map(|()| json!({ "path": dest.to_string_lossy() }))
                                .map_err(|e| e.to_string());
                            send_reply(&out_tx, req_id, res);
                        }
                    }
                }
            });

            let interrupt = init_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "timed out opening SQLite database".to_string())??;
            let id = state.next_conn_id;
            state.next_conn_id = state.next_conn_id.wrapping_add(1).max(1);
            state.conns.insert(id, ConnHandle { tx: cmd_tx, interrupt: Some(interrupt), path: display_path.clone() });
            Ok(Val::Str(json!({ "id": id, "path": display_path }).to_string()))
        })(),
        "db_query" => (|| {
            let conn_id = num(args, 0) as u32;
            let req_id = num(args, 1) as u32;
            let sql = s(args, 2).to_string();
            let params = parse_params(s(args, 3))?;
            let mode = parse_mode(s(args, 4));
            let Some(h) = state.conns.get(&conn_id) else {
                return Err("unknown or closed SQLite connection".into());
            };
            h.tx.send(DbCmd::Execute { req_id, sql, params, mode }).map_err(|_| "SQLite worker thread stopped".to_string())?;
            *pending_slots += 1;
            Ok(Val::Undefined)
        })(),
        "db_prepare" => (|| {
            let conn_id = num(args, 0) as u32;
            let req_id = num(args, 1) as u32;
            let sql = s(args, 2).to_string();
            let Some(h) = state.conns.get(&conn_id) else {
                return Err("unknown or closed SQLite connection".into());
            };
            let stmt_id = state.next_stmt_id;
            state.next_stmt_id = state.next_stmt_id.wrapping_add(1).max(1);
            h.tx.send(DbCmd::Prepare { req_id, stmt_id, sql }).map_err(|_| "SQLite worker thread stopped".to_string())?;
            *pending_slots += 1;
            Ok(Val::Num(stmt_id as f64))
        })(),
        "db_stmt_exec" => (|| {
            let conn_id = num(args, 0) as u32;
            let req_id = num(args, 1) as u32;
            let stmt_id = num(args, 2) as u32;
            let params = parse_params(s(args, 3))?;
            let mode = parse_mode(s(args, 4));
            let Some(h) = state.conns.get(&conn_id) else {
                return Err("unknown or closed SQLite connection".into());
            };
            h.tx.send(DbCmd::ExecStmt { req_id, stmt_id, params, mode }).map_err(|_| "SQLite worker thread stopped".to_string())?;
            *pending_slots += 1;
            Ok(Val::Undefined)
        })(),
        "db_stmt_finalize" => {
            let conn_id = num(args, 0) as u32;
            let stmt_id = num(args, 1) as u32;
            if let Some(h) = state.conns.get(&conn_id) {
                let _ = h.tx.send(DbCmd::FinalizeStmt { stmt_id });
            }
            Ok(Val::Undefined)
        }
        "db_migrate" => (|| {
            let conn_id = num(args, 0) as u32;
            let req_id = num(args, 1) as u32;
            let raw: Vec<Value> = serde_json::from_str(s(args, 2)).map_err(|e| format!("invalid migrations JSON: {e}"))?;
            let mut migrations = Vec::with_capacity(raw.len());
            for item in raw {
                let ver = item.get("version").and_then(|v| v.as_i64()).ok_or("migration requires integer 'version'")?;
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("unnamed").to_string();
                let sql = item.get("sql").and_then(|v| v.as_str()).ok_or("migration requires string 'sql'")?.to_string();
                migrations.push((ver, name, sql));
            }
            let Some(h) = state.conns.get(&conn_id) else {
                return Err("unknown or closed SQLite connection".into());
            };
            h.tx.send(DbCmd::Migrate { req_id, migrations }).map_err(|_| "SQLite worker thread stopped".to_string())?;
            *pending_slots += 1;
            Ok(Val::Undefined)
        })(),
        "db_backup" => (|| {
            let conn_id = num(args, 0) as u32;
            let req_id = num(args, 1) as u32;
            if !perms.db {
                return Err("permission denied: database backup requires permissions.db".into());
            }
            let dest = crate::fs_ext::validate_path(&perms.fs_write, s(args, 2))
                .ok_or("permission denied: backup path is outside permissions.fs_write")?;
            let Some(h) = state.conns.get(&conn_id) else {
                return Err("unknown or closed SQLite connection".into());
            };
            h.tx.send(DbCmd::Backup { req_id, dest }).map_err(|_| "SQLite worker thread stopped".to_string())?;
            *pending_slots += 1;
            Ok(Val::Undefined)
        })(),
        "db_cancel" => {
            let conn_id = num(args, 0) as u32;
            if let Some(h) = state.conns.get(&conn_id) {
                if let Some(ih) = &h.interrupt {
                    ih.interrupt();
                    return Some(Ok(Val::Bool(true)));
                }
            }
            Ok(Val::Bool(false))
        }
        "db_close" => Ok(Val::Bool(state.conns.remove(&(num(args, 0) as u32)).is_some())),
        "db_list" => {
            let items: Vec<Value> = state.conns.iter().map(|(id, h)| json!({ "id": id, "path": h.path })).collect();
            Ok(Val::Str(Value::Array(items).to_string()))
        }
        "db_stats" => Ok(Val::Str(state.query_log().to_string())),
        // ---- Persistent KV & Preferences ----
        "kv_get" => {
            let k = s(args, 0);
            if let Some(c) = &state.kv_conn {
                let res: Option<String> = c.query_row("SELECT value FROM kv WHERE key = ?1", [k], |r| r.get(0)).ok();
                Ok(res.map(Val::Str).unwrap_or(Val::Null))
            } else {
                Ok(state.kv_mem.get(k).cloned().map(Val::Str).unwrap_or(Val::Null))
            }
        }
        "kv_set" => (|| {
            let (k, v) = (s(args, 0), s(args, 1));
            if let Some(c) = &state.kv_conn {
                c.execute(
                    "INSERT INTO kv (key, value, updated_ms) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_ms=excluded.updated_ms",
                    rusqlite::params![k, v, now_ms()],
                ).map_err(|e| e.to_string())?;
            } else {
                state.kv_mem.insert(k.to_string(), v.to_string());
            }
            Ok(Val::Undefined)
        })(),
        "kv_delete" => (|| {
            let k = s(args, 0);
            if let Some(c) = &state.kv_conn {
                c.execute("DELETE FROM kv WHERE key = ?1", [k]).map_err(|e| e.to_string())?;
            } else {
                state.kv_mem.remove(k);
            }
            Ok(Val::Undefined)
        })(),
        "kv_keys" => (|| {
            let prefix = s(args, 0);
            if let Some(c) = &state.kv_conn {
                let pattern = format!("{prefix}%");
                let mut stmt = c.prepare("SELECT key FROM kv WHERE key LIKE ?1 ORDER BY key").map_err(|e| e.to_string())?;
                let keys: Vec<Val> = stmt.query_map([pattern], |r| r.get::<_, String>(0))
                    .map_err(|e| e.to_string())?
                    .filter_map(|r| r.ok().map(Val::Str))
                    .collect();
                Ok(Val::List(keys))
            } else {
                let mut keys: Vec<String> = state.kv_mem.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
                keys.sort();
                Ok(Val::List(keys.into_iter().map(Val::Str).collect()))
            }
        })(),
        // ---- Authenticated encrypted record helpers (AES-256-GCM + PBKDF2) ----
        "kv_encrypt" => (|| {
            let passphrase = s(args, 0).as_bytes();
            let plaintext = s(args, 1).as_bytes();
            let salt = format!("rendrix-kv:{app_name}").into_bytes();
            let key = derive_key_pbkdf2(passphrase, &salt, 50_000)?;
            let sealed = seal_bytes(&key, plaintext, app_name.as_bytes())?;
            Ok(Val::Str(base64_encode(&sealed)))
        })(),
        "kv_decrypt" => (|| {
            let passphrase = s(args, 0).as_bytes();
            let sealed = base64_decode(s(args, 1)).ok_or("EncodingError: invalid encrypted payload")?;
            let salt = format!("rendrix-kv:{app_name}").into_bytes();
            let key = derive_key_pbkdf2(passphrase, &salt, 50_000)?;
            let plain = open_bytes(&key, &sealed, app_name.as_bytes())?;
            String::from_utf8(plain).map(Val::Str).map_err(|_| "OperationError: decrypted value is not valid UTF-8".into())
        })(),
        // ---- IndexedDB persistence bridge ----
        "idb_put" => (|| {
            let (db, store, key, val) = (s(args, 0), s(args, 1), s(args, 2), s(args, 3));
            if let Some(c) = &state.kv_conn {
                c.execute(
                    "INSERT INTO idb_records (db, store, key, value) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(db, store, key) DO UPDATE SET value=excluded.value",
                    rusqlite::params![db, store, key, val],
                ).map_err(|e| e.to_string())?;
            } else {
                state.kv_mem.insert(format!("__idb__:{db}:{store}:{key}"), val.to_string());
            }
            Ok(Val::Undefined)
        })(),
        "idb_get" => {
            let (db, store, key) = (s(args, 0), s(args, 1), s(args, 2));
            if let Some(c) = &state.kv_conn {
                let res: Option<String> = c.query_row(
                    "SELECT value FROM idb_records WHERE db = ?1 AND store = ?2 AND key = ?3",
                    rusqlite::params![db, store, key],
                    |r| r.get(0),
                ).ok();
                Ok(res.map(Val::Str).unwrap_or(Val::Null))
            } else {
                Ok(state.kv_mem.get(&format!("__idb__:{db}:{store}:{key}")).cloned().map(Val::Str).unwrap_or(Val::Null))
            }
        }
        "idb_delete" => (|| {
            let (db, store, key) = (s(args, 0), s(args, 1), s(args, 2));
            if let Some(c) = &state.kv_conn {
                c.execute("DELETE FROM idb_records WHERE db = ?1 AND store = ?2 AND key = ?3", rusqlite::params![db, store, key]).map_err(|e| e.to_string())?;
            } else {
                state.kv_mem.remove(&format!("__idb__:{db}:{store}:{key}"));
            }
            Ok(Val::Undefined)
        })(),
        "idb_clear" => (|| {
            let (db, store) = (s(args, 0), s(args, 1));
            if let Some(c) = &state.kv_conn {
                c.execute("DELETE FROM idb_records WHERE db = ?1 AND store = ?2", rusqlite::params![db, store]).map_err(|e| e.to_string())?;
            } else {
                let prefix = format!("__idb__:{db}:{store}:");
                state.kv_mem.retain(|k, _| !k.starts_with(&prefix));
            }
            Ok(Val::Undefined)
        })(),
        "idb_all" => (|| {
            let (db, store) = (s(args, 0), s(args, 1));
            if let Some(c) = &state.kv_conn {
                let mut stmt = c.prepare("SELECT key, value FROM idb_records WHERE db = ?1 AND store = ?2 ORDER BY key").map_err(|e| e.to_string())?;
                let rows: Vec<Value> = stmt.query_map(rusqlite::params![db, store], |r| {
                    Ok(json!({ "key": r.get::<_, String>(0)?, "value": r.get::<_, String>(1)? }))
                }).map_err(|e| e.to_string())?.filter_map(|r| r.ok()).collect();
                Ok(Val::Str(Value::Array(rows).to_string()))
            } else {
                let prefix = format!("__idb__:{db}:{store}:");
                let mut rows: Vec<(String, String)> = state.kv_mem.iter()
                    .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|rk| (rk.to_string(), v.clone())))
                    .collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0));
                let out: Vec<Value> = rows.into_iter().map(|(k, v)| json!({ "key": k, "value": v })).collect();
                Ok(Val::Str(Value::Array(out).to_string()))
            }
        })(),
        // ---- OS Keychain integration (strictly gated by permissions.keychain) ----
        "keychain_set" => {
            if !perms.keychain {
                return Some(Err("permission denied: OS keychain access requires permissions.keychain".into()));
            }
            keychain_set(s(args, 0), s(args, 1), s(args, 2)).map(|()| Val::Undefined)
        }
        "keychain_get" => {
            if !perms.keychain {
                return Some(Err("permission denied: OS keychain access requires permissions.keychain".into()));
            }
            keychain_get(s(args, 0), s(args, 1)).map(|v| v.map(Val::Str).unwrap_or(Val::Null))
        }
        "keychain_delete" => {
            if !perms.keychain {
                return Some(Err("permission denied: OS keychain access requires permissions.keychain".into()));
            }
            keychain_delete(s(args, 0), s(args, 1)).map(Val::Bool)
        }
        _ => return None,
    })
}

fn keychain_set(service: &str, account: &str, secret: &str) -> Result<(), String> {
    if service.is_empty() || account.is_empty() {
        return Err("service and account must be non-empty".into());
    }
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("security")
            .args(["add-generic-password", "-U", "-s", service, "-a", account, "-w", secret])
            .status()
            .map_err(|e| format!("macOS keychain unavailable: {e}"))?;
        return if status.success() { Ok(()) } else { Err("security add-generic-password failed".into()) };
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        let mut child = Command::new("secret-tool")
            .args(["store", "--label", service, "service", service, "account", account])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("NotSupportedError: OS keychain (secret-tool / libsecret) unavailable: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(secret.as_bytes());
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        return if status.success() { Ok(()) } else { Err("secret-tool store failed (no unlocked Secret Service keyring)".into()) };
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account, secret);
        Err("NotSupportedError: OS keychain backend is not implemented on this platform yet".into())
    }
}

fn keychain_get(service: &str, account: &str) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("security")
            .args(["find-generic-password", "-w", "-s", service, "-a", account])
            .output()
            .map_err(|e| format!("macOS keychain unavailable: {e}"))?;
        if out.status.success() {
            return Ok(Some(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string()));
        }
        return Ok(None);
    }
    #[cfg(target_os = "linux")]
    {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", service, "account", account])
            .output()
            .map_err(|e| format!("NotSupportedError: OS keychain (secret-tool / libsecret) unavailable: {e}"))?;
        if out.status.success() {
            return Ok(Some(String::from_utf8_lossy(&out.stdout).to_string()));
        }
        return Ok(None);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account);
        Err("NotSupportedError: OS keychain backend is not implemented on this platform yet".into())
    }
}

fn keychain_delete(service: &str, account: &str) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("security")
            .args(["delete-generic-password", "-s", service, "-a", account])
            .status()
            .map_err(|e| format!("macOS keychain unavailable: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "linux")]
    {
        let status = Command::new("secret-tool")
            .args(["clear", "service", service, "account", account])
            .status()
            .map_err(|e| format!("NotSupportedError: OS keychain (secret-tool / libsecret) unavailable: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account);
        Err("NotSupportedError: OS keychain backend is not implemented on this platform yet".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recv_db(rx: &std::sync::mpsc::Receiver<FetchResult>, expected_id: u32) -> FetchResult {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(r) = rx.recv_timeout(Duration::from_millis(200)) {
                if r.id == expected_id {
                    return r;
                }
            }
        }
        panic!("timed out waiting for DB reply {expected_id}");
    }

    #[test]
    fn async_sqlite_params_migrations_and_stats() {
        let mut st = DbState::new(None);
        let perms = Permissions::default();
        let life = Lifetime::default();
        let (tx, rx) = channel();
        let mut pending = 0usize;

        let opened: Value = serde_json::from_str(
            db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "db_open", &[Val::Str(":memory:".into())])
                .unwrap().unwrap().as_str().unwrap(),
        ).unwrap();
        let cid = opened["id"].as_u64().unwrap() as f64;

        let mig = json!([{ "version": 1, "name": "init", "sql": "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);" }]).to_string();
        db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "db_migrate", &[Val::Num(cid), Val::Num(1.0), Val::Str(mig)]).unwrap().unwrap();
        assert_eq!(recv_db(&rx, 1).error, None);

        db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "db_query", &[
            Val::Num(cid), Val::Num(2.0), Val::Str("INSERT INTO items (name) VALUES (?1)".into()), Val::Str(r#"["rendrix"]"#.into()), Val::Str("run".into()),
        ]).unwrap().unwrap();
        assert_eq!(recv_db(&rx, 2).error, None);

        db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "db_query", &[
            Val::Num(cid), Val::Num(3.0), Val::Str("SELECT name FROM items WHERE id = :id".into()), Val::Str(r#"{"id":1}"#.into()), Val::Str("get".into()),
        ]).unwrap().unwrap();
        let r = recv_db(&rx, 3);
        assert_eq!(r.error, None);
        let row: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(row["name"], "rendrix");

        let stats: Value = serde_json::from_str(db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "db_stats", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
        assert!(stats["queryCount"].as_u64().unwrap() >= 2);

        // Encrypted KV roundtrip
        let ct = db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "kv_encrypt", &[Val::Str("pw".into()), Val::Str("secret-value".into())]).unwrap().unwrap();
        let pt = db_op(&mut st, &perms, &life, &tx, &mut pending, "app", "kv_decrypt", &[Val::Str("pw".into()), ct]).unwrap().unwrap();
        assert_eq!(pt, Val::Str("secret-value".into()));
    }
}
