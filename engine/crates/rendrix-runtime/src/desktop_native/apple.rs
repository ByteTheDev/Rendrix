//! macOS and iOS notifications through `UNUserNotificationCenter`.
//!
//! The notification center only serves bundled applications (it raises an exception otherwise), so
//! an unbundled macOS program falls back to `osascript`, which reports nothing back.

use super::*;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification, UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const CATEGORY: &str = "rendrix";
const NOT_ASKED: u8 = 0;
const GRANTED: u8 = 1;
const DENIED: u8 = 2;

/// Notification identifier → where its events go. The delegate is process-wide.
type Routes = Mutex<HashMap<String, (Sender<DesktopEvent>, u32)>>;

fn routes() -> &'static Routes {
    static ROUTES: OnceLock<Routes> = OnceLock::new();
    ROUTES.get_or_init(Default::default)
}

fn deliver(identifier: &str, kinds: &[NotificationEventKind], finished: bool) {
    let Ok(mut routes) = routes().lock() else { return };
    if let Some((tx, id)) = routes.get(identifier) {
        for kind in kinds {
            let _ = tx.send(DesktopEvent::Notification { id: *id, kind: *kind });
        }
    }
    if finished {
        routes.remove(identifier);
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RendrixNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        // Show notifications while the application is in the foreground too.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &UNUserNotificationCenter, _notification: &UNNotification, handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
            let identifier = response.notification().request().identifier().to_string();
            let action = response.actionIdentifier();
            // Either way the system has removed the notification.
            if &*action == unsafe { UNNotificationDefaultActionIdentifier } {
                deliver(&identifier, &[NotificationEventKind::Click, NotificationEventKind::Close], true);
            } else if &*action == unsafe { UNNotificationDismissActionIdentifier } {
                deliver(&identifier, &[NotificationEventKind::Close], true);
            }
            handler.call(());
        }
    }
);

fn encode(status: UNAuthorizationStatus) -> u8 {
    if status == UNAuthorizationStatus::NotDetermined {
        NOT_ASKED
    } else if status == UNAuthorizationStatus::Denied {
        DENIED
    } else {
        GRANTED
    }
}

struct Center {
    center: Retained<UNUserNotificationCenter>,
    /// The center holds its delegate weakly.
    _delegate: Retained<Delegate>,
    permission: Arc<AtomicU8>,
}

thread_local! {
    /// The notification center, its delegate and its categories are process-wide, so every window
    /// shares one `Center` (created on first use, on the main thread). Opening one per window made
    /// each new window replace the delegate, and closing that window dropped it, which silenced
    /// click and dismiss events for every other window.
    static SHARED: std::cell::OnceCell<Option<std::rc::Rc<Center>>> = const { std::cell::OnceCell::new() };
}

fn open_center() -> Option<std::rc::Rc<Center>> {
    SHARED.with(|s| s.get_or_init(|| open_new_center().map(std::rc::Rc::new)).clone())
}

fn open_new_center() -> Option<Center> {
    NSBundle::mainBundle().bundleIdentifier()?;
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // Dismissals are only reported for categories that ask for them.
    let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(&NSString::from_str(CATEGORY), &NSArray::new(), &NSArray::new(), UNNotificationCategoryOptions::CustomDismissAction);
    center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
    let permission = Arc::new(AtomicU8::new(NOT_ASKED));
    let (done, wait) = channel::<()>();
    let state = permission.clone();
    let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the system passes a valid settings object for the duration of the block.
        state.store(encode(unsafe { settings.as_ref() }.authorizationStatus()), Ordering::SeqCst);
        let _ = done.send(());
    });
    center.getNotificationSettingsWithCompletionHandler(&handler);
    // `Notification.permission` is synchronous; the answer arrives on a background queue.
    let _ = wait.recv_timeout(Duration::from_secs(1));
    Some(Center { center, _delegate: delegate, permission })
}

static NEXT: AtomicU32 = AtomicU32::new(1);

pub struct Notifier {
    tx: Sender<DesktopEvent>,
    center: Option<std::rc::Rc<Center>>,
    shown: HashMap<u32, String>,
}

impl Notifier {
    pub fn new(tx: Sender<DesktopEvent>) -> Notifier {
        Notifier { tx, center: open_center(), shown: HashMap::new() }
    }

    pub fn permission(&self) -> NotificationPermission {
        match self.center.as_ref().map(|c| c.permission.load(Ordering::SeqCst)) {
            Some(NOT_ASKED) => NotificationPermission::Default,
            Some(DENIED) => NotificationPermission::Denied,
            _ => NotificationPermission::Granted,
        }
    }

    pub fn request_permission(&mut self) {
        let Some(c) = self.center.as_ref() else {
            let _ = self.tx.send(DesktopEvent::PermissionChanged);
            return;
        };
        let (tx, state) = (self.tx.clone(), c.permission.clone());
        let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            state.store(if granted.as_bool() { GRANTED } else { DENIED }, Ordering::SeqCst);
            let _ = tx.send(DesktopEvent::PermissionChanged);
        });
        c.center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &handler);
    }

    pub fn show(&mut self, request: &NotificationRequest) -> Result<(), String> {
        let Some(c) = self.center.as_ref() else { return self.show_unbundled(request) };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&request.title));
        content.setBody(&NSString::from_str(&request.body));
        content.setCategoryIdentifier(&NSString::from_str(CATEGORY));
        if !request.silent {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let identifier = format!("rendrix-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let native = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&identifier), &content, None);
        if let Ok(mut r) = routes().lock() {
            r.insert(identifier.clone(), (self.tx.clone(), request.id));
        }
        self.shown.insert(request.id, identifier.clone());
        let handler = RcBlock::new(move |error: *mut NSError| {
            let failed = !error.is_null();
            deliver(&identifier, &[if failed { NotificationEventKind::Error } else { NotificationEventKind::Show }], failed);
        });
        c.center.addNotificationRequest_withCompletionHandler(&native, Some(&handler));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn show_unbundled(&self, request: &NotificationRequest) -> Result<(), String> {
        use std::process::{Command, Stdio};
        // Text travels as separate arguments, never inside a script or shell string.
        let mut command = Command::new("osascript");
        command.args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run", "--"]);
        command.arg(&request.title).arg(&request.body);
        let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("could not show the notification: {e}"))?;
        let (tx, id) = (self.tx.clone(), request.id);
        std::thread::spawn(move || {
            let kind = if child.wait().is_ok_and(|s| s.success()) { NotificationEventKind::Show } else { NotificationEventKind::Error };
            let _ = tx.send(DesktopEvent::Notification { id, kind });
        });
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn show_unbundled(&self, _request: &NotificationRequest) -> Result<(), String> {
        Err("notifications need an application bundle".into())
    }

    pub fn close(&mut self, id: u32) {
        let Some(c) = self.center.as_ref() else { return };
        let Some(identifier) = self.shown.remove(&id) else { return };
        let ids = NSArray::from_retained_slice(&[NSString::from_str(&identifier)]);
        c.center.removeDeliveredNotificationsWithIdentifiers(&ids);
        c.center.removePendingNotificationRequestsWithIdentifiers(&ids);
        if let Ok(mut r) = routes().lock() {
            r.remove(&identifier);
        }
    }

    pub fn reports_dismissal(&self) -> bool {
        self.center.is_some()
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        if let Ok(mut routes) = routes().lock() {
            for identifier in self.shown.values() {
                routes.remove(identifier);
            }
        }
    }
}
