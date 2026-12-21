//! Linux and BSD notifications through `org.freedesktop.Notifications`.

use super::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// `NotificationClosed` reason for a `CloseNotification` call: the application already knows.
const CLOSED_BY_CALL: u32 = 3;

/// Server notification id → application notification id.
type Live = Arc<Mutex<HashMap<u32, u32>>>;

struct Server {
    connection: Connection,
    proxy: Proxy<'static>,
    body_markup: bool,
}

pub struct Notifier {
    tx: Sender<DesktopEvent>,
    server: Option<Server>,
    live: Live,
    icons: Vec<PathBuf>,
}

fn connect(tx: &Sender<DesktopEvent>, live: &Live) -> zbus::Result<Server> {
    let connection = Connection::session()?;
    let proxy: Proxy<'static> = Proxy::new(&connection, NAME, PATH, NAME)?;
    let capabilities: Vec<String> = proxy.call("GetCapabilities", &())?;
    // Subscribe before the first `Notify` so no signal is missed.
    let actions = proxy.receive_signal("ActionInvoked")?;
    let closed = proxy.receive_signal("NotificationClosed")?;
    let (sender, ids) = (tx.clone(), live.clone());
    std::thread::spawn(move || {
        for message in actions {
            let Ok((server_id, _action)) = message.body().deserialize::<(u32, String)>() else { continue };
            let Some(id) = ids.lock().ok().and_then(|l| l.get(&server_id).copied()) else { continue };
            if sender.send(DesktopEvent::Notification { id, kind: NotificationEventKind::Click }).is_err() {
                break;
            }
        }
    });
    let (sender, ids) = (tx.clone(), live.clone());
    std::thread::spawn(move || {
        for message in closed {
            let Ok((server_id, reason)) = message.body().deserialize::<(u32, u32)>() else { continue };
            let Some(id) = ids.lock().ok().and_then(|mut l| l.remove(&server_id)) else { continue };
            if reason != CLOSED_BY_CALL && sender.send(DesktopEvent::Notification { id, kind: NotificationEventKind::Close }).is_err() {
                break;
            }
        }
    });
    Ok(Server { connection, proxy, body_markup: capabilities.iter().any(|c| c == "body-markup") })
}

impl Notifier {
    pub fn new(tx: Sender<DesktopEvent>) -> Notifier {
        Notifier { tx, server: None, live: Live::default(), icons: Vec::new() }
    }

    pub fn show(&mut self, request: &NotificationRequest) -> Result<(), String> {
        if self.server.is_none() {
            self.server = Some(connect(&self.tx, &self.live).map_err(|e| format!("no notification service is available: {e}"))?);
        }
        let icon = request.icon.as_deref().and_then(|bytes| {
            let path = notification_icon(bytes)?;
            self.icons.push(path.clone());
            Some(path.to_string_lossy().into_owned())
        });
        let server = self.server.as_ref().expect("connected above");
        // Servers that render markup must not read tags out of application text.
        let body = if server.body_markup { request.body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { request.body.clone() };
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("suppress-sound", Value::from(request.silent));
        // Held across the call so a signal cannot be handled before the id is known.
        let mut live = self.live.lock().map_err(|_| "notification state is poisoned".to_string())?;
        let actions: &[&str] = &["default", ""];
        let server_id: u32 = server
            .proxy
            .call("Notify", &(request.app_name.as_str(), 0u32, icon.as_deref().unwrap_or(""), request.title.as_str(), body.as_str(), actions, hints, -1i32))
            .map_err(|e| format!("could not show the notification: {e}"))?;
        live.insert(server_id, request.id);
        let _ = self.tx.send(DesktopEvent::Notification { id: request.id, kind: NotificationEventKind::Show });
        Ok(())
    }

    pub fn close(&mut self, id: u32) {
        let Some(server) = self.server.as_ref() else { return };
        let found = self.live.lock().ok().and_then(|l| l.iter().find(|(_, app)| **app == id).map(|(server_id, _)| *server_id));
        if let Some(server_id) = found {
            let _: zbus::Result<()> = server.proxy.call("CloseNotification", &(server_id,));
        }
    }

    pub fn reports_dismissal(&self) -> bool {
        true
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            // Signal iterators hold their own connection references.
            let _ = server.connection.close();
        }
        for path in &self.icons {
            let _ = std::fs::remove_file(path);
        }
    }
}
