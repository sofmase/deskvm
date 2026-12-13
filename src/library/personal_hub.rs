//! One Library view. Personal actions and agent decisions stay separate.
//! No decision selector is exported on the manager socket. The window keeps no credentials.
use super::*;
use crate::apps::mac_apps;
use crate::personal::{self, Template};
use crate::personal_access::console::{Item, Job, Page, Session, View};
mod catalog;
pub(super) mod home;
use home::{Filter, Snapshot};
mod forms;
mod manifest;
mod vault_ui;
use forms::*;
use personal::vault;

const W: f64 = 828.;
const H: f64 = 548.;
const PAGE: usize = 6;

#[derive(Clone)]
enum Action {
    List(usize),
    Instances(String, usize),
    Fresh(String),
    NewAgent,
    Chat(String),
    Plugin,
    VaultStart,
    VaultProject,
    Vaults(Option<String>),
    BeginVault(Option<String>, vault::Provider),
    CancelVault,
    Browser,
    Terminal,
    Check,
    Import,
    Manifest(Option<String>),
    Definition(String),
    Filter(Filter),
    Run(String, String),
    History,
    Activity,
    Reuse(String),
    Extras,
    Technical(String),
    Storage(String),
    Warm(String),
    Connections,
    New,
    Catalog(usize),
    AddToCatalog(String),
    ReviewProfile(String),
    NewProfile(&'static str),
    ReviseProfile(String),
    ExportProfile(String),
    RemoveProfile(String),
    StartProfile(String),
    Open(String),
    Setup(String),
    Save(String),
    Shortcut(String),
    Edit(String),
    Compare(String),
    Policy(String),
    Connect(String),
    Fetch(Session, Job),
    Detail(Session, Item),
}
impl Action {
    fn vm(&self) -> Option<&str> {
        match self {
            Self::Vaults(Some(v))
            | Self::BeginVault(Some(v), _)
            | Self::Open(v)
            | Self::Reuse(v)
            | Self::Technical(v)
            | Self::Storage(v)
            | Self::Manifest(Some(v))
            | Self::Warm(v)
            | Self::Setup(v)
            | Self::AddToCatalog(v)
            | Self::Save(v)
            | Self::Shortcut(v)
            | Self::Edit(v)
            | Self::Compare(v)
            | Self::Policy(v)
            | Self::Connect(v) => Some(v),
            Self::Fetch(s, _) | Self::Detail(s, _) => Some(&s.vm),
            _ => None,
        }
    }
}
type ButtonAction = (Retained<NSButton>, Action, Option<String>);
struct Hub {
    scroll: Retained<NSScrollView>,
    frames: Vec<NSRect>,
    filter: Filter,
    section: isize,
    actions: Vec<ButtonAction>,
    // A click for a prior page or an old reply must never act on the row now at its index.
    generation: u64,
    list: Option<usize>,
    states: Snapshot,
}
thread_local! { static HUB:RefCell<Option<Hub>>=const{RefCell::new(None)}; }

struct Screen<'a> {
    m: &'a Manager,
    body: Retained<FlippedView>,
    buttons: Vec<ButtonAction>,
    section: isize,
}
impl<'a> Screen<'a> {
    fn new(m: &'a Manager, title: &str, detail: &str) -> Self {
        let s = Self {
            m,
            body: flipped(m.mtm(), rect(0., 0., W, H)),
            buttons: vec![],
            section: 0,
        };
        s.text(24., 16., 596., title, 23., true, false);
        if !detail.is_empty() {
            s.text(24., 51., W - 48., detail, 13., false, true);
        }
        s
    }
    fn text(
        &self,
        x: f64,
        y: f64,
        width: f64,
        value: &str,
        size: f64,
        bold: bool,
        secondary: bool,
    ) {
        let field = label(value, size, bold, secondary, self.m.mtm());
        field.setFrame(rect(x, y, width, size + 8.));
        field.setToolTip(Some(&ns(value)));
        if let Some(c) = field.cell() {
            c.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
        }
        self.body.addSubview(&field);
    }
    fn line(&self, y: f64) {
        let line = NSBox::initWithFrame(NSBox::alloc(self.m.mtm()), rect(24., y, W - 48., 1.));
        line.setBoxType(NSBoxType::Separator);
        self.body.addSubview(&line);
    }
    fn primary(&mut self, x: f64, y: f64, width: f64, caption: &str, action: Action) {
        self.button(x, y, width, caption, action);
        if let Some((button, ..)) = self.buttons.last() {
            button.setBezelColor(Some(&objc2_app_kit::NSColor::controlAccentColor()));
        }
    }
    fn button(&mut self, x: f64, y: f64, w: f64, title: &str, action: Action) {
        let b = make_button(title, sel!(personalHubAction:), self.m, self.m.mtm());
        b.setFrame(rect(x, y, w, 30.));
        self.body.addSubview(&b);
        let identity = action.vm().and_then(|vm| personal::instance(vm).ok());
        self.buttons.push((b, action, identity));
    }
    fn commit(self, list: Option<usize>) -> u64 {
        let generation = HUB.with(|cell| {
            let mut slot = cell.borrow_mut();
            let hub = slot.as_mut().unwrap();
            hub.generation = hub.generation.wrapping_add(1);
            hub.list = list;
            hub.section = self.section;
            hub.actions = self.buttons;
            if hub.scroll.isHidden() {
                hub.actions.clear();
                hub.list = None;
                return hub.generation;
            }
            hub.frames = self.body.subviews().iter().map(|v| v.frame()).collect();
            hub.scroll.setDocumentView(Some(&self.body));
            hub.fit();
            self.body.scrollPoint(NSPoint::new(0., 0.));
            hub.generation
        });
        self.m.refresh_navigation();
        generation
    }
    fn page(&mut self, offset: usize, more: bool, select: impl Fn(usize) -> Action) {
        if offset > 0 {
            self.button(575., 506., 108., "Previous", select(offset - PAGE))
        }
        if more {
            self.button(691., 506., 112., "Next", select(offset + PAGE))
        }
    }
}
impl Manager {
    fn setup(&self, vm: &str, t: &Template) {
        let subject = if let Some((alias, share)) = t.binding() {
            format!("Service check  ·  {share} via {alias}")
        } else if t.id() == "foot" {
            "Linux terminal".into()
        } else if t.site().is_empty() {
            "Firefox  ·  Blank page".into()
        } else {
            format!("Firefox  ·  {}", t.site())
        };
        let mut s = Screen::new(self, &mac_apps::personal_label(vm, t), &subject);
        s.button(643., 14., 165., "‹ Workspaces", Action::List(0));
        s.primary(19., 84., 137., "Open", Action::Open(vm.into()));
        s.button(
            168.,
            84.,
            178.,
            "Mac Shortcut…",
            Action::Shortcut(vm.into()),
        );
        if t.current_image() {
            s.button(369., 84., 198., "New instance…", Action::Fresh(t.digest()));
        }
        if !self.is_up(vm) && !crate::suspend_file_exists(vm) {
            s.button(
                575.,
                84.,
                202.,
                "Prepare in background…",
                Action::Warm(vm.into()),
            );
        }
        s.line(144.);
        s.text(24., 169., 744., "Access", 16., true, false);
        if t.binding().is_some() {
            s.text(
                24.,
                201.,
                757.,
                "Request a check or set the approval policy for this service.",
                13.,
                false,
                true,
            );
            s.button(19., 235., 155., "Requests…", Action::Connect(vm.into()));
            s.button(
                184.,
                235.,
                230.,
                "Draft Access Policy…",
                Action::Policy(vm.into()),
            );
        } else {
            let can_send = t.id() == "foot" || !t.site().is_empty();
            let note = if t.id() == "foot" {
                "Send a vault field to one command. That command can copy it."
            } else if can_send {
                "Review the login and the site in the vault before sending anything."
            } else {
                "To use a vault login, create a browser with a start site."
            };
            s.text(24., 201., 757., note, 13., false, true);
            if can_send {
                s.button(
                    19.,
                    235.,
                    178.,
                    "Use Secret…",
                    Action::Vaults(Some(vm.into())),
                );
            }
            if t.id() == "foot" {
                s.button(210., 235., 168., "Approvals…", Action::Connect(vm.into()));
            }
        }
        s.text(
            24.,
            278.,
            763.,
            "Standard outbound network · Clipboard and shared folders off",
            12.,
            false,
            true,
        );
        s.text(
            24.,
            301.,
            763.,
            "Files and sign-ins persist. Sign out at the provider when finished.",
            12.,
            false,
            true,
        );
        if let Some(g) = &t.guidance {
            for (i, line) in [
                format!("Purpose   {}", g.purpose),
                format!("Use when   {}", g.use_when),
                format!("Stop when   {}", g.stop_when),
            ]
            .iter()
            .enumerate()
            {
                s.text(24., 333. + i as f64 * 25., 759., line, 13., false, false);
            }
            s.text(
                24.,
                411.,
                759.,
                "Guidance only. The Mac controls this workspace.",
                12.,
                false,
                true,
            );
        }
        s.line(454.);
        s.button(
            19.,
            471.,
            212.,
            "Reuse & updates…",
            Action::Reuse(vm.into()),
        );
        s.button(
            245.,
            471.,
            213.,
            "Technical details…",
            Action::Technical(vm.into()),
        );
        s.button(474., 471., 154., "VM storage…", Action::Storage(vm.into()));
        if t.current_image() {
            s.button(
                641.,
                471.,
                167.,
                "Manifest…",
                Action::Manifest(Some(vm.into())),
            );
        } else {
            s.text(639., 475., 162., "Older base image", 12., true, false);
        }
        s.commit(None);
    }

    fn reuse(&self, vm: &str, t: &Template) {
        let mut s = Screen::new(self, "Reuse & updates", &mac_apps::personal_label(vm, t));
        s.button(646., 14., 162., "‹ Details", Action::Setup(vm.into()));
        s.line(88.);
        s.text(24., 115., 734., "Save these settings", 17., true, false);
        s.text(
            24.,
            145.,
            756.,
            "A profile excludes files and logins. Check names and sites before sharing.",
            13.,
            false,
            true,
        );
        s.button(
            19.,
            182.,
            173.,
            "Save to setups",
            Action::AddToCatalog(vm.into()),
        );
        s.button(204., 182., 175., "Export Profile…", Action::Save(vm.into()));
        s.line(246.);
        s.text(24., 274., 748., "Create a new version", 17., true, false);
        s.text(
            24.,
            306.,
            765.,
            "The new version starts with a fresh disk. Your original keeps its files and sign-ins.",
            13.,
            false,
            true,
        );
        s.button(19., 343., 174., "New Revision…", Action::Edit(vm.into()));
        s.button(
            204.,
            343.,
            189.,
            "Compare Update…",
            Action::Compare(vm.into()),
        );
        s.commit(None);
    }
    pub(super) fn act_personal(&self, sender: &NSButton) {
        let action = HUB.with(|c| {
            let hub = c.borrow();
            let h = hub.as_ref().filter(|h| h.visible())?;
            h.actions
                .iter()
                .find(|(b, _, _)| std::ptr::eq(&**b, sender))
                .map(|(_, a, id)| (a.clone(), id.clone()))
        });
        let Some((action, identity)) = action else {
            return;
        };
        if let Some(vm) = action.vm()
            && !identity
                .as_ref()
                .is_some_and(|expected| personal::instance(vm).is_ok_and(|id| id == *expected))
        {
            self.personal_list(0);
            self.alert("Workspace changed", "Choose the current machine again.");
            return;
        }
        if let Err(e) = self.handle_personal(action, identity.unwrap_or_default()) {
            self.alert("Workspaces", &e)
        }
    }
    fn handle_personal(&self, action: Action, identity: String) -> Result<(), String> {
        let mtm = self.mtm();
        match action {
            Action::List(page) => self.personal_list(page),
            Action::VaultStart => self.vault_start(),
            Action::VaultProject => {
                self.open_agent_section(LibraryPage::Connections);
                self.start_project(true);
            }
            Action::Vaults(vm) => self.show_vaults(vm),
            Action::BeginVault(vm, provider) => self.begin_vault(vm, provider)?,
            Action::CancelVault => {
                vault::cancel();
                self.personal_list(0);
            }
            Action::Browser | Action::Terminal | Action::Check => {
                let creating = mac_apps::creating();
                match action {
                    Action::Browser => mac_apps::personal_dialog(false, mtm),
                    _ => new_terminal(self, matches!(action, Action::Check))?,
                }
                if !creating && mac_apps::creating() && home::selected() {
                    self.select_filter(Filter::All);
                }
            }
            Action::Definition(id) => self.definition_view(&id)?,
            Action::Manifest(vm) => self.configure_manifest(vm.as_deref())?,
            Action::Import => self.import_setup()?,
            Action::New => self.new_workspace(),
            Action::Instances(id, page) => self.instances(&id, page),
            Action::Fresh(pin) => self.fresh(&pin)?,
            Action::Chat(pin) => self.use_in_chat(&pin)?,
            Action::Plugin => self.agent_setup(),
            Action::NewAgent => {
                self.open_agent_section(LibraryPage::Connections);
                self.start_project(false);
            }
            Action::Filter(filter) => self.select_filter(filter),
            Action::Reuse(vm) => self.reuse(&vm, &personal::get(&vm)?),
            Action::Extras => self.more_starters(),
            Action::Storage(vm) => self.open_vm_storage(&vm),
            Action::Warm(vm) => {
                let key = personal::instance(&vm)?;
                if confirm(self,"Prepare this instance?", "Start its Linux VM with networking. It uses memory until stopped. DeskVM will not request a browser or terminal window. Open the app when you need it.",&["Prepare"]).is_some(){
                    self.warm_workspace(&vm,&key)?;
                    self.personal_list(0);
                }
            }
            Action::Technical(vm) => {
                let t = personal::get(&vm)?;
                self.alert(
                    "Workspace information",
                    &format!(
                        "{}\n\nVM name  {vm}\nRevision  {}\nProfile SHA-256\n{}",
                        t.summary(),
                        t.revision(),
                        t.digest()
                    ),
                );
            }
            Action::Connections => self.open_agent_section(LibraryPage::Connections),
            Action::Activity => self.show_activity(),
            Action::History => self.open_agent_section(LibraryPage::History),
            Action::Run(id, run) => {
                let valid = sessions::workspace_shortcuts()
                    .is_ok_and(|rows| rows.iter().any(|s| s.session == id && s.run == run));
                if !valid {
                    self.personal_list(0);
                    return Ok(());
                }
                self.open_agent_section(LibraryPage::Detail(id));
            }
            Action::Catalog(n) => self.catalog(n)?,
            Action::AddToCatalog(vm) => self.offer_profile(personal::get(&vm)?)?,
            Action::ReviewProfile(pin) => self.profile_details(&pin)?,
            Action::NewProfile("") => {
                if let Some(i) = confirm(
                    self,
                    "What should this profile open?",
                    "A saved setup can be reused without sharing files or sign-ins.",
                    &["Browser", "Terminal", "Service check"],
                ) {
                    self.edit_personal_profile(["browser", "terminal", "check"][i], None)?;
                }
            }
            Action::NewProfile(kind) => self.edit_personal_profile(kind, None)?,
            Action::ReviseProfile(pin) => {
                self.edit_personal_profile("", Some(personal::profiles::get_profile(&pin)?))?
            }
            Action::ExportProfile(pin) => mac_apps::save_definition(
                "workspace-profile",
                &personal::profiles::get_profile(&pin)?,
                mtm,
            ),
            Action::RemoveProfile(pin) => self.remove_profile(&pin)?,
            Action::StartProfile(pin) => self.start_profile(&pin)?,

            Action::Open(vm) => mac_apps::reopen(&vm, mtm),
            Action::Setup(vm) => self.setup(&vm, &personal::get(&vm)?),
            Action::Save(vm) => mac_apps::save_template_dialog(&vm, mtm),
            Action::Shortcut(vm) => {
                let t = personal::get(&vm)?;
                let s = Screen::new(
                    self,
                    "Preparing the shortcut…",
                    "The app will appear in Finder when it is ready.",
                );
                let generation = s.commit(None);
                std::thread::spawn(move || {
                    let result = if personal::instance(&vm).ok().as_ref() == Some(&identity) {
                        mac_apps::save_personal(&vm, &t)
                    } else {
                        Err("Workspace changed.".into())
                    };
                    DispatchQueue::main().exec_async(move || {
                        if !visible(generation) {
                            return;
                        }
                        MANAGER.with(|cell| {
                            if let Some(m) = cell.get().filter(|m| !m.is_quitting()) {
                                m.personal_list(0);
                                if personal::instance(&vm).ok().as_ref() != Some(&identity) {
                                    return;
                                }
                                match result {
                                    Ok(path) => reveal(&path),
                                    Err(e) => {
                                        let mut s =
                                            Screen::new(m, "Could not repair the shortcut", &e);
                                        s.button(
                                            21.,
                                            102.,
                                            176.,
                                            "All Workspaces",
                                            Action::List(0),
                                        );
                                        s.commit(None);
                                    }
                                }
                            }
                        })
                    });
                });
            }
            Action::Edit(vm) => revise(self, &vm, true)?,
            Action::Compare(vm) => revise(self, &vm, false)?,
            Action::Policy(vm) => draft(self, &vm)?,
            Action::Connect(vm) => {
                let t = personal::get(&vm)?;
                if !self.is_up(&vm) {
                    return Err("Open this workspace first. Wait until its terminal is ready and its SSH alias has been enrolled.".into());
                }
                let mut consent = false;
                let reviewer = if t.binding().is_none() {
                    match confirm(
                        self,
                        "Which requests do you want to review?",
                        "Use the independent terminal enrolled for this role. The service checks your identity. You cannot approve your own request.",
                        &["Record Owner", "My Agent"],
                    ) {
                        Some(0) => (),
                        Some(1) => consent = true,
                        _ => return Ok(()),
                    }
                    let Some(alias) = self.ask(
                        if consent { "Open my agent requests" } else { "Open owner approvals" },
                        "Enter the SSH alias enrolled for this role on a separate trusted review device. Never use an agent or requester’s workspace.",
                        "Open Inbox",
                        "",
                    ) else { return Ok(()) };
                    Some(alias)
                } else {
                    None
                };
                let mut session = Session::new(&vm, &t, reviewer, identity)?;
                if consent {
                    session.view = View::Consent;
                }
                self.fetch(session, Job::Refresh);
            }
            Action::Fetch(session, job) => {
                if matches!(job, Job::Request) {
                    let message = format!(
                        "{}\nWorkspace  {}\n\nThe service records your identity. Run the check separately after approval.",
                        session.subject, session.vm
                    );
                    if confirm(self, "Request one health check?", &message, &["Request"]).is_none()
                    {
                        return Ok(());
                    }
                }
                self.fetch(session, job)
            }
            Action::Detail(session, item) => self.review_item(session, item),
        }
        Ok(())
    }
}

impl Manager {
    fn fetch(&self, session: Session, job: Job) {
        let s = Screen::new(
            self,
            "Contacting the service…",
            "Wait for the result before retrying. Closing this window does not cancel a submitted operation.",
        );
        s.text(
            24.,
            113.,
            760.,
            &format!("Workspace   ·   {}", session.vm),
            15.,
            true,
            false,
        );
        let generation = s.commit(None);
        std::thread::spawn(move || {
            let reply = session.perform(job);
            DispatchQueue::main().exec_async(move || {
                if !visible(generation) {
                    return;
                }
                MANAGER.with(|cell| {
                    if let Some(m) = cell.get().filter(|m| !m.is_quitting()) {
                        if session.current() {
                            m.access_page(session, reply)
                        } else {
                            m.personal_list(0)
                        }
                    }
                })
            })
        });
    }
    fn access_page(&self, session: Session, reply: Result<(String, Page), String>) {
        let owner = session.reviewer.is_some();
        let title = match (session.view, owner) {
            (View::Shares, _) => "Shared records",
            (View::Inbox, _) => "Approval inbox",
            (View::Consent, _) => "My agent requests",
            (View::History, true) => "Owner history",
            _ => "My requests",
        };
        let caption = if let Some(alias) = &session.reviewer {
            format!(
                "Review terminal   ·   {}   ·   {}   ·   Current policy versions only",
                session.vm, alias
            )
        } else {
            format!(
                "{}   ·   {}   ·   Refresh to see decisions.",
                session.vm, session.subject
            )
        };
        let mut s = Screen::new(self, title, &caption);
        s.button(655., 16., 153., "All Workspaces", Action::List(0));
        let go = |view, offset| Action::Fetch(session.at(view, offset), Job::Refresh);
        if session.view == View::Consent {
            s.text(
                25.,
                90.,
                635.,
                "Consent sends the request to the record owner for a separate decision.",
                13.,
                false,
                true,
            );
        } else if owner {
            for (i, (title, view)) in [
                ("Inbox", View::Inbox),
                ("History", View::History),
                ("Shared Records", View::Shares),
            ]
            .into_iter()
            .enumerate()
            {
                s.button(19. + i as f64 * 151., 82., 145., title, go(view, 0))
            }
        } else if reply.as_ref().is_ok_and(|(_, p)| p.can_request) {
            s.button(
                19.,
                82.,
                166.,
                "Request Check…",
                Action::Fetch(session.at(session.view, 0), Job::Request),
            );
        }
        s.button(687., 82., 121., "Refresh", go(session.view, 0));
        s.line(126.);
        match reply {
            Err(error) => {
                s.text(
                    24.,
                    170.,
                    770.,
                    "Could not refresh the service view",
                    17.,
                    true,
                    false,
                );
                let explain = NSTextField::wrappingLabelWithString(&ns(&error), self.mtm());
                explain.setFrame(rect(24., 216., 751., 113.));
                s.body.addSubview(&explain);
                s.text(24.,342.,775.,"Check that the VM is running, the service is up to date and the SSH alias is enrolled in the guest.",13.,false,true);
            }
            Ok((result, page)) => {
                if !owner && !page.can_request {
                    s.text(
                        24.,
                        89.,
                        605.,
                        "This policy has expired. Contact the service operator.",
                        13.,
                        false,
                        true,
                    );
                }
                if page.items.is_empty() {
                    s.text(
                        24.,
                        175.,
                        754.,
                        match session.view {
                            View::Inbox | View::Consent => "No pending requests",
                            View::History => "No requests on this page",
                            View::Shares => "No shared records on this page",
                        },
                        17.,
                        true,
                        false,
                    );
                }
                for (i, item) in page.items.into_iter().enumerate() {
                    let y = 126. + 61. * i as f64;
                    let who = item.actor.as_deref().unwrap_or("Shared record");
                    let subject = match &item.on_behalf_of {
                        Some(person) => format!("{who} for {person}"),
                        None => who.to_owned(),
                    };
                    let heading = format!("{}   ·   {}   ·   {}", item.share, subject, item.state);
                    s.text(24., y + 8., 620., &heading, 15., true, false);
                    let detail = if let Some(id) = &item.request {
                        format!(
                            "{}   ·   {}   ·   v{}",
                            &id[..10],
                            stamp(item.started_at.unwrap_or_default()),
                            item.version
                        )
                    } else {
                        format!(
                            "{}   ·   v{}",
                            item.target.as_deref().unwrap_or_default(),
                            item.version
                        )
                    };
                    s.text(24., y + 32., 630., &detail, 12., false, true);
                    let title = match session.view {
                        View::Inbox | View::Consent => "Review…",
                        View::Shares => "Manage…",
                        _ if !owner && item.state == "approved" => "Run Check…",
                        _ => "Details…",
                    };
                    s.button(
                        663.,
                        y + 15.,
                        145.,
                        title,
                        Action::Detail(session.clone(), item),
                    );
                    s.line(y + 61.);
                }
                let note = if result.is_empty() {
                    "Results reflect the last refresh. The service checks permission again at use."
                } else {
                    &result
                };
                s.text(24., 511., 545., note, 12., false, result.is_empty());
                s.page(session.offset as usize, page.more, |n| {
                    go(session.view, n as u32)
                });
            }
        }
        s.commit(None);
    }
    fn review_item(&self, session: Session, item: Item) {
        let mut details = format!(
            "Share   {}   ·   version {}\nOperation   Service health check\nState   {}\nExpires   {}",
            item.share,
            item.version,
            item.state,
            stamp(item.expires_at)
        );
        if session.view == View::Consent {
            details += &format!(
                "\nDestination   {}",
                item.target.as_deref().unwrap_or_default()
            );
        } else if let Some(t) = &item.target {
            details += &format!(
                "\nDestination   {t}\nProvider   {}\nRecord ID   {}",
                item.provider.as_deref().unwrap_or_default(),
                item.record.as_deref().unwrap_or_default()
            );
        }
        if let Some(actor) = &item.actor {
            details += &format!("\nRequested by   {actor}")
        }
        if let Some(person) = &item.on_behalf_of {
            details += &format!("\nActing for   {person}")
        }
        if let Some(by) = &item.decided_by {
            details += &format!(
                "\nDecision by   {by}   ·   {}",
                stamp(item.decided_at.unwrap_or_default())
            )
        }
        if let Some(id) = &item.request {
            details += &format!("\nRequest   {id}")
        }
        details += &format!("\nProfile SHA-256\n{}", item.template_sha256);
        let job = match (session.reviewer.is_some(), session.view, item.request) {
            (true, View::Consent, Some(id)) if item.state == "consent_required" => {
                details += "\n\nConsent lets this agent request one check on your behalf. The record owner must still approve it.";
                match confirm(
                    self,
                    "Let my agent request this check?",
                    &details,
                    &["Consent Once", "Decline"],
                ) {
                    Some(0) => Job::Consent(id),
                    Some(1) => Job::Decline(id),
                    _ => return,
                }
            }
            (true, View::Inbox, Some(id)) if item.state == "pending" => {
                details += "\n\nApproval allows one check by the named requester before expiry.";
                match confirm(
                    self,
                    "Review one request",
                    &details,
                    &["Approve Once", "Deny"],
                ) {
                    Some(0) => Job::Approve(id),
                    Some(1) => Job::Deny(id),
                    _ => return,
                }
            }
            (true, View::Shares, None) => {
                details += "\n\nRevoking this version ends access for everyone on this share. A dispatched read may finish. Restoring access requires a new policy.";
                if confirm(self, "Manage shared record", &details, &["Revoke Share"]).is_none() {
                    return;
                }
                Job::Revoke(item.share, item.version)
            }
            (false, View::History, Some(id)) if item.state == "approved" => {
                if confirm(self, "Run this approved check?", &details, &["Run Once"]).is_none() {
                    return;
                }
                Job::Use(id)
            }
            _ => {
                confirm(self, "Request details", &details, &[]);
                return;
            }
        };
        self.fetch(session.at(session.view, 0), job);
    }
}
fn stamp(seconds: u64) -> String {
    if seconds > 253402300799 {
        return "Invalid date".into();
    }
    objc2_foundation::NSDate::dateWithTimeIntervalSince1970(seconds as f64)
        .description()
        .to_string()
}

fn visible(generation: u64) -> bool {
    HUB.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|h| h.generation == generation && h.visible())
    })
}
