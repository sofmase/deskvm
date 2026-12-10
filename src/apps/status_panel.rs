//! Native Quick Launch and VM controls behind DeskVM's macOS status item.

use super::*;
use objc2_app_kit::{NSBezelStyle, NSBox, NSBoxType, NSCellImagePosition, NSPopUpButton,
    NSPopover, NSPopoverBehavior, NSStatusBar, NSStatusItem, NSViewController};
use objc2_foundation::NSRectEdge;

const WIDTH: f64 = 380.0;
const INSET: f64 = 18.0;
const INNER: f64 = WIDTH - 2.0 * INSET;
const SHORTCUTS: [(debian::App, &str); 3] = [
    (debian::App::Firefox, "globe"),
    (debian::App::Terminal, "terminal"),
    (debian::App::Craterline, "gamecontroller"),
];

#[derive(PartialEq, Eq)]
struct Model {
    names: Vec<String>,
    vm: Option<String>,
    state: String,
    can_start: bool,
    running: bool,
    apps_mode: bool,
    can_stop: bool,
    apps_ready: bool,
    programs: Option<Vec<(String, String)>>,
}

impl Model {
    fn read(selection: Option<&str>) -> Self {
        let names = list_vms();
        MANAGER.with(|manager| {
            let manager = manager.get();
            let vm = selection.filter(|name| names.iter().any(|n| n == name)).map(str::to_owned)
                .or_else(|| names.iter().find(|n| manager.is_some_and(|m| m.is_up(n))).cloned())
                .or_else(|| names.first().cloned());
            let name = vm.as_deref().unwrap_or_default();
            let window = manager.and_then(|m| m.ivars().running.borrow().get(name).cloned());
            let state = manager.map_or_else(|| "stopped".into(), |m| m.state_text(name));
            let running = window.as_ref().is_some_and(|w| w.raw_state() == VZVirtualMachineState::Running);
            let apps_mode = running && window.as_ref().is_some_and(|w| w.apps_mode());
            let can_stop = running && window.as_ref().is_some_and(|w| unsafe { w.vm().canRequestStop() });
            let apps_ready = running && connected(name);
            let programs = if apps_ready {
                refresh_installed(name);
                INSTALLED.lock().unwrap().get(name).map(|(_, apps)| apps.clone())
            } else {
                None
            };
            let can_start = vm.is_some() && !manager.is_some_and(|m| m.is_up(name));
            Self { names, vm, state, can_start, running, apps_mode, can_stop, apps_ready, programs }
        })
    }
}

struct PanelIvars {
    item: Retained<NSStatusItem>,
    popover: Retained<NSPopover>,
    controller: Retained<NSViewController>,
    selection: RefCell<Option<String>>,
    model: RefCell<Option<Model>>,
    actions: RefCell<Vec<Option<Action>>>,
}

thread_local! {
    static PANEL: OnceCell<Retained<StatusPanel>> = const { OnceCell::new() };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMStatusPanel"]
    #[ivars = PanelIvars]
    struct StatusPanel;

    unsafe impl NSObjectProtocol for StatusPanel {}

    impl StatusPanel {
        #[unsafe(method(statusQuickLaunch:))]
        fn quick_launch(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|object| object.downcast_ref::<NSMenuItem>()) else { return };
            if let Some(&(app, _)) = SHORTCUTS.get(item.tag() as usize) {
                let vm = self.ivars().selection.borrow().clone();
                perform_action(Action::Quick(app, vm), self.mtm());
            }
        }

        #[unsafe(method(openStatusControls:))]
        fn open_controls(&self, _sender: Option<&AnyObject>) {
            // Wait for the status menu to finish tracking before showing the popover.
            DispatchQueue::main().exec_async(|| { show(None); });
        }

        #[unsafe(method(openStatusLibrary:))]
        fn open_library(&self, _sender: Option<&AnyObject>) {
            perform_action(Action::Library, self.mtm());
        }

        #[unsafe(method(changePanelVM:))]
        fn change_vm(&self, sender: Option<&AnyObject>) {
            let Some(picker) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else { return };
            *self.ivars().selection.borrow_mut() = picker.titleOfSelectedItem().map(|t| t.to_string());
            self.update();
        }

        #[unsafe(method(statusPanelAction:))]
        fn clicked(&self, sender: Option<&AnyObject>) {
            let tag = sender.and_then(|view| {
                view.downcast_ref::<NSButton>().map(|button| button.tag())
                    .or_else(|| view.downcast_ref::<NSMenuItem>().map(NSMenuItem::tag))
            });
            let Some(action) = tag.and_then(|tag| self.ivars().actions.borrow().get(tag as usize).cloned().flatten()) else { return };
            self.ivars().popover.close();
            if let Action::Launch(vm, _) = &action {
                if !vm_apps_mode(vm) {
                    perform_action(Action::Show(vm.clone()), self.mtm());
                }
            }
            perform_action(action, self.mtm());
        }
    }
);

impl StatusPanel {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        item.setAutosaveName(Some(&ns("DeskVM.QuickAccess")));
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        let controller = NSViewController::new(mtm);
        popover.setContentViewController(Some(&controller));
        let this = Self::alloc(mtm).set_ivars(PanelIvars {
            item, popover, controller, selection: RefCell::new(None),
            model: RefCell::new(None), actions: RefCell::new(Vec::new()),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        if let Some(button) = this.ivars().item.button(mtm) {
            if let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &ns("macwindow.on.rectangle"), Some(&ns("DeskVM")),
            ) {
                icon.setTemplate(true);
                button.setImage(Some(&icon));
            } else {
                button.setTitle(&ns("DeskVM"));
            }
            button.setToolTip(Some(&ns("DeskVM Quick Launch")));
        }
        let menu = NSMenu::new(mtm);
        for (index, (app, symbol)) in SHORTCUTS.into_iter().enumerate() {
            let item = this.menu_item(&menu, app.name(), sel!(statusQuickLaunch:));
            item.setTag(index as isize);
            if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol), None) {
                item.setImage(Some(&image));
            }
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        this.menu_item(&menu, "VM Controls…", sel!(openStatusControls:));
        this.menu_item(&menu, "Open Library", sel!(openStatusLibrary:));
        this.ivars().item.setMenu(Some(&menu));
        this
    }

    fn menu_item(&self, menu: &NSMenu, title: &str, action: Sel) -> Retained<NSMenuItem> {
        let item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()), &ns(title), Some(action), &ns(""),
            );
            item.setTarget(Some(self));
            item
        };
        menu.addItem(&item);
        item
    }

    fn show(&self, selection: Option<&str>) -> bool {
        if let Some(vm) = selection {
            *self.ivars().selection.borrow_mut() = Some(vm.into());
        }
        let Some(anchor) = self.ivars().item.button(self.mtm()) else { return false };
        self.update();
        NSApplication::sharedApplication(self.mtm()).activate();
        self.ivars().popover.showRelativeToRect_ofView_preferredEdge(anchor.bounds(), &anchor, NSRectEdge::MinY);
        if let Some(window) = self.ivars().controller.view().window() {
            window.makeKeyWindow();
        }
        self.ivars().popover.isShown()
    }

    fn update(&self) {
        let model = Model::read(self.ivars().selection.borrow().as_deref());
        if self.ivars().model.borrow().as_ref() == Some(&model) {
            return;
        }
        *self.ivars().selection.borrow_mut() = model.vm.clone();
        self.render(&model);
        *self.ivars().model.borrow_mut() = Some(model);
    }

    fn tag(&self, action: Option<Action>) -> isize {
        let mut actions = self.ivars().actions.borrow_mut();
        let tag = actions.len() as isize;
        actions.push(action);
        tag
    }

    fn button(&self, title: &str, frame: NSRect, action: Option<Action>, view: &NSView) -> Retained<NSButton> {
        let button = make_button(title, sel!(statusPanelAction:), self, self.mtm());
        button.setFrame(frame);
        button.setEnabled(action.is_some());
        button.setTag(self.tag(action));
        view.addSubview(&button);
        button
    }

    fn render(&self, model: &Model) {
        self.ivars().actions.borrow_mut().clear();
        let mtm = self.mtm();
        let height = if model.vm.is_some() { 330.0 } else { 224.0 };
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));
        text(&view, "DeskVM", rect(INSET, height - 43.0, 190.0, 25.0), 20.0, true, false, mtm);
        self.button("Open Library", rect(246.0, height - 46.0, 116.0, 28.0), Some(Action::Library), &view);
        text(&view, "Debian Quick Launch", rect(INSET, height - 74.0, INNER, 18.0), 12.0, true, true, mtm);
        for (index, (app, symbol)) in SHORTCUTS.into_iter().enumerate() {
            let button = self.button(app.name(), rect(INSET + index as f64 * 116.0, height - 136.0, 112.0, 53.0),
                Some(Action::Quick(app, model.vm.clone())), &view);
            button.setBezelStyle(NSBezelStyle::FlexiblePush);
            if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol), None) {
                button.setImage(Some(&image));
                button.setImagePosition(NSCellImagePosition::ImageLeading);
            }
        }
        let line = NSBox::initWithFrame(NSBox::alloc(mtm), rect(INSET, height - 151.0, INNER, 1.0));
        line.setBoxType(NSBoxType::Separator);
        view.addSubview(&line);

        if let Some(name) = &model.vm {
            self.render_vm(&view, model, name);
        } else {
            text(&view, "No virtual machines yet", rect(INSET, 37.0, INNER, 18.0), 12.0, false, true, mtm);
        }
        self.ivars().controller.setView(&view);
        self.ivars().popover.setContentSize(NSSize::new(WIDTH, height));
    }

    fn render_vm(&self, view: &NSView, model: &Model, name: &str) {
        let mtm = self.mtm();
        text(view, "Virtual Machine", rect(INSET, 152.0, INNER, 17.0), 12.0, true, true, mtm);
        let picker = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(INSET, 119.0, INNER, 27.0), false);
        for n in &model.names {
            picker.addItemWithTitle(&ns(n));
        }
        picker.selectItemWithTitle(&ns(name));
        unsafe {
            picker.setTarget(Some(self));
            picker.setAction(Some(sel!(changePanelVM:)));
        }
        view.addSubview(&picker);
        let status = match (model.running, model.apps_mode, model.state.as_str()) {
            (true, true, _) => "Running · Apps mode",
            (true, false, _) => "Running · Desktop mode",
            (_, _, "stopped") => "Stopped",
            (_, _, "suspended") => "Suspended",
            (_, _, state) => state,
        };
        text(view, status, rect(INSET + 3.0, 97.0, INNER - 3.0, 17.0), 12.0, false, true, mtm);

        if model.running {
            self.button("Show Desktop", rect(INSET, 59.0, 114.0, 28.0), Some(Action::Show(name.into())), view);
            self.button("Apps Mode", rect(136.0, 59.0, 106.0, 28.0),
                (model.apps_ready && !model.apps_mode).then(|| Action::Mode(name.into(), true)), view);
            self.button("Shut Down", rect(246.0, 59.0, 116.0, 28.0),
                model.can_stop.then(|| Action::Stop(name.into())), view);
        } else {
            let title = if model.state == "suspended" { "Resume" } else { "Start" };
            self.button(title, rect(INSET, 59.0, 114.0, 28.0), model.can_start.then(|| Action::Start(name.into())), view);
        }

        let programs = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(INSET, 19.0, INNER, 28.0), true);
        let title = match &model.programs {
            Some(apps) if apps.is_empty() => "No applications found",
            Some(_) => "Open App…",
            None if model.apps_ready => "Loading applications…",
            None => "Open App…",
        };
        programs.addItemWithTitle(&ns(title));
        programs.setEnabled(model.programs.as_ref().is_some_and(|apps| !apps.is_empty()));
        if let Some(apps) = &model.programs {
            for (index, (app, command)) in apps.iter().enumerate() {
                programs.addItemWithTitle(&ns(app));
                if let Some(item) = programs.itemAtIndex(index as isize + 1) {
                    item.setTag(self.tag(Some(Action::Launch(name.into(), command.clone()))));
                    unsafe {
                        item.setTarget(Some(self));
                        item.setAction(Some(sel!(statusPanelAction:)));
                    }
                }
            }
        }
        view.addSubview(&programs);
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn text(view: &NSView, value: &str, frame: NSRect, size: f64, bold: bool, secondary: bool, mtm: MainThreadMarker) {
    let field = label(value, size, bold, secondary, mtm);
    field.setFrame(frame);
    view.addSubview(&field);
}

pub(super) fn install(mtm: MainThreadMarker) {
    PANEL.with(|panel| { let _ = panel.set(StatusPanel::new(mtm)); });
}

pub(super) fn refresh() {
    PANEL.with(|panel| {
        if let Some(panel) = panel.get().filter(|p| p.ivars().popover.isShown()) {
            panel.update();
        }
    });
}

pub(super) fn show(selection: Option<&str>) -> bool {
    PANEL.with(|panel| panel.get().is_some_and(|panel| panel.show(selection)))
}

pub(super) fn visible_view() -> Option<Retained<NSView>> {
    PANEL.with(|panel| panel.get().filter(|p| p.ivars().popover.isShown()).map(|p| p.ivars().controller.view()))
}

/// Exercise the visible AppKit controls from the control socket.
pub(super) fn test_action(kind: &str, title: &str) -> bool {
    if kind == "menu" {
        DispatchQueue::main().exec_async(|| PANEL.with(|p| {
            if let Some(button) = p.get().and_then(|panel| panel.ivars().item.button(panel.mtm())) {
                // Start the native tracking loop after replying to the control socket.
                unsafe { button.performClick(None) };
            }
        }));
        return true;
    }
    if kind == "status" {
        return PANEL.with(|p| {
            let Some(panel) = p.get() else { return false };
            let Some(item) = panel.ivars().item.menu(panel.mtm()).and_then(|m| m.itemWithTitle(&ns(title))) else { return false };
            let Some(action) = item.action() else { return false };
            let app = NSApplication::sharedApplication(panel.mtm());
            unsafe { app.sendAction_to_from(action, item.target().as_deref(), Some(&item)) }
        });
    }
    let Some(view) = visible_view() else { return false };
    for child in &view.subviews() {
        let object: &AnyObject = child.as_ref();
        if let Some(popup) = object.downcast_ref::<NSPopUpButton>() {
            if !popup.isEnabled() {
                continue;
            }
            if kind == "select" && !popup.pullsDown() && popup.itemWithTitle(&ns(title)).is_some() {
                popup.selectItemWithTitle(&ns(title));
                return unsafe { popup.sendAction_to(popup.action(), popup.target().as_deref()) };
            }
            if kind == "app" && popup.pullsDown() {
                if let Some(item) = popup.itemWithTitle(&ns(title)).filter(|item| item.isEnabled() && item.action().is_some()) {
                    let app = NSApplication::sharedApplication(MainThreadMarker::from(&*view));
                    return unsafe { app.sendAction_to_from(item.action().unwrap(), item.target().as_deref(), Some(&item)) };
                }
            }
        } else if kind == "click" {
            if let Some(button) = object.downcast_ref::<NSButton>().filter(|b| b.isEnabled() && b.title().to_string() == title) {
                unsafe { button.performClick(None) };
                return true;
            }
        }
    }
    false
}
