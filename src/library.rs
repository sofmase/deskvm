//! The library window: a sidebar of VMs and, for the selected one, tabs for Overview,
//! Hardware, Storage, Network, Sharing, Snapshots and Logs. Everything updates live.

use super::ops::{self, Forward};
mod personal_hub;
mod workspaces;
pub(crate) use workspaces::cli as workspaces_cli;
use super::*;
use objc2_app_kit::{
    NSStandardKeyBindingResponding, NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSPopUpButton, NSSegmentSwitchTracking,
    NSSegmentedControl, NSSlider, NSTextView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectView, NSWorkspace,
};
use objc2_app_kit::NSUserInterfaceItemIdentification;
use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const SIDEBAR_W: f64 = 248.0;
const ROW_H: f64 = 54.0;
const TABS: [&str; 7] = ["Overview", "Hardware", "Storage", "Network", "Sharing", "Snapshots", "Logs"];
const LABEL_W: f64 = 170.0;

/// Work to do once a VM has shut down (then it is started again where that makes sense).
#[derive(Clone)]
enum Pending {
    Grow(u64),
    Snapshot(String),
    Restore(String),
    Restart,
    EnablePrivateNetwork,
}

struct QuickLaunch {
    vm: String,
    apps: Vec<debian::App>,
    deadline: Option<Instant>,
    preparation: Option<QuickAppPreparation>,
    notify: bool,
}

enum QuickAppPreparation {
    Installing(Receiver<Result<(), String>>),
    WaitingForSession(Instant),
}

struct Row {
    bg: Retained<NSBox>,
    dot: Retained<NSTextField>,
    sub: Retained<NSTextField>,
}

#[derive(Default)]
struct Pane {
    labels: HashMap<&'static str, Retained<NSTextField>>,
    bars: HashMap<&'static str, Retained<NSProgressIndicator>>,
    fields: HashMap<&'static str, Retained<NSTextField>>,
    sliders: HashMap<&'static str, Retained<NSSlider>>,
    buttons: HashMap<&'static str, Retained<NSButton>>,
    popups: HashMap<&'static str, Retained<NSPopUpButton>>,
    /// The VM this pane shows.
    vm: String,
    /// The width the pane was laid out for.
    width: f64,
    /// The height of the rows, before expanding to fill the viewport.
    content_height: f64,
    text: Option<Retained<NSTextView>>,
    /// Shape of list content; when it changes the pane is rebuilt.
    signature: String,
}

pub(crate) struct ManagerIvars {
    activity: RefCell<Option<ActivityWindow>>,
    activity_epoch: Cell<u64>,
    nav_highlight: RefCell<Option<Retained<NSBox>>>,
    home_nav: RefCell<Option<Retained<NSButton>>>,
    home_links: RefCell<Option<Retained<FlippedView>>>,
    personal_nav: RefCell<Option<Retained<NSButton>>>,
    workspace_switcher: RefCell<Option<WorkspaceSwitcher>>,
    pairing: Cell<bool>,
    opened_workspace_link: Cell<bool>,
    deferred_workspace_link: RefCell<Option<WorkspaceDestination>>,
    workspace_browsers:RefCell<HashMap<String,BrowserPanel>>,
    window: OnceCell<Retained<NSWindow>>,
    sidebar: OnceCell<Retained<FlippedView>>,
    detail: OnceCell<Retained<FlippedView>>,
    pane_scroll: OnceCell<Retained<NSScrollView>>,
    pane_view: OnceCell<Retained<FlippedView>>,
    header_title: OnceCell<Retained<NSTextField>>,
    header_dot: OnceCell<Retained<NSTextField>>,
    header_state: OnceCell<Retained<NSTextField>>,
    primary: OnceCell<Retained<NSButton>>,
    stop: OnceCell<Retained<NSButton>>,
    more: OnceCell<Retained<NSPopUpButton>>,
    tabs: OnceCell<Retained<NSSegmentedControl>>,
    empty: OnceCell<Retained<FlippedView>>,
    rows: RefCell<Vec<Row>>,
    names: RefCell<Vec<String>>,
    full_index: RefCell<Vec<(String,bool)>>,
    reveal_apps: Cell<bool>,
    selected: RefCell<Option<String>>,
    tab: Cell<usize>,
    pane: RefCell<Pane>,
    pending: RefCell<HashMap<String, Pending>>,
    quick_launch: RefCell<Option<QuickLaunch>>,
    pub(crate) running: RefCell<HashMap<String, Retained<VmWindow>>>,
    quitting: Cell<bool>,
    quit_deadline: Cell<u32>,
    ticks: Cell<u64>,
    /// A start from the control socket: errors go to the log and the answer, not an alert.
    quiet_start: Cell<bool>,
}

thread_local! {
    /// What the Sharing pane last showed, so a button acts on the row the owner saw even if
    /// the lists changed since (a request answered elsewhere, a new refusal).
    static SHOWN_GRANTS: std::cell::RefCell<Vec<(String, String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    static SHOWN_REFUSED: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMLibrary"]
    #[ivars = ManagerIvars]
    pub(crate) struct Manager;

    unsafe impl NSObjectProtocol for Manager {}

    unsafe impl NSWindowDelegate for Manager {
        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            self.fit_pane();
            personal_hub::home::fit();
            // Wrapped text was measured for the old width: lay the pane out again (not on every
            // step of a live resize; windowDidEndLiveResize covers that).
            if !self.window().inLiveResize() {
                self.relayout_if_width_changed();
            }
        }

        #[unsafe(method(windowDidEndLiveResize:))]
        fn did_end_live_resize(&self, _n: &NSNotification) {
            self.relayout_if_width_changed();
        }
    }

    unsafe impl NSApplicationDelegate for Manager {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            // Register the item once AppKit has connected to the macOS menu bar.
            apps::install_status_item(self.mtm());
            if !self.ivars().opened_workspace_link.get() && !std::env::args().any(|a|a=="--from-mac-app") {
                self.show_personal_hub();
                for name in login::autostart_vms() {
                    if !self.is_up(&name) { self.start_unattended(&name); }
                }
            }
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            if let Some(url) = urls.lastObject() {
                let value = url.absoluteString().map(|s| s.to_string()).unwrap_or_default();
                self.open_workspace_link(&value);
            }
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if self.live_vms().is_empty() && !apps::mac_apps::creating() {
                return NSApplicationTerminateReply::TerminateNow;
            }
            self.ivars().quitting.set(true);
            self.ivars().quit_deadline.set(60);
            // Suspend what can be suspended, so the next launch resumes where you left off.
            for w in self.live_vms() {
                if w.can_suspend() {
                    w.suspend();
                } else {
                    w.request_stop();
                }
            }
            NSApplicationTerminateReply::TerminateLater
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            self.window().makeKeyAndOrderFront(None);
            true
        }
    }

    impl Manager {
        #[unsafe(method(showPersonalHub:))]
        fn open_personal_hub(&self, sender: &NSButton) {
            if self.current_nav(sender,&self.ivars().home_nav) {self.show_personal_hub();}
        }
        #[unsafe(method(homeSection:))]
        fn home_section(&self, sender: &NSButton) {
            if self.ivars().sidebar.get().unwrap().isHidden()
                || !self.ivars().home_links.borrow().as_ref().is_some_and(|v|sender.isDescendantOf(v)) { return; }
            if matches!(sender.tag(),1|2|5) && !personal_hub::home::selected() {
                self.show_personal_hub();
            }
            match sender.tag() {
                1=>if let Err(e)=self.catalog(0){ self.alert("Could not open profiles",&e); },
                2=>self.vault_start(),
                3=>self.open_agent_section(LibraryPage::Connections),
                4=>self.show_activity(),
                5=>self.workspace_settings(),
                _=>{}
            }
        }
        #[unsafe(method(personalHubAction:))]
        fn personal_hub_action(&self, sender: &NSButton) {
            self.act_personal(sender);
        }
        #[unsafe(method(revealApps:))]
        fn toggle_apps(&self, sender:&NSButton) {
            if !self.ivars().workspace_switcher.borrow().as_ref().is_some_and(|s|!s.personal.isHidden()&&sender.isDescendantOf(&s.personal)){return;}
            let flag=&self.ivars().reveal_apps;
            flag.set(!flag.get());
            self.rebuild();
        }
        #[unsafe(method(vmOrigins:))]
        fn origins(&self, sender:&NSButton) {
            let Some(name)=self.sel() else{return};
            if sender.identifier().map(|s|s.to_string()).as_ref()!=Some(&name) || !sender.isDescendantOf(self.ivars().pane_view.get().unwrap()) {return;}
            let rows=crate::workspace_storage::inventory();
            let Some(row)=rows.iter().find(|r|r.vm==name) else{return};
            let a=NSAlert::new(self.mtm());
            a.setMessageText(&ns("Disk origin and related VMs"));
            a.setAccessoryView(Some(&self.pairing_text(&row.describe(&rows),245.)));
            a.addButtonWithTitle(&ns("Done"));
            a.runModal();
        }

        #[unsafe(method(selectRow:))]
        fn select_row(&self, sender: &NSButton) {
            if self.ivars().sidebar.get().unwrap().isHidden() { return; }
            let current = self.ivars().workspace_switcher.borrow().as_ref()
                .is_some_and(|s| !s.personal.isHidden() && sender.isDescendantOf(&s.personal));
            if current && let Some(name) = sender.identifier().map(|name| name.to_string())
                && self.ivars().names.borrow().contains(&name) {
                self.select(Some(name));
            }
        }

        #[unsafe(method(switchWorkspace:))]
        fn switch_workspace_action(&self, sender: &NSButton) {
            self.switch_to_workspace(sender);
        }

        #[unsafe(method(showPersonal:))]
        fn show_personal(&self, sender:&NSButton) {
            if self.current_nav(sender,&self.ivars().personal_nav) {self.select(self.sel());}
        }

        #[unsafe(method(workspaceTab:))]
        fn workspace_tab(&self, sender:&NSSegmentedControl) {
            if !self.ivars().activity.borrow().as_ref().is_some_and(|p|p.visible() && p.link.is_none() && sender.isDescendantOf(&p.content)) {return;}
            let page = match sender.selectedSegment() {1=>LibraryPage::History,0=>LibraryPage::Live,_=>return};
            self.navigate_workspaces(page);
        }

        #[unsafe(method(tabChanged:))]
        fn tab_changed(&self, _sender: Option<&AnyObject>) {
            let t = self.ivars().tabs.get().map(|t| t.selectedSegment()).unwrap_or(0).max(0) as usize;
            self.ivars().tab.set(t);
            self.build_pane();
        }

        #[unsafe(method(browserControl:))]
        fn browser_control(&self,sender:&NSButton){self.change_browser_control(sender);}
        #[unsafe(method(workspaceAction:))]
        fn workspace_action(&self, sender:Option<&AnyObject>) {
            if let Some(tag)=tag_of(sender) { self.act_on_workspace(tag); }
        }

        #[unsafe(method(localVaultReply:))]
        fn local_vault_reply(&self, value:&NSString) {
            self.present_local_vault(value);
        }

        // Auxiliary pairing controls switch views. The two decision codes
        // are reserved for the real NSAlert buttons, including cancellation.
        #[unsafe(method(pairingOption:))]
        fn pairing_option(&self,sender:&NSButton) {
            let app=NSApplication::sharedApplication(self.mtm());
            if !(1002..=1010).contains(&sender.tag()) || !sender.isEnabled(){return;}
            if let Some(w)=app.modalWindow()
                && w.contentView().is_some_and(|c|sender.isDescendantOf(&c)) {
                app.stopModalWithCode(sender.tag());
            }
        }

        #[unsafe(method(projectReviewTab:))]
        fn project_review_tab(&self,sender:&NSSegmentedControl) {
            let Some(parent)=(unsafe {sender.superview()}) else {return};
            let index=sender.selectedSegment();
            if index<0 || index>=sender.segmentCount(){return;}
            for view in parent.subviews().iter() {
                if let Some(scroll)=view.downcast_ref::<NSScrollView>() {
                    scroll.setHidden(scroll.identifier().is_none_or(|s|s.to_string()!=format!("review-{index}")));
                }
            }
        }

        #[unsafe(method(vaultSource:))]
        fn vault_source(&self,sender:&NSPopUpButton) {
            self.update_resource_fields(sender);
        }

        #[unsafe(method(brokerAuth:))]
        fn broker_auth(&self,sender:&NSPopUpButton) {
            self.update_broker_auth(sender);
        }

        #[unsafe(method(directDelivery:))]
        fn direct_delivery(&self, sender: &NSPopUpButton) {
            self.update_direct_fields(sender);
        }

        #[unsafe(method(pairingReply:))]
        fn pairing_reply_action(&self, value: &NSString) {
            self.receive_pairing_reply(value);
        }

        #[unsafe(method(activityReply:))]
        fn activity_reply_action(&self, value: &NSString) {
            self.receive_activity_reply(value);
        }

        #[unsafe(method(newVM:))]
        fn new_vm_action(&self, _sender: Option<&AnyObject>) {
            self.new_vm_dialog();
        }

        #[unsafe(method(primaryAction:))]
        fn primary_action(&self, _sender: Option<&AnyObject>) {
            if let Some(name) = self.sel() {
                self.start_vm(&name);
            }
        }

        #[unsafe(method(stopAction:))]
        fn stop_action(&self, _sender: Option<&AnyObject>) {
            if let Some(w) = self.sel_window() {
                w.request_stop();
            }
        }

        #[unsafe(method(suspendAction:))]
        fn suspend_action(&self, _sender: Option<&AnyObject>) {
            if let Some(w) = self.sel_window() {
                match w.suspend_blocker() {
                    None => w.suspend(),
                    Some(why) => self.alert("Cannot suspend", &capitalize(&why)),
                }
            }
        }

        #[unsafe(method(forceStop:))]
        fn force_stop_action(&self, _sender: Option<&AnyObject>) {
            if let Some(w) = self.sel_window() {
                w.force_stop();
            }
        }

        #[unsafe(method(restartAction:))]
        fn restart_action(&self, _sender: Option<&AnyObject>) {
            if let (Some(name), Some(w)) = (self.sel(), self.sel_window()) {
                self.ivars().pending.borrow_mut().insert(name, Pending::Restart);
                w.request_stop();
            }
        }

        #[unsafe(method(exportAction:))]
        fn export_action(&self, _sender: Option<&AnyObject>) {
            self.export_dialog();
        }

        #[unsafe(method(cloneAction:))]
        fn clone_action(&self, _sender: Option<&AnyObject>) {
            self.clone_dialog();
        }

        #[unsafe(method(deleteAction:))]
        fn delete_action(&self, _sender: Option<&AnyObject>) {
            if let Some(name) = self.sel() {
                self.delete_dialog(&name);
            }
        }

        #[unsafe(method(finderAction:))]
        fn finder_action(&self, _sender: Option<&AnyObject>) {
            if let Some(cfg) = self.sel_cfg() {
                reveal(&cfg.dir.join("vm.conf"));
            }
        }

        #[unsafe(method(terminalAction:))]
        fn terminal_action(&self, _sender: Option<&AnyObject>) {
            if let Some(cfg) = self.sel_cfg() {
                if let Err(e) = ops::open_terminal(&cfg) {
                    self.alert("Could not open Terminal", &e);
                }
            }
        }

        #[unsafe(method(copySSH:))]
        fn copy_ssh(&self, _sender: Option<&AnyObject>) {
            if let Some(cfg) = self.sel_cfg() {
                copy_text(&ops::ssh_command_line(&cfg));
                self.flash("ssh_note", "Copied");
            }
        }

        #[unsafe(method(retryInstall:))]
        fn retry_install(&self, _sender: Option<&AnyObject>) {
            if let Some(cfg) = self.sel_cfg() {
                self.retry_install_for(cfg);
            }
        }

        #[unsafe(method(installPlasma:))]
        fn install_plasma(&self, _sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            std::thread::spawn(move || {
                if let Err(err) = debian::install_plasma(&cfg) {
                    DispatchQueue::main().exec_async(move || {
                        MANAGER.with(|m| {
                            if let Some(m) = m.get() {
                                m.alert("Could not start the KDE Plasma installation", &err);
                            }
                        })
                    });
                }
            });
        }

        #[unsafe(method(openQuickMenu:))]
        fn open_quick_menu(&self, sender: Option<&AnyObject>) {
            if let Some(button) = sender.and_then(|object| object.downcast_ref::<NSButton>()) {
                apps::open_quick_menu(button);
            }
        }

        #[unsafe(method(sliderMoved:))]
        fn slider_moved(&self, _sender: Option<&AnyObject>) {
            self.hardware_changed();
        }

        #[unsafe(method(applyHardware:))]
        fn apply_hardware(&self, _sender: Option<&AnyObject>) {
            self.save_hardware();
        }

        #[unsafe(method(toggleMacAudio:))]
        fn toggle_mac_audio(&self, sender: Option<&AnyObject>) {
            let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let Some(cfg) = self.sel_cfg() else { return };
            let enabled = button.state() == objc2_app_kit::NSControlStateValueOn;
            if let Err(err) = self.set_mac_audio(cfg, enabled) {
                self.alert("Could not save audio", &err);
                self.rebuild();
            }
        }

        #[unsafe(method(toggleMacGpu:))]
        fn toggle_mac_gpu(&self, sender: Option<&AnyObject>) {
            let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let Some(cfg) = self.sel_cfg() else { return };
            let enabled = button.state() == objc2_app_kit::NSControlStateValueOn;
            if let Err(err) = self.set_mac_gpu(cfg, enabled) {
                self.alert("Could not change graphics", &err);
            }
            self.rebuild();
        }

        /// A setting in Sharing → What this VM may share (docs/INTEGRATION-POLICY.md).
        #[unsafe(method(integrationChanged:))]
        fn integration_changed(&self, sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            let Some(obj) = sender else { return };
            const FLOWS: [&str; 4] = ["both", "to-vm", "from-vm", "off"];
            let (key, value) = if let Some(pop) = obj.downcast_ref::<NSPopUpButton>() {
                let i = pop.indexOfSelectedItem().max(0) as usize;
                match pop.tag() {
                    0 => ("clipboard", FLOWS[i.min(3)]),
                    1 => ("file_drag", FLOWS[i.min(3)]),
                    _ => ("egress", if i == 1 { "limited" } else { "open" }),
                }
            } else if let Some(b) = obj.downcast_ref::<NSButton>() {
                let on = if b.state() == objc2_app_kit::NSControlStateValueOn { "on" } else { "off" };
                match b.tag() {
                    2 => ("keyboard_language", on),
                    3 => ("ssh", on),
                    _ => ("egress_ask", on),
                }
            } else {
                return;
            };
            if let Err(e) = crate::policy::owner_set(&cfg.name, key, value) {
                self.alert("Could not change the setting", &e);
            }
            self.build_pane();
        }

        #[unsafe(method(editEgressAllow:))]
        fn edit_egress_allow(&self, _sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(&ns(&format!("Destinations {} may reach", cfg.name)));
            alert.setInformativeText(&ns("Separate them with commas: names (github.com), wildcards below a name (*.github.com), addresses or networks (10.0.0.0/8), and host.deskvm.internal for this Mac."));
            let field = NSTextField::initWithFrame(NSTextField::alloc(self.mtm()), rect(0.0, 0.0, 420.0, 24.0));
            field.setStringValue(&ns(&cfg.integrations.get("egress_allow")));
            alert.setAccessoryView(Some(&field));
            alert.addButtonWithTitle(&ns("Save"));
            alert.addButtonWithTitle(&ns("Cancel"));
            if alert.runModal() == 1000
                && let Err(e) = crate::policy::owner_set(&cfg.name, "egress_allow", &field.stringValue().to_string().replace(' ', ""))
            {
                self.alert("Could not save the destinations", &e);
            }
            self.build_pane();
        }

        #[unsafe(method(oauthSetup:))]
        fn oauth_setup_action(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            if let Some(p) = crate::oauth::providers().get(i) {
                self.oauth_setup(p);
            }
        }

        #[unsafe(method(oauthAdd:))]
        fn oauth_add_action(&self, _sender: Option<&AnyObject>) {
            let fields = [
                ("Name", String::new(), false),
                ("Authorize URL", String::new(), false),
                ("Token URL", String::new(), false),
                ("API hosts", String::new(), false),
                ("Client ID", String::new(), false),
            ];
            let info = format!("An OAuth 2.0 provider of your own. Name: lower-case letters, digits and dashes. API hosts: the names its API answers on (api.example.com, *.example.com). Redirect URI to register: {}", crate::oauth::redirect_uri());
            let Some(v) = self.fields_dialog("Add an OAuth provider", &info, &fields) else { return };
            let pairs = [("authorize-url", &v[1]), ("token-url", &v[2]), ("hosts", &v[3]), ("client-id", &v[4])]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Vec<_>>();
            if let Err(e) = crate::oauth::add(&v[0], &pairs) {
                self.alert("Could not add the provider", &e);
            }
            crate::oauth::changed();
            self.build_pane();
        }

        #[unsafe(method(oauthConnect:))]
        fn oauth_connect_action(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            let Some(p) = crate::oauth::providers().into_iter().nth(i) else { return };
            if crate::oauth::connected(&p.id).is_some() {
                let alert = NSAlert::new(self.mtm());
                alert.setMessageText(&ns(&format!("Disconnect {}?", p.title)));
                alert.setInformativeText(&ns("Its token leaves the Keychain and VMs stop getting it at once. You can connect it again later."));
                alert.addButtonWithTitle(&ns("Disconnect"));
                alert.addButtonWithTitle(&ns("Cancel"));
                if alert.runModal() == 1000 {
                    if let Err(e) = crate::oauth::disconnect(&p.id) {
                        self.alert("Could not disconnect", &e);
                    }
                    crate::oauth::changed();
                    self.build_pane();
                }
                return;
            }
            let (id, title) = (p.id.clone(), p.title.clone());
            std::thread::spawn(move || {
                let say = |m: &str| {
                    let m = m.to_string();
                    DispatchQueue::main().exec_async(move || MANAGER.with(|slot| if let Some(lib) = slot.get() { lib.oauth_progress(&m) }));
                };
                let result = crate::oauth::connect(&id, false, true, &say);
                DispatchQueue::main().exec_async(move || MANAGER.with(|slot| if let Some(lib) = slot.get() { lib.oauth_done(&title, result) }));
            });
        }

        #[unsafe(method(editVmOAuth:))]
        fn edit_vm_oauth(&self, _sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            let ids = crate::oauth::providers().iter().map(|p| format!("{} ({})", p.id, crate::oauth::status_line(p).0)).collect::<Vec<_>>().join(", ");
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(&ns(&format!("Accounts {} may use", cfg.name)));
            alert.setInformativeText(&ns(&format!("Separate them with commas. Accounts: {ids}. The VM gets a placeholder; its requests to the provider's API carry the real token.")));
            let field = NSTextField::initWithFrame(NSTextField::alloc(self.mtm()), rect(0.0, 0.0, 420.0, 24.0));
            field.setStringValue(&ns(&cfg.integrations.get("oauth")));
            alert.setAccessoryView(Some(&field));
            alert.addButtonWithTitle(&ns("Save"));
            alert.addButtonWithTitle(&ns("Cancel"));
            if alert.runModal() == 1000 {
                let list = field.stringValue().to_string().replace(' ', "");
                let unknown = list.split(',').filter(|s| !s.is_empty() && crate::oauth::provider(s).is_none()).collect::<Vec<_>>();
                if !unknown.is_empty() {
                    self.alert("Unknown account", &format!("No OAuth account named {}.", unknown.join(", ")));
                } else if let Err(e) = crate::policy::owner_set(&cfg.name, "oauth", &list) {
                    self.alert("Could not save the accounts", &e);
                }
            }
            self.build_pane();
        }

        #[unsafe(method(revokeGrant:))]
        fn revoke_grant(&self, sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            // The row the owner saw, not whatever sits at that index now.
            let shown = SHOWN_GRANTS.with(|s| s.borrow().get(b.tag() as usize).cloned());
            if let Some((vm, key, value)) = shown
                && vm == cfg.name
                && let Err(e) = crate::policy::revoke(&cfg.name, &key, &value)
            {
                self.alert("Could not revoke", &e);
            }
            self.build_pane();
        }

        #[unsafe(method(allowRefused:))]
        fn allow_refused(&self, sender: Option<&AnyObject>) {
            let Some(cfg) = self.sel_cfg() else { return };
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let Some((vm, target)) = SHOWN_REFUSED.with(|s| s.borrow().get(b.tag() as usize).cloned()) else { return };
            if vm != cfg.name || !crate::policy::requestable_target(&target) {
                return;
            }
            let pending = crate::policy::pending().into_iter().find(|r| r.vm == cfg.name && r.key == "egress_allow" && r.value == target);
            let result = match pending {
                Some(r) => crate::policy::decide(&r.id, true).map(|_| ()),
                // A personal app's settings come from its setup: the owner's Allow is a grant.
                None if cfg.personal.is_some() => crate::policy::owner_grant(&cfg.name, "egress_allow", &target),
                None => {
                    let mut list = cfg.integrations.egress_allow.clone();
                    list.insert(target.clone());
                    crate::policy::owner_set(&cfg.name, "egress_allow", &list.into_iter().collect::<Vec<_>>().join(","))
                }
            };
            if let Err(e) = result {
                self.alert("Could not allow it", &e);
            }
            self.build_pane();
        }

        #[unsafe(method(growDisk:))]
        fn grow_disk_action(&self, _sender: Option<&AnyObject>) {
            self.grow_disk();
        }

        #[unsafe(method(toggleForward:))]
        fn toggle_forward(&self, sender: Option<&AnyObject>) {
            let on = sender
                .and_then(|s| s.downcast_ref::<NSButton>())
                .map(|b| b.state() == objc2_app_kit::NSControlStateValueOn)
                .unwrap_or(true);
            if let Some(mut cfg) = self.sel_cfg() {
                if let Err(e) = machine_tools::save_ports(&mut cfg, on) {
                    self.build_pane();
                    self.alert("Could not save port forwarding", &e);
                }
            }
        }

        #[unsafe(method(overlayModeChanged:))]
        fn overlay_mode_changed(&self, _sender: Option<&AnyObject>) {
            {
                // Swap in the new network's default server, unless a custom one was typed.
                let p = self.ivars().pane.borrow();
                if let (Some(pop), Some(url)) = (p.popups.get("overlay"), p.fields.get("ov_url")) {
                    let mode = OVERLAYS[pop.indexOfSelectedItem().max(0) as usize].0;
                    let cur = url.stringValue().to_string();
                    let cur = cur.trim();
                    if cur.is_empty() || OVERLAYS.iter().any(|(k, _)| overlay_default_url(k) == cur) {
                        url.setStringValue(&ns(overlay_default_url(mode)));
                    }
                }
            }
            self.overlay_form_changed();
        }

        #[unsafe(method(toggleOverlay:))]
        fn toggle_overlay_action(&self, _sender: Option<&AnyObject>) {
            self.toggle_overlay();
        }

        #[unsafe(method(saveOverlay:))]
        fn save_overlay_action(&self, _sender: Option<&AnyObject>) {
            self.save_overlay();
        }

        #[unsafe(method(importWireguard:))]
        fn import_wireguard_action(&self, _sender: Option<&AnyObject>) {
            self.import_wireguard();
        }

        #[unsafe(method(enablePrivateNetwork:))]
        fn enable_private_network_action(&self, _sender: Option<&AnyObject>) {
            let Some(name) = self.sel() else { return };
            if self.is_up(&name) && !self.confirm(
                &format!("Enable Cloudflare WARP for {name}?"),
                "DeskVM will shut the VM down and start it again with WARP. Save your work in the VM first.",
                "Restart with WARP",
                false,
            ) {
                return;
            }
            if let Err(err) = self.after_shutdown(&name, Pending::EnablePrivateNetwork) {
                self.alert("Could not enable private networking", &err);
            }
        }

        #[unsafe(method(overlaySignIn:))]
        fn overlay_sign_in(&self, _sender: Option<&AnyObject>) {
            if let Some(st) = self.sel().and_then(|n| ops::net_status(&n)) {
                if !st.auth_url.is_empty() {
                    let _ = Command::new("open").arg(&st.auth_url).status();
                }
            }
        }

        #[unsafe(method(copyOverlayAddress:))]
        fn copy_overlay_address(&self, _sender: Option<&AnyObject>) {
            if let Some(st) = self.sel().and_then(|n| ops::net_status(&n)) {
                // WireGuard's name is the server; the VM's own address is its tunnel IP.
                let text = if st.name.is_empty() || st.mode == "wireguard" { st.ips.first().cloned().unwrap_or_default() } else { st.name.clone() };
                let pb = NSPasteboard::generalPasteboard();
                pb.clearContents();
                pb.setString_forType(&ns(&text), unsafe { NSPasteboardTypeString });
            }
        }

        #[unsafe(method(openPort:))]
        fn open_port(&self, sender: Option<&AnyObject>) {
            if let Some(port) = tag_of(sender) {
                let url = NSURL::URLWithString(&ns(&format!("http://localhost:{port}/")));
                if let Some(url) = url {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
        }

        #[unsafe(method(addCert:))]
        fn add_cert(&self, _sender: Option<&AnyObject>) {
            self.add_cert_dialog();
        }

        #[unsafe(method(removeCert:))]
        fn remove_cert(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            if let Some(c) = certs::list().get(i) {
                if let Err(e) = certs::remove(&c.name) {
                    self.alert("Could not remove the certificate", &e);
                }
                certs::changed();
                self.build_pane();
            }
        }

        #[unsafe(method(addShare:))]
        fn add_share(&self, _sender: Option<&AnyObject>) {
            self.add_share_dialog();
        }

        #[unsafe(method(removeShare:))]
        fn remove_share(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            self.edit_shares(|shares| {
                if i < shares.len() {
                    shares.remove(i);
                }
            });
        }

        #[unsafe(method(toggleShareRO:))]
        fn toggle_share_ro(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            self.edit_shares(|shares| {
                if let Some(s) = shares.get_mut(i) {
                    s.read_only = !s.read_only;
                }
            });
        }

        #[unsafe(method(revealShare:))]
        fn reveal_share(&self, sender: Option<&AnyObject>) {
            let Some(i) = tag_of(sender) else { return };
            if let Some(s) = self.sel_cfg().and_then(|c| c.shares.get(i).cloned()) {
                reveal(&s.path);
            }
        }

        #[unsafe(method(takeSnapshot:))]
        fn take_snapshot_action(&self, _sender: Option<&AnyObject>) {
            self.take_snapshot();
        }

        #[unsafe(method(restoreSnapshot:))]
        fn restore_snapshot_action(&self, sender: Option<&AnyObject>) {
            if let Some(i) = tag_of(sender) {
                self.restore_snapshot(i);
            }
        }

        #[unsafe(method(deleteSnapshot:))]
        fn delete_snapshot_action(&self, sender: Option<&AnyObject>) {
            if let Some(i) = tag_of(sender) {
                self.delete_snapshot(i);
            }
        }

        #[unsafe(method(refreshLogs:))]
        fn refresh_logs(&self, _sender: Option<&AnyObject>) {
            self.fill_logs();
        }
    }
);

fn tag_of(sender: Option<&AnyObject>) -> Option<usize> {
    let tag = sender?.downcast_ref::<NSControl>()?.tag();
    (tag >= 0).then_some(tag as usize)
}

fn reveal(path: &Path) {
    let url = file_url(path);
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
}

fn copy_text(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    pb.setString_forType(&ns(text), unsafe { NSPasteboardTypeString });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn flipped(mtm: MainThreadMarker, frame: NSRect) -> Retained<FlippedView> {
    unsafe { msg_send![FlippedView::alloc(mtm), initWithFrame: frame] }
}

fn bar(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSProgressIndicator> {
    let b = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm), frame);
    b.setStyle(NSProgressIndicatorStyle::Bar);
    b.setIndeterminate(false);
    b.setMinValue(0.0);
    b.setMaxValue(1.0);
    b
}

fn pct(used: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { used as f64 / total as f64 }
}

fn dump_view(v: &NSView, depth: usize, out: &mut String) {
    if v.isHidden() {
        return;
    }
    let f = v.frame();
    let class = v.class().name().to_string_lossy().to_string();
    let any: &AnyObject = v.as_ref();
    let mut text = String::new();
    if let Some(b) = any.downcast_ref::<NSPopUpButton>() {
        text = format!("[{}]", b.titleOfSelectedItem().map(|t| t.to_string()).unwrap_or_default());
    } else if let Some(b) = any.downcast_ref::<NSButton>() {
        text = format!("({}){}", b.title(), if b.isEnabled() { "" } else { " disabled" });
    } else if let Some(t) = any.downcast_ref::<NSTextField>() {
        text = format!(
            "\"{}\"{}{}",
            t.stringValue(),
            if t.isEnabled() { "" } else { " disabled" },
            if t.isEditable() { " editable" } else { "" }
        );
    }
    let interesting = !text.is_empty() || depth < 3;
    if interesting {
        out.push_str(&format!(
            "{}{} {:.0},{:.0} {:.0}x{:.0} {}\n",
            "  ".repeat(depth),
            class,
            f.origin.x,
            f.origin.y,
            f.size.width,
            f.size.height,
            text.replace('\n', " ")
        ));
    }
    if text.is_empty() {
        for c in v.subviews().iter() {
            dump_view(&c, depth + 1, out);
        }
    }
}

/// Private networks deskvm-net can join: (vm.conf value, menu title).
const OVERLAYS: [(&str, &str); 4] = [
    ("", "Off"),
    ("warp", "Cloudflare WARP (free, WARP+ or team)"),
    ("tailscale", "Tailscale"),
    ("wireguard", "WireGuard (Surfshark, Mullvad, Proton…)"),
];

/// The server each network uses unless you run your own (Headscale).
fn overlay_default_url(mode: &str) -> &'static str {
    match mode {
        "tailscale" => "https://controlplane.tailscale.com",
        _ => "",
    }
}

/// Save the private-network choice; the key goes to a 0600 file, never into vm.conf.
pub(crate) fn set_overlay(cfg: &mut Config, mode: &str, url: &str, key: Option<&str>) -> Result<(), String> {
    // "cloudflare" (a team) is WARP with a team name now.
    let mode = if mode == "cloudflare" { "warp" } else { mode };
    if !OVERLAYS.iter().any(|(k, _)| *k == mode) {
        return Err(format!("unknown private network {mode:?} (use warp, tailscale, wireguard or off)"));
    }
    if let Some(k) = key {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(crate::overlay_key_file(cfg))
            .map_err(|e| e.to_string())?;
        use std::io::Write;
        f.write_all(k.as_bytes()).map_err(|e| e.to_string())?;
    }
    if mode != cfg.overlay {
        // Another network's identity must not carry over.
        let _ = std::fs::remove_dir_all(cfg.dir.join("overlay-state"));
    }
    if mode != cfg.overlay {
        cfg.overlay_paused = false;
    }
    cfg.overlay = mode.to_string();
    cfg.overlay_url = url.to_string();
    cfg.save().map_err(|e| e.to_string())
}

/// Copy a wg-quick configuration into the VM's folder (0600), after a basic check.
pub(crate) fn import_wireguard_conf(cfg: &Config, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let lower = text.to_lowercase();
    for need in ["[interface]", "privatekey", "address", "[peer]", "publickey", "endpoint"] {
        if !lower.contains(need) {
            return Err(format!("{} has no {need}", path.display()));
        }
    }
    use std::os::unix::fs::OpenOptionsExt;
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(crate::wireguard_conf_file(cfg))
        .map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

pub(crate) fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Builds a pane top-down: sections, label/value rows and controls.
struct Form<'a> {
    m: &'a Manager,
    view: Retained<FlippedView>,
    y: f64,
    width: f64,
    compact: bool,
    mtm: MainThreadMarker,
}

impl<'a> Form<'a> {
    const X: f64 = 28.0;

    fn row_height(&self) -> f64 {
        if self.compact { 20.0 } else { 26.0 }
    }

    fn section(&mut self, title: &str) {
        let (gap, heading, inset) = if self.compact { (10.0, 20.0, 7.0) } else { (22.0, 24.0, 10.0) };
        self.y += if self.y > 20.0 { gap } else { 6.0 };
        let l = label(title, 13.0, true, false, self.mtm);
        l.setFrame(rect(Self::X, self.y, self.width - 2.0 * Self::X, 18.0));
        self.view.addSubview(&l);
        self.y += heading;
        let line = NSBox::initWithFrame(NSBox::alloc(self.mtm), rect(Self::X, self.y, self.width - 2.0 * Self::X, 1.0));
        line.setBoxType(NSBoxType::Separator);
        line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        self.view.addSubview(&line);
        self.y += inset;
    }

    fn key(&mut self, text: &str) {
        let k = label(text, 12.0, false, true, self.mtm);
        k.setFrame(rect(Self::X, self.y + 2.0, LABEL_W - 8.0, 16.0));
        self.view.addSubview(&k);
    }

    /// "Key      value" row; returns the value label for live updates.
    fn text(&mut self, key: &str, value: &str) -> Retained<NSTextField> {
        self.key(key);
        let v = label(value, 12.0, false, false, self.mtm);
        v.setFrame(rect(Self::X + LABEL_W, self.y + 2.0, self.width - LABEL_W - 2.0 * Self::X, 16.0));
        v.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        v.setSelectable(true);
        self.view.addSubview(&v);
        self.y += self.row_height();
        v
    }

    /// "Key   [=====    ]  caption" row.
    fn meter(&mut self, key: &str) -> (Retained<NSProgressIndicator>, Retained<NSTextField>) {
        self.key(key);
        let b = bar(self.mtm, rect(Self::X + LABEL_W, self.y + 4.0, 220.0, 12.0));
        self.view.addSubview(&b);
        let c = label("", 12.0, false, true, self.mtm);
        c.setFrame(rect(Self::X + LABEL_W + 232.0, self.y + 2.0, self.width - LABEL_W - 260.0 - 2.0 * Self::X, 16.0));
        c.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        self.view.addSubview(&c);
        self.y += self.row_height();
        (b, c)
    }

    fn note(&mut self, text: &str) -> Retained<NSTextField> {
        let n = NSTextField::wrappingLabelWithString(&ns(text), self.mtm);
        n.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        n.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let w = self.width - 2.0 * Self::X;
        n.setFrame(rect(Self::X, self.y, w, 16.0));
        let h = n.sizeThatFits(NSSize::new(w, 1000.0)).height.max(16.0);
        n.setFrame(rect(Self::X, self.y, w, h));
        n.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        self.view.addSubview(&n);
        self.y += h + 8.0;
        n
    }

    /// A row of buttons starting at `x`; returns them in order.
    fn buttons(&mut self, x: f64, specs: &[(&str, Sel, isize)]) -> Vec<Retained<NSButton>> {
        let mut out = Vec::new();
        let mut cx = x;
        for (title, action, tag) in specs {
            let b = make_button(title, *action, self.m, self.mtm);
            b.setTag(*tag);
            let w = b.fittingSize().width.max(70.0) + 8.0;
            // Wrap to a new row rather than run past the pane's edge in a narrow window.
            if cx > x && cx + w > self.width - Self::X {
                cx = x;
                self.y += 32.0;
            }
            b.setFrame(rect(cx, self.y - 3.0, w, 28.0));
            self.view.addSubview(&b);
            cx += w + 6.0;
            out.push(b);
        }
        self.y += 32.0;
        out
    }

    fn done(self) -> f64 {
        self.y + if self.compact { 12.0 } else { 24.0 }
    }
}

impl Manager {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ManagerIvars {
            activity: RefCell::new(None),
            activity_epoch: Cell::new(0),
            nav_highlight: RefCell::new(None),
            home_nav: RefCell::new(None),
            home_links: RefCell::new(None),
            personal_nav: RefCell::new(None),
            workspace_switcher: RefCell::new(None),
            pairing: Cell::new(false),
            opened_workspace_link: Cell::new(false),
            deferred_workspace_link: RefCell::new(None),
            workspace_browsers:RefCell::default(),
            window: OnceCell::new(),
            sidebar: OnceCell::new(),
            detail: OnceCell::new(),
            pane_scroll: OnceCell::new(),
            pane_view: OnceCell::new(),
            header_title: OnceCell::new(),
            header_dot: OnceCell::new(),
            header_state: OnceCell::new(),
            primary: OnceCell::new(),
            stop: OnceCell::new(),
            more: OnceCell::new(),
            tabs: OnceCell::new(),
            empty: OnceCell::new(),
            rows: RefCell::new(Vec::new()),
            names: RefCell::new(Vec::new()),
            full_index: RefCell::new(Vec::new()),
            reveal_apps: Cell::new(false),
            selected: RefCell::new(None),
            tab: Cell::new(0),
            pane: RefCell::new(Pane::default()),
            pending: RefCell::new(HashMap::new()),
            quick_launch: RefCell::new(None),
            running: RefCell::new(HashMap::new()),
            quitting: Cell::new(false),
            quit_deadline: Cell::new(0),
            ticks: Cell::new(0),
            quiet_start: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn mtm(&self) -> MainThreadMarker {
        MainThreadMarker::from(self)
    }

    pub(crate) fn window(&self) -> &NSWindow {
        self.ivars().window.get().unwrap()
    }

    fn sel(&self) -> Option<String> {
        self.ivars().selected.borrow().clone()
    }

    fn sel_cfg(&self) -> Option<Config> {
        self.sel().and_then(|n| Config::load(&n).ok())
    }

    fn sel_window(&self) -> Option<Retained<VmWindow>> {
        let name = self.sel()?;
        self.ivars().running.borrow().get(&name).cloned()
    }

    pub(crate) fn is_up(&self, name: &str) -> bool {
        self.ivars().running.borrow().get(name).map(|w| !is_down(w.raw_state())).unwrap_or(false)
    }

    fn vz_state(&self, name: &str) -> VZVirtualMachineState {
        self.ivars()
            .running
            .borrow()
            .get(name)
            .map(|w| w.raw_state())
            .unwrap_or(VZVirtualMachineState::Stopped)
    }

    pub(crate) fn live_vms(&self) -> Vec<Retained<VmWindow>> {
        self.ivars().running.borrow().values().filter(|w| !is_down(w.raw_state())).cloned().collect()
    }

    fn alert(&self, title: &str, text: &str) {
        let a = NSAlert::new(self.mtm());
        a.setMessageText(&ns(title));
        a.setInformativeText(&ns(text));
        a.runModal();
    }

    pub(crate) fn confirm(&self, title: &str, text: &str, ok: &str, destructive: bool) -> bool {
        let a = NSAlert::new(self.mtm());
        if destructive {
            a.setAlertStyle(NSAlertStyle::Warning);
        }
        a.setMessageText(&ns(title));
        a.setInformativeText(&ns(text));
        a.addButtonWithTitle(&ns(ok));
        a.addButtonWithTitle(&ns("Cancel"));
        a.runModal() == 1000
    }

    /// Ask for one line of text.
    pub(crate) fn ask(&self, title: &str, text: &str, ok: &str, value: &str) -> Option<String> {
        let mtm = self.mtm();
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns(title));
        a.setInformativeText(&ns(text));
        a.addButtonWithTitle(&ns(ok));
        a.addButtonWithTitle(&ns("Cancel"));
        let f = NSTextField::textFieldWithString(&ns(value), mtm);
        f.setFrame(rect(0.0, 0.0, 280.0, 24.0));
        a.setAccessoryView(Some(&f));
        a.window().setInitialFirstResponder(Some(&f));
        (a.runModal() == 1000).then(|| f.stringValue().to_string().trim().to_string())
    }

    // ------------------------------------------------------------------ window

    pub(crate) fn build_window(&self) {
        let mtm = self.mtm();
        let (w, h) = (1120.0, 720.0);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, w, h),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("DeskVM"));
        window.setContentMinSize(NSSize::new(920.0, 560.0));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));

        let content = flipped(mtm, rect(0.0, 0.0, w, h));
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;

        // Sidebar
        let side_bg = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), rect(0.0, 0.0, SIDEBAR_W, h));
        side_bg.setMaterial(NSVisualEffectMaterial::Sidebar);
        side_bg.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        side_bg.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        content.addSubview(&side_bg);
        let sidebar = flipped(mtm, rect(0.0, 0.0, SIDEBAR_W, h));
        sidebar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        content.addSubview(&sidebar);
        let edge = NSBox::initWithFrame(NSBox::alloc(mtm), rect(SIDEBAR_W, 0.0, 1.0, h));
        edge.setBoxType(NSBoxType::Separator);
        edge.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        content.addSubview(&edge);

        // Detail
        let detail = flipped(mtm, rect(SIDEBAR_W + 1.0, 0.0, w - SIDEBAR_W - 1.0, h));
        detail.setAutoresizingMask(fill);
        content.addSubview(&detail);
        let dw = w - SIDEBAR_W - 1.0;
        let top = NSAutoresizingMaskOptions::ViewMaxYMargin;
        let right = NSAutoresizingMaskOptions::ViewMinXMargin | top;

        let title = label("", 24.0, true, false, mtm);
        title.setFrame(rect(28.0, 22.0, dw - 420.0, 30.0));
        title.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | top);
        detail.addSubview(&title);
        let dot = label("●", 13.0, false, false, mtm);
        dot.setFrame(rect(28.0, 58.0, 16.0, 18.0));
        detail.addSubview(&dot);
        let state = label("", 12.0, false, true, mtm);
        // Below the buttons, so it can use the whole width.
        state.setFrame(rect(44.0, 59.0, dw - 72.0, 16.0));
        state.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | top);
        detail.addSubview(&state);

        let more = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(dw - 78.0, 26.0, 52.0, 30.0), true);
        more.addItemWithTitle(&ns("⋯"));
        for (t, a) in [
            ("Suspend", sel!(suspendAction:)),
            ("Restart", sel!(restartAction:)),
            ("Force stop", sel!(forceStop:)),
            ("Clone…", sel!(cloneAction:)),
            ("Export…", sel!(exportAction:)),
            ("Open in Terminal", sel!(terminalAction:)),
            ("Show in Finder", sel!(finderAction:)),
            ("Delete…", sel!(deleteAction:)),
        ] {
            more.addItemWithTitle(&ns(t));
            if let Some(item) = more.lastItem() {
                unsafe {
                    item.setTarget(Some(self));
                    item.setAction(Some(a));
                }
            }
        }
        more.setAutoresizingMask(right);
        detail.addSubview(&more);
        let stop = make_button("Shut down", sel!(stopAction:), self, mtm);
        stop.setFrame(rect(dw - 190.0, 26.0, 106.0, 30.0));
        stop.setAutoresizingMask(right);
        detail.addSubview(&stop);
        let primary = make_button("Start", sel!(primaryAction:), self, mtm);
        primary.setFrame(rect(dw - 302.0, 26.0, 106.0, 30.0));
        primary.setAutoresizingMask(right);
        primary.setKeyEquivalent(&ns("\r"));
        detail.addSubview(&primary);

        let labels: Vec<Retained<NSString>> = TABS.iter().map(|t| ns(t)).collect();
        let tabs = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&labels),
                NSSegmentSwitchTracking::SelectOne,
                Some(self),
                Some(sel!(tabChanged:)),
                mtm,
            )
        };
        tabs.setSelectedSegment(0);
        tabs.setFrame(rect(28.0, 92.0, tabs.fittingSize().width, 26.0));
        detail.addSubview(&tabs);

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 128.0, dw, h - 128.0));
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setAutoresizingMask(fill);
        let pane = flipped(mtm, rect(0.0, 0.0, dw, 200.0));
        scroll.setDocumentView(Some(&pane));
        detail.addSubview(&scroll);
        let line = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 127.0, dw, 1.0));
        line.setBoxType(NSBoxType::Separator);
        line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | top);
        detail.addSubview(&line);

        // Shown instead of the detail when there are no VMs.
        let empty = flipped(mtm, rect(SIDEBAR_W + 1.0, 0.0, dw, h));
        empty.setAutoresizingMask(fill);
        let e1 = label("Virtual machines", 22.0, true, false, mtm);
        e1.setFrame(rect(40.0, 200.0, dw - 80.0, 30.0));
        empty.addSubview(&e1);
        let e2 = NSTextField::wrappingLabelWithString(
            &ns("Create a general-purpose VM here. Dedicated browsers and terminals are grouped under Workspace VMs in the sidebar."),
            mtm,
        );
        e2.setTextColor(Some(&NSColor::secondaryLabelColor()));
        e2.setFrame(rect(40.0, 240.0, 480.0, 40.0));
        empty.addSubview(&e2);
        let e3 = make_button("New VM…", sel!(newVM:), self, mtm);
        e3.setFrame(rect(36.0, 292.0, 120.0, 32.0));
        empty.addSubview(&e3);
        empty.setHidden(true);
        content.addSubview(&empty);

        window.setContentView(Some(&content));
        let _ = self.ivars().sidebar.set(sidebar);
        let _ = self.ivars().detail.set(detail);
        let _ = self.ivars().pane_scroll.set(scroll);
        let _ = self.ivars().pane_view.set(pane);
        let _ = self.ivars().header_title.set(title);
        let _ = self.ivars().header_dot.set(dot);
        let _ = self.ivars().header_state.set(state);
        let _ = self.ivars().primary.set(primary);
        let _ = self.ivars().stop.set(stop);
        let _ = self.ivars().more.set(more);
        let _ = self.ivars().tabs.set(tabs);
        let _ = self.ivars().empty.set(empty);
        let _ = self.ivars().window.set(window);
        let autosave = ns("deskvm-library");
        if !self.window().setFrameUsingName(&autosave) {
            self.window().center();
        }
        let _ = self.window().setFrameAutosaveName(&autosave);
        self.rebuild();
    }

    // ------------------------------------------------------------------ sidebar

    fn all_names() -> Vec<(String,bool)> {
        let mut names = list_vms();
        for n in PREPARING.lock().unwrap().keys() {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
        names.sort();
        names.into_iter().map(|n|{
            let grouped=vm_path(&n).join(".personal-v1").is_file()
                && crate::personal::get(&n).is_ok_and(|t|!t.is_vault());
            (n,grouped)
        }).collect()
    }

    /// Rebuild the sidebar rows (when the set of VMs changes).
    pub(crate) fn rebuild(&self) {
        let mtm = self.mtm();
        let index=Self::all_names();
        let grouped=index.iter().filter(|(_,group)| *group).count();
        let expanded=self.ivars().reveal_apps.get();
        let mut names=index.iter().filter(|(_,g)|!*g).map(|(n,_)|n.clone()).collect::<Vec<_>>();
        let ordinary=names.len();
        if expanded {names.extend(index.iter().filter(|(_,g)|*g).map(|(n,_)|n.clone()));}
        *self.ivars().full_index.borrow_mut()=index;
        let sidebar = self.ivars().sidebar.get().unwrap();
        let mut previous_switcher = self.ivars().workspace_switcher.borrow_mut().take();
        let focused_shortcut = self.window().firstResponder().and_then(|r| r.downcast::<NSButton>().ok())
            .filter(|b| previous_switcher.as_ref().is_some_and(|s| b.isDescendantOf(&s.list)));
        for v in sidebar.subviews().to_vec() {
            v.removeFromSuperview();
        }
        // AppKit changes content insets when a border is toggled. Move a
        // separate background behind the active row and keep every cell fixed.
        let highlight = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.,0.,1.,1.));
        highlight.setBoxType(NSBoxType::Custom);
        highlight.setTitlePosition(NSTitlePosition::NoTitle);
        highlight.setBorderWidth(0.);
        highlight.setCornerRadius(7.);
        highlight.setFillColor(&NSColor::unemphasizedSelectedContentBackgroundColor());
        sidebar.addSubview(&highlight);
        *self.ivars().nav_highlight.borrow_mut() = Some(highlight);
        let hub = make_button("Workspaces",sel!(showPersonalHub:),self,mtm);
        hub.setFrame(rect(20., 5., SIDEBAR_W - 40., 32.));
        hub.setKeyEquivalent(&ns("1"));
        hub.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        sidebar.addSubview(&hub);
        *self.ivars().home_nav.borrow_mut()=Some(hub);
        let links=flipped(mtm,rect(0.,42.,SIDEBAR_W,39.));
        for (tag,y,title,icon) in [(5,0.,"Settings","gearshape")] {
            let item=make_button(title,sel!(homeSection:),self,mtm);
            item.setFrame(rect(20.,y,SIDEBAR_W-40.,31.));
            item.setAlignment(objc2_app_kit::NSTextAlignment::Left);
            item.setButtonType(objc2_app_kit::NSButtonType::PushOnPushOff);
            item.setBordered(false);
            if let Some(symbol)=objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(icon),Some(&ns(""))) {
                item.setImage(Some(&symbol)); item.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
            }
            item.setTag(tag);
            links.addSubview(&item);
        }
        sidebar.addSubview(&links);
        *self.ivars().home_links.borrow_mut()=Some(links);
        let advanced=label("ADVANCED",11.,true,true,mtm);
        advanced.setFrame(rect(19.,102.,SIDEBAR_W-38.,18.));
        sidebar.addSubview(&advanced);
        let personal = make_button("Virtual machines",sel!(showPersonal:),self,mtm);
        personal.setFrame(rect(20.0,124.0,SIDEBAR_W - 40.0,32.0));
        personal.setKeyEquivalent(&ns("2"));
        personal.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        sidebar.addSubview(&personal);
        *self.ivars().personal_nav.borrow_mut()=Some(personal);
        for (nav,symbol) in [(&self.ivars().home_nav,"rectangle.grid.1x2"),(&self.ivars().personal_nav,"desktopcomputer")] {
            if let Some(b)=nav.borrow().as_ref() {
                b.setButtonType(objc2_app_kit::NSButtonType::PushOnPushOff);
                b.setAlignment(objc2_app_kit::NSTextAlignment::Left);
                if let Some(icon)=objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol),Some(&ns(""))) {
                    b.setImage(Some(&icon)); b.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
                }
            }
        }
        let sh = sidebar.frame().size.height;
        let list_scroll=NSScrollView::initWithFrame(NSScrollView::alloc(mtm),rect(0.0,166.0,SIDEBAR_W,(sh-221.0).max(1.0)));
        list_scroll.setDrawsBackground(false);
        list_scroll.setHasVerticalScroller(true);
        list_scroll.setAutohidesScrollers(true);
        list_scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        let extra=if grouped>0 {40.}else{0.};
        let list=flipped(mtm,rect(0.0,0.0,SIDEBAR_W-14.0,(names.len() as f64*ROW_H+extra).max(1.0)));
        if grouped>0 {
            let title=format!("{}  Workspace VMs ({grouped})",if expanded {"▾"}else{"▸"});
            let button=make_button(&title,sel!(revealApps:),self,mtm);
            button.setIdentifier(Some(&ns("workspace-vms")));
            button.setFrame(rect(16.,ordinary as f64*ROW_H+2.,SIDEBAR_W-36.,30.));
            button.setBordered(false);
            button.setAlignment(objc2_app_kit::NSTextAlignment::Left);
            list.addSubview(&button);
        }
        list_scroll.setDocumentView(Some(&list));
        sidebar.addSubview(&list_scroll);
        let switcher = match previous_switcher.take() {
            Some(mut switcher) => {
                switcher.personal = list_scroll.clone();
                switcher.scroll.setFrame(list_scroll.frame());
                switcher
            }
            None => WorkspaceSwitcher::new(mtm, &list_scroll),
        };
        sidebar.addSubview(&switcher.scroll);
        *self.ivars().workspace_switcher.borrow_mut() = Some(switcher);
        let mut rows = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let y = i as f64 * ROW_H + if i>=ordinary {extra} else {0.};
            let bg = NSBox::initWithFrame(NSBox::alloc(mtm), rect(8.0, y, SIDEBAR_W - 28.0, ROW_H - 4.0));
            bg.setBoxType(NSBoxType::Custom);
            bg.setTitlePosition(NSTitlePosition::NoTitle);
            bg.setCornerRadius(7.0);
            bg.setBorderWidth(0.0);
            bg.setFillColor(&NSColor::clearColor());
            list.addSubview(&bg);
            let dot = label("●", 12.0, false, false, mtm);
            dot.setFrame(rect(18.0, y + 9.0, 14.0, 16.0));
            list.addSubview(&dot);
            let friendly=if i>=ordinary {
                crate::personal::get(name).ok().map(|t|apps::mac_apps::personal_label(name,&t))
            }else{None};
            let t = label(friendly.as_deref().unwrap_or(name), 13.0, true, false, mtm);
            t.setFrame(rect(36.0, y + 8.0, SIDEBAR_W - 56.0, 18.0));
            list.addSubview(&t);
            let sub = label("", 11.0, false, true, mtm);
            sub.setFrame(rect(36.0, y + 27.0, SIDEBAR_W - 56.0, 15.0));
            list.addSubview(&sub);
            // Clicking anywhere on the row selects it.
            let hit = make_button(name, sel!(selectRow:), self, mtm);
            hit.setTransparent(true);
            hit.setIdentifier(Some(&ns(name)));
            hit.setToolTip(Some(&ns(name)));
            hit.setFrame(rect(8.0, y, SIDEBAR_W - 28.0, ROW_H - 4.0));
            list.addSubview(&hit);
            rows.push(Row { bg, dot, sub });
        }
        let add = make_button("＋  New VM", sel!(newVM:), self, mtm);
        add.setIdentifier(Some(&ns("vm-add")));
        add.setKeyEquivalent(&ns("n"));
        add.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        let sh = sidebar.frame().size.height;
        add.setFrame(rect(12.0, sh - 46.0, 103.0, 32.0));
        add.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
        sidebar.addSubview(&add);
        let quick = make_button("Quick Launch", sel!(openQuickMenu:), self, mtm);
        quick.setIdentifier(Some(&ns("quick-launch")));
        quick.setFrame(rect(121.0, sh - 46.0, SIDEBAR_W - 133.0, 32.0));
        quick.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
        sidebar.addSubview(&quick);

        *self.ivars().rows.borrow_mut() = rows;
        *self.ivars().names.borrow_mut() = names.clone();
        let keep = self.sel().filter(|s| names.contains(s));
        self.update_personal_selection(keep.or_else(|| names.first().cloned()));
        if let Some(button) = focused_shortcut
            && !sidebar.isHidden() && button.window().is_some() && self.workspace_selected() {
            self.window().makeFirstResponder(Some(&*button));
        }
    }

    fn select(&self, name: Option<String>) {
        personal_hub::home::leave();
        self.leave_workspace_page();
        self.window().setTitle(&ns("DeskVM"));
        if let Some(n)=&name && !self.ivars().names.borrow().contains(n) &&
           crate::personal::get(n).is_ok_and(|t|!t.is_vault()) {
            self.ivars().reveal_apps.set(true);
            self.rebuild();
        }
        self.update_personal_selection(name);
    }

    fn open_vm_storage(&self,vm:&str){
        self.ivars().tab.set(2);
        self.ivars().tabs.get().unwrap().setSelectedSegment(2);
        self.show_vm(vm);
        self.build_pane();
    }

    pub(crate) fn warm_workspace(&self,vm:&str,id:&str)->Result<String,String>{
        if !valid_name(vm) || self.is_quitting() || crate::personal::instance(vm)?!=id ||
            crate::personal::get(vm)?.is_vault(){
            return Err("Choose a current browser or terminal instance.".into());
        }
        if self.is_up(vm){
            return Ok(if apps::ready_for_quick_launch(vm)&&!ops::guest_screen_locked(vm){"ready"}else{"running"}.into());
        }
        if crate::suspend_file_exists(vm) {return Err("Open this suspended instance to resume its existing session.".into());}
        let result=self.start_vm_with_desktop(vm,false);
        if result=="starting" { Ok(result) } else { Err(result) }
    }

    fn update_personal_selection(&self, name: Option<String>) {
        let changed = *self.ivars().selected.borrow() != name;
        *self.ivars().selected.borrow_mut() = name.clone();
        let none = name.is_none();
        let workspaces = self.workspace_selected() || personal_hub::home::selected();
        self.ivars().empty.get().unwrap().setHidden(workspaces || !none);
        self.ivars().detail.get().unwrap().setHidden(workspaces || none);
        self.refresh_sidebar();
        self.refresh_header();
        if changed || self.ivars().pane.borrow().labels.is_empty() {
            self.build_pane();
        }
    }

    fn row_subtitle(&self, name: &str) -> String {
        if let Some(p) = PREPARING.lock().unwrap().get(name) {
            return format!("Creating · {p}");
        }
        let state = capitalize(state_name(self.vz_state(name)));
        if self.vz_state(name) == VZVirtualMachineState::Running {
            if let Some(t) = crate::firstboot::short_line(name) {
                return format!("{state} · {t}");
            }
        }
        match Config::load(name) {
            Ok(c) => format!("{state} · {} CPUs · {} GB", c.cpus, c.memory_gib),
            Err(_) => state,
        }
    }

    fn state_color_for(&self, name: &str) -> Retained<NSColor> {
        if PREPARING.lock().unwrap().contains_key(name) {
            NSColor::systemOrangeColor()
        } else {
            state_color(self.vz_state(name))
        }
    }

    fn current_nav(&self, sender:&NSButton, nav:&RefCell<Option<Retained<NSButton>>>) -> bool {
        !self.ivars().sidebar.get().unwrap().isHidden() &&
            nav.borrow().as_ref().is_some_and(|b| std::ptr::eq(&**b, sender))
    }

    fn refresh_navigation(&self) {
        let home=personal_hub::home::selected();
        let page=self.ivars().activity.borrow().as_ref()
            .filter(|p|!p.scroll.isHidden() && p.link.is_none()).map(|p|p.page.clone());
        let section=if home {personal_hub::home::section()} else if page==Some(LibraryPage::Connections) {3} else if page.is_some() {4} else {0};
        let section=if matches!(section,1|2|3|5){5}else{0};
        let mark=|b:&NSButton, selected:bool|{
            b.setBordered(false);
            if selected && let Some(bg) = self.ivars().nav_highlight.borrow().as_ref() {
                let row = b.convertRect_toView(b.bounds(), Some(self.ivars().sidebar.get().unwrap()));
                bg.setFrame(rect(10.,row.origin.y+1.,SIDEBAR_W-20.,row.size.height-2.));
            }
            b.setState(if selected {1} else {0});
        };
        for (nav,selected) in [
            (&self.ivars().home_nav,(home || page.is_some()) && section==0),
            (&self.ivars().personal_nav,!home && page.is_none())
        ] {
            if let Some(b)=nav.borrow().as_ref(){mark(b,selected);}
        }
        let in_vms = !home && page.is_none();
        for item in self.ivars().sidebar.get().unwrap().subviews().iter() {
            if let Some(b)=item.downcast_ref::<NSButton>() {
                match b.identifier().map(|v|v.to_string()).as_deref() {
                    Some("vm-add")=>b.setHidden(!in_vms),
                    Some("quick-launch")=>{
                        let left=if in_vms {121.} else {12.};
                        b.setFrame(rect(left,b.frame().origin.y,SIDEBAR_W-left-12.,32.));
                    }
                    _=>()
                }
            }
        }
        if let Some(links)=self.ivars().home_links.borrow().as_ref() {
            for b in links.subviews().iter().filter_map(|v|v.downcast::<NSButton>().ok()) {
                mark(&b,b.tag()==section);
            }
        }
    }

    fn refresh_sidebar(&self) {
        let names = self.ivars().names.borrow().clone();
        let sel = self.sel();
        let workspaces=self.workspace_selected();
        let home=personal_hub::home::selected();
        self.refresh_navigation();
        self.refresh_workspace_switcher();
        for (name, row) in names.iter().zip(self.ivars().rows.borrow().iter()) {
            row.dot.setTextColor(Some(&self.state_color_for(name)));
            row.sub.setStringValue(&ns(&self.row_subtitle(name)));
            let fill = if Some(name) == sel.as_ref() && !workspaces && !home {
                NSColor::unemphasizedSelectedContentBackgroundColor()
            } else {
                NSColor::clearColor()
            };
            row.bg.setFillColor(&fill);
        }
    }

    // ------------------------------------------------------------------ header

    fn refresh_header(&self) {
        let Some(name) = self.sel() else { return };
        let iv = self.ivars();
        iv.header_title.get().unwrap().setStringValue(&ns(&name));
        iv.header_dot.get().unwrap().setTextColor(Some(&self.state_color_for(&name)));
        let preparing = PREPARING.lock().unwrap().get(&name).cloned();
        let up = self.is_up(&name);
        let mut parts = Vec::new();
        match &preparing {
            Some(p) => parts.push(format!("Creating: {p}")),
            None => parts.push(capitalize(&self.state_text(&name))),
        }
        if self.vz_state(&name) == VZVirtualMachineState::Running {
            if let Some(t) = crate::firstboot::status_line(&name) {
                parts.push(t);
            }
        }
        if let Some(p) = iv.pending.borrow().get(&name) {
            parts.push(
                match p {
                    Pending::Grow(g) => format!("growing the disk to {g} GB after shutdown"),
                    Pending::Snapshot(_) => "taking a snapshot after shutdown".into(),
                    Pending::Restore(_) => "restoring a snapshot after shutdown".into(),
                    Pending::Restart => "restarting".into(),
                    Pending::EnablePrivateNetwork => "switching to Cloudflare WARP".into(),
                },
            );
        }
        if let Ok(c) = Config::load(&name) {
            let fallback = c.distro_title();
            let os = ops::guest_info(&name).map(|g| g.os).filter(|o| !o.is_empty()).unwrap_or_else(|| fallback.into());
            let session = match (c.distro.as_str(), c.desktop.as_str()) {
                ("debian", _) => "KWin Wayland",
                ("omarchy", _) => "Hyprland",
                (_, "gnome") => "GNOME",
                _ => "KDE Plasma",
            };
            parts.push(format!("{os} · {session}"));
        }
        let free = ops::host_free_bytes();
        if free < (6 << 30) {
            // A full Mac disk makes the VM's writes fail; say so before it happens.
            parts.push(format!("⚠ only {:.1} GB free on the Mac", free as f64 / (1u64 << 30) as f64));
        }
        iv.header_state.get().unwrap().setStringValue(&ns(&parts.join("  ·  ")));
        let busy = preparing.is_some();
        let primary = iv.primary.get().unwrap();
        let suspended = !up && crate::suspend_file_exists(&name);
        primary.setTitle(&ns(if up { "Open" } else if suspended { "Resume" } else { "Start" }));
        primary.setEnabled(!busy && !iv.pending.borrow().contains_key(&name));
        iv.stop.get().unwrap().setEnabled(up);
        let more = iv.more.get().unwrap();
        // Items: 0 title, 1 Suspend, 2 Restart, 3 Force stop, 4 Clone, 5 Terminal, 6 Finder, 7 Delete
        more.setAutoenablesItems(false);
        let enable = |i: isize, on: bool| {
            if let Some(it) = more.itemAtIndex(i) {
                it.setEnabled(on);
            }
        };
        let running = self.ivars().running.borrow().get(&name).map(|w| w.raw_state() == VZVirtualMachineState::Running).unwrap_or(false);
        enable(1, running);
        enable(2, up);
        enable(3, up);
        enable(4, !up && !busy);
        enable(5, up);
        enable(6, !busy);
        enable(7, !up && !busy);
    }

    // ------------------------------------------------------------------ panes

    fn relayout_if_width_changed(&self) {
        let Some(scroll) = self.ivars().pane_scroll.get() else { return };
        let w = scroll.contentSize().width;
        let built = self.ivars().pane.borrow().width;
        if (w - built).abs() > 1.0 && self.ivars().tab.get() != 6 {
            self.build_pane();
        }
    }

    fn fit_pane(&self) {
        let (Some(scroll), Some(pane)) = (self.ivars().pane_scroll.get(), self.ivars().pane_view.get()) else { return };
        let visible = scroll.contentSize();
        let h = self.ivars().pane.borrow().content_height.max(visible.height);
        pane.setFrame(rect(0.0, 0.0, visible.width, h));
        if let Some(t) = &self.ivars().pane.borrow().text {
            if let Some(sv) = t.enclosingScrollView() {
                let f = sv.frame();
                sv.setFrame(rect(f.origin.x, f.origin.y, visible.width - 2.0 * Form::X, (visible.height - f.origin.y - 20.0).max(200.0)));
            }
        }
    }

    fn build_pane(&self) {
        let mtm = self.mtm();
        let pane_view = self.ivars().pane_view.get().unwrap();
        // What the person was doing in the private-network form: the pane is rebuilt when the
        // VM's ports change, and that must not undo a half-filled form or steal the cursor.
        let keep = {
            let p = self.ivars().pane.borrow();
            let focused = |k: &str| {
                p.fields.get(k).and_then(|f| f.currentEditor()).map(|ed| ed.selectedRange())
            };
            (self.ivars().tab.get() == 3).then(|| {
                (
                    p.vm.clone(),
                    p.popups.get("overlay").map(|x| x.indexOfSelectedItem()),
                    ["ov_url", "ov_key"].map(|k| (k, p.fields.get(k).map(|f| f.stringValue().to_string()), focused(k))),
                )
            })
        };
        for v in pane_view.subviews().to_vec() {
            v.removeFromSuperview();
        }
        *self.ivars().pane.borrow_mut() = Pane::default();
        let Some(cfg) = self.sel_cfg() else {
            if let Some(name) = self.sel() {
                let l = label(&format!("{name} is being created: {}", self.row_subtitle(&name)), 13.0, false, true, mtm);
                l.setFrame(rect(28.0, 24.0, 600.0, 18.0));
                pane_view.addSubview(&l);
            }
            return;
        };
        let width = self.ivars().pane_scroll.get().unwrap().contentSize().width;
        let tab = self.ivars().tab.get();
        let mut f = Form { m: self, view: pane_view.clone(), y: 8.0, width, compact: tab == 0, mtm };
        let mut pane = Pane::default();
        match tab {
            0 => self.pane_overview(&mut f, &mut pane, &cfg),
            1 => self.pane_hardware(&mut f, &mut pane, &cfg),
            2 => self.pane_storage(&mut f, &mut pane, &cfg),
            3 => self.pane_network(&mut f, &mut pane, &cfg),
            4 => self.pane_sharing(&mut f, &mut pane, &cfg),
            5 => self.pane_snapshots(&mut f, &mut pane, &cfg),
            _ => self.pane_logs(&mut f, &mut pane, &cfg),
        }
        pane.signature = self.pane_signature(&cfg);
        let height = f.done();
        pane_view.setFrame(rect(0.0, 0.0, width, height));
        pane.vm = cfg.name.clone();
        pane.width = width;
        pane.content_height = height;
        *self.ivars().pane.borrow_mut() = pane;
        if let Some((vm, pop, fields)) = keep.filter(|k| k.0 == cfg.name && self.ivars().tab.get() == 3) {
            let _ = vm;
            let p = self.ivars().pane.borrow();
            if let (Some(x), Some(i)) = (p.popups.get("overlay"), pop) {
                x.selectItemAtIndex(i);
            }
            for (k, text, sel) in fields {
                let Some(f) = p.fields.get(k) else { continue };
                if let Some(t) = text {
                    f.setStringValue(&ns(&t));
                }
                if let Some(r) = sel {
                    self.window().makeFirstResponder(Some(f));
                    if let Some(ed) = f.currentEditor() {
                        ed.setSelectedRange(r);
                    }
                }
            }
            drop(p);
            self.overlay_form_changed();
        }
        self.fit_pane();
        self.refresh_pane();
        if self.ivars().tab.get() == 6 {
            self.fill_logs();
        }
    }

    /// What, when it changes, means the current pane must be laid out again.
    fn pane_signature(&self, cfg: &Config) -> String {
        let up = self.is_up(&cfg.name);
        match self.ivars().tab.get() {
            3 => format!(
                "{up}{:?}",
                ops::guest_info(&cfg.name).map(|g| g.ports.iter().map(|p| p.0).collect::<Vec<_>>())
            ),
            4 => format!("{up}{}", cfg.shares.iter().map(|s| format!("{}{}{}", s.name, s.read_only, s.path.display())).collect::<String>()),
            5 => format!("{up}{}", ops::list_snapshots(cfg).iter().map(|s| s.id.clone()).collect::<String>()),
            0 => format!(
                "{up}{:?}",
                crate::firstboot::state(&cfg.name).filter(|_| up).map(|s| matches!(s, crate::firstboot::State::Failed { .. }))
            ),
            _ => format!("{up}"),
        }
    }

    fn pane_overview(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        let up = self.is_up(&cfg.name);
        f.section("Machine");
        p.labels.insert("os", f.text("System", ""));
        p.labels.insert("uptime", f.text("Up for", ""));
        if up && crate::firstboot::state(&cfg.name).is_some() {
            // The first start installs the desktop (cloud-init): how far it is.
            let failed = matches!(crate::firstboot::state(&cfg.name), Some(crate::firstboot::State::Failed { .. }));
            let y = f.y;
            let (b, c) = f.meter("First setup");
            if failed {
                // No bar for a failed install: the message, and a way to try again.
                b.setHidden(true);
                c.setFrame(rect(Form::X + LABEL_W, y + 2.0, 240.0, 16.0));
                c.setTextColor(Some(&NSColor::systemRedColor()));
                let retry = make_button("Retry install", sel!(retryInstall:), self, f.mtm);
                retry.setFrame(rect(Form::X + LABEL_W + 246.0, y - 4.0, 120.0, 26.0));
                f.view.addSubview(&retry);
                f.y += 4.0;
            }
            p.bars.insert("setup", b);
            p.labels.insert("setup", c);
            let last = f.text("Last output", "");
            last.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(11.0, unsafe { objc2_app_kit::NSFontWeightRegular })));
            last.setTextColor(Some(&NSColor::secondaryLabelColor()));
            if let Some(cell) = last.cell() {
                cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            }
            p.labels.insert("setup_last", last);
        }
        if cfg.distro == "omarchy" {
            f.text("Sign-in", "deskvm (automatic)");
            f.text("Desktop", "Hyprland · Desktop pilot");
        } else {
            f.text("Sign-in", &format!("{} (password: linux)", cfg.ssh_user));
        }
        if cfg.distro == "debian" {
            let y = f.y;
            let status = f.text("Desktop", "");
            let button = make_button("Install KDE Plasma", sel!(installPlasma:), self, f.mtm);
            let width = button.fittingSize().width + 8.0;
            let x = f.width - Form::X - width;
            let value_x = Form::X + LABEL_W;
            status.setFrame(rect(value_x, y + 2.0, x - value_x - 12.0, 16.0));
            button.setFrame(rect(x, y - 2.0, width, 28.0));
            button.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&button);
            p.labels.insert("plasma", status);
            p.buttons.insert("install_plasma", button);
            f.y = y + 26.0;
        }
        f.section("Usage");
        let (b, c) = f.meter("CPU");
        p.bars.insert("cpu", b);
        p.labels.insert("cpu", c);
        let (b, c) = f.meter("Memory");
        p.bars.insert("mem", b);
        p.labels.insert("mem", c);
        let (b, c) = f.meter("Disk (in the VM)");
        p.bars.insert("disk", b);
        p.labels.insert("disk", c);
        p.labels.insert("host", f.text("On your Mac", ""));
        f.section("Connect");
        let access = if cfg.ssh_port > 0 { format!("127.0.0.1 port {}", cfg.ssh_port) } else { cfg.ip.clone() };
        f.text("SSH", &access);
        if !cfg.overlay.is_empty() {
            p.labels.insert("overlay", f.text(OVERLAYS.iter().find(|(k, _)| *k == cfg.overlay).map(|(_, t)| t.split(" (").next().unwrap_or("")).unwrap_or("Private"), ""));
        }
        f.key("Command");
        let ssh_command = ops::ssh_command_line(cfg);
        let cmd = label(&ssh_command, 12.0, false, false, f.mtm);
        cmd.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(12.0, unsafe { objc2_app_kit::NSFontWeightRegular })));
        cmd.setSelectable(true);
        cmd.setToolTip(Some(&ns(&ssh_command)));
        if let Some(cell) = cmd.cell() {
            cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle);
        }
        let cmd_width = (f.width - 2.0 * Form::X - LABEL_W - 132.0).max(160.0);
        cmd.setFrame(rect(Form::X + LABEL_W, f.y + 2.0, cmd_width, 16.0));
        f.view.addSubview(&cmd);
        let copy = make_button("Copy", sel!(copySSH:), self, f.mtm);
        copy.setFrame(rect(Form::X + LABEL_W + cmd_width + 6.0, f.y - 4.0, 70.0, 28.0));
        f.view.addSubview(&copy);
        let note = label("", 11.0, false, true, f.mtm);
        note.setFrame(rect(Form::X + LABEL_W + cmd_width + 82.0, f.y + 3.0, 50.0, 16.0));
        f.view.addSubview(&note);
        p.labels.insert("ssh_note", note);
        f.y += 30.0;
        let b = f.buttons(
            Form::X + LABEL_W,
            &[
                ("Open window", sel!(primaryAction:), 0),
                ("Open in Terminal", sel!(terminalAction:), 0),
                ("Show in Finder", sel!(finderAction:), 0),
            ],
        );
        b[0].setTitle(&ns(if up { "Open window" } else { "Start" }));
        b[1].setEnabled(up);
    }

    fn pane_hardware(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        // Rows fit the pane's width (the window's minimum size is 920 points).
        let avail = (f.width - LABEL_W - 2.0 * Form::X).max(300.0);
        let slider_w = (avail - 130.0).min(280.0);
        let max_cpus = unsafe { VZVirtualMachineConfiguration::maximumAllowedCPUCount() } as f64;
        let max_mem = (unsafe { VZVirtualMachineConfiguration::maximumAllowedMemorySize() } >> 30) as f64;
        let host_cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8) as f64;
        let host_mem = (run(Command::new("sysctl").args(["-n", "hw.memsize"])).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(16 << 30) >> 30) as f64;
        f.section("Processor and memory");
        for (key, title, value, min, max, host) in [
            ("cpus", "CPUs", cfg.cpus as f64, 1.0, max_cpus.min(host_cpus), host_cpus),
            ("mem", "Memory", cfg.memory_gib as f64, 2.0, max_mem.min(host_mem), host_mem),
        ] {
            f.key(title);
            let s = unsafe {
                NSSlider::sliderWithValue_minValue_maxValue_target_action(value, min, max, Some(self), Some(sel!(sliderMoved:)), f.mtm)
            };
            s.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, slider_w, 24.0));
            let steps = (max - min) as isize + 1;
            if steps <= 64 {
                s.setNumberOfTickMarks(steps);
                s.setAllowsTickMarkValuesOnly(true);
            }
            f.view.addSubview(&s);
            let v = label("", 12.0, false, false, f.mtm);
            v.setFrame(rect(Form::X + LABEL_W + slider_w + 12.0, f.y + 2.0, avail - slider_w - 12.0, 16.0));
            f.view.addSubview(&v);
            p.sliders.insert(key, s);
            p.labels.insert(key, v);
            f.y += 22.0;
            let hint = label(
                &if key == "cpus" { format!("Your Mac has {host} cores") } else { format!("Your Mac has {host} GB") },
                11.0,
                false,
                true,
                f.mtm,
            );
            hint.setFrame(rect(Form::X + LABEL_W, f.y, avail, 14.0));
            f.view.addSubview(&hint);
            f.y += 28.0;
        }
        f.section("Display");
        f.text("Size", "Follows the window. Drag the VM window, or use full screen (⌃⌘F).");
        f.key("Quality");
        for (key, title, hint, scale) in [
            ("sharp", "Sharp", "Retina pixels. Crisp text; the VM draws 4× the pixels (on the CPU, unless it draws with the Mac GPU).", 2u8),
            ("fast", "Fast", "One pixel per point. Smoother and lighter on the CPU; text is softer on a Retina screen.", 1u8),
        ] {
            let r = unsafe { NSButton::radioButtonWithTitle_target_action(&ns(title), Some(self), Some(sel!(sliderMoved:)), f.mtm) };
            r.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, 90.0, 20.0));
            r.setState(if cfg.display_scale == scale { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            f.view.addSubview(&r);
            let h = label(hint, 11.0, false, true, f.mtm);
            h.setFrame(rect(Form::X + LABEL_W + 92.0, f.y + 1.0, avail - 92.0, 14.0));
            f.view.addSubview(&h);
            p.buttons.insert(key, r);
            f.y += 24.0;
        }
        if gpu_available(&cfg).is_ok() || cfg.gpu == "virgl" {
            f.key("Graphics");
            let check = unsafe {
                NSButton::checkboxWithTitle_target_action(&ns("Draw with the Mac GPU"), Some(self), Some(sel!(toggleMacGpu:)), f.mtm)
            };
            check.setState(if cfg.gpu == "virgl" { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            check.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, avail, 20.0));
            f.view.addSubview(&check);
            f.y += 22.0;
            let h = label(
                "OpenGL and the KDE desktop run on the Mac's graphics chip (VirGL) instead of the CPU. Change it while the VM is shut down. A VM with it shuts down instead of suspending.",
                11.0, false, true, f.mtm,
            );
            h.setFrame(rect(Form::X + LABEL_W, f.y, avail, 28.0));
            f.view.addSubview(&h);
            f.y += 32.0;
        }
        f.y += 10.0;
        f.y += 8.0;
        let b = f.buttons(Form::X + LABEL_W, &[("Save", sel!(applyHardware:), 0)]);
        let status = label("", 12.0, false, true, f.mtm);
        status.setFrame(rect(Form::X + LABEL_W + 100.0, f.y - 30.0, avail - 100.0, 16.0));
        f.view.addSubview(&status);
        p.buttons.insert("save", b[0].clone());
        p.labels.insert("hw_status", status);
        f.note("Changes take effect the next time the VM starts. Use ⋯ → Restart to apply them now.");
        f.section("Audio");
        if cfg.distro == "omarchy" {
            f.text("Output", "Mac audio via the virtual sound device");
            return;
        }
        let check = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &ns("Play Linux audio through Mac Speakers"), Some(self), Some(sel!(toggleMacAudio:)), f.mtm,
            )
        };
        check.setState(if cfg.mac_audio { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
        check.setFrame(rect(Form::X, f.y, f.width - 2.0 * Form::X, 20.0));
        f.view.addSubview(&check);
        f.y += 26.0;
        f.note("Switches the Linux sound output while the VM is running.");
    }

    /// `gpu=virgl` on or off. It changes the VM's devices, so it applies at the next start.
    fn set_mac_gpu(&self, mut cfg: Config, enabled: bool) -> Result<String, String> {
        if enabled {
            gpu_available(&cfg)?;
        }
        let want = if enabled { "virgl" } else { "" };
        if cfg.gpu == want {
            return Ok(format!("Mac GPU already {}", if enabled { "on" } else { "off" }));
        }
        // The running VM keeps its devices; one suspended before its next start could not resume.
        if self.is_up(&cfg.name) {
            return Err("Shut the VM down first, then change the Mac GPU.".into());
        }
        if crate::suspend_file(&cfg).exists() {
            return Err("The VM is suspended. Start it and shut it down first: a saved VM resumes only with the same devices.".into());
        }
        cfg.gpu = want.into();
        cfg.save().map_err(|err| err.to_string())?;
        Ok(format!("Mac GPU {}: takes effect when the VM starts", if enabled { "on" } else { "off" }))
    }

    fn set_mac_audio(&self, mut cfg: Config, enabled: bool) -> Result<(), String> {
        if cfg.distro == "omarchy" {
            return Err("Omarchy uses its virtual sound device for Mac audio.".into());
        }
        cfg.mac_audio = enabled;
        cfg.save().map_err(|err| err.to_string())?;
        if enabled && self.is_up(&cfg.name) {
            audio::ensure(&cfg);
        } else {
            audio::stop(&cfg.name);
        }
        Ok(())
    }

    fn hardware_changed(&self) {
        let p = self.ivars().pane.borrow();
        let Some(cfg) = self.sel_cfg() else { return };
        let cpus = p.sliders.get("cpus").map(|s| s.doubleValue().round() as usize).unwrap_or(cfg.cpus);
        let mem = p.sliders.get("mem").map(|s| s.doubleValue().round() as u64).unwrap_or(cfg.memory_gib);
        if let Some(l) = p.labels.get("cpus") {
            l.setStringValue(&ns(&format!("{cpus} CPU{}", if cpus == 1 { "" } else { "s" })));
        }
        if let Some(l) = p.labels.get("mem") {
            l.setStringValue(&ns(&format!("{mem} GB")));
        }
        let scale = if p.buttons.get("fast").map(|b| b.state() == objc2_app_kit::NSControlStateValueOn).unwrap_or(false) { 1 } else { 2 };
        let dirty = cpus != cfg.cpus || mem != cfg.memory_gib || scale != cfg.display_scale;
        if let Some(l) = p.labels.get("hw_status") {
            if dirty {
                l.setStringValue(&ns("Not saved yet"));
            }
        }
    }

    fn save_hardware(&self) {
        let Some(mut cfg) = self.sel_cfg() else { return };
        let (cpus, mem, scale) = {
            let p = self.ivars().pane.borrow();
            (
                p.sliders.get("cpus").map(|s| s.doubleValue().round() as usize).unwrap_or(cfg.cpus),
                p.sliders.get("mem").map(|s| s.doubleValue().round() as u64).unwrap_or(cfg.memory_gib),
                if p.buttons.get("fast").map(|b| b.state() == objc2_app_kit::NSControlStateValueOn).unwrap_or(false) { 1u8 } else { 2u8 },
            )
        };
        if let Err(e) = machine_tools::save_hardware(&mut cfg, cpus, mem, scale) {
            self.alert("Could not save hardware", &e);
            return;
        }
        let msg = if self.is_up(&cfg.name) { "Saved. Restart the VM to apply." } else { "Saved." };
        if let Some(l) = self.ivars().pane.borrow().labels.get("hw_status") {
            l.setStringValue(&ns(msg));
        }
        self.refresh_sidebar();
    }

    fn pane_storage(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        f.section("Disk");
        p.labels.insert("size", f.text("Size", &format!("{} GB", cfg.disk_gib)));
        let (b, c) = f.meter("Used in the VM");
        p.bars.insert("disk", b);
        p.labels.insert("disk", c);
        p.labels.insert("host", f.text("Space on your Mac", ""));
        p.labels.insert("free", f.text("Free on your Mac", ""));
        if !cfg.personal.as_ref().is_some_and(|t|t.is_vault()) {
            let rows=crate::workspace_storage::inventory();
            if let Some(row)=rows.iter().find(|m|m.vm==cfg.name) {
                f.section("Disk origin");
                let from=row.parent_vm.as_ref().map(|p|format!("VM · {p}")).unwrap_or_else(||row.origin.title());
                f.text("Created from",&from);
                if let Some(name)=&row.workspace {f.text("Workspace",name);}
                let button=make_button("Related VMs…",sel!(vmOrigins:),self,f.mtm);
                button.setIdentifier(Some(&ns(&cfg.name)));
                button.setFrame(rect(Form::X+LABEL_W,f.y-3.,159.,28.));
                f.view.addSubview(&button);
                f.y+=33.;
                f.note("Private bytes belong to this disk alone. Allocated space includes shared blocks. Do not add it across VMs.");
            }
        }
        f.section("Grow the disk");
        f.key("New size");
        let field = NSTextField::textFieldWithString(&ns(&(cfg.disk_gib + 20).to_string()), f.mtm);
        field.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, 70.0, 22.0));
        f.view.addSubview(&field);
        let gb = label("GB", 12.0, false, true, f.mtm);
        gb.setFrame(rect(Form::X + LABEL_W + 76.0, f.y + 1.0, 30.0, 16.0));
        f.view.addSubview(&gb);
        let b = make_button("Grow", sel!(growDisk:), self, f.mtm);
        b.setFrame(rect(Form::X + LABEL_W + 110.0, f.y - 5.0, 80.0, 28.0));
        f.view.addSubview(&b);
        p.fields.insert("grow", field);
        f.y += 36.0;
        f.note(
            "Disks only grow. New writes can use more space on your Mac. \
             The VM grows its partition and filesystem by itself when it starts. If it is running, deskvm shuts it \
             down, grows the disk and starts it again.",
        );
    }

    fn grow_disk(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let Some(gib) = self
            .ivars()
            .pane
            .borrow()
            .fields
            .get("grow")
            .and_then(|f| f.stringValue().to_string().trim().parse::<u64>().ok())
        else {
            self.alert("Invalid size", "Type the new size in GB, for example 80.");
            return;
        };
        if gib <= cfg.disk_gib {
            self.alert("Disks only grow", &format!("It is {} GB now. Type a bigger number.", cfg.disk_gib));
            return;
        }
        if self.is_up(&cfg.name) {
            if !self.confirm(
                &format!("Grow {} to {gib} GB?", cfg.name),
                "deskvm shuts the VM down, grows the disk and starts it again. Save your work in the VM first.",
                "Shut down and grow",
                false,
            ) {
                return;
            }
        }
        if let Err(e) = self.after_shutdown(&cfg.name, Pending::Grow(gib)) {
            self.alert("Could not grow the disk", &e);
        }
    }

    fn pane_network(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        let up = self.is_up(&cfg.name);
        f.section("Connection");
        if cfg.network == "user" {
            f.text("Internet", "DeskVM user-mode network");
            f.text("VM address", &cfg.ip);
            f.text("SSH", &format!("127.0.0.1 port {}", cfg.ssh_port));
        } else {
            f.text("Internet", "macOS shared network (NAT)");
            f.text("VM address", &cfg.ip);
        }
        self.pane_private_network(f, p, cfg);
        f.section("Ports");
        let check = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &ns("Make the VM's servers reachable on this Mac at localhost, on the same port"),
                Some(self),
                Some(sel!(toggleForward:)),
                f.mtm,
            )
        };
        check.setState(if cfg.autoforward { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
        check.setFrame(rect(Form::X, f.y, f.width - 2.0 * Form::X, 20.0));
        check.setEnabled(cfg.network == "user");
        f.view.addSubview(&check);
        f.y += 32.0;
        if !up {
            f.note("Start the VM to see which ports its programs listen on.");
            return;
        }
        let info = ops::guest_info(&cfg.name);
        let fw = ops::forwards(&cfg.name);
        match info {
            None => {
                f.note("Reading the VM…");
            }
            Some(g) if g.ports.is_empty() => {
                f.note("No program in the VM is listening for connections from outside. Start a server bound to 0.0.0.0 and it appears here.");
            }
            Some(g) => {
                for (port, proc_name) in g.ports {
                    f.key(&format!("Port {port}"));
                    let state = match fw.get(&port) {
                        Some(Forward::Active) => format!("localhost:{port}  ·  {proc_name}"),
                        Some(Forward::HostBusy) => format!("Not forwarded: port {port} is busy on your Mac  ·  {proc_name}"),
                        Some(Forward::Failed(e)) => format!("Not forwarded: {e}"),
                        None if cfg.autoforward => format!("Forwarding…  ·  {proc_name}"),
                        None => format!("Not forwarded  ·  {proc_name}"),
                    };
                    let l = label(&state, 12.0, false, false, f.mtm);
                    l.setFrame(rect(Form::X + LABEL_W, f.y + 2.0, f.width - LABEL_W - 180.0, 16.0));
                    f.view.addSubview(&l);
                    let open = make_button("Open", sel!(openPort:), self, f.mtm);
                    open.setTag(port as isize);
                    open.setFrame(rect(f.width - Form::X - 76.0, f.y - 4.0, 76.0, 26.0));
                    open.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                    open.setEnabled(fw.get(&port) == Some(&Forward::Active));
                    f.view.addSubview(&open);
                    f.y += 30.0;
                }
            }
        }
        let _ = p;
        self.pane_certs(f);
        self.pane_oauth(f);
    }

    /// OAuth accounts connected once on this Mac; each VM's Accounts setting picks which it may use.
    fn pane_oauth(&self, f: &mut Form) {
        f.section("OAuth accounts (all VMs)");
        for (i, p) in crate::oauth::providers().iter().enumerate() {
            let (state, detail) = crate::oauth::status_line(p);
            let t = label(&p.title, 12.0, true, false, f.mtm);
            t.setFrame(rect(Form::X, f.y + 2.0, 150.0, 16.0));
            f.view.addSubview(&t);
            let d = label(&if detail.is_empty() { state.clone() } else { format!("{state} · {detail}") }, 12.0, false, true, f.mtm);
            d.setFrame(rect(Form::X + 150.0, f.y + 2.0, (f.width - 2.0 * Form::X - 150.0 - 200.0).max(80.0), 16.0));
            d.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            f.view.addSubview(&d);
            let setup = make_button("Set up…", sel!(oauthSetup:), self, f.mtm);
            setup.setTag(i as isize);
            setup.setFrame(rect(f.width - Form::X - 196.0, f.y - 4.0, 92.0, 26.0));
            setup.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&setup);
            let has_token = crate::oauth::connected(&p.id).is_some();
            let b = make_button(if has_token { "Disconnect" } else { "Connect" }, sel!(oauthConnect:), self, f.mtm);
            b.setTag(i as isize);
            b.setEnabled(has_token || state == "not connected");
            b.setFrame(rect(f.width - Form::X - 100.0, f.y - 4.0, 100.0, 26.0));
            b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&b);
            f.y += 30.0;
        }
        f.buttons(Form::X, &[("Add provider…", sel!(oauthAdd:), 0)]);
        f.note(&format!(
            "Register an OAuth app with the provider (redirect URI {}) and enter its client ID under Set up…. \
             Tokens stay in this Mac's Keychain: a VM gets a placeholder, and DeskVM puts the token into the VM's \
             requests to the provider's API hosts. Each VM's Sharing → Accounts chooses what it may use.",
            crate::oauth::redirect_uri()
        ));
    }

    /// A dialog of labelled fields; the values in order, or None when cancelled.
    fn fields_dialog(&self, title: &str, info: &str, fields: &[(&str, String, bool)]) -> Option<Vec<String>> {
        let mtm = self.mtm();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&ns(title));
        alert.setInformativeText(&ns(info));
        let h = fields.len() as f64 * 30.0;
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 440.0, h));
        let mut inputs = Vec::new();
        for (i, (name, value, secure)) in fields.iter().enumerate() {
            let y = h - (i as f64 + 1.0) * 30.0 + 4.0;
            let l = label(name, 12.0, false, true, mtm);
            l.setFrame(rect(0.0, y + 3.0, 120.0, 16.0));
            view.addSubview(&l);
            let field: Retained<NSTextField> = if *secure {
                Retained::into_super(objc2_app_kit::NSSecureTextField::new(mtm))
            } else {
                NSTextField::new(mtm)
            };
            field.setFrame(rect(124.0, y, 316.0, 22.0));
            field.setStringValue(&ns(value));
            view.addSubview(&field);
            inputs.push(field);
        }
        alert.setAccessoryView(Some(&view));
        alert.addButtonWithTitle(&ns("Save"));
        alert.addButtonWithTitle(&ns("Cancel"));
        if alert.runModal() != 1000 {
            return None;
        }
        Some(inputs.iter().map(|f| f.stringValue().to_string().trim().to_string()).collect())
    }

    fn oauth_setup(&self, p: &crate::oauth::Provider) {
        let secret_note = if crate::oauth::has_secret(&p.id) { "Client secret: stored in the Keychain; leave it empty to keep it, type a single dash to remove it." } else { "Client secret: only if the provider needs one for this app." };
        let mut fields = vec![("Client ID", p.client_id.clone(), false), ("Client secret", String::new(), true), ("Scopes", p.scopes.clone(), false)];
        if !p.preset {
            fields.extend([
                ("Authorize URL", p.authorize_url.clone(), false),
                ("Token URL", p.token_url.clone(), false),
                ("Device URL", p.device_url.clone(), false),
                ("API hosts", p.api_hosts.join(", "), false),
                ("Variables", p.env.join(", "), false),
            ]);
        }
        let info = format!("Your OAuth app's redirect URI: {}\n{secret_note}", crate::oauth::redirect_uri());
        let Some(v) = self.fields_dialog(&format!("Set up {}", p.title), &info, &fields) else { return };
        let mut result = crate::oauth::set_field(&p.id, "client-id", &v[0]).and_then(|_| crate::oauth::set_field(&p.id, "scopes", &v[2]));
        if result.is_ok() && !v[1].is_empty() {
            result = crate::oauth::set_secret(&p.id, if v[1] == "-" { "" } else { &v[1] });
        }
        if result.is_ok() && !p.preset {
            for (key, value) in [("authorize-url", &v[3]), ("token-url", &v[4]), ("device-url", &v[5]), ("hosts", &v[6]), ("env", &v[7])] {
                result = crate::oauth::set_field(&p.id, key, value);
                if result.is_err() {
                    break;
                }
            }
        }
        if let Err(e) = result {
            self.alert(&format!("Could not set up {}", p.title), &e);
        }
        crate::oauth::changed();
        self.build_pane();
    }

    fn oauth_progress(&self, message: &str) {
        // The code flow needs nothing more than the browser; the device flow needs its code read.
        if message.starts_with("Enter the code") {
            self.alert("Connect the account", message);
        }
    }

    fn oauth_done(&self, title: &str, result: Result<(), String>) {
        crate::oauth::changed();
        self.build_pane();
        if let Err(e) = result {
            self.alert(&format!("Could not connect {title}"), &e);
        }
    }

    /// CA certificates trusted by every VM (system store and Firefox).
    fn pane_certs(&self, f: &mut Form) {
        f.section("Trusted certificates (all VMs)");
        let certs = certs::list();
        if certs.is_empty() {
            f.note(
                "None. Behind TLS inspection (Zscaler, a corporate proxy), add your organisation's root \
                 certificate (.crt, .pem or .cer) so HTTPS works in the VMs: system tools and Firefox.",
            );
        }
        for (i, c) in certs.iter().enumerate() {
            let t = label(if c.subject.is_empty() { &c.name } else { &c.subject }, 12.0, true, false, f.mtm);
            t.setFrame(rect(Form::X, f.y + 2.0, f.width - 2.0 * Form::X - 360.0, 16.0));
            t.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            f.view.addSubview(&t);
            let d = label(&format!("until {}", c.expires), 12.0, false, true, f.mtm);
            d.setFrame(rect(f.width - Form::X - 350.0, f.y + 2.0, 250.0, 16.0));
            d.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&d);
            let b = make_button("Remove", sel!(removeCert:), self, f.mtm);
            b.setTag(i as isize);
            b.setFrame(rect(f.width - Form::X - 86.0, f.y - 4.0, 86.0, 26.0));
            b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&b);
            f.y += 32.0;
        }
        f.buttons(Form::X, &[("Add certificate…", sel!(addCert:), 0)]);
        if !certs.is_empty() {
            f.note("Installed in every VM: running ones within seconds, the others when they start.");
        }
    }

    fn add_cert_dialog(&self) {
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setMessage(Some(&ns("Choose a CA certificate (.crt, .pem or .cer) to trust in every VM")));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        match certs::add(&path) {
            Ok(_) => {
                certs::changed();
                self.build_pane();
            }
            Err(e) => self.alert("Could not add the certificate", &e),
        }
    }

    /// Cloudflare WARP, Tailscale or WireGuard for this VM, run by deskvm-net on the Mac: nothing to
    /// install in the guest.
    fn pane_private_network(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        f.section("Private network");
        if net_helper_path().is_none() {
            f.note("Private networks require a DeskVM build that includes deskvm-net.");
            return;
        }
        if cfg.network != "user" {
            if suspend_file(cfg).exists() && !self.is_up(&cfg.name) {
                f.note("Resume the VM before switching its network.");
            } else {
                f.note("Enable Cloudflare WARP to switch this VM to DeskVM networking and keep its guest address.");
                let title = if self.is_up(&cfg.name) { "Enable Cloudflare WARP…" } else { "Enable Cloudflare WARP" };
                f.buttons(Form::X, &[(title, sel!(enablePrivateNetwork:), 0)]);
            }
            return;
        }
        f.key("Join");
        // Fields shrink in narrow windows; the Turn off button sits right of the menu.
        let avail = (f.width - LABEL_W - 2.0 * Form::X).max(220.0);
        let fw = (avail - 108.0).min(300.0).max(160.0);
        let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(f.mtm), rect(Form::X + LABEL_W, f.y - 4.0, fw, 26.0), false);
        for (_, title) in OVERLAYS {
            pop.addItemWithTitle(&ns(title));
        }
        let idx = OVERLAYS.iter().position(|(k, _)| *k == cfg.overlay).unwrap_or(0);
        pop.selectItemAtIndex(idx as isize);
        unsafe {
            pop.setTarget(Some(self));
            pop.setAction(Some(sel!(overlayModeChanged:)));
        }
        f.view.addSubview(&pop);
        p.popups.insert("overlay", pop);
        let toggle = crate::make_button(if cfg.overlay_paused { "Turn on" } else { "Turn off" }, sel!(toggleOverlay:), self, f.mtm);
        toggle.setFrame(rect(Form::X + LABEL_W + fw + 8.0, f.y - 5.0, 100.0, 28.0));
        f.view.addSubview(&toggle);
        p.buttons.insert("ov_toggle", toggle);
        f.y += 32.0;

        f.key("Server");
        let shown = if cfg.overlay_url.is_empty() { overlay_default_url(&cfg.overlay) } else { cfg.overlay_url.as_str() };
        let url = NSTextField::textFieldWithString(&ns(shown), f.mtm);
        url.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, fw, 22.0));
        f.view.addSubview(&url);
        p.fields.insert("ov_url", url);
        let hint_w = (f.width - LABEL_W - 2.0 * Form::X).max(200.0);
        let hint = label("", 11.0, false, true, f.mtm);
        hint.setFrame(rect(Form::X + LABEL_W, f.y + 23.0, hint_w, 14.0));
        hint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        f.view.addSubview(&hint);
        p.labels.insert("ov_url_hint", hint);
        f.y += 44.0;

        f.key("Key");
        let key: Retained<NSTextField> = Retained::into_super(objc2_app_kit::NSSecureTextField::new(f.mtm));
        key.setFrame(rect(Form::X + LABEL_W, f.y - 2.0, fw, 22.0));
        f.view.addSubview(&key);
        p.fields.insert("ov_key", key);
        let khint = label("", 11.0, false, true, f.mtm);
        khint.setFrame(rect(Form::X + LABEL_W, f.y + 23.0, hint_w, 14.0));
        khint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        f.view.addSubview(&khint);
        p.labels.insert("ov_key_hint", khint);
        f.y += 44.0;

        let b = f.buttons(
            Form::X + LABEL_W,
            &[("Save", sel!(saveOverlay:), 0), ("WireGuard .conf…", sel!(importWireguard:), 0), ("Sign in…", sel!(overlaySignIn:), 0), ("Copy address", sel!(copyOverlayAddress:), 0)],
        );
        p.buttons.insert("ov_save", b[0].clone());
        p.buttons.insert("ov_conf", b[1].clone());
        p.buttons.insert("ov_signin", b[2].clone());
        p.buttons.insert("ov_copy", b[3].clone());
        p.labels.insert("ov_status", f.text("Status", ""));
        f.note("deskvm runs this on your Mac: nothing is installed in the VM. Join, Server and Key apply when the VM starts; Turn off/on works at once.");
        drop(b);
        // Fill hints and button states for the chosen mode.
        let _ = p;
    }

    fn overlay_form_changed(&self) {
        let p = self.ivars().pane.borrow();
        let Some(cfg) = self.sel_cfg() else { return };
        let mode = p.popups.get("overlay").map(|x| OVERLAYS[x.indexOfSelectedItem().max(0) as usize].0).unwrap_or("");
        let has_key = crate::overlay_key_file(&cfg).exists();
        let has_conf = crate::wireguard_conf_file(&cfg).exists();
        let (url_hint, key_hint) = match mode {
            "tailscale" => ("Tailscale's own server; or your Headscale URL", if has_key { "Saved. Leave empty to keep it." } else { "Auth key, optional: you can sign in instead" }),
            "warp" => (
                "Zero Trust team, e.g. acme; empty for WARP",
                if has_key { "Saved. Leave empty to keep it." } else { "Optional: WARP+ key, or team sign-in link" },
            ),
            "wireguard" => ("Not used: the .conf has the server", if has_conf { "Not used: .conf imported" } else { "Not used: import your provider's .conf" }),
            _ => ("", ""),
        };
        if let Some(l) = p.labels.get("ov_url_hint") {
            l.setStringValue(&ns(url_hint));
        }
        if let Some(l) = p.labels.get("ov_key_hint") {
            l.setStringValue(&ns(key_hint));
        }
        let on = |k: &str, v: bool| {
            if let Some(b) = p.buttons.get(k) {
                b.setEnabled(v);
            }
        };
        if let Some(f) = p.fields.get("ov_url") {
            f.setEnabled(matches!(mode, "tailscale" | "warp"));
        }
        if let Some(f) = p.fields.get("ov_key") {
            f.setEnabled(matches!(mode, "tailscale" | "warp"));
        }
        on("ov_conf", mode == "wireguard");
        if let Some(b) = p.buttons.get("ov_toggle") {
            // Only for the network that is saved; a new choice needs Save first.
            b.setEnabled(!cfg.overlay.is_empty() && mode == cfg.overlay);
            b.setTitle(&ns(if cfg.overlay_paused { "Turn on" } else { "Turn off" }));
        }
        // A stopped VM has no live network status (the last one can linger in the cache).
        let st = if self.is_up(&cfg.name) { ops::net_status(&cfg.name) } else { None };
        on("ov_signin", st.as_ref().map(|s| !s.auth_url.is_empty()).unwrap_or(false));
        on("ov_copy", st.as_ref().map(|s| s.state == "connected").unwrap_or(false));
        let text = match (&st, cfg.overlay.as_str()) {
            (_, "") => "Off".to_string(),
            _ if cfg.overlay_paused => "Turned off: the VM uses your Mac's own connection. Turn on to use it again.".to_string(),
            (None, _) if !self.is_up(&cfg.name) => "Connects when the VM starts".into(),
            (None, _) => "Starting…".into(),
            (Some(s), _) if s.mode != cfg.overlay => "Restart the VM to switch networks".into(),
            (Some(s), _) => {
                let mut parts = vec![match s.state.as_str() {
                    "connected" => "Connected".to_string(),
                    "needs-login" => "Needs sign-in".into(),
                    "error" => "Error".into(),
                    other => capitalize(other),
                }];
                if !s.name.is_empty() {
                    parts.push(s.name.clone());
                }
                if let Some(ip) = s.ips.first() {
                    parts.push(ip.clone()); // the IPv4 one; IPv6 makes the line too long
                }
                if s.peers > 0 {
                    parts.push(format!("{} peer{}", s.peers, if s.peers == 1 { "" } else { "s" }));
                }
                if !s.detail.is_empty() {
                    parts.push(s.detail.clone());
                }
                if !s.error.is_empty() {
                    parts.push(s.error.clone());
                }
                parts.join("  ·  ")
            }
        };
        if let Some(l) = p.labels.get("ov_status") {
            l.setStringValue(&ns(&text));
        }
    }

    /// Keep a NAT guest's network settings and put the host-side network on deskvm-net.
    fn enable_private_network(&self, name: &str) -> Result<(), String> {
        let mut cfg = Config::load(name)?;
        if net_helper_path().is_none() {
            return Err("Private networks require a DeskVM build that includes deskvm-net.".into());
        }
        if cfg.network == "user" {
            return Ok(());
        }
        if self.is_up(name) || self.ivars().pending.borrow().contains_key(name) || suspend_file(&cfg).exists() {
            return Err("Shut down the VM before enabling private networking.".into());
        }
        let valid_ip = cfg.ip.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| {
            let [a, b, c, host] = ip.octets();
            [a, b, c] == [192, 168, 64] && (2..254).contains(&host)
        });
        if cfg.network != "nat" || !valid_ip {
            return Err("This VM needs a static address on the macOS NAT subnet to switch networks.".into());
        }
        cfg.network = "user".into();
        cfg.ssh_port = next_free_ssh_port();
        if cfg.overlay.is_empty() {
            cfg.overlay = "warp".into();
        }
        cfg.save().map_err(|e| e.to_string())?;
        if self.sel().as_deref() == Some(name) {
            self.build_pane();
        }
        Ok(())
    }

    /// Turn the saved private network off or on. A running VM switches at once.
    fn toggle_overlay(&self) {
        let Some(mut cfg) = self.sel_cfg() else { return };
        if cfg.overlay.is_empty() {
            return;
        }
        let paused = !cfg.overlay_paused;
        if self.is_up(&cfg.name) {
            if let Err(e) = ops::set_net_paused(&cfg, paused) {
                self.alert("Could not switch the private network", &e);
                return;
            }
        }
        cfg.overlay_paused = paused;
        if let Err(e) = cfg.save() {
            self.alert("Could not save", &e.to_string());
            return;
        }
        self.overlay_form_changed();
    }

    fn save_overlay(&self) {
        let Some(mut cfg) = self.sel_cfg() else { return };
        let (mode, url, key) = {
            let p = self.ivars().pane.borrow();
            (
                p.popups.get("overlay").map(|x| OVERLAYS[x.indexOfSelectedItem().max(0) as usize].0).unwrap_or(""),
                p.fields.get("ov_url").map(|f| f.stringValue().to_string().trim().to_string()).unwrap_or_default(),
                p.fields.get("ov_key").map(|f| f.stringValue().to_string().trim().to_string()).unwrap_or_default(),
            )
        };
        if mode == "wireguard" && !crate::wireguard_conf_file(&cfg).exists() {
            self.alert("Import a WireGuard .conf first", "Download a WireGuard configuration from your VPN provider (Surfshark: Manual setup → WireGuard), then choose it with “WireGuard .conf…”.");
            return;
        }
        if let Err(e) = set_overlay(&mut cfg, mode, &url, if key.is_empty() { None } else { Some(&key) }) {
            self.alert("Could not save", &e);
            return;
        }
        let msg = if self.is_up(&cfg.name) { "Saved. Restart the VM (⋯ → Restart) to connect." } else { "Saved. It connects when the VM starts." };
        self.build_pane();
        self.alert("Private network", msg);
    }

    fn import_wireguard(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setMessage(Some(&ns("Choose your provider's WireGuard configuration (.conf)")));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        match import_wireguard_conf(&cfg, &path) {
            Ok(()) => {
                self.overlay_form_changed();
                self.alert("WireGuard configuration imported", "Choose WireGuard under Join and press Save.");
            }
            Err(e) => self.alert("Not a WireGuard configuration", &e),
        }
    }

    fn pane_sharing(&self, f: &mut Form, _p: &mut Pane, cfg: &Config) {
        self.pane_integrations(f, cfg);
        f.section("Mac folders in the VM");
        if cfg.personal.is_some() {
            f.note("This workspace keeps downloads in Linux. Mac folders are off.");
            return;
        }
        if cfg.shares.is_empty() {
            f.note("No folders shared yet. Shared folders appear in the VM under /mnt/mac.");
        }
        for (i, s) in cfg.shares.iter().enumerate() {
            let missing = !s.path.is_dir();
            let t = label(&format!("/mnt/mac/{}", s.name), 12.0, true, false, f.mtm);
            t.setFrame(rect(Form::X, f.y + 2.0, LABEL_W + 60.0, 16.0));
            f.view.addSubview(&t);
            let path = label(
                &format!("{}{}", s.path.display(), if missing { "  (missing)" } else { "" }),
                12.0,
                false,
                true,
                f.mtm,
            );
            path.setFrame(rect(Form::X + LABEL_W + 66.0, f.y + 2.0, f.width - LABEL_W - 420.0, 16.0));
            path.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            f.view.addSubview(&path);
            let ro = unsafe {
                NSButton::checkboxWithTitle_target_action(&ns("Read-only"), Some(self), Some(sel!(toggleShareRO:)), f.mtm)
            };
            ro.setState(if s.read_only { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            ro.setTag(i as isize);
            ro.setFrame(rect(f.width - Form::X - 270.0, f.y, 96.0, 20.0));
            ro.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&ro);
            for (title, action, x, w) in [("Show", sel!(revealShare:), 168.0, 76.0), ("Remove", sel!(removeShare:), 86.0, 86.0)] {
                let b = make_button(title, action, self, f.mtm);
                b.setTag(i as isize);
                b.setFrame(rect(f.width - Form::X - x, f.y - 4.0, w, 26.0));
                b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                f.view.addSubview(&b);
            }
            f.y += 32.0;
        }
        f.buttons(Form::X, &[("Add folder…", sel!(addShare:), 0)]);
        f.note("Changes reach a running VM right away. Files are shared live, both ways (unless read-only).");
        f.section("Also shared");
        f.text("Rosetta", "Intel (x86-64) Linux programs run in the VM through Rosetta");
    }

    /// What this VM may share, owner-approved grants and refused destinations.
    fn pane_integrations(&self, f: &mut Form, cfg: &Config) {
        use crate::integrations::Flow;
        let eff = crate::integrations::effective(cfg);
        let personal = cfg.personal.is_some();
        f.section("What this VM may share");
        let flows = [Flow::Both, Flow::ToVm, Flow::FromVm, Flow::Off];
        for (tag, title, value) in [(0, "Clipboard", eff.clipboard), (1, "File drag", eff.file_drag)] {
            f.key(title);
            let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(f.mtm), rect(Form::X + LABEL_W, f.y - 4.0, 200.0, 26.0), false);
            for fl in flows {
                pop.addItemWithTitle(&ns(fl.title()));
            }
            pop.selectItemAtIndex(flows.iter().position(|x| *x == value).unwrap_or(0) as isize);
            pop.setTag(tag);
            pop.setEnabled(!personal);
            unsafe {
                pop.setTarget(Some(self));
                pop.setAction(Some(sel!(integrationChanged:)));
            }
            f.view.addSubview(&pop);
            f.y += 32.0;
        }
        for (tag, title, text, on) in [
            (2, "Keyboard", "Follow the Mac's input language", eff.keyboard_language),
            (3, "SSH", "Allow deskvm ssh, Terminal and deskvm app commands", eff.ssh),
        ] {
            f.key(title);
            let b = unsafe { NSButton::checkboxWithTitle_target_action(&ns(text), Some(self), Some(sel!(integrationChanged:)), f.mtm) };
            b.setState(if on { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            b.setTag(tag);
            b.setEnabled(!personal);
            b.setFrame(rect(Form::X + LABEL_W, f.y, 400.0, 20.0));
            f.view.addSubview(&b);
            f.y += 28.0;
        }
        f.key("Network");
        let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(f.mtm), rect(Form::X + LABEL_W, f.y - 4.0, 260.0, 26.0), false);
        pop.addItemWithTitle(&ns("Open"));
        pop.addItemWithTitle(&ns("Limited to allowed destinations"));
        pop.selectItemAtIndex(if eff.egress_limited { 1 } else { 0 });
        pop.setTag(4);
        pop.setEnabled(!personal);
        unsafe {
            pop.setTarget(Some(self));
            pop.setAction(Some(sel!(integrationChanged:)));
        }
        f.view.addSubview(&pop);
        f.y += 32.0;
        if eff.egress_limited {
            let allowed = if eff.egress_allow.is_empty() { "Nothing yet".to_string() } else { eff.egress_allow.iter().cloned().collect::<Vec<_>>().join(", ") };
            f.text("Allowed", &allowed);
            if !personal {
                f.buttons(Form::X + LABEL_W, &[("Edit destinations…", sel!(editEgressAllow:), 0)]);
            }
            f.key("Ask");
            let b = unsafe { NSButton::checkboxWithTitle_target_action(&ns("Notify me when the VM is refused a new destination"), Some(self), Some(sel!(integrationChanged:)), f.mtm) };
            b.setState(if eff.egress_ask { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            b.setTag(5);
            b.setEnabled(!personal);
            b.setFrame(rect(Form::X + LABEL_W, f.y, 420.0, 20.0));
            f.view.addSubview(&b);
            f.y += 28.0;
        }
        f.text("Accounts", &if eff.oauth.is_empty() { "None".to_string() } else { eff.oauth.iter().cloned().collect::<Vec<_>>().join(", ") });
        if !personal {
            f.buttons(Form::X + LABEL_W, &[("Choose accounts…", sel!(editVmOAuth:), 0)]);
        }
        f.note(if personal {
            "This workspace takes these settings from its setup (Details → Edit setup…). Requests you allow are listed below."
        } else {
            "Agents ask for more with a reason; DeskVM shows you each request to allow or deny. Changes reach a running VM right away."
        });
        let grants = crate::integrations::load_grants(&cfg.dir);
        SHOWN_GRANTS.with(|s| *s.borrow_mut() = grants.iter().map(|g| (cfg.name.clone(), g.key.clone(), g.value.clone())).collect());
        SHOWN_REFUSED.with(|s| s.borrow_mut().clear());
        if !grants.is_empty() {
            f.section("Allowed on request");
            for (i, g) in grants.iter().enumerate() {
                let t = label(&format!("{} {}", g.key, g.value), 12.0, false, false, f.mtm);
                t.setFrame(rect(Form::X, f.y + 2.0, f.width - 2.0 * Form::X - 100.0, 16.0));
                f.view.addSubview(&t);
                let b = make_button("Revoke", sel!(revokeGrant:), self, f.mtm);
                b.setTag(i as isize);
                b.setFrame(rect(f.width - Form::X - 90.0, f.y - 4.0, 90.0, 26.0));
                b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                f.view.addSubview(&b);
                f.y += 30.0;
            }
        }
        let refused = crate::policy::refused(&cfg.name);
        if eff.egress_limited && !refused.is_empty() {
            f.section("Refused destinations");
            for r in refused.iter().rev().take(12) {
                let what = if r.proto == "dns" { format!("{}  ·  lookup ×{}", r.target, r.count) } else { format!("{}  ·  {} {} ×{}", r.target, r.proto, r.port, r.count) };
                let t = label(&what, 12.0, false, false, f.mtm);
                t.setFrame(rect(Form::X, f.y + 2.0, f.width - 2.0 * Form::X - 100.0, 16.0));
                f.view.addSubview(&t);
                // Only a plain host name or one address gets a button: the guest picks the names.
                if crate::policy::requestable_target(&r.target) {
                    let i = SHOWN_REFUSED.with(|s| {
                        let mut s = s.borrow_mut();
                        s.push((cfg.name.clone(), r.target.clone()));
                        s.len() - 1
                    });
                    let b = make_button("Allow", sel!(allowRefused:), self, f.mtm);
                    b.setTag(i as isize);
                    b.setFrame(rect(f.width - Form::X - 90.0, f.y - 4.0, 90.0, 26.0));
                    b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                    f.view.addSubview(&b);
                }
                f.y += 30.0;
            }
        }
    }

    fn add_share_dialog(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(false);
        panel.setAllowsMultipleSelection(false);
        panel.setPrompt(Some(&ns("Share")));
        panel.setMessage(Some(&ns(&format!("Choose a folder to share with {}", cfg.name))));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        if let Err(e) = crate::machine_tools::outside_deskvm(&path) {
            self.alert("This folder can't be shared", &e);
            return;
        }
        let name = Self::share_name_for(&cfg, &path);
        self.edit_shares(|shares| shares.push(Share { name, path, read_only: false }));
    }

    fn edit_shares(&self, change: impl FnOnce(&mut Vec<Share>)) {
        let Some(name) = self.sel() else { return };
        if let Err(e) = self.set_shares(&name, change) {
            self.alert("Could not change shared folders", &e);
        }
    }

    fn pane_snapshots(&self, f: &mut Form, _p: &mut Pane, cfg: &Config) {
        if cfg.personal.is_some() {
            f.section("Personal workspace");
            f.note("Snapshots are disabled to avoid copying sign-ins. Export the setup with deskvm personal export.");
            return;
        }
        f.section("Snapshots");
        f.note(
            "A snapshot saves the whole VM (disk and settings) so you can go back to it later. \
             Snapshots are APFS clones: instant, and they only use space for what changes afterwards. \
             A running VM is shut down for the snapshot and started again.",
        );
        f.buttons(Form::X, &[("Take snapshot…", sel!(takeSnapshot:), 0)]);
        let snaps = ops::list_snapshots(cfg);
        if snaps.is_empty() {
            f.note("No snapshots yet.");
        }
        for (i, s) in snaps.iter().enumerate() {
            let t = label(&s.label, 12.0, true, false, f.mtm);
            t.setFrame(rect(Form::X, f.y + 2.0, f.width - 420.0, 16.0));
            t.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            f.view.addSubview(&t);
            let d = label(&ops::when(s.created), 12.0, false, true, f.mtm);
            d.setFrame(rect(f.width - Form::X - 360.0, f.y + 2.0, 170.0, 16.0));
            d.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            f.view.addSubview(&d);
            for (title, action, x, w) in [("Restore…", sel!(restoreSnapshot:), 186.0, 96.0), ("Delete", sel!(deleteSnapshot:), 84.0, 84.0)] {
                let b = make_button(title, action, self, f.mtm);
                b.setTag(i as isize);
                b.setFrame(rect(f.width - Form::X - x, f.y - 4.0, w, 26.0));
                b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
                f.view.addSubview(&b);
            }
            f.y += 32.0;
        }
    }

    fn take_snapshot(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let up = self.is_up(&cfg.name);
        let Some(label) = self.ask(
            "Take a snapshot",
            if up {
                "Name it (optional). The VM shuts down, is saved, and starts again: save your work in it first."
            } else {
                "Name it (optional)."
            },
            if up { "Shut down and snapshot" } else { "Take snapshot" },
            "",
        ) else {
            return;
        };
        if let Err(e) = self.after_shutdown(&cfg.name, Pending::Snapshot(label)) {
            self.alert("Could not take the snapshot", &e);
        }
    }

    fn restore_snapshot(&self, i: usize) {
        let Some(cfg) = self.sel_cfg() else { return };
        let Some(s) = ops::list_snapshots(&cfg).get(i).cloned() else { return };
        let up = self.is_up(&cfg.name);
        if !self.confirm(
            &format!("Go back to “{}”?", s.label),
            &format!(
                "{}The VM's current state is saved as a snapshot first, so you can undo this.",
                if up { "The VM shuts down, goes back, and starts again. " } else { "" }
            ),
            "Restore",
            true,
        ) {
            return;
        }
        if let Err(e) = self.after_shutdown(&cfg.name, Pending::Restore(s.id)) {
            self.alert("Could not restore", &e);
        }
    }

    fn delete_snapshot(&self, i: usize) {
        let Some(cfg) = self.sel_cfg() else { return };
        let Some(s) = ops::list_snapshots(&cfg).get(i).cloned() else { return };
        if !self.confirm(&format!("Delete the snapshot “{}”?", s.label), "This cannot be undone.", "Delete", true) {
            return;
        }
        if let Err(e) = ops::delete_snapshot(&cfg, &s.id) {
            self.alert("Could not delete", &e);
        }
        self.build_pane();
    }

    fn pane_logs(&self, f: &mut Form, p: &mut Pane, cfg: &Config) {
        f.buttons(Form::X, &[("Refresh", sel!(refreshLogs:), 0), ("Show in Finder", sel!(finderAction:), 0)]);
        let sv = NSTextView::scrollableTextView(f.mtm);
        sv.setFrame(rect(Form::X, f.y, f.width - 2.0 * Form::X, 420.0));
        sv.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        sv.setBorderType(objc2_app_kit::NSBorderType::BezelBorder);
        f.view.addSubview(&sv);
        if let Some(tv) = sv.documentView().and_then(|d| d.downcast::<NSTextView>().ok()) {
            tv.setEditable(false);
            tv.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(11.0, unsafe { objc2_app_kit::NSFontWeightRegular })));
            p.text = Some(tv);
        }
        f.y += 430.0;
        let _ = cfg;
    }

    fn fill_logs(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let text = machine_tools::logs(&cfg);
        if let Some(tv) = &self.ivars().pane.borrow().text {
            tv.setString(&ns(&text));
            unsafe { tv.scrollToEndOfDocument(None) };
        }
    }

    fn flash(&self, key: &'static str, text: &str) {
        if let Some(l) = self.ivars().pane.borrow().labels.get(key) {
            l.setStringValue(&ns(text));
        }
    }

    /// Update the live values of the visible pane.
    fn refresh_pane(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        let sig = self.pane_signature(&cfg);
        if sig != self.ivars().pane.borrow().signature {
            self.build_pane();
            return;
        }
        let up = self.is_up(&cfg.name);
        let g = if up { ops::guest_info(&cfg.name) } else { None };
        let p = self.ivars().pane.borrow();
        let set = |k: &str, v: &str| {
            if let Some(l) = p.labels.get(k) {
                l.setStringValue(&ns(v));
            }
        };
        let meter = |k: &str, frac: f64| {
            if let Some(b) = p.bars.get(k) {
                b.setDoubleValue(frac.clamp(0.0, 1.0));
            }
        };
        let dash = "—";
        match self.ivars().tab.get() {
            0 => {
                if cfg.distro == "debian" {
                    use debian::Plasma;
                    let state = g.as_ref().filter(|g| g.error.is_none()).map(|g| g.plasma);
                    set("plasma", match state {
                        Some(Plasma::Available) => "Optional KDE Plasma desktop",
                        Some(Plasma::Installing) => "Installing in the background…",
                        Some(Plasma::Restart) => "Installed · Restart the VM to use Plasma",
                        Some(Plasma::Running) => "KDE Plasma is running",
                        Some(Plasma::Failed) => "Installation failed · You can try again",
                        None if up => "Waiting for Debian…",
                        None => "Start the VM to manage KDE Plasma",
                    });
                    if let Some(b) = p.buttons.get("install_plasma") {
                        let restart = state == Some(Plasma::Restart);
                        b.setTitle(&ns(if restart { "Restart VM" } else { "Install KDE Plasma" }));
                        unsafe { b.setAction(Some(if restart { sel!(restartAction:) } else { sel!(installPlasma:) })) };
                        b.setHidden(state == Some(Plasma::Running));
                        b.setEnabled(matches!(state, Some(Plasma::Available | Plasma::Failed | Plasma::Restart)));
                    }
                }
                if let Some(st) = crate::firstboot::state(&cfg.name).filter(|_| up) {
                    use crate::firstboot::State;
                    let (frac, caption, last) = match st {
                        State::Starting { min } => (0.0, format!("starting the first boot · {min} min"), String::new()),
                        State::Installing { min, step, progress, last } => (
                            progress.unwrap_or(0.0),
                            match progress {
                                Some(p) if p > 0.0 => format!("{:.0}% · {min} min · {step}", p * 100.0),
                                _ => format!("{min} min · {step}"),
                            },
                            last,
                        ),
                        State::Restarting => (1.0, "desktop installed, restarting".into(), String::new()),
                        State::Failed { last } => (0.0, "Desktop install failed — see Logs".into(), last),
                        State::Ready => (1.0, "done: desktop ready".into(), String::new()),
                    };
                    meter("setup", frac);
                    set("setup", &caption);
                    if let Some(l) = p.labels.get("setup") {
                        l.setToolTip(Some(&ns(&caption))); // the caption can be cut at 920 wide
                    }
                    set("setup_last", if last.is_empty() { dash } else { &last });
                }
                match &g {
                    Some(g) if g.updated.is_some() => {
                        set("os", &format!("{}  ·  kernel {}", g.os, g.kernel));
                        set("uptime", &g.uptime);
                        let cpus = g.cpus.max(1) as f64;
                        meter("cpu", g.load1 / cpus);
                        set("cpu", &format!("load {:.2} on {} CPUs", g.load1, g.cpus));
                        meter("mem", pct(g.mem_used, g.mem_total));
                        set("mem", &format!("{} of {}", gib(g.mem_used), gib(g.mem_total)));
                        meter("disk", pct(g.disk_used, g.disk_total));
                        set("disk", &format!("{} of {}", gib(g.disk_used), gib(g.disk_total)));
                    }
                    _ => {
                        let waiting = if up { "waiting for the VM…" } else { dash };
                        set("os", if up { waiting } else { cfg.distro_title() });
                        set("uptime", if up { waiting } else { "not running" });
                        for k in ["cpu", "mem", "disk"] {
                            meter(k, 0.0);
                            set(k, waiting);
                        }
                    }
                }
                set("host",&crate::workspace_storage::disk_label(&cfg.dir));
                if !cfg.overlay.is_empty() {
                    let t = match if up { ops::net_status(&cfg.name) } else { None } {
                        _ if cfg.overlay_paused => "turned off (Network tab)".to_string(),
                        Some(st) if st.state == "connected" => {
                            let ip = st.ips.first().cloned().unwrap_or_default();
                            if st.name.is_empty() { ip } else { format!("{}  ({ip})", st.name) }
                        }
                        Some(st) if st.state == "needs-login" => "needs sign-in: Network tab".into(),
                        Some(st) => st.state.clone(),
                        None if up => "starting…".into(),
                        None => "connects when the VM starts".into(),
                    };
                    set("overlay", &t);
                }
            }
            1 => {
                drop(p);
                self.hardware_changed();
                return;
            }
            2 => {
                set("size", &format!("{} GB", cfg.disk_gib));
                match &g {
                    Some(g) if g.updated.is_some() => {
                        meter("disk", pct(g.disk_used, g.disk_total));
                        set("disk", &format!("{} of {} (filesystem)", gib(g.disk_used), gib(g.disk_total)));
                    }
                    _ => {
                        meter("disk", 0.0);
                        set("disk", if up { "waiting for the VM…" } else { "start the VM to see this" });
                    }
                }
                set("host",&crate::workspace_storage::disk_label(&cfg.dir));
                set("free", &gib(ops::host_free_bytes()));
            }
            3 => {
                drop(p);
                self.overlay_form_changed();
                return;
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------ operations (UI and CLI)

    /// Run `p` now if the VM is off, or shut it down and run it after (then start again).
    fn after_shutdown(&self, name: &str, p: Pending) -> Result<String, String> {
        if matches!(p, Pending::Snapshot(_) | Pending::Restore(_)) && Config::load(name)?.personal.is_some() {
            return Err("Snapshots are disabled for personal workspaces. Export the setup instead.".into());
        }
        if self.is_up(name) {
            self.ivars().pending.borrow_mut().insert(name.to_string(), p);
            if let Some(w) = self.ivars().running.borrow().get(name) {
                w.request_stop();
            }
            self.refresh_header();
            return Ok("shutting down first; it starts again when done".into());
        }
        let cfg = Config::load(name)?;
        match p {
            Pending::Grow(g) => ops::grow_disk(&cfg, g)?,
            Pending::Snapshot(l) => ops::take_snapshot(&cfg, &l)?,
            Pending::Restore(id) => {
                ops::restore_snapshot(&cfg, &id)?;
                self.ivars().running.borrow_mut().remove(name);
            }
            Pending::Restart => {}
            Pending::EnablePrivateNetwork => self.enable_private_network(name)?,
        }
        if self.sel().as_deref() == Some(name) {
            self.build_pane();
        }
        Ok("done".into())
    }

    fn set_shares(&self, name: &str, change: impl FnOnce(&mut Vec<Share>)) -> Result<(), String> {
        let mut cfg = Config::load(name)?;
        change(&mut cfg.shares);
        cfg.save().map_err(|e| e.to_string())?;
        let w = self.ivars().running.borrow().get(name).cloned();
        if let Some(w) = w {
            if !is_down(w.raw_state()) {
                w.update_mac_folders(&cfg.shares);
                let c = cfg.clone();
                std::thread::spawn(move || {
                    if let Err(e) = ops::ensure_guest_mount(&c) {
                        vm_log(&c, &format!("could not mount /mnt/mac in the VM: {e}"));
                    }
                });
            }
        }
        if self.sel().as_deref() == Some(name) {
            self.build_pane();
        }
        Ok(())
    }

    fn share_name_for(cfg: &Config, path: &Path) -> String {
        let base: String = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "folder".into())
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' })
            .collect();
        let stem = if base.is_empty() { "folder".to_string() } else { base };
        let taken: BTreeSet<String> = cfg.shares.iter().map(|s| s.name.clone()).collect();
        let mut name = stem.clone();
        let mut n = 2;
        while taken.contains(&name) {
            name = format!("{stem}-{n}");
            n += 1;
        }
        name
    }

    // ------------------------------------------------------------------ VMs

    /// Bring the library window to the front (menu-bar menu).
    pub(crate) fn show_library(&self) {
        self.window().makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(self.mtm()).activate();
    }

    /// Select `name` in the library and bring the library forward.
    pub(crate) fn show_vm(&self, name: &str) {
        personal_hub::home::leave();
        self.leave_workspace_page();
        self.window().setTitle(&ns("DeskVM"));
        if crate::personal::get(name).is_ok_and(|t|!t.is_vault()) {self.ivars().reveal_apps.set(true);}
        *self.ivars().selected.borrow_mut() = Some(name.to_string());
        self.rebuild();
        self.show_library();
    }

    /// Shut the guest down and start it again (the status menu's Restart).
    pub(crate) fn restart_vm(&self, name: &str) {
        let w = self.ivars().running.borrow().get(name).cloned();
        if let Some(w) = w {
            self.ivars().pending.borrow_mut().insert(name.to_string(), Pending::Restart);
            w.request_stop();
        }
    }

    /// The VM a Quick Launch request is waiting on, if one is.
    pub(crate) fn is_quitting(&self) -> bool {
        self.ivars().quitting.get()
    }

    pub(crate) fn quick_launch_vm(&self) -> Option<String> {
        self.ivars().quick_launch.borrow().as_ref().map(|q| q.vm.clone())
    }

    /// The programs a Quick Launch request is waiting to open.
    pub(crate) fn quick_launch_apps(&self) -> Vec<debian::App> {
        self.ivars().quick_launch.borrow().as_ref().map(|q| q.apps.clone()).unwrap_or_default()
    }

    pub(crate) fn locked_quick_vm(&self) -> Option<String> {
        self.quick_launch_vm().filter(|vm| ops::guest_screen_locked(vm))
    }

    pub(crate) fn quick_app_progress(&self) -> Option<String> {
        let pending = self.ivars().quick_launch.borrow();
        let request = pending.as_ref()?;
        match request.preparation.as_ref()? {
            QuickAppPreparation::Installing(_) => Some(format!("preparing {}", request.apps.first()?.name())),
            QuickAppPreparation::WaitingForSession(_) => Some("starting the Debian graphical session".into()),
        }
    }

    pub(crate) fn quick_session_stalled(&self) -> bool {
        let pending = self.ivars().quick_launch.borrow();
        let Some(request) = pending.as_ref() else { return false };
        matches!(request.preparation, Some(QuickAppPreparation::WaitingForSession(until))
            if Instant::now() + Duration::from_secs(60) >= until)
    }

    /// The progress window's Restart VM: restart the stuck VM and give the request time to
    /// finish on the fresh boot.
    pub(crate) fn restart_for_quick_launch(&self) {
        let vm = self.quick_launch_vm();
        if let Some(vm) = vm {
            if let Some(request) = self.ivars().quick_launch.borrow_mut().as_mut() {
                request.preparation = Some(QuickAppPreparation::WaitingForSession(Instant::now() + Duration::from_secs(150)));
            }
            self.restart_vm(&vm);
        }
    }

    /// Drop the waiting Quick Launch request (the progress window's Cancel). A VM that is
    /// starting keeps starting.
    pub(crate) fn cancel_quick_launch(&self) {
        if let Some(q) = self.ivars().quick_launch.borrow_mut().take() {
            apps::mac_apps::cancel(&q.vm);
        }
    }

    pub(crate) fn start_vm(&self, name: &str) -> String {
        self.start_vm_with_desktop(name, true)
    }

    pub(crate) fn start_unattended(&self, name: &str) -> String {
        let old = self.ivars().quiet_start.replace(true);
        let result = self.start_vm(name);
        self.ivars().quiet_start.set(old);
        result
    }

    pub(crate) fn close_failed_resume(&self, name: &str) {
        let stopped = self.ivars().running.borrow().get(name).is_some_and(|window|
            is_down(window.raw_state()) && window.ivars().last_error.borrow().is_some());
        if !stopped { return; }
        let failed = self.ivars().running.borrow_mut().remove(name);
        if let Some(window) = failed {
            window.stop_network();
            if let Some(view) = window.ivars().view.get() {
                unsafe { view.setVirtualMachine(None) };
            }
            window.window().close();
        }
    }

    fn choose_resume_recovery(&self, cfg: &Config, reason: &str) -> Result<(), String> {
        if self.ivars().quiet_start.get() {
            return Err(format!("Resume failed for {}: {reason}. Open the VM in the library for recovery.", cfg.name));
        }
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&ns(&format!("Could not resume {}", cfg.name)));
        alert.setInformativeText(&ns(&format!("{reason}\n\nRetry to recover open apps and unsaved work. Starting from saved files keeps a recovery copy of the disk, firmware and memory, then boots Linux. Only files saved to disk appear in the new session.")));
        alert.addButtonWithTitle(&ns("Retry resume"));
        alert.addButtonWithTitle(&ns("Cancel"));
        alert.addButtonWithTitle(&ns("Start from saved files"));
        match alert.runModal() {
            1000 => Ok(()),
            1002 => {
                match crate::recovery::preserve(&cfg.dir) {
                    Ok(path) => {
                        crate::vm_log(cfg, &format!("saved recovery copy at {}", path.display()));
                        Ok(())
                    }
                    Err(error) => {
                        self.alert("Could not save the recovery copy", &format!("{error}\n\nFree space and try again. Your original saved state is still available."));
                        Err(error)
                    }
                }
            }
            _ => Err("Recovery canceled. The saved VM is still available.".into()),
        }
    }

    pub(crate) fn start_vm_with_desktop(&self, name: &str, show_desktop: bool) -> String {
        let existing = self.ivars().running.borrow().get(name).cloned();
        if let Some(w) = existing {
            if !is_down(w.raw_state()) {
                if show_desktop {
                    if w.apps_mode() {
                        // Showing the desktop is Desktop mode: in Apps mode every program
                        // opened inside it would also get its own Mac window.
                        apps::show_desktop(name, self.mtm());
                    } else {
                        w.show();
                    }
                }
                return "already running".into();
            }
            // Stopped: build it again so settings and networking start fresh.
            w.stop_network();
            w.window().close();
            self.ivars().running.borrow_mut().remove(name);
        }
        let cfg = match Config::load(name) {
            Ok(c) => c,
            Err(e) => return e,
        };
        if crate::suspend_file(&cfg).exists() {
            match std::fs::read_to_string(cfg.dir.join(crate::recovery::ERROR)) {
                Ok(reason) => if let Err(message) = self.choose_resume_recovery(&cfg, &reason) {
                    return message;
                },
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return error.to_string(),
                Err(_) => {}
            }
        }
        // Suspended in Apps mode: resume without the desktop and go back to Apps mode once the
        // guest helper reconnects.
        let apps_marker = crate::suspend_file(&cfg).with_extension("apps");
        let show_desktop = if apps_marker.exists() && crate::suspend_file(&cfg).exists() {
            apps::resume_in_apps_mode(name);
            false
        } else {
            show_desktop
        };
        match VmWindow::new(cfg, self.mtm()) {
            Ok(w) => {
                w.start(show_desktop, !self.ivars().quiet_start.get());
                self.ivars().running.borrow_mut().insert(name.to_string(), w);
                self.refresh_header();
                "starting".into()
            }
            Err(e) => {
                if let Ok(cfg) = Config::load(name) {
                    crate::vm_log(&cfg, &format!("cannot start: {e}"));
                }
                // No modal from a script (the control socket would hang until it is clicked).
                if show_desktop && !self.ivars().quiet_start.get() {
                    self.alert(&format!("Cannot start {name}"), &e);
                }
                e
            }
        }
    }

    pub(crate) fn open_quick_app_from_menu(&self, app: debian::App, preferred: Option<&str>) {
        if let Err(error) = self.open_quick_app(app, true, preferred) {
            self.alert("Could not open the Debian app", &error);
        }
    }

    pub(crate) fn open_quick_app(&self, app: debian::App, notify: bool, preferred: Option<&str>) -> Result<String, String> {
        if self.ivars().quitting.get() {
            return Err("DeskVM is quitting.".into());
        }
        // Unnamed launches must never borrow an authenticated personal workspace.
        let eligible = |c: &Config| (preferred.is_some() || c.personal.is_none()) && c.distro == "debian" && (app != debian::App::Craterline || c.games);
        let preferred = match preferred {
            Some(vm) => {
                let cfg = Config::load(vm)?;
                if !eligible(&cfg) { return Err(format!("{} is unavailable in {vm}.", app.name())); }
                Some(cfg.name)
            }
            None => None,
        };
        if let Some(request) = self.ivars().quick_launch.borrow_mut().as_mut() {
            if preferred.is_none() && Config::load(&request.vm).is_ok_and(|c| c.personal.is_some()) {
                return Err("A dedicated workspace is starting. Try again when it opens.".into());
            }
            if preferred.as_ref().is_some_and(|vm| vm != &request.vm) {
                return Err(format!("Quick Launch is still opening an app in {}. Try again once it opens.", request.vm));
            }
            if app == debian::App::Craterline && Config::load(&request.vm).is_ok_and(|cfg| !cfg.games) {
                return Err("Craterline is disabled in the Debian VM that is starting.".into());
            }
            if !request.apps.contains(&app) {
                request.apps.push(app);
            }
            request.notify |= notify;
            return Ok(format!("Opening {} in {}", app.name(), request.vm));
        }
        let vm = preferred.or_else(|| self.sel_cfg().filter(eligible).map(|c| c.name)).or_else(|| {
            list_vms().into_iter()
                .filter(|n| Config::load(n).is_ok_and(|c| eligible(&c)))
                .max_by_key(|n| self.is_up(n))
        });
        let create = vm.is_none();
        let (cpus, memory, disk) = debian::QUICK_RESOURCES;
        let vm = match vm {
            Some(n) => n,
            None => {
                check_limits(cpus, memory, disk)?;
                (1..).map(|i| if i == 1 { "debian".into() } else { format!("debian-{i}") })
                    .find(|n| !vm_path(n).exists() && !PREPARING.lock().unwrap().contains_key(n))
                    .unwrap()
            }
        };
        *self.ivars().quick_launch.borrow_mut() = Some(QuickLaunch {
            vm: vm.clone(), apps: vec![app], deadline: None, preparation: None, notify,
        });
        if create {
            set_progress(&vm, if debian::have_image() { "copying the Debian template" } else { "downloading Debian" });
            *self.ivars().selected.borrow_mut() = Some(vm.clone());
            self.rebuild();
            let name = vm.clone();
            std::thread::spawn(move || {
                let result = create_with_template(&name, cpus, memory, disk, "kde", "debian", None, Some(app),None);
                DispatchQueue::main().exec_async(move || MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.rebuild();
                        if m.quick_launch_vm().as_deref() == Some(name.as_str()) {
                            match result {
                                Ok(()) => m.start_quick_vm(&name),
                                Err(error) => m.fail_quick_launch(&error),
                            }
                        }
                    }
                }));
            });
        } else {
            self.start_quick_vm(&vm);
        }
        Ok(format!("Opening {} in {vm}", app.name()))
    }

    fn start_quick_vm(&self, vm: &str) {
        if self.ivars().quitting.get() {
            self.ivars().quick_launch.borrow_mut().take();
            return;
        }
        let status = self.start_vm_with_desktop(vm, false);
        if status != "starting" && status != "already running" {
            self.fail_quick_launch(&status);
            return;
        }
        if let Some(request) = self.ivars().quick_launch.borrow_mut().as_mut() {
            request.deadline = Some(Instant::now() + Duration::from_secs(90));
        }
        self.check_quick_launch();
    }

    fn check_quick_launch(&self) {
        let mut pending = self.ivars().quick_launch.borrow_mut();
        let Some(request) = pending.as_mut() else { return };
        let Some(deadline) = request.deadline else { return };
        let vm = request.vm.clone();
        if self.ivars().pending.borrow().contains_key(&vm) {
            return;
        }
        let guest = ops::guest_info(&vm).filter(|info| info.error.is_none());
        if guest.is_none() && request.preparation.is_none() {
            drop(pending);
            if Instant::now() >= deadline {
                self.fail_quick_launch("Debian did not start SSH. Open its display from the VMs menu to check the guest.");
            }
            return;
        }
        let cfg = match Config::load(&vm) {
            Ok(cfg) => cfg,
            Err(e) => {
                drop(pending);
                self.fail_quick_launch(&e);
                return;
            }
        };

        // Opening a shell never waits for a package installation or for Wayland.
        if let Some(index) = guest.as_ref().and_then(|_| request.apps.iter().position(|app| *app == debian::App::Terminal)) {
            if let Err(error) = ops::open_terminal(&cfg) {
                drop(pending);
                self.fail_quick_launch(&error);
                return;
            }
            request.apps.remove(index);
            if request.apps.is_empty() {
                pending.take();
                apps::hide_quick_progress();
                return;
            }
        }

        let app = request.apps[0];
        if ops::guest_screen_locked(&vm) {
            let until = Instant::now() + Duration::from_secs(90);
            request.deadline = Some(until);
            if let Some(QuickAppPreparation::WaitingForSession(deadline)) = request.preparation.as_mut() {
                *deadline = until;
            }
            let desktop_requested = app == debian::App::Desktop;
            if desktop_requested {
                request.apps.remove(0);
                request.preparation = None;
                if request.apps.is_empty() {
                    pending.take();
                }
            }
            drop(pending);
            let hidden = self.ivars().running.borrow().get(&vm)
                .is_some_and(|w| w.apps_mode() || !w.window().isVisible());
            if desktop_requested || hidden {
                apps::show_desktop(&vm, self.mtm());
            }
            return;
        }
        match &request.preparation {
            None => {
                let (sender, receiver) = mpsc::channel();
                request.preparation = Some(QuickAppPreparation::Installing(receiver));
                std::thread::spawn(move || {
                    let _ = sender.send(debian::prepare_app(&cfg, app));
                });
            }
            Some(QuickAppPreparation::Installing(receiver)) => match receiver.try_recv() {
                Ok(Ok(())) => {
                    request.preparation = Some(QuickAppPreparation::WaitingForSession(Instant::now() + Duration::from_secs(90)));
                }
                Err(TryRecvError::Empty) => {}
                Ok(Err(error)) => {
                    drop(pending);
                    self.fail_quick_launch(&format!("Could not prepare {} in {vm}: {error}", app.name()));
                }
                Err(TryRecvError::Disconnected) => {
                    drop(pending);
                    self.fail_quick_launch("The Debian app installer stopped. Choose the app again to retry.");
                }
            },
            Some(QuickAppPreparation::WaitingForSession(until)) => {
                if apps::ready_for_quick_launch(&vm) {
                    request.apps.remove(0);
                    request.preparation = None;
                    if request.apps.is_empty() {
                        pending.take();
                    }
                    drop(pending);
                    apps::quick_launch(&vm, app, self.mtm());
                } else if Instant::now() >= *until {
                    drop(pending);
                    self.fail_quick_launch("Debian did not connect to Apps Mode. Open its display from the VMs menu to check the guest.");
                }
            }
        }
    }

    fn fail_quick_launch(&self, error: &str) {
        let request = self.ivars().quick_launch.borrow_mut().take();
        apps::hide_quick_progress();
        if let Some(request) = request {
            if let Ok(cfg) = Config::load(&request.vm) {
                vm_log(&cfg, &format!("quick launch: {error}"));
            } else {
                eprintln!("{}: {error}", request.vm);
            }
            apps::mac_apps::failed(&request.vm, error);
            let stuck = matches!(request.preparation, Some(QuickAppPreparation::WaitingForSession(_)))
                && self.is_up(&request.vm) && !apps::connected(&request.vm);
            if request.notify && stuck {
                if self.confirm("Could not open the Debian app", error, &format!("Restart {}", request.vm), false) {
                    self.restart_vm(&request.vm);
                }
            } else if request.notify {
                self.alert("Could not open the Debian app", error);
            }
        }
    }

    /// Run the desktop install again in the background (over SSH); an alert if that cannot start.
    fn retry_install_for(&self, cfg: Config) {
        std::thread::spawn(move || {
            let name = cfg.name.clone();
            if let Err(e) = crate::firstboot::retry(&cfg) {
                DispatchQueue::main().exec_async(move || {
                    MANAGER.with(|m| {
                        if let Some(m) = m.get() {
                            m.alert(&format!("Could not retry the install in {name}"), &format!("{e}\n\n{}", crate::firstboot::NO_NETWORK_HINT));
                        }
                    })
                });
            }
        });
    }

    /// "running", "suspended", "stopped", ... including VMs without a window.
    pub(crate) fn state_text(&self, name: &str) -> String {
        match self.ivars().running.borrow().get(name) {
            Some(w) => w.status_text(),
            None if crate::suspend_file_exists(name) && crate::vm_path(name).join(crate::recovery::ERROR).exists() => "resume failed · recovery available".into(),
            None if crate::suspend_file_exists(name) => "suspended".into(),
            None => "stopped".into(),
        }
    }

    pub(crate) fn vm_state(&self, name: &str) -> String {
        if let Some(p) = PREPARING.lock().unwrap().get(name) {
            return p.clone();
        }
        match self.ivars().running.borrow().get(name) {
            Some(w) if w.raw_state() == VZVirtualMachineState::Running => match crate::firstboot::status_line(name) {
                Some(t) => format!("{} · {t}", w.status_text()),
                None => w.status_text(),
            },
            Some(w) => w.status_text(),
            None => self.state_text(name),
        }
    }

    pub(crate) fn summary(name: &str) -> String {
        match Config::load(name) {
            Ok(c) => format!(
                "{} CPUs · {} GB memory · {} GB disk ({} used) · {}",
                c.cpus,
                c.memory_gib,
                c.disk_gib,
                gib(c.disk_used()),
                if c.ssh_port > 0 { format!("ssh port {}", c.ssh_port) } else { c.ip.clone() }
            ),
            Err(_) => "being created".into(),
        }
    }

    /// Run work queued for after shutdown, then start the VM again.
    fn run_pending(&self) {
        let ready: Vec<(String, Pending)> = self
            .ivars()
            .pending
            .borrow()
            .iter()
            .filter(|(n, _)| !self.is_up(n))
            .map(|(n, p)| (n.clone(), p.clone()))
            .collect();
        for (name, p) in ready {
            self.ivars().pending.borrow_mut().remove(&name);
            let Ok(cfg) = Config::load(&name) else { continue };
            let result = match &p {
                Pending::Grow(g) => ops::grow_disk(&cfg, *g),
                Pending::Snapshot(l) => ops::take_snapshot(&cfg, l),
                Pending::Restore(id) => ops::restore_snapshot(&cfg, id),
                Pending::Restart => Ok(()),
                Pending::EnablePrivateNetwork => self.enable_private_network(&name),
            };
            if let Err(e) = result {
                self.alert(&format!("{name}: that did not work"), &e);
            }
            // Start again with a fresh configuration, in the mode it was in.
            let mut desktop = true;
            if let Some(w) = self.ivars().running.borrow_mut().remove(&name) {
                desktop = !w.apps_mode();
                w.stop_network();
                w.window().close();
            }
            if !desktop {
                apps::resume_in_apps_mode(&name);
            }
            self.start_vm_with_desktop(&name, desktop);
            if self.sel().as_deref() == Some(&name) {
                self.build_pane();
            }
        }
    }

    pub(crate) fn tick(&self) {
        // A link must never cancel a personal form or a pending Save dialog.
        if NSApplication::sharedApplication(self.mtm()).modalWindow().is_none()
            && self.window().attachedSheet().is_none() {
            let queued = self.ivars().deferred_workspace_link.borrow_mut().take();
            if let Some(target) = queued { self.route_workspace(target); }
        }
        apps::clipboard::tick();
        self.refresh_activity();
        self.refresh_workspace_browsers();
        let t = self.ivars().ticks.get() + 1;
        self.ivars().ticks.set(t);
        // Drop VMs whose window is closed and that are stopped, so new settings apply next start.
        let pending: BTreeSet<String> = self.ivars().pending.borrow().keys().cloned().collect();
        self.ivars().running.borrow_mut().retain(|n, w| {
            w.tick();
            let gone = is_down(w.raw_state()) && !w.window().isVisible() && !pending.contains(n);
            if gone {
                w.stop_network();
            }
            !gone
        });
        self.run_pending();
        apps::refresh_status_panel();
        apps::resume_pending(self.mtm());
        if !self.ivars().quitting.get() {
            let locked: Vec<String> = self.ivars().running.borrow().iter()
                .filter(|(name, w)| w.apps_mode() && ops::guest_screen_locked(name))
                .map(|(name, _)| name.clone()).collect();
            for name in locked {
                apps::show_desktop(&name, self.mtm());
            }
            self.check_quick_launch();
            apps::mac_apps::tick(self);
        }
        let mut up = BTreeSet::new();
        let mut apps_mode = BTreeSet::new();
        for (name, w) in self.ivars().running.borrow().iter() {
            if w.raw_state() == VZVirtualMachineState::Running {
                up.insert(name.clone());
                if w.apps_mode() {
                    apps_mode.insert(name.clone());
                }
            }
        }
        ops::set_watched(up, apps_mode);

        if t % 4 == 0 {self.refresh_personal_hub();}
        if t % 4 == 0 && let Ok((requests, notify)) = sessions::poll_attention() {
            let (policy_requests, policy_new) = crate::policy::poll();
            apps::update_workspace_attention(requests.len() + policy_requests, notify || policy_new);
            if self.window().isVisible() && !self.ivars().sidebar.get().unwrap().isHidden()
                && let Some(nav) = self.ivars().home_nav.borrow().as_ref() {
                let count=requests.iter().map(|r| &r.session).collect::<BTreeSet<_>>().len();
                let title=if count>0 {format!("Workspaces   ·   {count}")} else {"Workspaces".into()};
                if nav.title().to_string()!=title {nav.setTitle(&ns(&title));}
            }
        }
        if Self::all_names() != *self.ivars().full_index.borrow() {
            self.rebuild();
        } else {
            self.refresh_sidebar();
            self.refresh_header();
            if t % 2 == 0 {
                self.refresh_pane();
            }
        }
        if self.ivars().quitting.get() {
            let live = self.live_vms();
            let left = self.ivars().quit_deadline.get().saturating_sub(1);
            self.ivars().quit_deadline.set(left);
            if left == 0 {
                live.iter().for_each(|w| w.force_stop());
            }
            if live.is_empty() && !apps::mac_apps::creating() {
                self.ivars().quitting.set(false);
                NSApplication::sharedApplication(self.mtm()).replyToApplicationShouldTerminate(true);
            }
        }
    }

    // ------------------------------------------------------------------ dialogs

    fn export_dialog(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        if cfg.personal.is_some() {
            apps::mac_apps::save_template_dialog(&cfg.name, self.mtm());
            return;
        }
        if self.is_up(&cfg.name) {
            self.alert("Shut the VM down first", "A VM is exported while it is shut down, so its disk is consistent.");
            return;
        }
        let panel = objc2_app_kit::NSSavePanel::savePanel(self.mtm());
        panel.setNameFieldStringValue(&ns(&format!("{}.deskvm", cfg.name)));
        panel.setMessage(Some(&ns("Export the VM (disk and settings) to one file. Private-network keys are not included.")));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(dest) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        set_progress(&cfg.name, "exporting…");
        std::thread::spawn(move || {
            let result = ops::export_vm(&cfg, &dest);
            DispatchQueue::main().exec_async(move || {
                PREPARING.lock().unwrap().remove(&cfg.name);
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.rebuild();
                        match result {
                            Ok(()) => m.alert("Exported", &format!("{} is saved in {}.", cfg.name, dest.display())),
                            Err(e) => m.alert("Could not export the VM", &e),
                        }
                    }
                });
            });
        });
    }

    fn import_dialog(&self) {
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setMessage(Some(&ns("Choose a deskvm export (.deskvm)")));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(file) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        std::thread::spawn(move || {
            let result = ops::import_vm(&file, None);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        match result {
                            Ok(name) => {
                                *m.ivars().selected.borrow_mut() = Some(name.clone());
                                m.rebuild();
                                m.alert("Imported", &format!("The VM is called {name}. Start it when you are ready."));
                            }
                            Err(e) => m.alert("Could not import", &e),
                        }
                    }
                });
            });
        });
    }

    fn new_vm_dialog(&self) {
        let mtm = self.mtm();
        let mut n = 1;
        let existing = list_vms();
        let mut default = "ubuntu".to_string();
        while existing.contains(&default) {
            n += 1;
            default = format!("ubuntu-{n}");
        }
        let default_name = default.clone();
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns("New Linux VM"));
        a.setInformativeText(&ns(
            "Omarchy is a Desktop pilot with automatic setup and a first-use download of about 3.3 GB. Debian starts with a lightweight desktop. Ubuntu and Fedora install their desktop on first start.",
        ));
        a.addButtonWithTitle(&ns("Create"));
        a.addButtonWithTitle(&ns("Cancel"));
        a.addButtonWithTitle(&ns("Import…"));
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 340.0, 150.0));
        let mut fields = Vec::new();
        for (i, (k, v)) in [("Name", default), ("CPUs", "4".into()), ("Memory (GB)", "8".into()), ("Disk (GB)", "40".into())]
            .into_iter()
            .enumerate()
        {
            let y = 150.0 - 30.0 * (i as f64 + 1.0);
            let l = NSTextField::labelWithString(&ns(k), mtm);
            l.setFrame(rect(0.0, y + 4.0, 120.0, 18.0));
            view.addSubview(&l);
            let f = NSTextField::textFieldWithString(&ns(&v), mtm);
            f.setFrame(rect(125.0, y + 2.0, 210.0, 24.0));
            view.addSubview(&f);
            fields.push(f);
        }
        let l = NSTextField::labelWithString(&ns("Desktop"), mtm);
        l.setFrame(rect(0.0, 4.0, 120.0, 18.0));
        view.addSubview(&l);
        let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(122.0, 0.0, 216.0, 26.0), false);
        popup.addItemWithTitle(&ns("Ubuntu 24.04 · KDE Plasma"));
        popup.addItemWithTitle(&ns("Fedora 43 · KDE Plasma"));
        popup.addItemWithTitle(&ns("Debian 13 · Quick Apps"));
        popup.addItemWithTitle(&ns("Omarchy · Desktop Pilot"));
        view.addSubview(&popup);
        a.setAccessoryView(Some(&view));
        a.window().setInitialFirstResponder(Some(&fields[0]));
        match a.runModal() {
            1000 => {}
            1002 => {
                self.import_dialog();
                return;
            }
            _ => return,
        }
        let v: Vec<String> = fields.iter().map(|f| f.stringValue().to_string().trim().to_string()).collect();
        let (distro, desktop) = match popup.indexOfSelectedItem() {
            1 => ("fedora", "kde"),
            2 => ("debian", "kde"),
            3 => ("omarchy", "hyprland"),
            _ => ("ubuntu", "kde"),
        };
        let (distro, desktop) = (distro.to_string(), desktop.to_string());
        let name = if distro == "omarchy" && v[0] == default_name {
            let available = |name: &str| !vm_path(name).exists() && !PREPARING.lock().unwrap().contains_key(name);
            if available("omarchy") {
                "omarchy".into()
            } else {
                (2..).map(|n| format!("omarchy-{n}")).find(|name| available(name)).unwrap()
            }
        } else {
            v[0].clone()
        };
        if distro == "debian" {
            if let Err(error) = debian::image() {
                self.alert("Debian template unavailable", &error);
                return;
            }
        }
        let (Ok(cpus), Ok(mem), Ok(disk)) = (v[1].parse::<usize>(), v[2].parse::<u64>(), v[3].parse::<u64>()) else {
            self.alert("Invalid values", "CPUs, memory and disk must be whole numbers.");
            return;
        };
        if let Err(e) = check_limits(cpus, mem, disk) {
            self.alert("Invalid values", &e);
            return;
        }
        if distro == "omarchy" && disk < omarchy::DISK_GIB {
            self.alert("Omarchy disk is too small", &format!("Choose at least {} GB.", omarchy::DISK_GIB));
            return;
        }
        if !valid_name(&name) || vm_path(&name).exists() || PREPARING.lock().unwrap().contains_key(&name) {
            self.alert("Invalid name", "Use a new name made of letters, digits, - or _.");
            return;
        }
        set_progress(&name, "preparing");
        *self.ivars().selected.borrow_mut() = Some(name.clone());
        self.rebuild();
        std::thread::spawn(move || {
            let result = create_vm(&name, cpus, mem, disk, &desktop, &distro);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        match result {
                            Ok(()) => {
                                m.rebuild();
                                m.start_vm(&name);
                            }
                            Err(e) => {
                                m.rebuild();
                                m.alert("Could not create the VM", &e);
                            }
                        }
                    }
                })
            });
        });
    }

    fn clone_dialog(&self) {
        let Some(cfg) = self.sel_cfg() else { return };
        if self.is_up(&cfg.name) {
            self.alert("Shut the VM down first", "A running VM cannot be cloned.");
            return;
        }
        let mut n = 2;
        let mut default = format!("{}-copy", cfg.name);
        while vm_path(&default).exists() {
            default = format!("{}-copy-{n}", cfg.name);
            n += 1;
        }
        let Some(name) = self.ask(
            &format!("Clone {}", cfg.name),
            "The copy is instant and shares disk space until either VM changes. It gets its own network address, SSH port and hostname.",
            "Clone",
            &default,
        ) else {
            return;
        };
        match ops::clone_vm(&cfg, &name) {
            Ok(()) => {
                *self.ivars().selected.borrow_mut() = Some(name);
                self.rebuild();
            }
            Err(e) => self.alert("Could not clone", &e),
        }
    }

    fn delete_dialog(&self, name: &str) {
        if self.is_up(name) {
            self.alert("Shut the VM down first", "A running VM cannot be deleted.");
            return;
        }
        let snaps = Config::load(name).map(|c| ops::list_snapshots(&c).len()).unwrap_or(0);
        if !self.confirm(
            &format!("Delete {name}?"),
            &format!(
                "Its disk{} and everything in it is removed for good.",
                if snaps > 0 { format!(" and {snaps} snapshot(s)") } else { String::new() }
            ),
            "Delete",
            true,
        ) {
            return;
        }
        if let Some(w) = self.ivars().running.borrow_mut().remove(name) {
            w.window().close();
        }
        PREPARING.lock().unwrap().remove(name);
        if let Err(e) = std::fs::remove_dir_all(vm_path(name)) {
            self.alert("Could not delete", &e.to_string());
        }
        *self.ivars().selected.borrow_mut() = None;
        self.rebuild();
    }

    // ------------------------------------------------------------------ control socket

    pub(crate) fn handle(&self, line: &str) -> String {
        if let Some(reply) = apps::mac_apps::control(self, line) { return reply; }
        if let Some(request) = line.strip_prefix("workspace-ui ") {
            // Test hooks can press any button, including Allow in an owner's dialog, so only
            // an app started for UI tests answers them.
            if !crate::ui_test_hooks() {
                return "{\"ok\":false,\"error\":\"UI test hooks are off (start DeskVM with DESKVM_UI_TEST=1)\"}\n".into();
            }
            return self.workspace_ui_test(request);
        }
        if line == "oauth-changed" {
            crate::oauth::changed();
            self.build_pane();
            return "ok\n".into();
        }
        if let Some((cmd, rest)) = line.split_once(' ')
            && matches!(cmd, "policy" | "policy-set" | "policy-request" | "policy-status")
        {
            let reply = crate::policy::command(cmd, rest);
            if cmd == "policy-set" && reply == "ok\n" {
                self.rebuild();
            }
            return reply;
        }
        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("").to_string();
        match cmd {
            "list" => {
                let mut out = String::new();
                for n in list_vms() {
                    out += &format!("{n}\t{}\t{}\n", self.vm_state(&n), Self::summary(&n));
                }
                out
            }
            "vault-for-run" => {
                let Some(v)=parts.next().and_then(|s|s.parse::<i64>().ok()) else {return "invalid\n".into()};
                if parts.next().is_some() || !self.queue_local_vault(&name,v) {return "invalid\n".into()}
                "ok\n".into()
            }
            "personal-vaults" | "personal-vault-example" => {
                let selected = match (name.as_str(), parts.next(), parts.next()) {
                    ("", None, None) => None,
                    (vm, Some(id), None) if crate::personal::vault::Target::load(vm).is_ok_and(|t| t.identity == id) => Some(name),
                    _ => return "invalid workspace\n".into(),
                };
                self.show_personal_hub();
                if cmd == "personal-vault-example" {
                    if self.begin_vault(selected, crate::personal::vault::Provider::Sample).is_err() {
                        return "busy\n".into();
                    }
                } else {
                    self.show_vaults(selected);
                }
                "ok\n".into()
            }
            "workspace-list" => workspaces::inventory(self),
            "workspace-warm" => {
                let id=parts.next().unwrap_or("");
                if parts.next().is_some(){return "Invalid workspace identity.".into();}
                self.warm_workspace(&name,id).unwrap_or_else(|e|format!("error: {e}"))
            },
            "personal-hub" => { self.show_personal_hub(); "Opened Workspaces\n".into() }
            "status" => self.vm_state(&name) + "\n",
            "hardware" | "ports" | "logs" => match machine_tools::library_request(line) {
                Ok(value) => {
                    if cmd != "logs" && parts.next().is_some() { self.refresh_sidebar(); }
                    format!("{value}\n")
                }
                Err(error) => format!("error: {error}\n"),
            },
            "audio" => match Config::load(&name) {
                Ok(cfg) if cfg.distro == "omarchy" => "Omarchy audio uses its virtual sound device.\n".into(),
                Ok(cfg) => match parts.next() {
                    None | Some("status") => format!("{}\n", audio::status(&cfg)),
                    Some(mode @ ("on" | "off")) => match self.set_mac_audio(cfg, mode == "on") {
                        Ok(()) => {
                            self.rebuild();
                            format!("Mac Speakers {}\n", if mode == "on" { "enabled" } else { "disabled" })
                        }
                        Err(err) => format!("{err}\n"),
                    },
                    _ => "usage: audio NAME [status|on|off]\n".into(),
                },
                Err(err) => format!("{err}\n"),
            },
            "gpu" => match Config::load(&name) {
                Ok(cfg) => match parts.next() {
                    None | Some("status") => format!("{}\n", gpu_status(&cfg, self.is_up(&name))),
                    Some(mode @ ("on" | "off")) => match self.set_mac_gpu(cfg, mode == "on") {
                        Ok(text) => {
                            self.rebuild();
                            format!("{text}\n")
                        }
                        Err(err) => format!("error: {err}\n"),
                    },
                    _ => "usage: gpu NAME [status|on|off]\n".into(),
                },
                Err(err) => format!("{err}\n"),
            },
            "quick-app" => match debian::App::parse(&name) {
                Some(app) => match self.open_quick_app(app, false, None) {
                    Ok(status) => format!("{status}\n"),
                    Err(error) => format!("{error}\n"),
                },
                None => "usage: quick-app firefox|chrome|terminal|dolphin|craterline\n".into(),
            },
            "retry-install" => match Config::load(&name) {
                Ok(cfg) if cfg.distro == "debian" => "This VM uses the prebuilt Debian app session.\n".into(),
                Ok(cfg) if cfg.distro == "omarchy" => "Omarchy runs its own automatic first-boot setup.\n".into(),
                Ok(cfg) if self.is_up(&name) => {
                    self.retry_install_for(cfg);
                    "retrying the desktop install\n".into()
                }
                Ok(_) => "start the VM first\n".into(),
                Err(e) => format!("{e}\n"),
            },
            // A caller on the socket runs any command it names, so this is a command route like
            // `deskvm ssh`. DeskVM's own launches (Library, Dock, vault) call apps::launch directly.
            "app" if !Config::load(&name).is_ok_and(|c| crate::integrations::effective(&c).ssh) => {
                format!("SSH access to {name} is off in its settings, so commands from outside DeskVM are refused. Ask the owner: deskvm policy {name} request ssh on --reason \"…\"\n")
            }
            "app" => apps::launch(&name, line.splitn(3, char::is_whitespace).nth(2).unwrap_or("").trim()),
            "apps" => apps::list(&name),
            "menu" => apps::dump_menu(self.mtm()),
            "quickmenu" => apps::dump_quick_menu(self.mtm()),
            "panel" if name.is_empty() => apps::show_status_panel(),
            "panel" if !crate::ui_test_hooks() && name != "inspect" => "UI test hooks are off (start DeskVM with DESKVM_UI_TEST=1)\n".into(),
            "panel" => apps::test_status_panel(&name, &parts.collect::<Vec<_>>().join(" ")),
            "appstats" => apps::stats_text(),
            "click" | "rclick" | "key" | "close" | "wresize" | "wpng" | "drag" => {
                let n: Vec<f64> = line.split_whitespace().skip(2).filter_map(|x| x.parse().ok()).collect();
                match (cmd, &n[..]) {
                    ("click", [id, x, y]) => apps::test_input(&name, *id as u32, *x, *y, 0x110),
                    ("rclick", [id, x, y]) => apps::test_input(&name, *id as u32, *x, *y, 0x111),
                    ("key", [id, codes @ ..]) if !codes.is_empty() => {
                        apps::test_keys(&name, *id as u32, &codes.iter().map(|c| *c as u32).collect::<Vec<_>>())
                    }
                    ("close", [id]) => apps::test_close(&name, *id as u32),
                    ("wpng", [id]) => apps::test_png(&name, *id as u32, &vms_root().join(format!(".app-{name}-{}.png", *id as u32))),
                    ("wresize", [id, w, h]) => apps::test_resize(&name, *id as u32, *w, *h),
                    ("drag", [id, x, y, dx, dy]) => apps::test_drag(&name, *id as u32, *x, *y, *dx, *dy),
                    _ => "usage: click|rclick NAME WINDOW X Y, key NAME WINDOW EVDEV..., close NAME WINDOW, wresize NAME WINDOW W H, drag NAME WINDOW X Y DX DY\n".into(),
                }
            }
            "scroll" => {
                let n: Vec<f64> = line.split_whitespace().skip(2).filter_map(|x| x.parse().ok()).collect();
                match n[..] {
                    [id, x, y, dy] => apps::test_scroll(&name, id as u32, x, y, dy, false),
                    [id, x, y, dy, m] => apps::test_scroll(&name, id as u32, x, y, dy, m != 0.0),
                    _ => "usage: scroll NAME WINDOW X Y DY [MOMENTUM 0|1]\n".into(),
                }
            }
            "point" => {
                let n: Vec<f64> = line.split_whitespace().skip(2).filter_map(|x| x.parse().ok()).collect();
                match n[..] {
                    [id, x, y] => apps::test_pointer(&name, id as u32, x, y),
                    _ => "usage: point NAME WINDOW X Y\n".into(),
                }
            }
            "cursor" => apps::cursor_snap(&name, &vms_root().join(format!(".cursor-{name}.png"))),
            // Tests the guest → Mac clipboard without reading it out: same as TOKEN or not.
            "clipcheck" => format!("{}\n", apps::clipboard::holds(&name)),
            "mode" => match line.split_whitespace().nth(2) {
                Some(m @ ("apps" | "desktop")) => {
                    // No alert from a script: a modal would block the control socket until clicked.
                    if m == "apps" && Config::load(&name).is_ok_and(|cfg| !cfg.supports_apps()) {
                        format!("{name}: Omarchy is a Desktop-only pilot\n")
                    } else if m == "apps" && !apps::connected(&name) {
                        format!("{name}: Apps mode is not available yet (the guest agent is not connected)\n")
                    } else {
                        apps::set_mode(&name, m == "apps", self.mtm());
                        format!("{name}: {m} mode\n")
                    }
                }
                _ => "usage: mode NAME apps|desktop\n".into(),
            },
            "start" => self.start_unattended(&name) + "\n",
            "fullscreen" => match self.ivars().running.borrow().get(&name) {
                Some(w) => {
                    let want = match line.split_whitespace().nth(2) {
                        Some("on") => Some(true),
                        Some("off") => Some(false),
                        _ => None,
                    };
                    format!("{}\n", if w.full_screen(want) { "on" } else { "off" })
                }
                None => "not running\n".into(),
            },
            "suspend" => match self.ivars().running.borrow().get(&name) {
                Some(w) => match w.suspend_blocker() {
                    None => {
                        w.suspend();
                        "suspending\n".into()
                    }
                    Some(why) => format!("cannot suspend: {why}\n"),
                },
                None => "not running\n".into(),
            },
            "stop" | "kill" => match self.ivars().running.borrow().get(&name) {
                Some(w) if cmd == "stop" => {
                    w.request_stop();
                    "stop requested\n".into()
                }
                Some(w) => {
                    w.force_stop();
                    "force stopped\n".into()
                }
                None => "not running\n".into(),
            },
            "rebuild" => {
                self.rebuild();
                "ok\n".into()
            }
            "grow" => {
                let gib = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                match self.after_shutdown(&name, Pending::Grow(gib)) {
                    Ok(m) => format!("{m}\n"),
                    Err(e) => format!("error: {e}\n"),
                }
            }
            "snapshot" => {
                let label: Vec<&str> = parts.collect();
                match self.after_shutdown(&name, Pending::Snapshot(label.join(" "))) {
                    Ok(m) => format!("{m}\n"),
                    Err(e) => format!("error: {e}\n"),
                }
            }
            "snapshots" => match Config::load(&name) {
                Ok(c) => ops::list_snapshots(&c).iter().map(|s| format!("{}\t{}\t{}\n", s.id, ops::when(s.created), s.label)).collect(),
                Err(e) => format!("error: {e}\n"),
            },
            "restore" => {
                let id = parts.next().unwrap_or("").to_string();
                match self.after_shutdown(&name, Pending::Restore(id)) {
                    Ok(m) => format!("{m}\n"),
                    Err(e) => format!("error: {e}\n"),
                }
            }
            "clone" => {
                let new = parts.next().unwrap_or("").to_string();
                if self.is_up(&name) {
                    return "error: shut the VM down first\n".into();
                }
                match Config::load(&name).and_then(|c| ops::clone_vm(&c, &new)) {
                    Ok(()) => {
                        self.rebuild();
                        format!("cloned {name} to {new}\n")
                    }
                    Err(e) => format!("error: {e}\n"),
                }
            }
            "share" => {
                let rest: Vec<&str> = parts.collect();
                let ro = rest.contains(&"--ro");
                let path_str = rest.iter().filter(|a| **a != "--ro").cloned().collect::<Vec<_>>().join(" ");
                let path = PathBuf::from(path_str);
                if !path.is_dir() {
                    return format!("error: {} is not a folder\n", path.display());
                }
                if let Err(e) = crate::machine_tools::outside_deskvm(&path) {
                    return format!("error: {e}\n");
                }
                let Ok(cfg) = Config::load(&name) else { return format!("error: no VM named {name}\n") };
                let share = Self::share_name_for(&cfg, &path);
                let s2 = share.clone();
                match self.set_shares(&name, move |v| v.push(Share { name: s2, path, read_only: ro })) {
                    Ok(()) => format!("shared as /mnt/mac/{share}\n"),
                    Err(e) => format!("error: {e}\n"),
                }
            }
            "unshare" => {
                let share = parts.next().unwrap_or("").to_string();
                match self.set_shares(&name, |v| v.retain(|s| s.name != share)) {
                    Ok(()) => "ok\n".into(),
                    Err(e) => format!("error: {e}\n"),
                }
            }
            // UI automation for checking the app without screen access.
            "select" => {
                self.select(Some(name));
                "ok\n".into()
            }
            "tab" => {
                let t = name.parse::<usize>().unwrap_or(0).min(TABS.len() - 1);
                self.ivars().tab.set(t);
                if let Some(s) = self.ivars().tabs.get() {
                    s.setSelectedSegment(t as isize);
                }
                self.build_pane();
                "ok\n".into()
            }
            "resize" => {
                let w: f64 = name.parse().unwrap_or(1120.0);
                let h: f64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(720.0);
                let win = self.window();
                let mut frame = win.frame();
                let content = win.frameRectForContentRect(rect(0.0, 0.0, w, h));
                frame.size = content.size;
                win.setFrame_display(frame, true);
                "ok\n".into()
            }
            "network" => {
                let Ok(mut cfg) = Config::load(&name) else { return format!("no VM named {name}\n") };
                let args: Vec<&str> = parts.collect();
                if args.is_empty() {
                    return match ops::net_status(&name) {
                        Some(s) => format!(
                            "mode={}\nstate={}\nname={}\nips={}\nsign_in={}\npeers={}\ndetail={}\nerror={}\n",
                            s.mode, s.state, s.name, s.ips.join(","), s.auth_url, s.peers, s.detail, s.error
                        ),
                        None => format!("mode={}\nstate={}\n", if cfg.overlay.is_empty() { "off" } else { &cfg.overlay }, if self.is_up(&name) { "starting" } else { "vm not running" }),
                    };
                }
                if args.as_slice() == ["enable-private"] {
                    return match self.enable_private_network(&name) {
                        Ok(()) => "Private networking enabled.\n".into(),
                        Err(e) => e + "\n",
                    };
                }
                if args[0] != "off" && (cfg.network != "user" || net_helper_path().is_none()) {
                    return "Enable private networking for this VM in the Network tab first.\n".into();
                }
                if matches!(args[0], "pause" | "resume") {
                    if cfg.overlay.is_empty() {
                        return "no private network is set\n".into();
                    }
                    let paused = args[0] == "pause";
                    if self.is_up(&name) {
                        if let Err(e) = ops::set_net_paused(&cfg, paused) {
                            return e + "\n";
                        }
                    }
                    cfg.overlay_paused = paused;
                    if let Err(e) = cfg.save() {
                        return e.to_string() + "\n";
                    }
                    if self.sel().as_deref() == Some(&name) {
                        self.build_pane();
                    }
                    return format!("{} {}\n", cfg.overlay, if paused { "turned off" } else { "turned on" });
                }
                let mode = if args[0] == "off" { "" } else { args[0] };
                let mut url = cfg.overlay_url.clone();
                let mut key = None;
                let mut i = 1;
                while i < args.len() {
                    match args[i] {
                        "--url" if i + 1 < args.len() => {
                            url = args[i + 1].to_string();
                            i += 1;
                        }
                        "--key" if i + 1 < args.len() => {
                            key = Some(args[i + 1].to_string());
                            i += 1;
                        }
                        "--conf" if i + 1 < args.len() => {
                            if let Err(e) = import_wireguard_conf(&cfg, Path::new(args[i + 1])) {
                                return e + "\n";
                            }
                            i += 1;
                        }
                        other => return format!("unknown option {other}\n"),
                    }
                    i += 1;
                }
                if mode == "wireguard" && !crate::wireguard_conf_file(&cfg).exists() {
                    return "wireguard needs --conf FILE (your provider's wg-quick .conf)\n".into();
                }
                match set_overlay(&mut cfg, mode, &url, key.as_deref()) {
                    Ok(()) => {
                        if self.sel().as_deref() == Some(&name) {
                            self.build_pane();
                        }
                        if self.is_up(&name) { "saved; restart the VM to connect\n".into() } else { "saved; connects when the VM starts\n".into() }
                    }
                    Err(e) => e + "\n",
                }
            }
            "display" => {
                let want = match parts.next() {
                    Some("sharp") => 2u8,
                    Some("fast") => 1u8,
                    _ => return "usage: display NAME sharp|fast\n".into(),
                };
                match Config::load(&name) {
                    Ok(mut cfg) => {
                        if cfg.display_scale != want {
                            cfg.width = cfg.width * want as isize / cfg.display_scale as isize;
                            cfg.height = cfg.height * want as isize / cfg.display_scale as isize;
                            cfg.display_scale = want;
                            let _ = cfg.save();
                        }
                        if self.is_up(&name) { "saved; restart the VM to apply\n".into() } else { "saved\n".into() }
                    }
                    Err(e) => e + "\n",
                }
            }
            "resize-vm" => {
                let w: f64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1280.0);
                let h: f64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(800.0);
                match self.ivars().running.borrow().get(&name) {
                    Some(vm) => {
                        let win = vm.window();
                        let mut frame = win.frame();
                        frame.size = win.frameRectForContentRect(rect(0.0, 0.0, w, h + 40.0)).size;
                        win.setFrame_display(frame, true);
                        "ok\n".into()
                    }
                    None => "not running\n".into(),
                }
            }
            "show-library" => {
                self.window().makeKeyAndOrderFront(None);
                NSApplication::sharedApplication(self.mtm()).activate();
                "ok\n".into()
            }
            "open-workspace" => {
                let valid = parts.next().is_none() && self.open_workspace_link(&name);
                if valid { "ok\n".into() } else { format!("{}\n", sessions::links::UNAVAILABLE) }
            }
            "activity" => {
                if !name.is_empty(){
                    let id=name.as_str();
                    if parts.next().is_some() || !sessions::activity().is_ok_and(|rows|rows.iter().any(|s|s.session==id && s.phase=="ready" && s.policy.browser)){
                        return "Managed browser unavailable.\n".into();
                    }
                    self.open_workspace_browser(id);
                    return "ok\n".into();
                }
                self.show_activity();
                "ok\n".into()
            }
            "snap" => {
                let mut shots: Vec<(PathBuf, Retained<NSView>)> = Vec::new();
                if let Some(v) = self.window().contentView() {
                    shots.push((vms_root().join(".snap-manager.png"), v));
                }
                if let Some(view) = self.ivars().activity.borrow().as_ref().filter(|p|p.visible()).and_then(|_|self.window().contentView()) {
                    shots.push((vms_root().join(".snap-activity.png"), view));
                }
                for (id,p) in self.ivars().workspace_browsers.borrow().iter(){
                    if p.window.isVisible() && p.sequence.is_some() && let Some(view)=p.window.contentView(){
                        shots.push((vms_root().join(format!(".snap-workspace-{id}.png")),view));
                    }
                }
                // The detail pane on its own: the window snapshot can miss scroll-view content.
                if let Some(v) = self.ivars().pane_view.get() {
                    shots.push((vms_root().join(".snap-pane.png"), Retained::into_super(v.clone())));
                }
                if let Some(v) = crate::request_panel::visible_view() {
                    shots.push((vms_root().join(".snap-request.png"), v));
                }
                for (n, w) in self.ivars().running.borrow().iter() {
                    if let Some(v) = w.window().contentView() {
                        shots.push((vms_root().join(format!(".snap-vm-{n}.png")), v));
                    }
                }
                let mut out = String::new();
                for (path, view) in shots {
                    out += &snap_view(&view, &path);
                }
                out
            }
            "popup" | "type" | "drop-files" if !crate::ui_test_hooks() => "UI test hooks are off (start DeskVM with DESKVM_UI_TEST=1)\n".into(),
            "drop-files" => {
                // Test hook: drop Mac files on Apps mode window ID (0: the desktop) at X,Y, like
                // a drop from Finder (window points, or screen fractions for 0).
                let id: u32 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let x: f64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0.5);
                let y: f64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0.5);
                let files: Vec<PathBuf> = parts.map(PathBuf::from).collect();
                if files.is_empty() || !crate::apps::drop_allowed(&name) {
                    return format!("no drop: {} (file drag off, or the VM's helper cannot)\n", if files.is_empty() { "no files" } else { "not allowed" });
                }
                crate::apps::drop_files(&name, id, x, y, files);
                "ok\n".into()
            }
            "popup" => {
                // Test hook: choose item N of a pane popup and send its action, like a click.
                let key = name.clone();
                let idx: isize = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let pop = self.ivars().pane.borrow().popups.iter().find(|(k, _)| **k == key).map(|(_, v)| v.clone());
                match pop {
                    Some(pop) => {
                        pop.selectItemAtIndex(idx);
                        if let Some(action) = pop.action() {
                            let _: bool = unsafe {
                                let app = NSApplication::sharedApplication(self.mtm());
                                msg_send![&*app, sendAction: action, to: pop.target().as_deref(), from: Some(&*pop)]
                            };
                        }
                        "ok\n".into()
                    }
                    None => format!("no popup {key}\n"),
                }
            }
            "type" => {
                // Test hook: focus pane field KEY and type TEXT into it, like the keyboard.
                let key = name.clone();
                let text: Vec<&str> = parts.collect();
                let field = self.ivars().pane.borrow().fields.iter().find(|(k, _)| **k == key).map(|(_, v)| v.clone());
                match field {
                    Some(f) => {
                        let w = self.window();
                        w.makeFirstResponder(Some(&f));
                        match f.currentEditor() {
                            Some(ed) => {
                                let _: () = unsafe { msg_send![&*ed, insertText: &*ns(&text.join(" "))] };
                                "ok\n".into()
                            }
                            None => "field did not take focus\n".into(),
                        }
                    }
                    None => format!("no field {key}\n"),
                }
            }
            "dump" => {
                // The library window's views as text (class, frame, text, state): a check that
                // does not depend on the window being drawable.
                let mut out = String::new();
                // `dump NAME`: that VM's window instead (status bar, first-setup overlay).
                let vm = self.ivars().running.borrow().get(&name).map(|w| w.window().retain());
                let w = match &vm {
                    Some(w) => w,
                    None => self.window(),
                };
                out += &format!(
                    "window canBecomeKey={} key={} firstResponder={}\n",
                    w.canBecomeKeyWindow(),
                    w.isKeyWindow(),
                    w.firstResponder().map(|r| r.class().name().to_string_lossy().to_string()).unwrap_or_default()
                );
                if let Some(v) = w.contentView() {
                    dump_view(&v, 0, &mut out);
                }
                if vm.is_none() {
                    let scroll = self.ivars().pane_scroll.get().unwrap();
                    let pane = self.ivars().pane_view.get().unwrap();
                    let visible = scroll.contentSize();
                    let document = pane.frame().size;
                    out += &format!(
                        "pane viewport {:.0}x{:.0} document {:.0}x{:.0}\n",
                        visible.width, visible.height, document.width, document.height,
                    );
                }
                out
            }
            "quit" => {
                // Not from inside this main-queue block: terminate's wait-for-VMs loop needs
                // the main queue free, or the 60 s force-stop never fires.
                let app = NSApplication::sharedApplication(self.mtm());
                let _: () = unsafe {
                    msg_send![&*app, performSelector: sel!(terminate:), withObject: std::ptr::null::<AnyObject>(), afterDelay: 0.0f64]
                };
                "quitting\n".into()
            }
            _ => format!("unknown command: {line}\n"),
        }
    }
}

pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' || (c.is_control() && c != '\n' && c != '\t') {
            continue;
        }
        out.push(c);
    }
    out
}

#[allow(dead_code)]
fn _unused(_: Duration) {}

include!("workspace_library.rs");
include!("workspace_activity.rs");
include!("workspace_pairing.rs");
include!("agent_setup.rs");
include!("workspace_comparison.rs");
include!("workspace_results.rs");
include!("workspace_adoption.rs");
include!("workspace_browser.rs");
include!("workspace_ui_test.rs");

/// Why this VM cannot draw on the Mac GPU, if it cannot.
fn gpu_available(cfg: &Config) -> Result<(), String> {
    if cfg.distro != "debian" {
        return Err("The Mac GPU is available for Debian (KDE Plasma) VMs.".into());
    }
    if !crate::gpu::supported() {
        return Err("The Mac GPU needs macOS 27 or later (custom Virtio devices).".into());
    }
    if crate::virgl::library_path().is_none() {
        return Err("This deskvm build does not include the VirGL renderer.".into());
    }
    Ok(())
}

fn gpu_status(cfg: &Config, running: bool) -> String {
    let setting = if cfg.gpu == "virgl" { "on" } else { "off" };
    let note = match gpu_available(cfg) {
        Err(why) if cfg.gpu != "virgl" => format!(" ({why})"),
        _ if running && cfg.gpu == "virgl" => {
            if std::fs::read_to_string(cfg.dir.join("gpu.log")).is_ok_and(|l| l.lines().rev().take(4000).any(|x| x.contains("driver ok") && x.contains("virgl"))) {
                " (in use)".to_string()
            } else {
                " (restart the VM to use it)".to_string()
            }
        }
        _ => String::new(),
    };
    format!("Mac GPU: {setting}{note}")
}
