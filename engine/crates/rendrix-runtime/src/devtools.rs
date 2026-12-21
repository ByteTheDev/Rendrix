//! Developer-tools overlay (R5.2): a live panel over a running app, driven by the same snapshot
//! the `--inspect` file dump uses.
//!
//! Nothing here exists unless `--devtools` was passed: [`Devtools`] is `None`, the overlay script
//! is never evaluated, and no frame does any extra work. With the flag, the runtime polls the
//! overlay's `wants()` at most ten times a second and, only while the panel is open, hands it an
//! [`inspector::snapshot`] — so the panel costs a snapshot per tenth of a second while it is
//! visible and nothing while it is closed or the flag is off.
//!
//! The overlay itself is ordinary DOM drawn by the app's own engine (see `devtools/overlay.js`),
//! which is why it needs nothing from the renderer: element picker via `elementFromPoint`, box
//! model via `getBoundingClientRect` and `getComputedStyle`, engine numbers via the snapshot.

use crate::inspector;
use crate::session::Session;
use rendrix_js::Val;
use std::time::{Duration, Instant};

/// The overlay script, evaluated once when devtools are enabled.
pub const OVERLAY_JS: &str = include_str!("devtools/overlay.js");

/// How often the runtime asks the overlay whether it is open.
const POLL: Duration = Duration::from_millis(100);

pub struct Devtools {
    next_poll: Instant,
    /// Whether this panel asked the session to measure its frames.
    measuring: bool,
}

impl Default for Devtools {
    fn default() -> Self {
        Self::new()
    }
}

impl Devtools {
    pub fn new() -> Self {
        Devtools { next_poll: Instant::now(), measuring: false }
    }

    /// Evaluate the overlay in one session's JS context. Every window owns its own context, so
    /// this is per window; the overlay itself refuses to install twice in the same context.
    pub fn install(&mut self, session: &mut Session) -> Result<(), String> {
        session.js.run_script("__rendrix_devtools", OVERLAY_JS).map_err(|e| e.to_string())
    }

    /// Ask the overlay whether it is open and, if so, feed it a fresh snapshot.
    /// Returns true when a snapshot was pushed (so a window knows to repaint).
    pub fn tick(&mut self, session: &mut Session) -> bool {
        let now = Instant::now();
        if now < self.next_poll {
            return false;
        }
        self.next_poll = now + POLL;
        // One cheap JS call; a session that never installed the overlay simply answers false.
        let open = matches!(session.js.eval("typeof __rendrixDevtools === 'object' && __rendrixDevtools.wants()"), Ok(Val::Bool(true)));
        if self.measuring != open {
            self.measuring = open;
            session.measure_gpu = open;
        }
        if !open {
            return false;
        }
        self.refresh(session).is_ok()
    }

    /// Push one snapshot regardless of the open state (used by `--devtools` headless runs and
    /// by tests to prove the feed path works).
    pub fn refresh(&mut self, session: &mut Session) -> Result<(), String> {
        let json = {
            let mut v = inspector::snapshot(session);
            v["graphics"] = inspector::graphics(session);
            serde_json::to_string(&v)
        }.map_err(|e| e.to_string())?;
        session.js.eval(&format!("__rendrixDevtools.feed({json})")).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Install the overlay in a session and open it, returning the state the overlay reports.
pub fn open(session: &mut Session) -> Result<String, String> {
    let mut d = Devtools::new();
    d.install(session)?;
    session.js.eval("__rendrixDevtools.open()").map_err(|e| e.to_string())?;
    d.refresh(session)?;
    let state = session.js.eval("JSON.stringify(__rendrixDevtools.state())").map_err(|e| e.to_string())?;
    match state {
        Val::Str(s) => Ok(s),
        other => Err(format!("the overlay did not report its state ({other:?})")),
    }
}
