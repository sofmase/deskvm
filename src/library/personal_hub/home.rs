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

#[derive(Clone, PartialEq, Eq)]
struct Run {
    session: String,
    run: String,
    name: String,
    origin: String,
    status: &'static str,
    attention: bool,
    running: bool,
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    personal: Vec<(String, String, String, String, bool)>,
    runs: Vec<Run>,
    unavailable: bool,
}

impl Snapshot {
    fn read(manager: &Manager) -> Self {
        let mut snapshot = Self::default();
        for vm in list_vms() {
            let (Ok(identity), Ok(t)) = (personal::instance(&vm), personal::get(&vm)) else {
                continue;
            };
            let name = mac_apps::personal_label(&vm, &t);
            snapshot.personal.push((
                vm.clone(),
                identity,
                name,
                manager.vm_state(&vm),
                manager.vz_state(&vm) == VZVirtualMachineState::Running,
            ));
        }
        // Never bring prompts, command output, or secrets into the home view.
        match sessions::workspace_index() {
            Ok(entries) => {
                for s in entries {
                    let origin = if s.origin.as_ref().is_some_and(|o| !o.adopted) {
                        "Your copy".to_owned()
                    } else {
                        s.label.clone()
                    };
                    snapshot.runs.push(Run {
                        name: workspace_name(&s).to_owned(),
                        origin,
                        status: workspace_state(&s),
                        attention: workspace_group(&s) == 0,
                        running: s.phase == "ready",
                        session: s.session,
                        run: s.run,
                    });
                }
            }
            Err(_) => snapshot.unavailable = true,
        }
        // Stable tie-breakers matter when two harnesses use the same name.
        snapshot.runs.sort_by(|a, b| {
            (!a.attention, &a.name, &a.session).cmp(&(!b.attention, &b.name, &b.session))
        });
        snapshot
    }
}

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

pub(in crate::library) fn activity_button() -> Option<Retained<NSButton>> {
    HUB.with(|c| {
        let slot = c.borrow();
        let h = slot.as_ref().filter(|h| h.visible() && h.list.is_some())?;
        h.actions
            .iter()
            .find(|(_, a, _)| matches!(a, Action::Activity))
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
            let states = Snapshot::read(self);
            if HUB.with(|c| c.borrow().as_ref().is_some_and(|h| h.states != states)) {
                self.draw_home(page, states);
            }
        }
    }

    pub(super) fn personal_list(&self, start: usize) {
        self.draw_home(start, Snapshot::read(self));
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
        let personal = snapshot.personal.len();
        let mut s = Screen::new(self, "Workspaces", "");
        if personal == 0 && snapshot.runs.is_empty() && filter == Filter::All {
            s.button(676., 14., 132., "Activity", Action::Activity);
            s.text(24., 77., 730., "Choose a starting point", 16., true, false);
            s.starters(109.);
            if snapshot.unavailable {
                s.text(
                    24.,
                    464.,
                    720.,
                    "Agent activity unavailable",
                    13.,
                    false,
                    true,
                );
            }
            s.commit(Some(0));
            HUB.with(|c| {
                if let Some(h) = c.borrow_mut().as_mut() {
                    h.states = snapshot
                }
            });
            return;
        }
        s.primary(622., 14., 186., "New Workspace…", Action::New);
        let mut x = 19.;
        for (kind, title, width) in [
            (Filter::All, "All", 76.),
            (Filter::Attention, "Needs attention", 188.),
            (Filter::Running, "Running", 115.),
        ] {
            s.button(x, 62., width, title, Action::Filter(kind));
            let b = &s.buttons.last().unwrap().0;
            b.setButtonType(objc2_app_kit::NSButtonType::PushOnPushOff);
            b.setState(if filter == kind { 1 } else { 0 });
            b.setBordered(filter == kind);
            x += width + 4.;
        }
        s.button(676., 62., 132., "Activity", Action::Activity);
        enum Row<'a> {
            Personal(usize),
            Agent(&'a Run),
        }
        let mut rows = Vec::new();
        let show_run = |r: &&Run| filter != Filter::Running || r.running;
        rows.extend(
            snapshot
                .runs
                .iter()
                .filter(show_run)
                .filter(|r| r.attention)
                .map(Row::Agent),
        );
        if filter != Filter::Attention {
            rows.extend(
                (0..personal)
                    .filter(|i| filter != Filter::Running || snapshot.personal[*i].4)
                    .map(Row::Personal),
            );
            rows.extend(
                snapshot
                    .runs
                    .iter()
                    .filter(show_run)
                    .filter(|r| !r.attention)
                    .map(Row::Agent),
            );
        }
        let offset = if start < rows.len() { start } else { 0 };
        if rows.is_empty() {
            s.line(110.);
            {
                let empty = match filter {
                    _ if snapshot.unavailable => "Agent activity unavailable",
                    Filter::Attention => "Nothing needs your attention",
                    _ => "No workspaces running",
                };
                s.text(24., 175., 720., empty, 19., true, false);
                s.button(19., 229., 184., "Show all", Action::Filter(Filter::All));
                s.button(211., 229., 140., "History", Action::History);
            }
        } else {
            for (x, title) in [(24., "Workspace"), (282., "Status"), (583., "Actions")] {
                s.text(x, 106., 180., title, 12., true, true);
            }
        }
        let mut count = 0;
        for (i, row) in rows.iter().skip(offset).take(PAGE).enumerate() {
            let y = 132. + 59. * i as f64;
            s.line(y);
            count += 1;
            match row {
                Row::Agent(run) => {
                    let short = run.run.chars().take(8).collect::<String>();
                    s.text(24., y + 7., 248., &run.name, 14., true, false);
                    s.text(
                        24.,
                        y + 29.,
                        248.,
                        &format!("Agent · {short} · {}", run.origin),
                        12.,
                        false,
                        true,
                    );
                    s.text(
                        282.,
                        y + 17.,
                        275.,
                        run.status,
                        13.,
                        run.attention,
                        !run.attention,
                    );
                    s.button(
                        702.,
                        y + 13.,
                        106.,
                        "View",
                        Action::Run(run.session.clone(), run.run.clone()),
                    );
                    let button = &s.buttons.last().unwrap().0;
                    button.setIdentifier(Some(&ns(&format!("{}/{}", run.session, run.run))));
                    button.setToolTip(Some(&ns(&format!(
                        "View {} · {} · {short}",
                        run.name, run.origin
                    ))));
                }
                Row::Personal(index) => {
                    let (vm, id, name, state, _) = &snapshot.personal[*index];
                    let Ok(t) = personal::get(vm) else { continue };
                    if personal::instance(vm).as_ref().ok() != Some(id) {
                        continue;
                    }
                    let subtitle = format!(
                        "{} · {vm}{}",
                        t.kind(),
                        if t.current_image() {
                            ""
                        } else {
                            " · Older image"
                        }
                    );
                    s.text(24., y + 7., 248., name, 14., true, false);
                    s.text(24., y + 29., 248., &subtitle, 12., false, true);
                    let status = match state.as_str() {
                        "running" => "Running",
                        "stopped" => "Stopped",
                        "paused" => "Paused",
                        "saved" => "Saved",
                        _ => state,
                    };
                    s.text(282., y + 17., 166., status, 13., false, true);
                    if t.is_vault() {
                        s.button(466., y + 13., 132., "Vaults…", Action::Vaults(None));
                        s.button(
                            603.,
                            y + 13.,
                            205.,
                            "Mac Shortcut…",
                            Action::Shortcut(vm.clone()),
                        );
                        continue;
                    }
                    if t.binding().is_some() {
                        s.button(
                            456.,
                            y + 13.,
                            126.,
                            "Requests…",
                            Action::Connect(vm.clone()),
                        );
                    } else if t.id() == "foot" || !t.site().is_empty() {
                        s.button(
                            456.,
                            y + 13.,
                            126.,
                            "Use Secret…",
                            Action::Vaults(Some(vm.clone())),
                        );
                    }
                    s.button(587., y + 13., 110., "Details…", Action::Setup(vm.clone()));
                    s.button(702., y + 13., 106., "Open", Action::Open(vm.clone()));
                }
            }
        }
        s.line(494.);
        let summary = if snapshot.unavailable {
            "Agent service unavailable".to_owned()
        } else if rows.len() > PAGE {
            format!("{}–{} of {}", offset + 1, offset + count, rows.len())
        } else {
            let n = rows.len();
            format!("{n} workspace{}", if n == 1 { "" } else { "s" })
        };
        s.text(24., 511., 530., &summary, 12., false, true);
        s.page(offset, rows.len() > offset + PAGE, Action::List);
        s.commit(Some(offset));
        HUB.with(|c| {
            if let Some(h) = c.borrow_mut().as_mut() {
                h.states = snapshot;
            }
        });
    }
}
