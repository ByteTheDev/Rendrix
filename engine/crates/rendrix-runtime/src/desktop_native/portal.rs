//! Wayland global shortcuts through the XDG desktop portal (`org.freedesktop.portal.GlobalShortcuts`).
//!
//! A portal session accepts one `BindShortcuts` call, so every change to the set opens a new
//! session. The desktop may ask the user to confirm, and may assign a different key than the one
//! requested; registration therefore succeeds before the user has answered.

use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

type Bindings = BTreeMap<String, Accelerator>;
type Results = HashMap<String, OwnedValue>;
type Options<'a> = HashMap<&'a str, Value<'a>>;

pub struct Portal {
    /// The complete set to bind, sent after each change.
    changes: Sender<Bindings>,
    connection: Connection,
    bound: Bindings,
}

/// Call a portal method that answers through a `Request` object and wait for that answer.
fn request(connection: &Connection, token: &str, call: impl FnOnce() -> zbus::Result<OwnedObjectPath>) -> zbus::Result<Results> {
    let unique = connection.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let path = format!("{PATH}/request/{unique}/{token}");
    let reply: Proxy<'_> = Proxy::new(connection, NAME, path, "org.freedesktop.portal.Request")?;
    // Subscribe first: the answer may beat the method reply.
    let mut responses = reply.receive_signal("Response")?;
    call()?;
    let message = responses.next().ok_or_else(|| zbus::Error::Failure("the portal closed the request".into()))?;
    let (code, results): (u32, Results) = message.body().deserialize()?;
    if code != 0 {
        return Err(zbus::Error::Failure("the request was declined".into()));
    }
    Ok(results)
}

fn bind(connection: &Connection, proxy: &Proxy<'_>, bindings: &Bindings, serial: u32) -> zbus::Result<String> {
    let token = format!("rendrix_{}_{serial}", std::process::id());
    let create = format!("{token}_create");
    let results = request(connection, &create, || {
        let options: Options<'_> = HashMap::from([("handle_token", Value::from(create.as_str())), ("session_handle_token", Value::from(token.as_str()))]);
        proxy.call("CreateSession", &(options,))
    })?;
    let session = results.get("session_handle").and_then(|v| v.downcast_ref::<String>().ok()).ok_or_else(|| zbus::Error::Failure("the portal returned no session".into()))?;
    let session_path = OwnedObjectPath::try_from(session.as_str())?;
    let bind = format!("{token}_bind");
    request(connection, &bind, || {
        let shortcuts: Vec<(&str, Options<'_>)> = bindings
            .iter()
            .map(|(name, a)| (name.as_str(), HashMap::from([("description", Value::from(name.as_str())), ("preferred_trigger", Value::from(a.xdg_trigger()))])))
            .collect();
        let options: Options<'_> = HashMap::from([("handle_token", Value::from(bind.as_str()))]);
        proxy.call("BindShortcuts", &(&session_path, shortcuts, "", options))
    })?;
    Ok(session)
}

fn close_session(connection: &Connection, session: &str) {
    let proxy: zbus::Result<Proxy<'_>> = Proxy::new(connection, NAME, session.to_string(), "org.freedesktop.portal.Session");
    if let Ok(proxy) = proxy {
        let _: zbus::Result<()> = proxy.call("Close", &());
    }
}

impl Portal {
    pub fn connect(tx: Sender<DesktopEvent>) -> Result<Portal, String> {
        let unavailable = |e: zbus::Error| format!("global shortcuts are unavailable: this Wayland desktop offers no shortcut portal ({e})");
        let connection = Connection::session().map_err(unavailable)?;
        let proxy: Proxy<'static> = Proxy::new(&connection, NAME, PATH, SHORTCUTS).map_err(unavailable)?;
        let _: u32 = proxy.get_property("version").map_err(unavailable)?;
        let activated = proxy.receive_signal("Activated").map_err(unavailable)?;
        let session = Arc::new(Mutex::new(None::<String>));
        let current = session.clone();
        std::thread::spawn(move || {
            for message in activated {
                let Ok((handle, shortcut, _, _)) = message.body().deserialize::<(OwnedObjectPath, String, u64, Results)>() else { continue };
                if current.lock().is_ok_and(|s| s.as_deref() == Some(handle.as_str())) && tx.send(DesktopEvent::Shortcut(shortcut)).is_err() {
                    break;
                }
            }
        });
        let owner = connection.clone();
        let (changes, queue) = channel::<Bindings>();
        std::thread::spawn(move || {
            let mut serial = 0;
            while let Ok(mut bindings) = queue.recv() {
                // Registrations made together share one prompt.
                std::thread::sleep(std::time::Duration::from_millis(100));
                while let Ok(newer) = queue.try_recv() {
                    bindings = newer;
                }
                let previous = session.lock().ok().and_then(|mut s| s.take());
                if let Some(previous) = previous {
                    close_session(&connection, &previous);
                }
                if bindings.is_empty() {
                    continue;
                }
                serial += 1;
                match bind(&connection, &proxy, &bindings, serial) {
                    Ok(next) => {
                        if let Ok(mut s) = session.lock() {
                            *s = Some(next);
                        }
                    }
                    Err(e) => eprintln!("[rendrix] the desktop did not bind the global shortcuts: {e}"),
                }
            }
            let last = session.lock().ok().and_then(|mut s| s.take());
            if let Some(last) = last {
                close_session(&connection, &last);
            }
        });
        Ok(Portal { changes, connection: owner, bound: Bindings::new() })
    }

    pub fn register(&mut self, accelerator: &Accelerator) -> Result<(), String> {
        self.bound.insert(accelerator.canonical(), accelerator.clone());
        self.changes.send(self.bound.clone()).map_err(|_| "the shortcut portal has stopped".to_string())
    }

    pub fn unregister(&mut self, accelerator: &Accelerator) {
        if self.bound.remove(&accelerator.canonical()).is_some() {
            let _ = self.changes.send(self.bound.clone());
        }
    }
}

// Closing the private bus connection also wakes an unanswered portal request
// and the activation listener, both of which can otherwise wait indefinitely.
impl Drop for Portal {
    fn drop(&mut self) {
        let _ = self.connection.clone().close();
    }
}
