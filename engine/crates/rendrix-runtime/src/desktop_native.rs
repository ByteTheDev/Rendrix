//! The operating-system [`DesktopBackend`] used by the native window driver (desktop only).
//!
//! | service          | Windows                  | macOS                  | Linux / BSD            |
//! |------------------|--------------------------|------------------------|------------------------|
//! | notifications    | WinRT toasts             | `osascript` (no events)| `notify-send` (no events) |
//! | global shortcuts | `global-hotkey`          | `global-hotkey`        | `global-hotkey` (X11)  |
//! | tray icon        | `tray-icon`              | `tray-icon`            | not supported          |
//!
//! Everything here is created and used on the thread that runs the window event loop.

use rendrix_js::desktop::{Accelerator, DesktopBackend, DesktopEvent, NotificationEventKind, NotificationRequest, TraySpec};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

thread_local! {
    /// The OS libraries publish every window's hotkey presses on one process-wide channel, so
    /// presses are routed to the backend that owns the registration.
    static HOTKEY_OWNERS: RefCell<HashMap<u32, (Sender<DesktopEvent>, String)>> = RefCell::new(HashMap::new());
}

fn route_hotkeys() {
    while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
        if event.state != HotKeyState::Pressed {
            continue;
        }
        HOTKEY_OWNERS.with(|owners| {
            if let Some((tx, name)) = owners.borrow().get(&event.id) {
                let _ = tx.send(DesktopEvent::Shortcut(name.clone()));
            }
        });
    }
}

fn hotkey(a: &Accelerator) -> Result<HotKey, String> {
    let code: Code = a.code.parse().map_err(|_| format!("key '{}' cannot be registered on this platform", a.code))?;
    let mut mods = Modifiers::empty();
    for (on, m) in [(a.ctrl, Modifiers::CONTROL), (a.alt, Modifiers::ALT), (a.shift, Modifiers::SHIFT), (a.meta, Modifiers::META)] {
        if on {
            mods |= m;
        }
    }
    Ok(HotKey::new(Some(mods), code))
}

pub struct NativeDesktop {
    tx: Sender<DesktopEvent>,
    rx: Receiver<DesktopEvent>,
    manager: Option<GlobalHotKeyManager>,
    hotkeys: HashMap<String, HotKey>,
    notifier: notifications::Notifier,
    tray: Option<tray::Tray>,
}

impl NativeDesktop {
    pub fn new() -> NativeDesktop {
        let (tx, rx) = channel();
        NativeDesktop { notifier: notifications::Notifier::new(tx.clone()), tx, rx, manager: None, hotkeys: HashMap::new(), tray: None }
    }
}

impl Default for NativeDesktop {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopBackend for NativeDesktop {
    fn notify(&mut self, request: &NotificationRequest) -> Result<(), String> {
        self.notifier.show(request)
    }

    fn close_notification(&mut self, id: u32) {
        self.notifier.close(id);
    }

    fn register_shortcut(&mut self, accelerator: &Accelerator) -> Result<(), String> {
        #[cfg(not(any(windows, target_os = "macos")))]
        if std::env::var_os("DISPLAY").is_none() {
            return Err("global shortcuts need an X11 display (Wayland is not supported)".into());
        }
        let key = hotkey(accelerator)?;
        if self.manager.is_none() {
            self.manager = Some(GlobalHotKeyManager::new().map_err(|e| format!("global shortcuts are unavailable: {e}"))?);
        }
        let name = accelerator.canonical();
        self.manager.as_ref().expect("created above").register(key).map_err(|e| format!("could not register '{name}' (is another application using it?): {e}"))?;
        HOTKEY_OWNERS.with(|o| o.borrow_mut().insert(key.id(), (self.tx.clone(), name.clone())));
        self.hotkeys.insert(name, key);
        Ok(())
    }

    fn unregister_shortcut(&mut self, accelerator: &Accelerator) {
        if let (Some(key), Some(manager)) = (self.hotkeys.remove(&accelerator.canonical()), self.manager.as_ref()) {
            let _ = manager.unregister(key);
            HOTKEY_OWNERS.with(|o| o.borrow_mut().remove(&key.id()));
        }
    }

    fn set_tray(&mut self, spec: &TraySpec) -> Result<(), String> {
        match self.tray.as_mut() {
            Some(t) => t.update(spec),
            None => {
                self.tray = Some(tray::Tray::new(spec, self.tx.clone())?);
                Ok(())
            }
        }
    }

    fn remove_tray(&mut self) {
        self.tray = None;
    }

    fn reports_dismissal(&self) -> bool {
        cfg!(windows)
    }

    fn poll(&mut self) -> Vec<DesktopEvent> {
        route_hotkeys();
        tray::route();
        self.rx.try_iter().collect()
    }
}

impl Drop for NativeDesktop {
    fn drop(&mut self) {
        for (_, key) in std::mem::take(&mut self.hotkeys) {
            if let Some(m) = self.manager.as_ref() {
                let _ = m.unregister(key);
            }
            let _ = HOTKEY_OWNERS.try_with(|o| o.borrow_mut().remove(&key.id()));
        }
    }
}

#[cfg(windows)]
mod notifications {
    use super::*;
    use std::path::PathBuf;
    use windows::core::{IInspectable, Interface, HSTRING, PCWSTR};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    use windows::UI::Notifications::{ToastDismissalReason, ToastDismissedEventArgs, ToastFailedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier};

    pub struct Notifier {
        tx: Sender<DesktopEvent>,
        toasts: HashMap<u32, (ToastNotifier, ToastNotification)>,
        icons: Vec<PathBuf>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Unpackaged programs must name themselves under `AppUserModelId` before Windows will show
    /// their toasts. This writes one per-user registry value the first time an app notifies.
    fn register_app_id(app_name: &str) -> Result<String, String> {
        let safe: String = app_name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
        let id = format!("Rendrix.App.{}", if safe.is_empty() { "app" } else { &safe });
        let key = wide(&format!("Software\\Classes\\AppUserModelId\\{id}"));
        let name = wide("DisplayName");
        let value = wide(app_name);
        let status = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(value.as_ptr().cast()), (value.len() * 2) as u32) };
        status.ok().map_err(|e| format!("could not register the notification sender: {e}"))?;
        Ok(id)
    }

    fn escape(s: &str) -> String {
        // XML 1.0 forbids most control characters outright.
        let clean: String = s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
        clean.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    fn extension(bytes: &[u8]) -> &'static str {
        match image::guess_format(bytes) {
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::Gif) => "gif",
            _ => "png",
        }
    }

    pub(super) fn toast_xml(request: &NotificationRequest, icon_url: Option<&str>) -> String {
        let image = icon_url.map(|u| format!("<image placement=\"appLogoOverride\" src=\"{}\"/>", escape(u))).unwrap_or_default();
        let audio = if request.silent { "<audio silent=\"true\"/>" } else { "" };
        format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text>{image}</binding></visual>{audio}</toast>", escape(&request.title), escape(&request.body))
    }

    impl Notifier {
        pub fn new(tx: Sender<DesktopEvent>) -> Notifier {
            Notifier { tx, toasts: HashMap::new(), icons: Vec::new() }
        }

        pub fn show(&mut self, request: &NotificationRequest) -> Result<(), String> {
            let app_id = register_app_id(&request.app_name)?;
            let icon_url = request.icon.as_deref().and_then(|bytes| {
                let path = std::env::temp_dir().join(format!("rendrix-toast-{}-{}.{}", std::process::id(), request.id, extension(bytes)));
                std::fs::write(&path, bytes).ok()?;
                let url = format!("file:///{}", path.to_string_lossy().replace('\\', "/"));
                self.icons.push(path);
                Some(url)
            });
            let xml = toast_xml(request, icon_url.as_deref());
            self.present(request.id, &app_id, &xml).map_err(|e| format!("could not show the notification: {e}"))?;
            let _ = self.tx.send(DesktopEvent::Notification { id: request.id, kind: NotificationEventKind::Show });
            Ok(())
        }

        fn present(&mut self, id: u32, app_id: &str, xml: &str) -> windows::core::Result<()> {
            let document = XmlDocument::new()?;
            document.LoadXml(&HSTRING::from(xml))?;
            let toast = ToastNotification::CreateToastNotification(&document)?;
            let send = move |tx: &Sender<DesktopEvent>, kind| {
                let _ = tx.send(DesktopEvent::Notification { id, kind });
            };
            let tx = self.tx.clone();
            toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
                send(&tx, NotificationEventKind::Click);
                Ok(())
            }))?;
            let tx = self.tx.clone();
            toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, args| {
                // A timed-out toast moves to the notification centre and can still be clicked.
                if let Some(args) = args.as_ref() {
                    if args.Reason()? != ToastDismissalReason::TimedOut {
                        send(&tx, NotificationEventKind::Close);
                    }
                }
                Ok(())
            }))?;
            let tx = self.tx.clone();
            toast.Failed(&TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, _| {
                send(&tx, NotificationEventKind::Error);
                Ok(())
            }))?;
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?;
            notifier.Show(&toast)?;
            self.toasts.insert(id, (notifier, toast.cast()?));
            Ok(())
        }

        pub fn close(&mut self, id: u32) {
            if let Some((notifier, toast)) = self.toasts.remove(&id) {
                let _ = notifier.Hide(&toast);
            }
        }
    }

    impl Drop for Notifier {
        fn drop(&mut self) {
            for path in &self.icons {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn toast_markup_escapes_application_text() {
            let r = NotificationRequest { title: "a <b> & \"c\"\u{1}\u{a0}".into(), body: "</text><audio/>".into(), silent: true, ..Default::default() };
            let xml = toast_xml(&r, None);
            assert!(!xml.contains("<b>") && !xml.contains("</text><audio/>") && !xml.contains('\u{1}'), "{xml}");
            assert!(xml.contains("<audio silent=\"true\"/>"));
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(xml.as_str())).expect("well-formed");
        }
    }
}

/// macOS and other Unix systems hand the text to a system tool. Neither reports clicks or
/// dismissal back, so only `show` (or `error`) is delivered.
#[cfg(not(windows))]
mod notifications {
    use super::*;
    use std::process::{Command, Stdio};

    pub struct Notifier {
        tx: Sender<DesktopEvent>,
    }

    impl Notifier {
        pub fn new(tx: Sender<DesktopEvent>) -> Notifier {
            Notifier { tx }
        }

        pub fn show(&mut self, request: &NotificationRequest) -> Result<(), String> {
            // Text travels as separate arguments, never inside a script or shell string.
            #[cfg(target_os = "macos")]
            let mut command = {
                let mut c = Command::new("osascript");
                c.args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run", "--"]);
                c.arg(&request.title).arg(&request.body);
                c
            };
            #[cfg(not(target_os = "macos"))]
            let mut command = {
                let mut c = Command::new("notify-send");
                c.arg("-a").arg(&request.app_name).arg("--").arg(&request.title).arg(&request.body);
                c
            };
            let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("could not show the notification: {e}"))?;
            let tx = self.tx.clone();
            let id = request.id;
            std::thread::spawn(move || {
                let kind = if child.wait().is_ok_and(|s| s.success()) { NotificationEventKind::Show } else { NotificationEventKind::Error };
                let _ = tx.send(DesktopEvent::Notification { id, kind });
            });
            Ok(())
        }

        pub fn close(&mut self, _id: u32) {}
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod tray {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    thread_local! {
        static TRAY_OWNERS: RefCell<HashMap<String, Sender<DesktopEvent>>> = RefCell::new(HashMap::new());
    }

    static NEXT: AtomicU32 = AtomicU32::new(1);

    pub struct Tray {
        key: String,
        icon: TrayIcon,
    }

    /// Menu item ids are prefixed with the owning tray's key (`key/id`).
    pub fn route() {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { id, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                TRAY_OWNERS.with(|o| {
                    if let Some(tx) = o.borrow().get(&id.0) {
                        let _ = tx.send(DesktopEvent::TrayClick);
                    }
                });
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some((key, item)) = event.id.0.split_once('/') {
                TRAY_OWNERS.with(|o| {
                    if let Some(tx) = o.borrow().get(key) {
                        let _ = tx.send(DesktopEvent::TraySelect(item.to_string()));
                    }
                });
            }
        }
    }

    fn icon(bytes: Option<&[u8]>) -> Result<Icon, String> {
        let (rgba, w, h) = match bytes {
            Some(b) => {
                let img = image::load_from_memory(b).map_err(|e| format!("tray icon: {e}"))?.thumbnail(64, 64).to_rgba8();
                let (w, h) = img.dimensions();
                (img.into_raw(), w, h)
            }
            None => {
                // A plain rounded square in the accent colour.
                let n = 32u32;
                let mut px = Vec::with_capacity((n * n * 4) as usize);
                for y in 0..n {
                    for x in 0..n {
                        let corner = |v: u32| (v.min(n - 1 - v) as f32 - 8.0).min(0.0);
                        let inside = (corner(x).powi(2) + corner(y).powi(2)).sqrt() <= 8.0;
                        px.extend_from_slice(&[26, 115, 232, if inside { 255 } else { 0 }]);
                    }
                }
                (px, n, n)
            }
        };
        Icon::from_rgba(rgba, w, h).map_err(|e| format!("tray icon: {e}"))
    }

    fn menu(key: &str, spec: &TraySpec) -> Result<Option<Menu>, String> {
        if spec.menu.is_empty() {
            return Ok(None);
        }
        let menu = Menu::new();
        for item in &spec.menu {
            let added = if item.separator {
                menu.append(&PredefinedMenuItem::separator())
            } else {
                menu.append(&MenuItem::with_id(format!("{key}/{}", item.id), &item.label, item.enabled, None))
            };
            added.map_err(|e| format!("tray menu: {e}"))?;
        }
        Ok(Some(menu))
    }

    fn build(key: &str, spec: &TraySpec) -> Result<TrayIcon, String> {
        let mut builder = TrayIconBuilder::new().with_id(key).with_icon(icon(spec.icon.as_deref())?).with_tooltip(&spec.tooltip).with_menu_on_left_click(false);
        if let Some(m) = menu(key, spec)? {
            builder = builder.with_menu(Box::new(m));
        }
        builder.build().map_err(|e| format!("could not create the tray icon: {e}"))
    }

    impl Tray {
        pub fn new(spec: &TraySpec, tx: Sender<DesktopEvent>) -> Result<Tray, String> {
            let key = format!("rendrix-tray-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let icon = build(&key, spec)?;
            TRAY_OWNERS.with(|o| o.borrow_mut().insert(key.clone(), tx));
            Ok(Tray { key, icon })
        }

        pub fn update(&mut self, spec: &TraySpec) -> Result<(), String> {
            // A fresh id keeps the old icon and the new one distinct while they swap.
            let key = format!("rendrix-tray-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let next = build(&key, spec)?;
            TRAY_OWNERS.with(|o| {
                let mut o = o.borrow_mut();
                if let Some(tx) = o.remove(&self.key) {
                    o.insert(key.clone(), tx);
                }
            });
            self.icon = next;
            self.key = key;
            Ok(())
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            let _ = TRAY_OWNERS.try_with(|o| o.borrow_mut().remove(&self.key));
            let _ = self.icon.set_visible(false);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod tray {
    use super::*;

    pub struct Tray;

    pub fn route() {}

    impl Tray {
        pub fn new(_spec: &TraySpec, _tx: Sender<DesktopEvent>) -> Result<Tray, String> {
            Err("the system tray is not supported on this platform yet".into())
        }
        pub fn update(&mut self, _spec: &TraySpec) -> Result<(), String> {
            Ok(())
        }
    }
}
