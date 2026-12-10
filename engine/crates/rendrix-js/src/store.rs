//! Durable storage behind `localStorage`: one SQLite database per app.
//!
//! The surface stays exactly `Storage` (`getItem`/`setItem`/`removeItem`/`clear`/`key`/`length`
//! plus property access); this module is only the durable part underneath. Every mutation is its
//! own transaction on a WAL database with `synchronous = FULL`, so a committed `setItem` is on disk
//! before it returns and a process killed at any point reads back exactly the values it was told
//! were saved — half-written state is never visible.
//!
//! Why SQLite: it is the only embedded engine that is one file, ACID with a documented crash
//! model, ships as a C source we compile ourselves (`bundled`, so no system library and no new
//! build requirement past the `cc` toolchain QuickJS already needs), runs unchanged on every
//! desktop, Android, iOS and BSD target, and costs no extra thread. A JSON file rewritten on every
//! `setItem` (the previous format) loses data on a crash mid-write and degrades to O(n) per write.
//!
//! Limits are documented in `docs/STORAGE.md`: 5 MiB per app across keys and values.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::host::STORAGE_QUOTA as LOCAL_QUOTA;

/// A failed mutation, rendered for script as `Name: message` (see the prelude's `storageThrow`,
/// which turns the name into a `DOMException`).
#[derive(Debug)]
pub enum StorageError {
    /// The write would push the app past [`LOCAL_QUOTA`].
    Quota { used: u64, wanted: u64 },
    /// The database refused the write (disk full, corrupt file, a second process holding the lock).
    Failed(String),
}

impl StorageError {
    pub fn message(&self, key: &str) -> String {
        match self {
            StorageError::Quota { used, wanted } => format!(
                "QuotaExceededError: localStorage holds {used} of {LOCAL_QUOTA} bytes; '{key}' needs {wanted} more"
            ),
            StorageError::Failed(e) => format!("UnknownError: localStorage write failed: {e}"),
        }
    }
}

fn failed(e: rusqlite::Error) -> StorageError {
    StorageError::Failed(e.to_string())
}

/// One app's key-value database.
pub struct Store {
    conn: Connection,
    /// Payload bytes (keys + values) currently stored, kept in step with every mutation so a
    /// `setItem` never has to scan the table to answer the quota question.
    bytes: u64,
}

impl Store {
    /// Open (or create) the database at `path`, creating its directory.
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        // WAL: readers never block the writer and a crash mid-commit rolls back to the last
        // committed transaction. `synchronous = FULL` makes the commit durable (fsync) before
        // `setItem` returns; `NORMAL` would leave the newest commit in the OS cache, which is
        // exactly the value a killed app is least willing to lose.
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if !mode.eq_ignore_ascii_case("wal") {
            // Some network filesystems refuse WAL; the rollback journal is still atomic, just slower.
            eprintln!("rendrix: localStorage journal_mode is '{mode}', not WAL");
        }
        conn.pragma_update(None, "synchronous", 2u32).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY NOT NULL, v TEXT NOT NULL) STRICT;",
        )
        .map_err(|e| format!("cannot create the storage schema: {e}"))?;
        let mut store = Store { conn, bytes: 0 };
        store.bytes = store.sum_payload().map_err(|e| e.to_string())?;
        Ok(store)
    }

    fn sum_payload(&self) -> rusqlite::Result<u64> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(CAST(key AS BLOB)) + LENGTH(CAST(value AS BLOB))), 0) FROM kv",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as u64)
    }

    /// Every stored pair, in key order (the order `Storage` enumerates).
    pub fn load(&self) -> Result<BTreeMap<String, String>, String> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM kv").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (k, v) = row.map_err(|e| e.to_string())?;
            out.insert(k, v);
        }
        Ok(out)
    }

    /// Bytes of key + value payload stored right now.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Store `value` under `key`, or fail with [`StorageError::Quota`] before touching the file.
    pub fn put(&mut self, key: &str, value: &str) -> Result<(), StorageError> {
        let previous: u64 = self
            .conn
            .query_row(
                "SELECT LENGTH(CAST(key AS BLOB)) + LENGTH(CAST(value AS BLOB)) FROM kv WHERE key = ?1",
                params![key],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(failed)?
            .map(|n| n.max(0) as u64)
            .unwrap_or(0);
        let next = self.bytes - previous + key.len() as u64 + value.len() as u64;
        if next > LOCAL_QUOTA {
            return Err(StorageError::Quota { used: self.bytes - previous, wanted: key.len() as u64 + value.len() as u64 });
        }
        let tx = self.conn.transaction().map_err(failed)?;
        tx.execute("INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])
            .map_err(failed)?;
        tx.commit().map_err(failed)?;
        self.bytes = next;
        Ok(())
    }

    /// Drop `key` (a missing key is not an error, as in `removeItem`).
    pub fn remove(&mut self, key: &str) -> Result<(), StorageError> {
        let previous: u64 = self
            .conn
            .query_row(
                "SELECT LENGTH(CAST(key AS BLOB)) + LENGTH(CAST(value AS BLOB)) FROM kv WHERE key = ?1",
                params![key],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(failed)?
            .map(|n| n.max(0) as u64)
            .unwrap_or(0);
        let tx = self.conn.transaction().map_err(failed)?;
        tx.execute("DELETE FROM kv WHERE key = ?1", params![key]).map_err(failed)?;
        tx.commit().map_err(failed)?;
        self.bytes -= previous;
        Ok(())
    }

    /// Drop every pair. The file keeps its page count (SQLite reuses freed pages, so a later
    /// workload is not charged for part of the previous one beyond the quota itself).
    pub fn clear(&mut self) -> Result<(), StorageError> {
        let tx = self.conn.transaction().map_err(failed)?;
        tx.execute("DELETE FROM kv", []).map_err(failed)?;
        tx.commit().map_err(failed)?;
        self.bytes = 0;
        Ok(())
    }

    /// Import pairs from the pre-SQLite `localStorage.json`, all in one transaction. Existing keys
    /// win, so re-running an interrupted import cannot clobber newer values.
    pub fn import(&mut self, entries: &BTreeMap<String, String>) -> Result<usize, StorageError> {
        let tx = self.conn.transaction().map_err(failed)?;
        let mut imported = 0;
        {
            let mut stmt = tx
                .prepare("INSERT OR IGNORE INTO kv (key, value) VALUES (?1, ?2)")
                .map_err(failed)?;
            for (k, v) in entries {
                imported += stmt.execute(params![k, v]).map_err(failed)?;
            }
        }
        tx.commit().map_err(failed)?;
        self.bytes = self.sum_payload().map_err(failed)?;
        Ok(imported)
    }

    /// Record that `done` (a named one-time step) has run, so it never runs again.
    pub fn mark(&mut self, done: &str) -> Result<(), StorageError> {
        self.conn
            .execute("INSERT OR REPLACE INTO meta (k, v) VALUES ('migration', ?1)", params![done])
            .map_err(failed)?;
        Ok(())
    }

    /// Whether [`Store::mark`] recorded `done`.
    pub fn marked(&self, done: &str) -> bool {
        self.conn
            .query_row("SELECT v FROM meta WHERE k = 'migration'", [], |r| r.get::<_, String>(0))
            .optional()
            .map(|v| v.as_deref() == Some(done))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rendrix-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("storage.db")
    }

    #[test]
    fn commits_are_readable_by_a_second_handle() {
        let path = temp_db("reopen");
        {
            let mut s = Store::open(&path).unwrap();
            s.put("a", "1").unwrap();
            s.put("b", "two").unwrap();
            s.put("a", "three").unwrap();
            assert_eq!(s.bytes(), 1 + 5 + 1 + 3);
        }
        let s = Store::open(&path).unwrap();
        let all = s.load().unwrap();
        assert_eq!(all.get("a").map(String::as_str), Some("three"));
        assert_eq!(all.get("b").map(String::as_str), Some("two"));
        assert_eq!(s.bytes(), 10);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn quota_is_enforced_before_the_write() {
        let path = temp_db("quota");
        let mut s = Store::open(&path).unwrap();
        let big = "x".repeat(LOCAL_QUOTA as usize);
        match s.put("k", &big) {
            Err(StorageError::Quota { .. }) => {}
            other => panic!("expected a quota error, got {other:?}"),
        }
        assert!(s.load().unwrap().is_empty(), "a rejected write must not store anything");
        // Replacing an existing value is charged the difference, not the whole value.
        s.put("k", &"y".repeat(1000)).unwrap();
        s.put("k", &"z".repeat(2000)).unwrap();
        assert_eq!(s.bytes(), 2001);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn remove_and_clear_keep_the_byte_count_honest() {
        let path = temp_db("clear");
        let mut s = Store::open(&path).unwrap();
        s.put("a", "1").unwrap();
        s.put("b", "2").unwrap();
        s.remove("a").unwrap();
        s.remove("missing").unwrap();
        assert_eq!(s.bytes(), 2);
        s.clear().unwrap();
        assert_eq!(s.bytes(), 0);
        assert!(s.load().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn import_keeps_existing_values_and_is_idempotent() {
        let path = temp_db("import");
        let mut s = Store::open(&path).unwrap();
        s.put("keep", "new").unwrap();
        let legacy: BTreeMap<String, String> =
            [("keep".to_string(), "old".to_string()), ("fresh".to_string(), "v".to_string())].into_iter().collect();
        assert_eq!(s.import(&legacy).unwrap(), 1);
        assert_eq!(s.import(&legacy).unwrap(), 0);
        let all = s.load().unwrap();
        assert_eq!(all.get("keep").map(String::as_str), Some("new"));
        assert_eq!(all.get("fresh").map(String::as_str), Some("v"));
        assert_eq!(s.bytes(), (4 + 3) + (5 + 1));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn marks_persist() {
        let path = temp_db("mark");
        {
            let mut s = Store::open(&path).unwrap();
            assert!(!s.marked("legacy-json"));
            s.mark("legacy-json").unwrap();
        }
        assert!(Store::open(&path).unwrap().marked("legacy-json"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
