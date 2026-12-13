//! The Library home combines identity and navigation only. Choosing a run is
//! never a request for control. Keep the two kinds of authority separate.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::library) enum Filter {
    #[default]
    All,
    Attention,
    Running,
}

pub(super) use super::super::workspaces::Snapshot;
use super::super::workspaces::{self, Instance, Workspace};

impl Hub {
    pub(super) fn visible(&self) -> bool {
        !self.scroll.isHidden() && self.scroll.window().is_some_and(|w| w.isVisible())
    }

    pub(super) fn fit(&self) {
        let Some(body) = self.scroll.documentView() else {
            return;
        };
        let bounds = self.scroll.contentSize();
        let width = bounds.width.max(650.);
        let scale = (width / W).min(1.4);
        let left = (width - W * scale) / 2.;
        body.setFrameSize(NSSize::new(width, H.max(bounds.height)));
        // Keep the system font and native control height at every window size.
        // Derive each layout from the initial frames to prevent rounding drift.
        for (view, original) in body.subviews().iter().zip(&self.frames) {
            let x = (original.origin.x * scale + left).round();
            let right = ((original.origin.x + original.size.width) * scale + left).round();
            view.setFrame(rect(x, original.origin.y, right - x, original.size.height));
        }
    }
}

pub(in crate::library) fn selected() -> bool {
    HUB.with(|c| c.borrow().as_ref().is_some_and(|h| !h.scroll.isHidden()))
}

pub(in crate::library) fn section() -> isize {
    HUB.with(|c| c.borrow().as_ref().map(|h| h.section).unwrap_or_default())
}

pub(in crate::library) fn fit() {
    HUB.with(|c| {
        if let Some(h) = c.borrow().as_ref().filter(|h| !h.scroll.isHidden()) {
            h.fit();
        }
    });
}

pub(in crate::library) fn leave() {
    HUB.with(|c| {
        if let Some(h) = c.borrow_mut().as_mut().filter(|h| !h.scroll.isHidden()) {
            h.generation = h.generation.wrapping_add(1);
            h.list = None;
            h.states = Snapshot::default();
            h.actions.clear();
            h.frames.clear();
            h.scroll.setHidden(true);
            h.scroll.setDocumentView(None);
        }
    });
}

/// Expose only navigation controls to the existing owner-side UI fixture.
pub(in crate::library) fn shortcuts() -> Vec<Retained<NSButton>> {
    HUB.with(|c| {
        let slot = c.borrow();
        let Some(h) = slot.as_ref().filter(|h| h.visible() && h.list.is_some()) else {
            return Vec::new();
        };
        h.actions
            .iter()
            .filter(|(_, a, _)| matches!(a, Action::Run(..)))
            .map(|(b, _, _)| b.clone())
            .collect()
    })
}

pub(in crate::library) fn draft_button(target:Option<&str>) -> Option<Retained<NSButton>> {
    HUB.with(|c| {
        let slot = c.borrow();
        let h = slot.as_ref().filter(|h| h.visible())?;
        h.actions
            .iter()
            .find(|(_, a, _)| match target{
                None=>matches!(a, Action::New | Action::NewAgent),
                Some("browser")=>matches!(a,Action::Browser),
                Some("terminal")=>matches!(a,Action::Terminal),
                Some(pin)=>matches!(a,Action::Definition(id) if id==pin),
            })
            .map(|(b, _, _)| b.clone())
    })
}

pub(in crate::library) fn filter_button(index: usize) -> Option<Retained<NSButton>> {
    let filter = *[Filter::All, Filter::Attention, Filter::Running].get(index)?;
    HUB.with(|c| {
        let slot = c.borrow();
        let h = slot.as_ref().filter(|h| h.visible() && h.list.is_some())?;
        h.actions
            .iter()
            .find(|(_, a, _)| matches!(a,Action::Filter(f) if *f==filter))
            .map(|(b, _, _)| b.clone())
    })
}

pub(in crate::library) fn location() -> Option<(Filter, usize)> {
    HUB.with(|c| {
        let slot = c.borrow();
        let h = slot.as_ref().filter(|h| h.visible())?;
        Some((h.filter, h.list?))
    })
}

impl Manager {
    pub(crate) fn show_personal_hub(&self) {
        self.restore_home(Filter::All, 0);
    }

    pub(in crate::library) fn restore_home(&self, filter: Filter, offset: usize) {
        self.leave_workspace_page();
        let win = self.window();
        let mtm = self.mtm();
        let host = win.contentView().unwrap();
        let size = host.bounds().size;
        let frame = rect(SIDEBAR_W + 1., 0., size.width - SIDEBAR_W - 1., size.height);
        HUB.with(|cell| {
            let mut slot = cell.borrow_mut();
            let hub = slot.get_or_insert_with(|| {
                let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
                scroll.setHasVerticalScroller(true);
                scroll.setAutohidesScrollers(true);
                scroll.setDrawsBackground(true);
                scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
                scroll.setAutoresizingMask(
                    NSAutoresizingMaskOptions::ViewWidthSizable
                        | NSAutoresizingMaskOptions::ViewHeightSizable,
                );
                host.addSubview(&scroll);
                Hub {
                    scroll,
                    actions: vec![],
                    generation: 0,
                    list: None,
                    states: Snapshot::default(),
                    filter: Filter::All,
                    section: 0,
                    frames: vec![],
                }
            });
            hub.filter = filter;
            hub.scroll.setFrame(frame);
            hub.scroll.setHidden(false);
        });
        self.ivars().detail.get().unwrap().setHidden(true);
        self.ivars().empty.get().unwrap().setHidden(true);
        self.ivars().sidebar.get().unwrap().setHidden(false);
        win.setTitle(&ns("DeskVM — Workspaces"));
        win.makeFirstResponder(None);
        self.personal_list(offset);
        self.refresh_sidebar();
        if win.isMiniaturized() {
            win.deminiaturize(None);
        }
        self.show_library();
    }

    pub(crate) fn refresh_personal_hub(&self) {
        let page = HUB.with(|c| {
            c.borrow()
                .as_ref()
                .filter(|h| h.visible())
                .and_then(|h| h.list)
        });
        if let Some(page) = page {
            let states = Snapshot::read(Some(self));
            if HUB.with(|c| c.borrow().as_ref().is_some_and(|h| h.states != states)) {
                self.draw_home(page, states);
            }
        }
    }

    pub(super) fn personal_list(&self, start: usize) {
        self.draw_home(start, Snapshot::read(Some(self)));
    }

    pub(super) fn select_filter(&self, filter: Filter) {
        HUB.with(|cell| {
            if let Some(h) = cell.borrow_mut().as_mut() {
                h.filter = filter;
            }
        });
        self.personal_list(0);
    }

    fn draw_home(&self, start: usize, snapshot: Snapshot) {
        let filter = HUB.with(|c| c.borrow().as_ref().map(|h| h.filter).unwrap_or_default());
        let mut s = Screen::new(self, "Workspaces", "");
        if snapshot.workspaces.is_empty() && filter == Filter::All {
            s.text(
                24.,
                54.,
                756.,
                "Create your first workspace",
                15.,
                false,
                true,
            );
            s.starters();
            if snapshot.unavailable {
                s.text(
                    24.,
                    460.,
                    760.,
                    "Some workspaces are unavailable.",
                    13.,
                    false,
                    true,
                );
            }
            s.commit(Some(0));
        } else {
            s.primary(616., 14., 192., "New Workspace…", Action::New);
            let mut x = 19.;
            for (kind, title, width) in [
                (Filter::All, "All", 75.),
                (Filter::Attention, "Needs attention", 186.),
                (Filter::Running, "Running", 118.),
            ] {
                s.button(x, 61., width, title, Action::Filter(kind));
                let b = &s.buttons.last().unwrap().0;
                b.setButtonType(objc2_app_kit::NSButtonType::PushOnPushOff);
                b.setState(if filter == kind { 1 } else { 0 });
                b.setBordered(filter == kind);
                x += width + 4.;
            }
            s.button(674., 61., 134., "History", Action::History);
            s.buttons.last().unwrap().0.setBordered(false);
            // A pending decision belongs to one exact conversation. Keep live
            // sessions directly actionable even when they share a definition.
            let mut rows = Vec::new();
            for w in &snapshot.workspaces {
                if w.agent_run() && !w.instances.is_empty() && (!w.saved || w.attention()) {
                    for i in &w.instances {
                        rows.push(Workspace {
                            instances: vec![i.clone()],
                            ..w.clone()
                        });
                    }
                } else {
                    rows.push(w.clone());
                }
            }
            rows.retain(|w| match filter {
                Filter::Attention => w.attention(),
                Filter::Running => w.running(),
                Filter::All => true,
            });
            rows.sort_by_key(|w| (!w.attention(), !w.running()));
            let offset = if start < rows.len() { start } else { 0 };
            if rows.is_empty() {
                s.text(
                    24.,
                    165.,
                    720.,
                    if filter == Filter::Attention {
                        "Nothing needs your attention"
                    } else {
                        "No workspaces running"
                    },
                    19.,
                    true,
                    false,
                );
                s.button(19., 217., 152., "Show all", Action::Filter(Filter::All));
            }
            let count = rows.len().saturating_sub(offset).min(PAGE);
            if count > 0 {
                s.group(109., count as f64 * 63.);
            }
            for (index, w) in rows.iter().skip(offset).take(PAGE).enumerate() {
                let y = 109. + 63. * index as f64;
                if index > 0 {
                    s.line(y);
                }
                let duplicate = rows
                    .iter()
                    .any(|other| other.name == w.name && other.id != w.id);
                let same_client = rows.iter().filter(|other| other.id == w.id).count() > 1;
                let name = if same_client {
                    format!(
                        "{} · {}",
                        w.name,
                        w.instances[0].run.chars().take(8).collect::<String>()
                    )
                } else if duplicate {
                    format!("{} · {}", w.name, &w.id[..8])
                } else {
                    w.name.clone()
                };
                let (icon, color) = match w.kind.as_str() {
                    _ if w.attention() => {
                        ("exclamationmark.circle.fill", NSColor::systemOrangeColor())
                    }
                    "Agent" => ("folder.badge.person.crop", NSColor::systemPurpleColor()),
                    "Browser" => ("globe", NSColor::systemBlueColor()),
                    _ => ("terminal", NSColor::systemGreenColor()),
                };
                s.symbol(34., y + 14., 18., icon, &color);
                s.text(
                    91.,
                    y + 9.,
                    if w.agent_run() && w.saved { 228. } else { 328. },
                    &name,
                    14.,
                    true,
                    false,
                );
                let hint = match w.instances.as_slice() {
                    [] if w.draft => "Agent · No access granted".into(),
                    [] if w.chat_request => "Agent · Ready for a task".into(),
                    [] if w.agent_run() => "Agent · Saved in the original chat".into(),
                    [] => format!("{} · Ready to start", w.kind),
                    [one] if w.agent_run() && one.name != w.name => format!("Agent · {}", one.name),
                    [_] => w.kind.clone(),
                    many => format!("{} · {} instances", w.kind, many.len()),
                };
                s.text(
                    91.,
                    y + 32.,
                    if w.agent_run() && w.saved { 228. } else { 328. },
                    &hint,
                    12.,
                    false,
                    true,
                );
                if w.agent_run() && w.saved && !w.draft {
                    s.button(
                        322.,
                        y + 16.,
                        88.,
                        "Setup…",
                        Action::Definition(w.id.clone()),
                    );
                    let b = &s.buttons.last().unwrap().0;
                    b.setBordered(false);
                    b.setToolTip(Some(&ns("View workspace manifest")));
                }
                match w.instances.as_slice() {
                    [] if w.draft => s.primary(608.,y+16.,183.,"Set up…",Action::Definition(w.id.clone())),
                    [] if w.agent_run() => s.button(
                        608.,
                        y + 16.,
                        183.,
                        if w.chat_request {
                            "Use in chat…"
                        } else {
                            "Resume in chat…"
                        },
                        Action::Chat(w.id.clone()),
                    ),
                    [] => {
                        s.button(
                            483.,
                            y + 16.,
                            144.,
                            "Setup…",
                            Action::Definition(w.id.clone()),
                        );
                        s.primary(630., y + 16., 161., "Start…", Action::Fresh(w.id.clone()));
                    }
                    [one] => s.instance_actions(y, w, one),
                    many => {
                        let pending = many.iter().filter(|i| i.attention).count();
                        let active = many.iter().filter(|i| i.running).count();
                        let state = if pending > 0 {
                            format!("{pending} waiting")
                        } else {
                            format!("{active} running")
                        };
                        s.text(443., y + 21., 164., &state, 13., pending > 0, pending == 0);
                        let action = Action::Instances(w.id.clone(), 0);
                        if pending > 0 {
                            s.primary(620., y + 16., 171., "Review", action);
                        } else {
                            s.button(620., y + 16., 171., "Instances", action);
                        }
                    }
                }
            }
            if snapshot.unavailable {
                s.text(
                    24.,
                    510.,
                    472.,
                    "Some workspaces are unavailable.",
                    12.,
                    false,
                    true,
                );
            } else if rows.len() > PAGE {
                s.text(
                    24.,
                    510.,
                    472.,
                    &format!("{}–{} of {}", offset + 1, offset + count, rows.len()),
                    12.,
                    false,
                    true,
                );
            }
            s.page(offset, rows.len() > offset + PAGE, Action::List);
            s.commit(Some(offset));
        }
        HUB.with(|c| {
            if let Some(h) = c.borrow_mut().as_mut() {
                h.states = snapshot;
            }
        });
    }

    pub(super) fn instances(&self, id: &str, start: usize) {
        let inventory = Snapshot::read(Some(self));
        let Some(w) = inventory.workspaces.iter().find(|w| w.id == id) else {
            self.personal_list(0);
            return;
        };
        let offset = if start < w.instances.len() { start } else { 0 };
        let mut s = Screen::new(self, &w.name, "Instances");
        s.button(636., 14., 172., "‹ Workspaces", Action::List(0));
        if w.current && (!w.agent_run() || w.saved) {
            s.button(445.,56.,148.,"Edit setup…",Action::Definition(id.into()));
        }
        if w.chat_request {
            s.primary(601., 56., 207., "Use in chat…", Action::Chat(id.into()));
        }
        if !w.agent_run() && w.current {
            s.primary(601., 56., 207., "New instance…", Action::Fresh(id.into()));
        }
        for (n, i) in w.instances.iter().skip(offset).take(PAGE).enumerate() {
            let y = 107. + 63. * n as f64;
            s.line(y);
            s.text(36., y + 9., 372., &i.name, 14., true, false);
            let label = if w.agent_run() {
                format!("Run {}", i.run.chars().take(8).collect::<String>())
            } else {
                i.id.clone()
            };
            s.text(36., y + 32., 372., &label, 12., false, true);
            s.instance_actions(y, w, i);
        }
        s.page(offset, w.instances.len() > offset + PAGE, |page| {
            Action::Instances(id.into(), page)
        });
        s.commit(None);
    }

    pub(super) fn use_in_chat(&self, pin: &str) -> Result<(), String> {
        let w = Snapshot::read(Some(self))
            .workspaces
            .into_iter()
            .find(|w| w.agent_run() && w.id == pin && w.saved)
            .ok_or("This connection has changed. Open Workspaces and choose again.")?;
        if !crate::sandbox::templates::definitions::approval_current(pin)?{
            if confirm(self,"This connection uses an earlier revision","Review the new setup before requesting another instance. Existing keys remain valid until revoked in Agent connections.",&["Review setup…"])==Some(0){
                self.definition_view(pin)?;
            }
            return Ok(());
        }
        if !w.chat_request {
            if confirm(
                self,
                &w.name,
                "Return to the original conversation. Ask the agent to start a fresh instance with the same setup and reviewed files. A different chat requires its own setup.",
                &["Manage access"],
            ) == Some(0)
            {
                self.open_agent_section(LibraryPage::Connections);
            }
            return Ok(());
        }
        self.copy_chat_request(&w.name, pin, w.approved_https);
        Ok(())
    }

    pub(super) fn fresh(&self, pin: &str) -> Result<(), String> {
        let (source,doc)=workspaces::source(pin)?;
        let t=doc.app_target()?;
        if !t.current_image() {
            return Err("Update this setup first.".into());
        }
        let mut body = format!(
            "{}\n\nThis instance starts with a clean disk. Your files and sign-ins stay in the original.",
            t.label
        );
        if let Some((alias, share)) = t.binding() {
            body.push_str(&format!("\nService check · {share} via {alias}"));
        }
        body.push_str("\n\nPrepare starts Linux with networking. It uses memory until stopped. Open the app when you need it.");
        if let Some(choice) = confirm(
            self,
            "Start a new instance?",
            &body,
            &["Create & Open", "Prepare in background"],
        ) {
            if workspaces::source(pin)?.0!=source{return Err("Workspace changed. Review it again.".into());}
            self.select_filter(Filter::All);
            mac_apps::start_manifest(doc,source.id,None,self.mtm(),choice==1);
        }
        Ok(())
    }
    pub(in crate::library) fn workspace_settings(&self) {
        let mut s = Screen::new(self, "Settings", "");
        s.section = 5;
        s.button(638., 14., 170., "‹ Workspaces", Action::List(0));
        s.group(83., 312.);
        s.task(
            83.,
            "lock",
            &NSColor::systemOrangeColor(),
            "Secrets",
            "Connect a vault or use a saved login.",
            Action::VaultStart,
        );
        s.line(161.);
        s.task(
            161.,
            "link",
            &NSColor::systemPurpleColor(),
            "Agent connections",
            "Set up a project, change access or disconnect an agent.",
            Action::Connections,
        );
        s.line(239.);
        s.task(
            239.,
            "square.grid.2x2",
            &NSColor::systemBlueColor(),
            "App profiles",
            "Manage older profiles and CLI imports.",
            Action::Catalog(0),
        );
        s.line(317.);
        s.task(
            317.,
            "clock",
            &NSColor::secondaryLabelColor(),
            "Activity",
            "Review active requests and past work.",
            Action::Activity,
        );
        s.commit(None);
    }
}

impl Screen<'_> {
    fn instance_actions(&mut self, y: f64, w: &Workspace, i: &Instance) {
        let state = match i.status.as_str() {
            "running" => "Running",
            "stopped" => "Stopped",
            "paused" => "Paused",
            "saved" => "Saved",
            other => other,
        };
        if w.agent_run() {
            if w.chat_request && !i.attention {
                self.text(414., y + 21., 101., state, 13., false, true);
                self.button(
                    518.,
                    y + 16.,
                    141.,
                    "Use in chat…",
                    Action::Chat(w.id.clone()),
                );
                self.buttons.last().unwrap().0.setBordered(false);
            } else {
                self.text(436., y + 21., 217., state, 13., i.attention, !i.attention);
            }
            let action = Action::Run(i.id.clone(), i.run.clone());
            if i.attention {
                self.primary(660., y + 16., 131., "Review", action);
            } else {
                self.button(660., y + 16., 131., "Open", action);
            }
            let button = &self.buttons.last().unwrap().0;
            button.setIdentifier(Some(&ns(&format!("{}/{}", i.id, i.run))));
            button.setToolTip(Some(&ns(&i.name)));
        } else if personal::instance(&i.id).ok().as_ref() == Some(&i.run) {
            self.text(
                432.,
                y + 21.,
                105.,
                if i.app_ready { "Ready" } else { state },
                13.,
                false,
                true,
            );
            self.button(541., y + 16., 111., "Details", Action::Setup(i.id.clone()));
            self.buttons.last().unwrap().0.setBordered(false);
            self.button(660., y + 16., 131., "Open", Action::Open(i.id.clone()));
        }
    }
}

pub(in crate::library) fn settings_item(connections: bool) -> Option<Retained<NSButton>> {
    HUB.with(|c| {
        let slot = c.borrow();
        let h = slot.as_ref().filter(|h| h.visible() && h.section == 5)?;
        h.actions
            .iter()
            .find(|(_, a, _)| {
                matches!(
                    (connections, a),
                    (true, Action::Connections) | (false, Action::Activity)
                )
            })
            .map(|(b, _, _)| b.clone())
    })
}
