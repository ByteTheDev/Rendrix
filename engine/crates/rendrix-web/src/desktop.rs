//! Notifications in the browser. The engine runs in a worker, so requests are queued for the page
//! to perform and its events are queued back. Global shortcuts and the tray do not exist here.

use rendrix_js::desktop::{Accelerator, DesktopBackend, DesktopEvent, NotificationEventKind, NotificationPermission, NotificationRequest, TraySpec};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn parse_permission(s: &str) -> NotificationPermission {
    match s {
        "granted" => NotificationPermission::Granted,
        "default" => NotificationPermission::Default,
        _ => NotificationPermission::Denied,
    }
}

#[derive(Default)]
struct Shared {
    /// Requests the page has not collected yet.
    commands: RefCell<Vec<Value>>,
    events: RefCell<Vec<DesktopEvent>>,
    permission: Cell<NotificationPermission>,
}

#[derive(Clone)]
pub struct WebDesktopState(Rc<Shared>);

impl WebDesktopState {
    pub fn new(permission: &str) -> WebDesktopState {
        let shared = Shared::default();
        shared.permission.set(parse_permission(permission));
        WebDesktopState(Rc::new(shared))
    }
    pub fn take_commands(&self) -> Vec<Value> {
        std::mem::take(&mut *self.0.commands.borrow_mut())
    }
    pub fn notification_event(&self, id: u32, kind: &str) {
        let kind = match kind {
            "show" => NotificationEventKind::Show,
            "click" => NotificationEventKind::Click,
            "close" => NotificationEventKind::Close,
            _ => NotificationEventKind::Error,
        };
        self.0.events.borrow_mut().push(DesktopEvent::Notification { id, kind });
    }
    pub fn set_permission(&self, permission: &str) {
        self.0.permission.set(parse_permission(permission));
        self.0.events.borrow_mut().push(DesktopEvent::PermissionChanged);
    }
}

pub struct WebDesktop(pub WebDesktopState);

impl DesktopBackend for WebDesktop {
    fn notify(&mut self, r: &NotificationRequest) -> Result<(), String> {
        let command = json!({ "op": "show", "id": r.id, "title": r.title, "body": r.body, "tag": r.tag, "silent": r.silent, "icon": r.icon });
        self.0 .0.commands.borrow_mut().push(command);
        Ok(())
    }
    fn close_notification(&mut self, id: u32) {
        self.0 .0.commands.borrow_mut().push(json!({ "op": "close", "id": id }));
    }
    fn permission(&self) -> NotificationPermission {
        self.0 .0.permission.get()
    }
    fn request_permission(&mut self) {
        self.0 .0.commands.borrow_mut().push(json!({ "op": "request" }));
    }
    fn needs_polling(&self) -> bool {
        false // the page's messages wake the frame loop
    }
    fn register_shortcut(&mut self, _accelerator: &Accelerator) -> Result<(), String> {
        Err("global shortcuts are only available on desktop".into())
    }
    fn unregister_shortcut(&mut self, _accelerator: &Accelerator) {}
    fn set_tray(&mut self, _tray: &TraySpec) -> Result<(), String> {
        Err("the system tray is only available on desktop".into())
    }
    fn remove_tray(&mut self) {}
    fn poll(&mut self) -> Vec<DesktopEvent> {
        std::mem::take(&mut *self.0 .0.events.borrow_mut())
    }
}
