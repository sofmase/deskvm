//! DeskVM's macOS status item: one menu (filled by `AppsMenu::fill_quick`) with Quick Launch,
//! every VM's programs and each VM's controls. Keep the icon square so it takes the same space
//! throughout Quick Launch. The menu and a small progress window show the current step.

use super::*;
use objc2_app_kit::{NSBackingStoreType, NSPanel, NSProgressIndicator, NSProgressIndicatorStyle,
    NSScreen, NSSquareStatusItemLength, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior, NSWindowStyleMask};

const HUD_W: f64 = 360.0;
const HUD_H: f64 = 66.0;

struct Hud {
    panel: Retained<NSPanel>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    spinner: Retained<NSProgressIndicator>,
    button: Retained<NSButton>,
}

/// After the request is done: wait for the VM's new window (or give up quietly after 20 s).
struct Linger {
    vm: String,
    windows: usize,
    since: Instant,
    /// The window arrived while another app had focus: offer Show until then.
    ready: Option<Instant>,
}

struct ItemIvars {
    item: Retained<NSStatusItem>,
    hud: OnceCell<Hud>,
    started: Cell<Option<Instant>>,
    names: RefCell<String>,
    linger: RefCell<Option<Linger>>,
    menu_opens: Cell<u64>,
    workspace_requests: Cell<usize>,
    workspace_signals: Cell<u64>,
    workspace_pulse_until: Cell<Option<Instant>>,
    /// The VM runs but its desktop has not answered for a while: the button restarts it.
    stuck: Cell<bool>,
}

thread_local! {
    static ITEM: OnceCell<Retained<StatusItem>> = const { OnceCell::new() };
    // Test the real old AppKit menu item after a newer notice replaces it.
    static HELD_INBOX_ITEM: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMStatusItem"]
    #[ivars = ItemIvars]
    struct StatusItem;

    unsafe impl NSObjectProtocol for StatusItem {}

    impl StatusItem {
        /// Cancel while Quick Launch works; Show once its window opened behind another app.
        #[unsafe(method(cancelQuickLaunch:))]
        fn cancel_quick_launch(&self, _sender: Option<&AnyObject>) {
            if mac_apps::preparing().is_some() {
                mac_apps::skip_open();
                self.hide_hud();
                return;
            }
            let locked = MANAGER.with(|m| m.get().and_then(|m| m.locked_quick_vm()));
            if let Some(vm) = locked {
                show_desktop(&vm, self.mtm());
                return;
            }
            let ready = self.ivars().linger.borrow().as_ref().filter(|l| l.ready.is_some()).map(|l| l.vm.clone());
            if let Some(vm) = ready {
                front_newest(&vm, self.mtm());
            } else if self.ivars().stuck.get() {
                // The VM runs but its desktop never came up: restart it, keep waiting.
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.restart_for_quick_launch();
                    }
                });
                self.ivars().stuck.set(false);
                self.ivars().started.set(Some(Instant::now()));
                return;
            } else {
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.cancel_quick_launch();
                    }
                });
            }
            self.hide_hud();
        }
    }
);

impl StatusItem {
    fn new(mtm: MainThreadMarker, menus: &AppsMenu) -> Retained<Self> {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
        // Give the compact item a fresh slot instead of restoring the old variable-width placement.
        item.setAutosaveName(Some(&ns("DeskVM.StatusMenu")));
        if let Some(button) = item.button(mtm) {
            if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &ns("macwindow.on.rectangle"), Some(&ns("DeskVM")),
            ) {
                icon.setTemplate(true);
                button.setImage(Some(&icon));
                button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageOnly);
            } else {
                item.setLength(NSVariableStatusItemLength);
                button.setTitle(&ns("DeskVM"));
            }
            button.setToolTip(Some(&ns("DeskVM")));
        }
        // Filled each time it opens: see `fill_quick`.
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(STATUS_MENU));
        menu.setDelegate(Some(ProtocolObject::from_ref(menus)));
        menus.fill_quick(&menu);
        item.setMenu(Some(&menu));
        let this = Self::alloc(mtm).set_ivars(ItemIvars {
            item, hud: OnceCell::new(), started: Cell::new(None),
            names: RefCell::new(String::new()), linger: RefCell::new(None), menu_opens: Cell::new(0), workspace_requests: Cell::new(0), workspace_signals: Cell::new(0), workspace_pulse_until: Cell::new(None),
            stuck: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn hud(&self) -> &Hud {
        self.ivars().hud.get_or_init(|| {
            let mtm = self.mtm();
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(HUD_W, HUD_H));
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm), frame,
                NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered, false,
            );
            unsafe { panel.setReleasedWhenClosed(false) };
            panel.setLevel(25); // kCGStatusWindowLevel: above app windows, beside the menu bar
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&objc2_app_kit::NSColor::clearColor()));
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
            let spinner = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm), rect(16.0, 25.0, 16.0, 16.0));
            spinner.setStyle(NSProgressIndicatorStyle::Spinning);
            spinner.setControlSize(objc2_app_kit::NSControlSize::Small);
            unsafe { spinner.startAnimation(None) };
            fx.addSubview(&spinner);
            let title = label("", 13.0, true, false, mtm);
            title.setFrame(rect(42.0, 34.0, HUD_W - 150.0, 18.0));
            fx.addSubview(&title);
            let detail = label("", 11.0, false, true, mtm);
            detail.setFrame(rect(42.0, 15.0, HUD_W - 150.0, 16.0));
            fx.addSubview(&detail);
            let cancel = make_button("Cancel", sel!(cancelQuickLaunch:), self, mtm);
            cancel.setFrame(rect(HUD_W - 104.0, 19.0, 90.0, 28.0));
            fx.addSubview(&cancel);
            panel.setContentView(Some(&fx));
            Hud { panel, title, detail, spinner, button: cancel }
        })
    }

    fn icon_anchor(&self) -> Option<(NSRect, Retained<NSScreen>)> {
        let item = &self.ivars().item;
        if !item.isVisible() {
            return None;
        }
        let window = item.button(self.mtm())?.window()?;
        let frame = window.frame();
        let screen = window.screen()?;
        let bounds = screen.frame();
        let top = bounds.origin.y + bounds.size.height;
        // The button can have a window even while macOS parks it off screen.
        (frame.origin.x >= bounds.origin.x
            && frame.origin.x + frame.size.width <= bounds.origin.x + bounds.size.width
            && frame.origin.y >= top - 2.0 * frame.size.height
            && frame.origin.y < top).then_some((frame, screen))
    }

    /// Under the status item, or beside the menu bar when macOS hides the icon.
    fn place_hud(&self, panel: &NSPanel) {
        let (x, top) = if let Some((icon, screen)) = self.icon_anchor() {
            let vf = screen.visibleFrame();
            let x = (icon.origin.x + icon.size.width / 2.0 - HUD_W / 2.0)
                .min(vf.origin.x + vf.size.width - HUD_W - 8.0).max(vf.origin.x + 8.0);
            (x, icon.origin.y)
        } else if let Some(screen) = NSScreen::mainScreen(self.mtm()) {
            let vf = screen.visibleFrame();
            (vf.origin.x + vf.size.width - HUD_W - 8.0, vf.origin.y + vf.size.height)
        } else {
            return;
        };
        panel.setFrameOrigin(NSPoint::new(x, top - HUD_H - 6.0));
    }

    fn hide_hud(&self) {
        self.ivars().stuck.set(false);
        if let Some(hud) = self.ivars().hud.get() {
            hud.panel.orderOut(None);
        }
        self.ivars().started.set(None);
        self.ivars().linger.borrow_mut().take();
    }

    /// Each second: what Quick Launch is doing, with the time it has taken so far.
    fn update_hud(&self) {
        if let Some((name, step)) = mac_apps::preparing() {
            let hud = self.hud();
            hud.spinner.setHidden(false);
            hud.button.setTitle(&ns("Skip Open"));
            hud.button.setKeyEquivalent(&ns(""));
            hud.title.setStringValue(&ns(&format!("Creating {name}")));
            hud.detail.setStringValue(&ns(&library::capitalize(&step)));
            if !hud.panel.isVisible() {
                self.place_hud(&hud.panel);
                hud.panel.orderFrontRegardless();
            }
            return;
        }
        let (vm, apps) = MANAGER.with(|m| m.get().map(|m| (m.quick_launch_vm(), m.quick_launch_apps())).unwrap_or_default());
        let locked = vm.as_deref().is_some_and(ops::guest_screen_locked);
        let detail = if let Some(vm) = vm {
            let started = *self.ivars().started.get().get_or_insert_with(Instant::now);
            self.ivars().started.set(Some(started));
            if !apps.is_empty() {
                let names: Vec<&str> = apps.iter().map(|a| a.name()).collect();
                *self.ivars().names.borrow_mut() = names.join(" and ");
            }
            *self.ivars().linger.borrow_mut() = Some(Linger { vm: vm.clone(), windows: window_count(&vm), since: Instant::now(), ready: None });
            let secs = started.elapsed().as_secs();
            let stuck = !locked && !connected(&vm) && MANAGER.with(|m| {
                m.get().is_some_and(|m| m.is_up(&vm) && m.quick_session_stalled())
            });
            self.ivars().stuck.set(stuck);
            if locked {
                "Unlock Debian to continue".into()
            } else {
                let step = if stuck { format!("{vm}'s desktop is not answering") } else { quick_progress().unwrap_or_default() };
                format!("{} · {}:{:02}", library::capitalize(&step), secs / 60, secs % 60)
            }
        } else {
            let app = NSApplication::sharedApplication(self.mtm());
            let mut linger = self.ivars().linger.borrow_mut();
            let Some(l) = linger.as_mut() else {
                drop(linger);
                self.hide_hud();
                return;
            };
            let gone = !MANAGER.with(|m| m.get().is_some_and(|m| m.is_up(&l.vm)));
            let arrived = window_count(&l.vm) > l.windows;
            let active = app.isActive() || mac_apps::active_vm().as_ref() == Some(&l.vm);
            let done = match l.ready {
                // Shown for 10 s, or until the user brings DeskVM forward some other way.
                Some(t) => t.elapsed() > Duration::from_secs(10) || active,
                None if arrived && !active => {
                    l.ready = Some(Instant::now());
                    false
                }
                None => arrived || gone || l.since.elapsed() > Duration::from_secs(20),
            };
            let ready = l.ready.is_some();
            drop(linger);
            if done || gone {
                self.hide_hud();
                return;
            }
            if ready {
                let hud = self.hud();
                hud.title.setStringValue(&ns(&format!("{} is open", self.ivars().names.borrow())));
                hud.detail.setStringValue(&ns("Behind the app you are using"));
                hud.spinner.setHidden(true);
                hud.button.setTitle(&ns("Show"));
                hud.button.setKeyEquivalent(&ns("\r"));
                return;
            }
            "Opening the window…".to_string()
        };
        let hud = self.hud();
        hud.spinner.setHidden(locked);
        hud.button.setTitle(&ns(if locked { "Show Desktop" } else if self.ivars().stuck.get() { "Restart VM" } else { "Cancel" }));
        hud.button.setKeyEquivalent(&ns(""));
        hud.title.setStringValue(&ns(&format!("Opening {}", self.ivars().names.borrow())));
        hud.detail.setStringValue(&ns(&detail));
        if !hud.panel.isVisible() {
            self.place_hud(&hud.panel);
            hud.panel.orderFrontRegardless();
        }
    }
}

pub(super) fn install(mtm: MainThreadMarker, menus: &AppsMenu) {
    ITEM.with(|cell| { let _ = cell.set(StatusItem::new(mtm, menus)); });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// A program was asked to open in a running VM: show "Opening NAME" until its window arrives.
pub(super) fn expect_window(vm: &str, name: &str) {
    ITEM.with(|cell| {
        let Some(item) = cell.get() else { return };
        *item.ivars().names.borrow_mut() = name.to_string();
        *item.ivars().linger.borrow_mut() = Some(Linger { vm: vm.to_string(), windows: window_count(vm), since: Instant::now(), ready: None });
        item.update_hud();
    });
}

/// The progress window's two lines while it is on screen (for the control socket).
pub(super) fn progress_text() -> Option<String> {
    ITEM.with(|cell| {
        let hud = cell.get()?.ivars().hud.get().filter(|h| h.panel.isVisible())?;
        Some(format!("{} — {} [{}]", hud.title.stringValue(), hud.detail.stringValue(), hud.button.title()))
    })
}

/// Quick Launch gave up (its alert says why): take the progress window down now.
pub(crate) fn hide_progress() {
    ITEM.with(|cell| {
        if let Some(item) = cell.get() {
            item.hide_hud();
        }
    });
}

pub(super) fn workspace_attention(count: usize, notify: bool) {
    ITEM.with(|cell| {
        let Some(status) = cell.get() else { return; };
        let mtm = status.mtm();
        let iv = status.ivars();
        if notify { iv.workspace_signals.set(iv.workspace_signals.get()+1); }
        let previous = iv.workspace_pulse_until.get();
        let pulse = if count == 0 { None } else if notify {
            Some(Instant::now()+Duration::from_secs(4))
        } else {
            previous.filter(|until| Instant::now()<*until)
        };
        iv.workspace_pulse_until.set(pulse);
        if (iv.workspace_requests.replace(count) != count || notify || pulse != previous)
            && let Some(button) = iv.item.button(mtm) {
            let (symbol, description) = if count == 0 {
                ("macwindow.on.rectangle", "DeskVM".to_owned())
            } else {
                let symbol = if pulse.is_none() { "bell.badge.fill" }
                    else if iv.workspace_signals.get()%2==0 { "bell.fill" } else { "bell.circle.fill" };
                let prefix = if pulse.is_some() {"DeskVM · New request"} else {"DeskVM"};
                (symbol,format!("{prefix} · {count} pending {}",if count==1 {"request"} else {"requests"}))
            };
            if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol), Some(&ns(&description))) {
                icon.setTemplate(true);
                button.setImage(Some(&icon));
                button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageOnly);
            } else {
                button.setTitle(&ns(if count==0 {"DeskVM"} else {"●"}));
            }
            button.setToolTip(Some(&ns(&description)));
        }
        if notify {
            let app=NSApplication::sharedApplication(mtm);
            if !app.isActive() { app.requestUserAttention(objc2_app_kit::NSRequestUserAttentionType::InformationalRequest); }
        }
    });
}

pub(super) fn refresh() {
    ITEM.with(|cell| {
        if let Some(item) = cell.get() {
            item.update_hud();
        }
    });
}

pub(super) fn record_open() {
    ITEM.with(|cell| {
        if let Some(status) = cell.get() {
            let count = &status.ivars().menu_opens;
            count.set(count.get() + 1);
        }
    });
}

/// Describe the registered item's AppKit window for the control socket.
pub(super) fn diagnostics() -> String {
    ITEM.with(|cell| {
        let Some(status) = cell.get() else { return "no status item\n".into() };
        let mtm = status.mtm();
        let item = &status.ivars().item;
        let mut s = format!("visible={} length={} menu_bar_visible={} opens={} on_screen={}\n",
                            item.isVisible(), item.length(), NSMenu::menuBarVisible(mtm),
                            status.ivars().menu_opens.get(), status.icon_anchor().is_some());
        s.push_str(&format!("workspace_requests={} workspace_signals={}\n", status.ivars().workspace_requests.get(), status.ivars().workspace_signals.get()));
        if let Some(button) = item.button(mtm) {
            if let Some(tiff) = button.image().and_then(|image| image.TIFFRepresentation()) {
                use std::hash::{DefaultHasher, Hasher};
                let mut image_hash = DefaultHasher::new();
                image_hash.write(&tiff.to_vec());
                s.push_str(&format!("status_image={:x}\n", image_hash.finish()));
            }
            s.push_str(&format!("workspace_tooltip={}\n",button.toolTip().map_or_else(String::new,|v|v.to_string())));
            s.push_str(&format!("button frame={:?} image={:?} hidden={} enabled={}\n",
                               button.frame(), button.image().map(|i| i.size()),
                               button.isHiddenOrHasHiddenAncestor(), button.isEnabled()));
            if let Some(window) = button.window() {
                s.push_str(&format!("window frame={:?} visible={} occlusion={:?} number={}\n",
                                   window.frame(), window.isVisible(), window.occlusionState(), window.windowNumber()));
            } else {
                s.push_str("no button window\n");
            }
        }
        for screen in objc2_app_kit::NSScreen::screens(mtm).iter() {
            s.push_str(&format!("screen={:?} visible={:?} safe_right={:?}\n",
                                screen.frame(), screen.visibleFrame(), screen.auxiliaryTopRightArea()));
        }
        s
    })
}

/// Open the status menu (after the caller returns: the menu runs its own tracking loop).
pub(super) fn open() -> bool {
    let ok = ITEM.with(|cell| cell.get().is_some());
    DispatchQueue::main().exec_async(|| ITEM.with(|cell| {
        if let Some(button) = cell.get().and_then(|s| s.ivars().item.button(s.mtm())) {
            unsafe { button.performClick(None) };
        }
    }));
    ok
}

/// Run the status menu item titled `title` (`kind` "status"), or open the menu ("menu").
pub(super) fn test_action(kind: &str, title: &str) -> bool {
    match kind {
        "menu" => open(),
        // Press the progress window's button (Cancel, Restart VM or Show).
        "hud" => ITEM.with(|cell| {
            let Some(hud) = cell.get().and_then(|s| s.ivars().hud.get()).filter(|h| h.panel.isVisible()) else { return false };
            unsafe { hud.button.performClick(None) };
            true
        }),
        "deliver-inbox-item" => HELD_INBOX_ITEM.with(|held| {
            let Some(item) = held.borrow_mut().take() else { return false };
            let app = NSApplication::sharedApplication(item.mtm());
            unsafe { app.sendAction_to_from(sel!(workspaceInboxAction:), item.target().as_deref(), Some(&item)) }
        }),
        "status" | "hold-inbox-item" => ITEM.with(|cell| {
            let Some(s) = cell.get() else { return false };
            let mtm = s.mtm();
            let Some(menu) = s.ivars().item.menu(mtm) else { return false };
            if let Some(delegate) = menu.delegate() {
                delegate.menuNeedsUpdate(&menu);
            }
            let Some(item) = find_item(&menu, title) else { return false };
            let Some(action) = item.action().filter(|_| item.isEnabled()) else { return false };
            if kind == "hold-inbox-item" {
                if action != sel!(workspaceInboxAction:) { return false; }
                HELD_INBOX_ITEM.with(|held| *held.borrow_mut()=Some(item));
                return true;
            }
            let app = NSApplication::sharedApplication(mtm);
            unsafe { app.sendAction_to_from(action, item.target().as_deref(), Some(&item)) }
        }),
        _ => false,
    }
}

/// `title` may be a path through submenus: "fedora › Machine › Suspend".
fn find_item(menu: &NSMenu, title: &str) -> Option<Retained<NSMenuItem>> {
    let mut parts = title.split(" › ");
    let mut item = menu.itemWithTitle(&ns(parts.next()?))?;
    for part in parts {
        item = item.submenu()?.itemWithTitle(&ns(part))?;
    }
    Some(item)
}
