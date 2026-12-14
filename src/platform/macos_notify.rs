//! System notifications for agents that start waiting where the user can't
//! see them. Clicking one jumps to its tab. macOS only for now; elsewhere
//! `init` and `post` do nothing.

/// A notification's title and body: the tab's title, and what the agent
/// asked (or a plain "Needs you").
pub fn notification_text(title: &str, ask: Option<&str>) -> (String, String) {
    let body = ask.map(str::trim).filter(|a| !a.is_empty()).unwrap_or("Needs you");
    (title.to_string(), body.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn init(_proxy: winit::event_loop::EventLoopProxy<crate::events::UserEvent>) {}

#[cfg(not(target_os = "macos"))]
pub fn post(_pane: crate::pane::PaneId, _title: &str, _body: &str) {}

#[cfg(target_os = "macos")]
pub use imp::{init, post};

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::OnceLock;

    use block2::{Block, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol};
    use objc2::{ClassType, DeclaredClass, class, declare_class, msg_send, msg_send_id, mutability};
    use objc2_foundation::NSString;
    use winit::event_loop::EventLoopProxy;

    use crate::events::UserEvent;
    use crate::pane::PaneId;

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    /// `UNAuthorizationOptionSound | UNAuthorizationOptionAlert`.
    const AUTH_OPTIONS: usize = (1 << 1) | (1 << 2);
    /// `UNNotificationPresentationOptionSound | …Banner`.
    const PRESENT_OPTIONS: usize = (1 << 1) | (1 << 4);
    /// A notification's identifier names its pane: a click finds the tab,
    /// and a pane's newer notification replaces its older one.
    const ID_PREFIX: &str = "pane-";

    static PROXY: OnceLock<EventLoopProxy<UserEvent>> = OnceLock::new();
    /// Whether notifications can be used at all (see [`bundled`]).
    static READY: OnceLock<bool> = OnceLock::new();

    declare_class!(
        struct Delegate;

        // SAFETY: NSObject has no subclassing requirements, the class has
        // no state, and it doesn't implement Drop.
        unsafe impl ClassType for Delegate {
            type Super = NSObject;
            type Mutability = mutability::InteriorMutable;
            const NAME: &'static str = "RidgeNotificationDelegate";
        }

        impl DeclaredClass for Delegate {}

        unsafe impl NSObjectProtocol for Delegate {}

        // UNUserNotificationCenterDelegate.
        unsafe impl Delegate {
            /// Show notifications while Ridge is frontmost too: they're
            /// only posted for tabs the user can't see.
            #[method(userNotificationCenter:willPresentNotification:withCompletionHandler:)]
            fn will_present(&self, _center: &AnyObject, _notification: &AnyObject, done: &Block<dyn Fn(usize)>) {
                done.call((PRESENT_OPTIONS,));
            }

            /// A click: tell the app which pane to show.
            #[method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:)]
            fn did_receive(&self, _center: &AnyObject, response: &AnyObject, done: &Block<dyn Fn()>) {
                // SAFETY: response → notification → request → identifier
                // are all non-null per the framework's headers.
                let id: Retained<NSString> = unsafe {
                    let notification: Retained<AnyObject> = msg_send_id![response, notification];
                    let request: Retained<AnyObject> = msg_send_id![&*notification, request];
                    msg_send_id![&*request, identifier]
                };
                if let Some(pane) = pane_of(&id.to_string())
                    && let Some(proxy) = PROXY.get() {
                        let _ = proxy.send_event(UserEvent::NotificationClicked(pane));
                    }
                done.call(());
            }
        }
    );

    fn pane_of(identifier: &str) -> Option<PaneId> {
        identifier.strip_prefix(ID_PREFIX)?.parse().ok().map(PaneId)
    }

    /// `UNUserNotificationCenter` aborts the process outside an app bundle
    /// (a bare `cargo run`), so check before touching it.
    fn bundled() -> bool {
        // SAFETY: plain Foundation getters.
        let id: Option<Retained<NSString>> = unsafe {
            let bundle: Retained<AnyObject> = msg_send_id![class!(NSBundle), mainBundle];
            msg_send_id![&*bundle, bundleIdentifier]
        };
        id.is_some()
    }

    fn center() -> Retained<AnyObject> {
        // SAFETY: only reached when bundled.
        unsafe { msg_send_id![class!(UNUserNotificationCenter), currentNotificationCenter] }
    }

    /// Ask (once, by macOS's own memory) for permission and listen for
    /// clicks. Does nothing outside an app bundle.
    pub fn init(proxy: EventLoopProxy<UserEvent>) {
        let _ = PROXY.set(proxy);
        if !*READY.get_or_init(bundled) {
            log::info!("not running from an app bundle: no system notifications (see scripts/bundle-macos.sh)");
            return;
        }
        let center = center();
        // The centre holds its delegate weakly; ours lives for the process.
        // SAFETY: a stateless NSObject subclass.
        let delegate: Retained<Delegate> = unsafe { msg_send_id![Delegate::class(), new] };
        let granted = RcBlock::new(|granted: Bool, error: *mut AnyObject| {
            if granted.as_bool() {
                return;
            }
            // SAFETY: a valid NSError or nil, per the framework.
            let why: Option<Retained<NSString>> =
                unsafe { error.as_ref() }.map(|e| unsafe { msg_send_id![e, localizedDescription] });
            match why {
                Some(why) => log::warn!("notifications unavailable: {why}"),
                None => log::info!("notifications are not allowed for Ridge (System Settings → Notifications)"),
            }
        });
        // SAFETY: documented selectors with matching argument types.
        unsafe {
            let _: () = msg_send![&*center, setDelegate: &*delegate];
            let _: () = msg_send![&*center, requestAuthorizationWithOptions: AUTH_OPTIONS, completionHandler: &*granted];
        }
        std::mem::forget(delegate);
    }

    /// Post a notification for `pane`; clicking it jumps there.
    pub fn post(pane: PaneId, title: &str, body: &str) {
        if !READY.get().copied().unwrap_or(false) {
            return;
        }
        // SAFETY: documented selectors with matching argument types; a nil
        // trigger delivers at once and a nil handler is allowed.
        unsafe {
            let content: Retained<AnyObject> = msg_send_id![class!(UNMutableNotificationContent), new];
            let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
            let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
            let sound: Retained<AnyObject> = msg_send_id![class!(UNNotificationSound), defaultSound];
            let _: () = msg_send![&*content, setSound: &*sound];
            let id = NSString::from_str(&format!("{ID_PREFIX}{}", pane.0));
            let request: Retained<AnyObject> = msg_send_id![
                class!(UNNotificationRequest),
                requestWithIdentifier: &*id,
                content: &*content,
                trigger: std::ptr::null::<AnyObject>()
            ];
            let no_handler: *const Block<dyn Fn(*mut AnyObject)> = std::ptr::null();
            let _: () = msg_send![&*center(), addNotificationRequest: &*request, withCompletionHandler: no_handler];
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn identifier_round_trips_the_pane() {
            assert_eq!(pane_of(&format!("{ID_PREFIX}{}", 42)), Some(PaneId(42)));
            assert_eq!(pane_of("something-else"), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_text_defaults_to_needs_you() {
        assert_eq!(
            notification_text("codex — web", Some("Wants to run: npm test")),
            ("codex — web".to_string(), "Wants to run: npm test".to_string())
        );
        assert_eq!(notification_text("claude — api", None).1, "Needs you");
        assert_eq!(notification_text("claude — api", Some("  ")).1, "Needs you", "a blank ask says nothing");
    }
}
