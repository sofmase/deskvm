//! DeskVM's macOS status item: one menu (filled by `AppsMenu::fill_quick`) with Quick Launch,
//! every VM's programs and each VM's controls. While Quick Launch downloads or boots Debian the
//! item's title shows how far it got, so a click from the menu bar never goes silent.

use super::*;
use objc2_app_kit::{NSStatusBar, NSStatusItem};

struct ItemIvars {
    item: Retained<NSStatusItem>,
    title: RefCell<String>,
}

thread_local! {
    static ITEM: OnceCell<Retained<StatusItem>> = const { OnceCell::new() };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMStatusItem"]
    #[ivars = ItemIvars]
    struct StatusItem;

    unsafe impl NSObjectProtocol for StatusItem {}
);

impl StatusItem {
    fn new(mtm: MainThreadMarker, menus: &AppsMenu) -> Retained<Self> {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        item.setAutosaveName(Some(&ns("DeskVM.QuickAccess")));
        if let Some(button) = item.button(mtm) {
            if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &ns("macwindow.on.rectangle"), Some(&ns("DeskVM")),
            ) {
                icon.setTemplate(true);
                button.setImage(Some(&icon));
                button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
            } else {
                button.setTitle(&ns("DeskVM"));
            }
            button.setToolTip(Some(&ns("DeskVM")));
        }
        // Filled each time it opens: see `fill_quick`.
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(STATUS_MENU));
        menu.setDelegate(Some(ProtocolObject::from_ref(menus)));
        menus.fill_quick(&menu);
        item.setMenu(Some(&menu));
        let this = Self::alloc(mtm).set_ivars(ItemIvars { item, title: RefCell::new(String::new()) });
        unsafe { msg_send![super(this), init] }
    }

    /// Show Quick Launch progress next to the icon; nothing otherwise.
    fn update(&self) {
        let title = quick_progress().map(|p| format!(" {}", short_progress(&p))).unwrap_or_default();
        if *self.ivars().title.borrow() == title {
            return;
        }
        if let Some(button) = self.ivars().item.button(self.mtm()) {
            button.setTitle(&ns(&title));
        }
        *self.ivars().title.borrow_mut() = title;
    }
}

/// The menu-bar form of a progress line: "downloading Debian: 37% of 1.2 GB" → "37%".
fn short_progress(p: &str) -> String {
    p.split_whitespace().find(|w| w.ends_with('%')).map(str::to_owned).unwrap_or_else(|| "…".into())
}

pub(super) fn install(mtm: MainThreadMarker, menus: &AppsMenu) {
    ITEM.with(|cell| { let _ = cell.set(StatusItem::new(mtm, menus)); });
}

pub(super) fn refresh() {
    ITEM.with(|cell| {
        if let Some(item) = cell.get() {
            item.update();
        }
    });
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
        "status" => ITEM.with(|cell| {
            let Some(s) = cell.get() else { return false };
            let mtm = s.mtm();
            let Some(menu) = s.ivars().item.menu(mtm) else { return false };
            if let Some(delegate) = menu.delegate() {
                delegate.menuNeedsUpdate(&menu);
            }
            let Some(item) = find_item(&menu, title) else { return false };
            let Some(action) = item.action().filter(|_| item.isEnabled()) else { return false };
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
