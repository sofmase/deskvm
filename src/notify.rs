//! Mac notifications for owner decisions: a policy request shows the VM, the change and the
//! requester's reason, with Allow and Deny buttons (UserNotifications.framework). Allow needs
//! the Mac unlocked. Clicking the notification itself opens the request in DeskVM.
//!
//! Only the GUI process inside DeskVM.app sets this up: UNUserNotificationCenter needs an
//! app bundle and raises an exception without one.
use block2::{Block, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSError, NSSet, NSString};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

const CATEGORY: &str = "deskvm.policy-request";
pub(crate) const ALLOW: &str = "allow";
pub(crate) const DENY: &str = "deny";
const DEFAULT_ACTION: &str = "com.apple.UNNotificationDefaultActionIdentifier";

/// What the owner did with a notification.
pub(crate) enum Answer {
    Allow,
    Deny,
    Open,
}

static HANDLER: OnceLock<fn(&str, Answer)> = OnceLock::new();
static READY: OnceLock<()> = OnceLock::new();
/// macOS lets DeskVM post notifications (false until it says so).
static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Whether a notification reaches the owner. Without it, `request_panel` asks instead.
pub(crate) fn allowed() -> bool {
    ALLOWED.load(Ordering::Relaxed)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "DeskVMNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    impl Delegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &AnyObject, response: &AnyObject, done: &Block<dyn Fn()>) {
            let action: Retained<NSString> = unsafe { msg_send![response, actionIdentifier] };
            let notification: Retained<AnyObject> = unsafe { msg_send![response, notification] };
            let request: Retained<AnyObject> = unsafe { msg_send![&*notification, request] };
            let id: Retained<NSString> = unsafe { msg_send![&*request, identifier] };
            let answer = match action.to_string().as_str() {
                ALLOW => Some(Answer::Allow),
                DENY => Some(Answer::Deny),
                DEFAULT_ACTION => Some(Answer::Open),
                _ => None,
            };
            if let (Some(answer), Some(handler)) = (answer, HANDLER.get().copied()) {
                let id = id.to_string();
                DispatchQueue::main().exec_async(move || handler(&id, answer));
            }
            done.call(());
        }

        // Show the banner even while DeskVM is the frontmost app.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &AnyObject, _notification: &AnyObject, done: &Block<dyn Fn(usize)>) {
            // UNNotificationPresentationOptionList | Banner | Sound.
            done.call(((1 << 3) | (1 << 4) | (1 << 1),));
        }
    }
);

fn center() -> Option<Retained<AnyObject>> {
    // Without a bundle identifier (a bare binary, the CLI) the framework throws.
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier()?;
    if !bundle.bundlePath().to_string().ends_with(".app") {
        return None;
    }
    let cls = AnyClass::get(c"UNUserNotificationCenter")?;
    Some(unsafe { msg_send![cls, currentNotificationCenter] })
}

/// Set up notifications once, in the GUI. `handler` runs on the main thread with the request
/// id and the owner's answer.
pub(crate) fn setup(handler: fn(&str, Answer)) {
    let Some(center) = center() else { return };
    if READY.set(()).is_err() {
        return;
    }
    let _ = HANDLER.set(handler);
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
    unsafe {
        let _: () = msg_send![&*center, setDelegate: &*delegate];
    }
    // The center keeps a weak reference; the delegate lives as long as the app.
    std::mem::forget(delegate);
    let Some(action_cls) = AnyClass::get(c"UNNotificationAction") else { return };
    let Some(category_cls) = AnyClass::get(c"UNNotificationCategory") else { return };
    unsafe {
        // UNNotificationActionOptionAuthenticationRequired = 1: Allow only on an unlocked Mac.
        let allow: Retained<AnyObject> = msg_send![action_cls, actionWithIdentifier: &*NSString::from_str(ALLOW), title: &*NSString::from_str("Allow"), options: 1usize];
        // UNNotificationActionOptionDestructive = 2.
        let deny: Retained<AnyObject> = msg_send![action_cls, actionWithIdentifier: &*NSString::from_str(DENY), title: &*NSString::from_str("Deny"), options: 2usize];
        let actions = NSArray::from_retained_slice(&[allow, deny]);
        let none: Retained<NSArray<NSString>> = NSArray::new();
        let category: Retained<AnyObject> = msg_send![category_cls, categoryWithIdentifier: &*NSString::from_str(CATEGORY), actions: &*actions, intentIdentifiers: &*none, options: 0usize];
        let set = NSSet::from_retained_slice(&[category]);
        let _: () = msg_send![&*center, setNotificationCategories: &*set];
        let asked = RcBlock::new(|granted: Bool, err: *mut NSError| {
            let why = err.as_ref().map(|e| format!(" ({})", e.localizedDescription())).unwrap_or_default();
            ALLOWED.store(granted.as_bool(), Ordering::Relaxed);
            crate::request_panel::refresh_soon();
            if granted.as_bool() {
                eprintln!("deskvm: notifications allowed");
            } else {
                eprintln!("deskvm: notifications are off for DeskVM{why}; requests appear in DeskVM's request panel and the status menu");
            }
        });
        // UNAuthorizationOptionSound | UNAuthorizationOptionAlert.
        let _: () = msg_send![&*center, requestAuthorizationWithOptions: (1usize << 1) | (1usize << 2), completionHandler: &*asked];
    }
}

/// Show a decision. `id` identifies it in the answer; `thread` groups one VM's requests.
pub(crate) fn post(id: &str, title: &str, subtitle: &str, body: &str, thread: &str) {
    if READY.get().is_none() {
        return;
    }
    let Some(center) = center() else { return };
    let (Some(content_cls), Some(request_cls)) = (AnyClass::get(c"UNMutableNotificationContent"), AnyClass::get(c"UNNotificationRequest")) else {
        return;
    };
    unsafe {
        let content: Retained<AnyObject> = msg_send![content_cls, new];
        let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*content, setSubtitle: &*NSString::from_str(subtitle)];
        let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
        let _: () = msg_send![&*content, setCategoryIdentifier: &*NSString::from_str(CATEGORY)];
        let _: () = msg_send![&*content, setThreadIdentifier: &*NSString::from_str(thread)];
        let info = NSDictionary::from_retained_objects(&[&*NSString::from_str("request")], &[NSString::from_str(id)]);
        let _: () = msg_send![&*content, setUserInfo: &*info];
        let sound_cls = AnyClass::get(c"UNNotificationSound");
        if let Some(sound_cls) = sound_cls {
            let sound: Retained<AnyObject> = msg_send![sound_cls, defaultSound];
            let _: () = msg_send![&*content, setSound: &*sound];
        }
        let trigger: Option<&AnyObject> = None;
        let request: Retained<AnyObject> = msg_send![request_cls, requestWithIdentifier: &*NSString::from_str(id), content: &*content, trigger: trigger];
        let added = RcBlock::new(|err: *mut NSError| {
            if let Some(err) = err.as_ref() {
                eprintln!("deskvm: notification not shown: {}", err.localizedDescription());
            }
        });
        let _: () = msg_send![&*center, addNotificationRequest: &*request, withCompletionHandler: &*added];
    }
}

/// Remove a decided request's notification from Notification Center.
pub(crate) fn remove(id: &str) {
    if READY.get().is_none() {
        return;
    }
    let Some(center) = center() else { return };
    let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
    unsafe {
        let _: () = msg_send![&*center, removeDeliveredNotificationsWithIdentifiers: &*ids];
        let _: () = msg_send![&*center, removePendingNotificationRequestsWithIdentifiers: &*ids];
    }
}
