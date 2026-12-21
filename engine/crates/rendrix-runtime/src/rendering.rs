//! The `rendering` section of an application's configuration.
//!
//! ```json
//! { "rendering": { "threading": "auto", "workerThreads": "auto", "frameRate": "display", "powerMode": "balanced" } }
//! ```
//!
//! Everything has a default that needs no tuning. The CLI rejects mistakes when it builds an
//! application; a runtime that meets a value it does not know (from a newer CLI) uses the default
//! instead of refusing to start.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Threading {
    /// A render thread and worker threads where the platform and the machine allow them.
    #[default]
    Auto,
    /// Everything on the window's own thread.
    Single,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerMode {
    /// Every core the engine can make use of.
    Performance,
    #[default]
    Balanced,
    /// Few threads, and no more than 60 frames per second.
    Efficiency,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(from = "Value", into = "Value")]
pub struct RenderingConfig {
    pub threading: Threading,
    /// Worker threads besides the window's own, or as many as suit the machine.
    pub worker_threads: Option<usize>,
    /// Frames per second at most, or whatever the display does.
    pub frame_rate: Option<f64>,
    pub power_mode: PowerMode,
}

/// Most worker threads an application can ask for.
pub const MAX_WORKERS: usize = 16;

/// A configuration applied to this machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rendering {
    /// Threads one frame may use, the window's own included.
    pub threads: usize,
    /// Whether windows may present from a thread of their own.
    pub render_thread: bool,
    /// Shortest time between two frames, if limited.
    pub frame_interval: Option<Duration>,
}

impl From<Value> for RenderingConfig {
    fn from(v: Value) -> RenderingConfig {
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        RenderingConfig {
            threading: if text("threading") == Some("single") { Threading::Single } else { Threading::Auto },
            worker_threads: v.get("workerThreads").and_then(Value::as_u64).map(|n| (n as usize).min(MAX_WORKERS)),
            frame_rate: v.get("frameRate").and_then(Value::as_f64).filter(|r| (1.0..=1000.0).contains(r)),
            power_mode: match text("powerMode") {
                Some("performance") => PowerMode::Performance,
                Some("efficiency") => PowerMode::Efficiency,
                _ => PowerMode::Balanced,
            },
        }
    }
}

impl From<RenderingConfig> for Value {
    fn from(c: RenderingConfig) -> Value {
        json!({
            "threading": match c.threading { Threading::Auto => "auto", Threading::Single => "single" },
            "workerThreads": c.worker_threads.map_or(json!("auto"), |n| json!(n)),
            "frameRate": c.frame_rate.map_or(json!("display"), |r| json!(r)),
            "powerMode": match c.power_mode { PowerMode::Performance => "performance", PowerMode::Balanced => "balanced", PowerMode::Efficiency => "efficiency" },
        })
    }
}

/// Threads per frame in `balanced` mode, leaving cores for the rest of the machine. Provisional:
/// scaling has not been measured yet.
const BALANCED_THREADS: usize = 4;
const EFFICIENT_THREADS: usize = 2;
const EFFICIENT_RATE: f64 = 60.0;

impl RenderingConfig {
    /// What this configuration means on a machine that offers `available` threads.
    pub fn on(&self, available: usize) -> Rendering {
        let threads = match (self.threading, self.worker_threads, self.power_mode) {
            (Threading::Single, ..) => 1,
            (_, Some(n), _) => n + 1,
            (_, None, PowerMode::Performance) => available,
            (_, None, PowerMode::Balanced) => available.min(BALANCED_THREADS),
            (_, None, PowerMode::Efficiency) => available.min(EFFICIENT_THREADS),
        };
        let limit = if self.power_mode == PowerMode::Efficiency { Some(EFFICIENT_RATE) } else { None };
        let rate = [self.frame_rate, limit].into_iter().flatten().reduce(f64::min);
        Rendering { threads: threads.max(1), render_thread: self.threading == Threading::Auto, frame_interval: rate.map(|r| Duration::from_secs_f64(1.0 / r)) }
    }

    /// What this configuration means here. `RENDRIX_THREADING=single` and `RENDRIX_THREADS=n`
    /// override it, to compare the two on any application.
    pub fn resolve(&self) -> Rendering {
        let mut c = *self;
        match std::env::var("RENDRIX_THREADING").as_deref() {
            Ok("single") => c.threading = Threading::Single,
            Ok("auto") => c.threading = Threading::Auto,
            _ => {}
        }
        if let Some(n) = rendrix_sched::requested_threads() {
            c.worker_threads = Some(n - 1);
        }
        let r = c.on(rendrix_sched::default_threads());
        rendrix_sched::reserve_threads(r.threads);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(v: Value) -> RenderingConfig {
        RenderingConfig::from(v)
    }

    #[test]
    fn defaults_need_no_configuration() {
        let c = config(json!({}));
        assert_eq!(c, RenderingConfig::default());
        assert_eq!(c.on(12), Rendering { threads: 4, render_thread: true, frame_interval: None });
        assert_eq!(c.on(1).threads, 1);
    }

    #[test]
    fn profiles_choose_threads_and_rate() {
        let on = |v| config(v).on(8);
        assert_eq!(on(json!({ "powerMode": "performance" })).threads, 8);
        assert_eq!(on(json!({ "threading": "single", "workerThreads": 6 })), Rendering { threads: 1, render_thread: false, frame_interval: None });
        assert_eq!(on(json!({ "workerThreads": 0 })).threads, 1);
        assert_eq!(on(json!({ "workerThreads": 900 })).threads, MAX_WORKERS + 1);
        let e = on(json!({ "powerMode": "efficiency", "frameRate": 120 }));
        assert_eq!((e.threads, e.frame_interval), (2, Some(Duration::from_secs_f64(1.0 / 60.0))));
        assert_eq!(on(json!({ "powerMode": "efficiency", "frameRate": 30 })).frame_interval, Some(Duration::from_secs_f64(1.0 / 30.0)));
    }

    #[test]
    fn unknown_values_fall_back_and_known_ones_round_trip() {
        assert_eq!(config(json!({ "threading": "fibers", "workerThreads": "many", "frameRate": -1, "powerMode": 3 })), RenderingConfig::default());
        let c = config(json!({ "threading": "single", "workerThreads": 3, "frameRate": 144, "powerMode": "efficiency" }));
        assert_eq!(config(Value::from(c)), c);
    }
}
