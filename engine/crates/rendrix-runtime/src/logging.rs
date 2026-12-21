//! Structured logging with configurable levels, JSON/text formatting, size-based log rotation,
//! and crash report writing for Rendrix diagnostics (Phase 9).

use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
    Off = 5,
}

impl LogLevel {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "trace" => Self::Trace,
            "debug" => Self::Debug,
            "info" => Self::Info,
            "warn" | "warning" => Self::Warn,
            "error" => Self::Error,
            "off" | "none" => Self::Off,
            _ => Self::Info,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Off => "off",
        }
    }
}

pub struct RotatingLogger {
    level: LogLevel,
    json_format: bool,
    file_path: Option<PathBuf>,
    max_bytes: u64,
    keep_files: usize,
    inner: Mutex<()>,
}

impl RotatingLogger {
    pub fn new(level: LogLevel, json_format: bool, file_path: Option<PathBuf>, max_bytes: u64, keep_files: usize) -> Self {
        Self {
            level,
            json_format,
            file_path,
            max_bytes: max_bytes.max(1024),
            keep_files: keep_files.max(1),
            inner: Mutex::new(()),
        }
    }

    pub fn from_env() -> Self {
        let level = std::env::var("RENDRIX_LOG").map(|s| LogLevel::parse(&s)).unwrap_or(LogLevel::Warn);
        let json_format = std::env::var("RENDRIX_LOG_FORMAT").is_ok_and(|s| s.eq_ignore_ascii_case("json"));
        let file_path = std::env::var_os("RENDRIX_LOG_FILE").map(PathBuf::from);
        Self::new(level, json_format, file_path, 5 * 1024 * 1024, 3)
    }

    pub fn log(&self, level: LogLevel, component: &str, message: &str, fields: Option<Value>) {
        if level < self.level || self.level == LogLevel::Off {
            return;
        }
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let line = if self.json_format {
            json!({
                "ts": ts,
                "level": level.name(),
                "component": component,
                "message": message,
                "fields": fields.unwrap_or(Value::Null),
            })
            .to_string()
        } else {
            format!("[{:.3}] [{}] [{}] {}", ts, level.name().to_uppercase(), component, message)
        };
        let _guard = self.inner.lock();
        if let Some(path) = &self.file_path {
            let _ = self.rotate_if_needed(path);
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{line}");
            }
        } else if level >= LogLevel::Warn {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    }

    fn rotate_if_needed(&self, path: &Path) -> std::io::Result<()> {
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if len < self.max_bytes {
            return Ok(());
        }
        for i in (1..self.keep_files).rev() {
            let src = path.with_extension(format!("log.{i}"));
            let dst = path.with_extension(format!("log.{}", i + 1));
            if src.exists() {
                let _ = fs::rename(src, dst);
            }
        }
        let rotated = path.with_extension("log.1");
        fs::rename(path, rotated)
    }
}

/// Write a structured JSON crash report to `dir`.
pub fn write_crash_report(dir: &Path, app_name: &str, reason: &str, backtrace: Option<&str>) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("crash-{}-{ts}.json", std::process::id()));
    let report = json!({
        "app": app_name,
        "version": env!("CARGO_PKG_VERSION"),
        "timestamp": ts,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "pid": std::process::id(),
        "reason": reason,
        "backtrace": backtrace,
    });
    fs::write(&path, serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_rotates_and_writes_crash_report() {
        let dir = std::env::temp_dir().join(format!("rendrix-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_file = dir.join("app.log");
        let logger = RotatingLogger::new(LogLevel::Info, true, Some(log_file.clone()), 1024, 2);
        let big = "x".repeat(400);
        for i in 0..6 {
            logger.log(LogLevel::Info, "runtime", &format!("msg-{i}-{big}"), None);
        }
        assert!(log_file.exists());
        assert!(log_file.with_extension("log.1").exists());
        let report = write_crash_report(&dir, "demo", "simulated panic", None).unwrap();
        let parsed: Value = serde_json::from_str(&fs::read_to_string(report).unwrap()).unwrap();
        assert_eq!(parsed["app"], "demo");
        assert_eq!(parsed["reason"], "simulated panic");
        let _ = fs::remove_dir_all(&dir);
    }
}
