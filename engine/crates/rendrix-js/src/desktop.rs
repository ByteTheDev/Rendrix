//! OS shell services: notifications, global shortcuts and the system tray.
//!
//! The engine only knows the [`DesktopBackend`] trait. Every host starts on [`HeadlessDesktop`],
//! an in-memory backend that shows nothing; only the native window driver installs a backend that
//! talks to the operating system. Tests and headless runs therefore never touch the desktop.

use std::collections::VecDeque;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotificationRequest {
    pub id: u32,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub tag: String,
    pub silent: bool,
    /// Encoded image bytes of the `icon` option, when it resolves to a bundled asset or data URL.
    pub icon: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEventKind {
    Show,
    Click,
    Close,
    Error,
}

impl NotificationEventKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Click => "click",
            Self::Close => "close",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DesktopEvent {
    Notification { id: u32, kind: NotificationEventKind },
    /// A registered global shortcut was pressed, by its canonical [`Accelerator`] string.
    Shortcut(String),
    TrayClick,
    /// A tray menu item was chosen, by its application id.
    TraySelect(String),
    /// The user answered (or dismissed) a notification permission prompt.
    PermissionChanged,
}

/// What the platform says about showing notifications, on top of the app's declared capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationPermission {
    /// Not asked yet: `requestPermission()` prompts the user.
    Default,
    #[default]
    Granted,
    Denied,
}

impl NotificationPermission {
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Granted => "granted",
            Self::Denied => "denied",
        }
    }
}

/// A parsed global shortcut such as `CommandOrControl+Shift+K`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accelerator {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    /// W3C `KeyboardEvent.code` of the main key.
    pub code: String,
}

impl Accelerator {
    pub fn parse(text: &str) -> Result<Accelerator, String> {
        let bad = |why: &str| format!("invalid shortcut '{text}': {why}");
        let mut out = Accelerator { ctrl: false, alt: false, shift: false, meta: false, code: String::new() };
        for part in text.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => out.ctrl = true,
                "commandorcontrol" | "cmdorctrl" => {
                    if cfg!(target_os = "macos") {
                        out.meta = true;
                    } else {
                        out.ctrl = true;
                    }
                }
                "command" | "cmd" | "meta" | "super" => out.meta = true,
                "alt" | "option" => out.alt = true,
                "shift" => out.shift = true,
                "" => return Err(bad("empty key name")),
                _ => {
                    if !out.code.is_empty() {
                        return Err(bad("more than one non-modifier key"));
                    }
                    out.code = key_code(&lower).ok_or_else(|| bad(&format!("unknown key '{part}'")))?;
                }
            }
        }
        if out.code.is_empty() {
            return Err(bad("no key"));
        }
        let function_key = out.code.len() > 1 && out.code.starts_with('F') && out.code[1..].parse::<u8>().is_ok();
        if !(out.ctrl || out.alt || out.meta || function_key) {
            return Err(bad("needs Control, Alt or Meta (only function keys may be registered alone)"));
        }
        Ok(out)
    }

    /// The XDG "shortcuts" spelling the Wayland portal takes as a preferred trigger.
    pub fn xdg_trigger(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "CTRL+"), (self.alt, "ALT+"), (self.shift, "SHIFT+"), (self.meta, "LOGO+")] {
            if on {
                s.push_str(name);
            }
        }
        s.push_str(&keysym(&self.code));
        s
    }

    /// Stable spelling used as the identity of a registration.
    pub fn canonical(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+"), (self.meta, "Meta+")] {
            if on {
                s.push_str(name);
            }
        }
        s.push_str(&self.code);
        s
    }
}

/// The xkb keysym name for a `KeyboardEvent.code` produced by [`key_code`].
fn keysym(code: &str) -> String {
    if let Some(letter) = code.strip_prefix("Key") {
        return letter.to_ascii_lowercase();
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        return digit.to_string();
    }
    match code {
        "Space" => "space",
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "Minus" => "minus",
        "Equal" => "equal",
        "BracketLeft" => "bracketleft",
        "BracketRight" => "bracketright",
        "Backslash" => "backslash",
        "Semicolon" => "semicolon",
        "Quote" => "apostrophe",
        "Comma" => "comma",
        "Period" => "period",
        "Slash" => "slash",
        "Backquote" => "grave",
        other => other, // Tab, Escape, Delete, Insert, Home, End, F1…
    }
    .to_string()
}

fn key_code(lower: &str) -> Option<String> {
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return Some(format!("Key{}", c.to_ascii_uppercase()));
        }
        if c.is_ascii_digit() {
            return Some(format!("Digit{c}"));
        }
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=24).contains(&n).then(|| format!("F{n}"));
    }
    let name = match lower {
        "space" => "Space",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "escape" | "esc" => "Escape",
        "backspace" => "Backspace",
        "delete" | "del" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" | "arrowup" => "ArrowUp",
        "down" | "arrowdown" => "ArrowDown",
        "left" | "arrowleft" => "ArrowLeft",
        "right" | "arrowright" => "ArrowRight",
        "-" | "minus" => "Minus",
        "=" | "equal" => "Equal",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        "\\" => "Backslash",
        ";" => "Semicolon",
        "'" => "Quote",
        "," => "Comma",
        "." => "Period",
        "/" => "Slash",
        "`" => "Backquote",
        _ => return None,
    };
    Some(name.to_string())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayMenuItem {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    /// `Some` for a checkable item. Choosing it flips the state.
    pub checked: Option<bool>,
    /// Non-empty for an item that opens a submenu instead of being chosen.
    pub submenu: Vec<TrayMenuItem>,
}

/// The item with application id `id`, anywhere in the menu tree.
pub fn find_menu_item<'a>(items: &'a mut [TrayMenuItem], id: &str) -> Option<&'a mut TrayMenuItem> {
    for item in items {
        if !item.separator && item.id == id {
            return Some(item);
        }
        if let Some(found) = find_menu_item(&mut item.submenu, id) {
            return Some(found);
        }
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraySpec {
    pub tooltip: String,
    /// Encoded image bytes; `None` asks the backend for its default icon.
    pub icon: Option<Vec<u8>>,
    pub menu: Vec<TrayMenuItem>,
}

pub trait DesktopBackend {
    /// Show a notification. Its `show`/`click`/`close`/`error` events arrive through [`Self::poll`].
    fn notify(&mut self, request: &NotificationRequest) -> Result<(), String>;
    fn close_notification(&mut self, id: u32);
    /// `false` when nothing follows a notification's `show`, so the host can stop waiting on it.
    fn reports_dismissal(&self) -> bool {
        true
    }
    fn permission(&self) -> NotificationPermission {
        NotificationPermission::Granted
    }
    /// Ask the user; the answer arrives as [`DesktopEvent::PermissionChanged`].
    fn request_permission(&mut self) {
        // Platforms without a prompt have nothing to wait for.
    }
    /// `false` when the host is woken by whoever queues events, so it need not poll on a timer.
    fn needs_polling(&self) -> bool {
        true
    }
    fn register_shortcut(&mut self, accelerator: &Accelerator) -> Result<(), String>;
    fn unregister_shortcut(&mut self, accelerator: &Accelerator);
    /// Create the tray icon, or update it if it exists.
    fn set_tray(&mut self, tray: &TraySpec) -> Result<(), String>;
    fn remove_tray(&mut self);
    /// Events since the last call. Must not block.
    fn poll(&mut self) -> Vec<DesktopEvent>;
}

/// The default backend: records requests and delivers only what a test injects.
#[derive(Debug, Default)]
pub struct HeadlessDesktop {
    pub notifications: Vec<NotificationRequest>,
    pub closed: Vec<u32>,
    pub shortcuts: Vec<String>,
    pub tray: Option<TraySpec>,
    /// Set to [`NotificationPermission::Default`] to simulate a platform that prompts.
    pub permission: NotificationPermission,
    pub permission_requests: u32,
    queue: VecDeque<DesktopEvent>,
}

impl HeadlessDesktop {
    /// Simulate the user: a click on a notification, a shortcut press, a tray selection.
    pub fn inject(&mut self, event: DesktopEvent) {
        self.queue.push_back(event);
    }

    pub fn has_events(&self) -> bool {
        !self.queue.is_empty()
    }
}

impl DesktopBackend for HeadlessDesktop {
    fn notify(&mut self, request: &NotificationRequest) -> Result<(), String> {
        self.notifications.push(request.clone());
        self.inject(DesktopEvent::Notification { id: request.id, kind: NotificationEventKind::Show });
        Ok(())
    }
    fn close_notification(&mut self, id: u32) {
        self.closed.push(id);
    }
    fn permission(&self) -> NotificationPermission {
        self.permission
    }
    fn request_permission(&mut self) {
        self.permission_requests += 1;
    }
    fn register_shortcut(&mut self, accelerator: &Accelerator) -> Result<(), String> {
        self.shortcuts.push(accelerator.canonical());
        Ok(())
    }
    fn unregister_shortcut(&mut self, accelerator: &Accelerator) {
        let name = accelerator.canonical();
        self.shortcuts.retain(|s| *s != name);
    }
    fn set_tray(&mut self, tray: &TraySpec) -> Result<(), String> {
        self.tray = Some(tray.clone());
        Ok(())
    }
    fn remove_tray(&mut self) {
        self.tray = None;
    }
    fn poll(&mut self) -> Vec<DesktopEvent> {
        self.queue.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerators_parse_and_normalise() {
        let a = Accelerator::parse("shift + control + k").unwrap();
        assert_eq!(a.canonical(), "Ctrl+Shift+KeyK");
        assert_eq!(Accelerator::parse("F9").unwrap().canonical(), "F9");
        assert_eq!(Accelerator::parse("Alt+Left").unwrap().code, "ArrowLeft");
        assert_eq!(Accelerator::parse("Super+1").unwrap().canonical(), "Meta+Digit1");
        assert_eq!(a.xdg_trigger(), "CTRL+SHIFT+k");
        assert_eq!(Accelerator::parse("Super+PageUp").unwrap().xdg_trigger(), "LOGO+Page_Up");
        let platform = Accelerator::parse("CmdOrCtrl+Space").unwrap();
        assert_eq!(platform.meta, cfg!(target_os = "macos"));
        for bad in ["", "K", "Shift+K", "Ctrl", "Ctrl+K+J", "Ctrl+Nope", "F99", "Ctrl++"] {
            assert!(Accelerator::parse(bad).is_err(), "{bad:?}");
        }
    }
}
