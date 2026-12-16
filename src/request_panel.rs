//! A small DeskVM window at the top right of the screen for owner decisions, used when macOS
//! notifications are not available to DeskVM: an ad hoc signed build cannot post them, and the
//! owner may have turned them off. It shows the oldest pending request with its reason and
//! Allow, Deny and Later. Later hides that request until a new one arrives; it stays in the
//! status menu under "Needs attention". The panel never takes focus from the VM.
use crate::policy;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSFont, NSPanel, NSScreen, NSTextField, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize, NSString};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::sync::Mutex;

const W: f64 = 384.0;
const H: f64 = 136.0;

/// Requests the owner put off with Later.
static LATER: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Parts {
    panel: Retained<NSPanel>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    count: Retained<NSTextField>,
}

#[derive(Default)]
struct Ivars {
    parts: OnceCell<Parts>,
    current: RefCell<Option<String>>,
    /// When the request on screen appeared. A click that lands right after a new request
    /// replaced the answered one was aimed at the old one, so it is ignored.
    shown: std::cell::Cell<Option<std::time::Instant>>,
}

const SETTLE: std::time::Duration = std::time::Duration::from_millis(700);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMRequestPanel"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(allowRequest:))]
        fn allow_request(&self, _sender: &AnyObject) {
            self.answer(Some(true));
        }

        #[unsafe(method(denyRequest:))]
        fn deny_request(&self, _sender: &AnyObject) {
            self.answer(Some(false));
        }

        #[unsafe(method(laterRequest:))]
        fn later_request(&self, _sender: &AnyObject) {
            self.answer(None);
        }
    }
);

thread_local! {
    static TARGET: OnceCell<Retained<Target>> = const { OnceCell::new() };
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        unsafe { msg_send![super(this), init] }
    }

    fn parts(&self) -> &Parts {
        self.ivars().parts.get_or_init(|| {
            let mtm = self.mtm();
            let frame = rect(0.0, 0.0, W, H);
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered,
                false,
            );
            unsafe { panel.setReleasedWhenClosed(false) };
            panel.setLevel(25); // kCGStatusWindowLevel: above app and VM windows
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setHasShadow(true);
            panel.setHidesOnDeactivate(false);
            panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
            let fx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
            fx.setMaterial(NSVisualEffectMaterial::Popover);
            fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            fx.setState(NSVisualEffectState::Active);
            fx.setWantsLayer(true);
            if let Some(layer) = fx.layer() {
                let _: () = unsafe { msg_send![&*layer, setCornerRadius: 12.0f64] };
                let _: () = unsafe { msg_send![&*layer, setMasksToBounds: true] };
            }
            let title = NSTextField::labelWithString(&ns(""), mtm);
            title.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
            title.setFrame(rect(16.0, H - 34.0, W - 32.0, 18.0));
            title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            fx.addSubview(&title);
            let detail = NSTextField::wrappingLabelWithString(&ns(""), mtm);
            detail.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
            detail.setFrame(rect(16.0, 46.0, W - 32.0, H - 34.0 - 50.0));
            detail.setMaximumNumberOfLines(4);
            fx.addSubview(&detail);
            let count = NSTextField::labelWithString(&ns(""), mtm);
            count.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            count.setTextColor(Some(&NSColor::tertiaryLabelColor()));
            count.setFrame(rect(16.0, 17.0, 90.0, 16.0));
            fx.addSubview(&count);
            let target: &AnyObject = unsafe { &*(self as *const Self as *const AnyObject) };
            let mut x = W - 16.0;
            for (label, action) in [("Allow", sel!(allowRequest:)), ("Deny", sel!(denyRequest:)), ("Later", sel!(laterRequest:))] {
                let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(label), Some(target), Some(action), mtm) };
                x -= 78.0;
                b.setFrame(rect(x, 10.0, 74.0, 28.0));
                // No Return key equivalent: a held or repeated key would allow the next request too.
                fx.addSubview(&b);
            }
            panel.setContentView(Some(&fx));
            Parts { panel, title, detail, count }
        })
    }

    fn answer(&self, allow: Option<bool>) {
        let Some(id) = self.ivars().current.borrow().clone() else { return };
        if self.ivars().shown.get().is_some_and(|t| t.elapsed() < SETTLE) {
            return;
        }
        match allow {
            Some(allow) => {
                if let Err(e) = policy::decide(&id, allow) {
                    self.parts().detail.setStringValue(&ns(&format!("Not changed: {e}")));
                    return;
                }
            }
            None => {
                LATER.lock().unwrap().insert(id);
            }
        }
        self.refresh();
    }

    fn refresh(&self) {
        let pending = policy::pending();
        {
            // Forget postponed requests once they are decided or expired.
            let mut later = LATER.lock().unwrap();
            later.retain(|id| pending.iter().any(|r| &r.id == id));
        }
        let later = LATER.lock().unwrap().clone();
        let waiting: Vec<_> = pending.iter().filter(|r| !later.contains(&r.id)).collect();
        let Some(r) = waiting.first() else {
            self.ivars().current.borrow_mut().take();
            if let Some(p) = self.ivars().parts.get() {
                p.panel.orderOut(None);
            }
            return;
        };
        let parts = self.parts();
        // Only a request that takes the place of another one on screen waits: a click then may
        // have been aimed at the one before. A panel that just appeared answers at once.
        let replaced = self.ivars().current.borrow().as_deref().is_some_and(|id| id != r.id);
        if replaced {
            self.ivars().shown.set(Some(std::time::Instant::now()));
        } else if self.ivars().current.borrow().is_none() {
            self.ivars().shown.set(None);
        }
        *self.ivars().current.borrow_mut() = Some(r.id.clone());
        parts.title.setStringValue(&ns(&policy::headline(r)));
        parts.detail.setStringValue(&ns(&policy::reason_line(r)));
        parts.count.setStringValue(&ns(&if waiting.len() > 1 { format!("1 of {}", waiting.len()) } else { String::new() }));
        if let Some(screen) = NSScreen::mainScreen(self.mtm()) {
            let vf = screen.visibleFrame();
            parts.panel.setFrameOrigin(NSPoint::new(vf.origin.x + vf.size.width - W - 12.0, vf.origin.y + vf.size.height - H - 12.0));
        }
        parts.panel.orderFrontRegardless();
    }
}

/// Show the oldest pending request that is not put off, or hide the panel when there is none.
/// With macOS notifications available, the notification asks instead and the panel stays hidden.
pub(crate) fn refresh(mtm: MainThreadMarker) {
    TARGET.with(|cell| {
        let target = cell.get_or_init(|| Target::new(mtm));
        if crate::notify::allowed() {
            target.ivars().current.borrow_mut().take();
            if let Some(p) = target.ivars().parts.get() {
                p.panel.orderOut(None);
            }
            return;
        }
        target.refresh();
    });
}

/// Ask for a refresh from any thread.
pub(crate) fn refresh_soon() {
    dispatch2::DispatchQueue::main().exec_async(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            refresh(mtm);
        }
    });
}

/// The panel's view while it is on screen (the `snap` test hook draws it to a PNG).
pub(crate) fn visible_view() -> Option<Retained<objc2_app_kit::NSView>> {
    TARGET.with(|cell| {
        let parts = cell.get()?.ivars().parts.get()?;
        if parts.panel.isVisible() { parts.panel.contentView() } else { None }
    })
}
