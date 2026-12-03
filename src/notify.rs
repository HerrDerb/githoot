//! Desktop notifications, optionally leading to one of GitHoot's own pages when clicked.
//!
//! A notification carries only the page's path, such as `agents#field-agentsPermissionGuard`, never
//! its URL: the port and the token change with every run, and the token is a secret that has no
//! business in the system's notification store. A click is handled in this process, which makes the
//! URL then, through `serve::open_page`. So a click after GitHoot quit opens nothing.
//!
//!   * **Linux:** the desktop's notification service on the session bus, with GTK's GIO. A notification
//!     with a page gets the `default` action, which the service sends back as `ActionInvoked` when it
//!     is clicked; `prepare` listens for that on the GTK main thread. A service without actions shows
//!     it all the same and ignores the click.
//!   * **Windows:** a WinRT toast. Windows shows a toast only for an app id it knows, so `prepare`
//!     registers GitHoot's under `HKCU\Software\Classes\AppUserModelId`, the way the Windows App SDK
//!     does for an unpackaged app. Per user, no elevation.
//!   * **macOS:** `UNUserNotificationCenter`, which only works inside `githoot.app`; anything else (a
//!     `cargo run`) says it cannot, and the caller's log line stands.

use std::collections::HashMap;
use std::sync::Mutex;

/// Notifications shown with a page, by the id the notification service gave them (Linux) or ours.
static PENDING: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);

/// Remembers that notification `id` leads to `page`.
fn remember(pending: &mut HashMap<u32, String>, id: u32, page: &str) {
    pending.insert(id, page.to_string());
}

/// The page a click on notification `id` leads to, once: `action` must be the click on the
/// notification itself (`default`), and the notification one of ours.
fn clicked(pending: &mut HashMap<u32, String>, id: u32, action: &str) -> Option<String> {
    if action != "default" {
        return None;
    }
    pending.remove(&id)
}

/// Opens the page a click on `id` leads to, if any.
#[allow(dead_code)]
fn follow(id: u32, action: &str) {
    let page = PENDING.lock().ok().and_then(|mut p| clicked(p.get_or_insert_with(HashMap::new), id, action));
    if let Some(page) = page {
        crate::serve::open_page(&page);
    }
}

#[allow(dead_code)]
fn pending(id: u32, page: &str) {
    if let Ok(mut p) = PENDING.lock() {
        remember(p.get_or_insert_with(HashMap::new), id, page);
    }
}

/// Sets up what a click needs, before the event loop runs: on the main thread.
pub fn prepare() {
    #[cfg(target_os = "linux")]
    linux::prepare();
    #[cfg(target_os = "windows")]
    windows::prepare();
    #[cfg(target_os = "macos")]
    macos::prepare();
}

/// A desktop notification: `summary` as its title, `body` under it, and when `open` is a page path, a
/// click opens that page. For something only you can do, when the log is not where you would look.
pub fn show(summary: &str, body: &str, open: Option<&str>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::show(summary, body, open);
    #[cfg(target_os = "windows")]
    return windows::show(summary, body, open);
    #[cfg(target_os = "macos")]
    return macos::show(summary, body, open);
}

#[cfg(target_os = "linux")]
mod linux {
    use gtk::gio;
    use gtk::glib::{ToVariant, Variant};

    const SERVICE: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    pub fn prepare() {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
        // Kept for the life of the process: the subscription ends when its id is dropped unused.
        let id = bus.signal_subscribe(Some(SERVICE), Some(SERVICE), Some("ActionInvoked"), Some(PATH), None, gio::DBusSignalFlags::NONE, |_, _, _, _, _, args| {
            if let Some((id, action)) = args.get::<(u32, String)>() {
                super::follow(id, &action);
            }
        });
        std::mem::forget(id);
    }

    pub fn show(summary: &str, body: &str, open: Option<&str>) -> Result<(), String> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| e.to_string())?;
        let reply = bus
            .call_sync(Some(SERVICE), PATH, SERVICE, "Notify", Some(&args(summary, body, open.is_some())), None, gio::DBusCallFlags::NONE, 5_000, gio::Cancellable::NONE)
            .map_err(|e| e.to_string())?;
        if let (Some(page), Some((id,))) = (open, reply.get::<(u32,)>()) {
            super::pending(id, page);
        }
        Ok(())
    }

    /// `Notify`'s arguments, as the specification orders them: app name, the id to replace (0, none), an
    /// icon (none), the summary, the body, the actions, the hints (none), and the timeout (-1, the
    /// desktop's own default). A `clickable` one has the `default` action, the click on it.
    pub(super) fn args(summary: &str, body: &str, clickable: bool) -> Variant {
        let hints: std::collections::HashMap<String, Variant> = std::collections::HashMap::new();
        let actions: Vec<String> = if clickable { vec!["default".into(), "Open".into()] } else { Vec::new() };
        ("GitHoot", 0u32, "", summary, body, actions, hints, -1i32).to_variant()
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use tauri_winrt_notification::Toast;

    /// GitHoot's app id, as Windows knows it once `prepare` has registered it.
    const APP_ID: &str = "HerrDerb.GitHoot";

    pub fn prepare() {
        if let Err(e) = register() {
            crate::infoln!("notifications: could not register GitHoot with Windows: {e}");
        }
    }

    /// `HKCU\Software\Classes\AppUserModelId\<id>`, with the name a toast shows.
    fn register() -> Result<(), String> {
        crate::autostart::register_app_id(APP_ID, "GitHoot")
    }

    pub fn show(summary: &str, body: &str, open: Option<&str>) -> Result<(), String> {
        let mut toast = Toast::new(APP_ID).title(summary).text1(body);
        if let Some(page) = open {
            let page = page.to_string();
            toast = toast.on_activated(move |_| {
                crate::serve::open_page(&page);
                Ok(())
            });
        }
        toast.show().map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AllocAnyThread, define_class, msg_send};
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationDefaultActionIdentifier,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };

    /// A notification's identifier is this, then the page a click opens: what the click hands back.
    const PAGE: &str = "githoot-page:";

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "GitHootNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// A click on the notification itself opens its page; anything else, such as dismissing it,
            /// opens nothing.
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
                // SAFETY: a constant the framework defines, read after it is loaded.
                let clicked = &*response.actionIdentifier() == unsafe { UNNotificationDefaultActionIdentifier };
                let id = response.notification().request().identifier().to_string();
                if clicked && let Some(page) = id.strip_prefix(PAGE).filter(|p| !p.is_empty()) {
                    crate::serve::open_page(page);
                }
                done.call(());
            }

            /// Shown even while GitHoot is the active app, which by default would swallow it.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(&self, _center: &UNUserNotificationCenter, _n: &UNNotification, done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
                done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
            }
        }
    );

    /// Only an app bundle has a notification center: outside one, such as a `cargo run`, asking for it
    /// raises an Objective-C exception rather than an error.
    fn bundled() -> bool {
        NSBundle::mainBundle().bundleIdentifier().is_some()
    }

    /// The delegate, set before the event loop runs, as Apple asks, so a click that launched the app
    /// is not missed. The center keeps only a weak reference, so it is kept for the process's life.
    pub fn prepare() {
        if !bundled() {
            return;
        }
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
        UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        std::mem::forget(delegate);
    }

    /// Asks for permission the first time, which macOS remembers, and shows it once given. Not shown
    /// is not an error here: the answer comes later, from a dialog you may not have answered yet.
    pub fn show(summary: &str, body: &str, open: Option<&str>) -> Result<(), String> {
        if !bundled() {
            return Err("notifications need GitHoot to run as githoot.app".to_string());
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(summary));
        content.setBody(&NSString::from_str(body));
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let id = match open {
            Some(page) => format!("{PAGE}{page}"),
            None => format!("githoot-{unique}"),
        };
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, None);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let adder = center.clone();
        let then = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            if granted.as_bool() {
                adder.addNotificationRequest_withCompletionHandler(&request, None);
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &then);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click on one of ours opens its page once; a button other than the click itself, or a
    /// notification of somebody else's, opens nothing.
    #[test]
    fn a_click_on_one_of_ours_opens_its_page_once() {
        let mut pending = HashMap::new();
        remember(&mut pending, 7, "agents#field-agentsPermissionGuard");
        assert_eq!(clicked(&mut pending, 8, "default"), None, "not ours");
        assert_eq!(clicked(&mut pending, 7, "snooze"), None, "not the click");
        assert_eq!(clicked(&mut pending, 7, "default"), Some("agents#field-agentsPermissionGuard".to_string()));
        assert_eq!(clicked(&mut pending, 7, "default"), None, "once");
    }

    /// The notification service rejects a call whose arguments are not exactly this shape, so the
    /// shape is pinned here rather than found out on a desktop; a page adds the `default` action.
    #[cfg(target_os = "linux")]
    #[test]
    fn notify_sends_exactly_the_arguments_the_specification_names() {
        let args = linux::args("Orca is not running", "Open Orca.", false);
        assert_eq!(args.type_().as_str(), "(susssasa{sv}i)");
        assert_eq!(args.child_value(3).str(), Some("Orca is not running"));
        assert_eq!(args.child_value(4).str(), Some("Open Orca."));
        assert_eq!(args.child_value(5).n_children(), 0);
        let clickable = linux::args("t", "b", true);
        assert_eq!(clickable.child_value(5).get::<Vec<String>>(), Some(vec!["default".to_string(), "Open".to_string()]));
    }

    /// A real notification on this desktop. Run by hand: it pops one up, and a click opens the page.
    #[test]
    #[ignore = "shows a real desktop notification; run on its own"]
    fn a_real_notification_shows_on_this_desktop() {
        prepare();
        show("An agent was not started", "Click to open the Agents page.", Some("agents")).expect("the desktop shows it");
    }
}
