// Navigation and overview for the workspace side of the native VM library.
// The broker remains the authority for all actions, including scoped links.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
enum LibraryPage {
    Live,
    History,
    Connections,
    Detail(String),
}

struct WorkspaceSwitcher {
    personal: Retained<NSScrollView>,
    scroll: Retained<NSScrollView>,
    list: Retained<FlippedView>,
    entries: Vec<sessions::WorkspaceShortcut>,
    selected: Option<String>,
}

impl WorkspaceSwitcher {
    fn new(mtm: MainThreadMarker, personal: &Retained<NSScrollView>) -> Self {
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), personal.frame());
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        let list = flipped(mtm, rect(0.0, 0.0, SIDEBAR_W - 14.0, 1.0));
        scroll.setDocumentView(Some(&list));
        scroll.setHidden(true);
        Self {
            personal: personal.clone(),
            scroll,
            list,
            entries: Vec::new(),
            selected: None,
        }
    }
}

enum WorkspaceDestination {
    Link(String),
    Inbox(sessions::AttentionItem),
}

struct WorkspacePrompt<'a> {
    heading: &'static str,
    message: &'a str,
    action: Option<(&'static str, &'static str)>,
    question: bool,
}

fn workspace_prompt(
    s: &sessions::Session,
    preferred_review: Option<i64>,
) -> Option<WorkspacePrompt<'_>> {
    if s.phase != "ready" {
        return None;
    }
    let review = s.task.as_ref().and_then(|t| t.pending_review.as_ref());
    let focused_review = review.is_some_and(|r| Some(r.revision) == preferred_review);
    if !focused_review
        && matches!(s.owner.as_str(), "waiting" | "human")
        && !s.retained()
        && let Some(question) = s.question.as_deref()
    {
        if s.owner == "human" {
            return Some(WorkspacePrompt {
                heading: "Question from the agent",
                message: question,
                action: Some(("Return to agent…", "return")),
                question: true,
            });
        }
        return Some(WorkspacePrompt {
            heading: "Your input is needed",
            message: question,
            action: Some(("Take control", "take")),
            question: true,
        });
    }
    let review = review?;
    let action = match s.owner.as_str() {
        "agent" | "waiting" => Some(("Take control to review", "take")),
        "human" if s.baseline.is_some() => Some(("Review patch…", "review")),
        "human" if s.policy.browser => Some(("Open Firefox", "browser")),
        _ => None,
    };
    Some(WorkspacePrompt {
        heading: "Review requested",
        message: &review.summary,
        action,
        question: false,
    })
}

fn reported_task(s: &sessions::Session) -> Option<String> {
    let task = s.task.as_ref()?;
    let state = if workspace_finished(s) || task.fresh {
        format!("Agent status · {}", task.state.label())
    } else {
        format!("Status unknown · last reported {}", task.state.label())
    };
    Some(if task.summary.is_empty() {
        state
    } else {
        format!("{state} · {}", task.summary)
    })
}

fn observed_task_operation(s: &sessions::Session) -> Option<String> {
    if s.active.is_some() {
        return None;
    }
    let last = s.last_command.as_ref()?;
    let outcome = match last.exit_code {
        Some(code) if last.outcome == "exited" => format!("exit {code}"),
        _ => last.outcome.clone(),
    };
    Some(format!(
        "Last confirmed command result · {} · {outcome}",
        last.operation
    ))
}

impl ActivityWindow {
    fn visible(&self) -> bool {
        !self.scroll.isHidden() && self.scroll.window().is_some_and(|w| w.isVisible())
    }
}

fn workspace_finished(s: &sessions::Session) -> bool {
    matches!(s.phase.as_str(), "ended" | "expired" | "finalized")
}

fn workspace_group(s: &sessions::Session) -> u8 {
    if workspace_finished(s) {
        return 4;
    }
    if s.phase == "lost"
        || s.task.as_ref().is_some_and(|t| t.pending_review.is_some())
        || (s.owner == "waiting" && !s.retained())
        || s.network
            .as_ref()
            .is_some_and(|g| g.state == "requested" && g.version == s.version)
    {
        return 0;
    }
    if s.owner == "human" && s.phase == "ready" {
        return 1;
    }
    if s.phase == "parked" {
        return 3;
    }
    2
}

fn workspace_state(s: &sessions::Session) -> &'static str {
    if s.retained() && s.phase == "ready" && s.owner == "human" {
        return "Kept for you";
    }
    if s.phase == "ready"
        && s.network
            .as_ref()
            .is_some_and(|g| g.state == "requested" && g.version == s.version)
    {
        return "Network request";
    }
    match (s.phase.as_str(), s.owner.as_str(), s.active.is_some()) {
        ("ready", "waiting", _) => "Waiting for you",
        ("ready", "human", _) => "You have control",
        ("ready", "taking", _) => "Taking control",
        ("ready", _, true) => "Running a command",
        ("ready", _, false) => "Ready",
        ("preparing", _, _) => "Starting",
        ("queued", _, _) => "Queued",
        ("parking", _, _) => "Saving workspace",
        ("parked", _, _) => "Parked · No running VM",
        ("resume_queued", _, _) => "Queued to resume",
        ("restoring", _, _) => "Resuming · Control unavailable",
        ("recovery_pending", _, _) => "Checking saved workspace",
        ("lost", _, _) => "Interrupted",
        ("ended", _, _) => "Ended",
        ("finalized", _, _) => "Workspace access ended · Review finalized",
        ("expired", _, _) => "Expired",
        _ => "Unavailable",
    }
}

fn workspace_name(s: &sessions::Session) -> &str {
    if let Some(origin) = &s.origin
        && !origin.adopted
    {
        return &origin.label;
    }
    if s.conversation.is_empty() {
        &s.project
    } else {
        &s.conversation
    }
}

impl Manager {
    fn refresh_workspace_switcher(&self) {
        let activity = self.ivars().activity.borrow();
        let active = activity
            .as_ref()
            .filter(|p| !p.scroll.isHidden() && p.link.is_none());
        let mut slot = self.ivars().workspace_switcher.borrow_mut();
        let Some(switcher) = slot.as_mut() else {
            return;
        };
        switcher.personal.setHidden(active.is_some() || personal_hub::home::selected());
        switcher.scroll.setHidden(active.is_none());
        let Some(panel) = active.filter(|p| p.visible()) else {
            return;
        };
        let selected = match &panel.page {
            LibraryPage::Detail(id) => Some(id.clone()),
            _ => None,
        };
        let entries = sessions::workspace_shortcuts().unwrap_or_default();
        if entries == switcher.entries && selected == switcher.selected {
            return;
        }
        let focused = self
            .window()
            .firstResponder()
            .and_then(|r| r.downcast::<NSButton>().ok())
            .filter(|b| b.isDescendantOf(&switcher.list))
            .and_then(|b| b.identifier());
        let origin = switcher.scroll.contentView().bounds().origin;
        for v in switcher.list.subviews().to_vec() {
            v.removeFromSuperview();
        }
        let width = SIDEBAR_W - 14.0;
        let top = 29.0;
        switcher.list.setFrameSize(NSSize::new(
            width,
            (top + entries.len() as f64 * ROW_H).max(1.0),
        ));
        if !entries.is_empty() {
            let heading = label("AGENT TASKS", 11.0, true, true, self.mtm());
            heading.setFrame(rect(18.0, 4.0, width - 32.0, 18.0));
            switcher.list.addSubview(&heading);
        }
        for (index, entry) in entries.iter().enumerate() {
            let y = top + index as f64 * ROW_H;
            if selected.as_ref() == Some(&entry.session) {
                let highlight = NSBox::initWithFrame(
                    NSBox::alloc(self.mtm()),
                    rect(8.0, y, width - 12.0, ROW_H - 4.0),
                );
                highlight.setBoxType(NSBoxType::Custom);
                highlight.setTitlePosition(NSTitlePosition::NoTitle);
                highlight.setBorderWidth(0.0);
                highlight.setCornerRadius(7.0);
                highlight.setFillColor(&NSColor::unemphasizedSelectedContentBackgroundColor());
                switcher.list.addSubview(&highlight);
            }
            let title = label(&entry.title, 13.0, true, false, self.mtm());
            title.setFrame(rect(18.0, y + 5.0, width - 31.0, 20.0));
            if let Some(cell) = title.cell() {
                cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            }
            switcher.list.addSubview(&title);
            let harness = label(&entry.origin, 11.0, false, true, self.mtm());
            harness.setFrame(rect(18.0, y + 26.0, width - 125.0, 17.0));
            if let Some(cell) = harness.cell() {
                cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            }
            switcher.list.addSubview(&harness);
            let vm = format!("VM {}", &entry.session[..8]);
            let identity = label(&vm, 11.0, false, true, self.mtm());
            identity.setFrame(rect(width - 103.0, y + 26.0, 88.0, 17.0));
            identity.setAlignment(objc2_app_kit::NSTextAlignment::Right);
            switcher.list.addSubview(&identity);
            let accessible = format!("Switch to {}, {}, {}", entry.title, entry.origin, vm);
            let hit = make_button(&accessible, sel!(switchWorkspace:), self, self.mtm());
            let id = ns(&format!("{}/{}", entry.session, entry.run));
            hit.setIdentifier(Some(&id));
            hit.setToolTip(Some(&ns(&accessible)));
            hit.setTransparent(true);
            hit.setFrame(rect(8.0, y, width - 12.0, ROW_H - 4.0));
            switcher.list.addSubview(&hit);
            if focused.as_deref() == Some(&*id) {
                self.window().makeFirstResponder(Some(&*hit));
            }
        }
        switcher.list.scrollPoint(origin);
        switcher.entries = entries;
        switcher.selected = selected;
    }

    fn switch_to_workspace(&self, sender: &NSButton) {
        let valid = self
            .ivars()
            .workspace_switcher
            .borrow()
            .as_ref()
            .is_some_and(|s| !s.scroll.isHidden() && sender.isDescendantOf(&s.list));
        if !valid
            || !self
                .ivars()
                .activity
                .borrow()
                .as_ref()
                .is_some_and(|p| p.visible() && p.link.is_none())
        {
            return;
        }
        let Some(id) = sender.identifier() else {
            return;
        };
        let identity = id.to_string();
        let Some((session, run)) = identity.split_once('/') else {
            return;
        };
        if sessions::workspace_shortcuts()
            .is_ok_and(|rows| rows.iter().any(|s| s.session == session && s.run == run))
        {
            self.navigate_workspaces(LibraryPage::Detail(session.to_owned()));
        }
    }

    pub(crate) fn open_attention(&self, item: sessions::AttentionItem) {
        self.route_workspace(WorkspaceDestination::Inbox(item));
    }

    fn route_workspace(&self, target: WorkspaceDestination) {
        if NSApplication::sharedApplication(self.mtm())
            .modalWindow()
            .is_some()
            || self.window().attachedSheet().is_some()
        {
            *self.ivars().deferred_workspace_link.borrow_mut() = Some(target);
            return;
        }
        self.ivars().deferred_workspace_link.borrow_mut().take();
        match target {
            WorkspaceDestination::Link(url) => self.show_activity_for(Some(url)),
            WorkspaceDestination::Inbox(item) => {
                if !sessions::attention_items().is_ok_and(|items| items.contains(&item)) {
                    self.show_activity_for(Some("unavailable".into()));
                } else if matches!(
                    item.kind,
                    sessions::AttentionKind::Interrupted
                        | sessions::AttentionKind::RunDeadline
                        | sessions::AttentionKind::Deletion
                ) || sessions::library_session(&item.session).is_ok_and(|s| s.retained())
                {
                    // Owner menu only. External chat links never grant recovery access.
                    self.show_activity();
                    self.navigate_workspaces(LibraryPage::Detail(item.session));
                } else {
                    let review = if item.kind == sessions::AttentionKind::Review {
                        item.ticket.parse().ok()
                    } else {
                        None
                    };
                    self.enter_workspace_page(
                        Some(format!("deskvm://workspace/{}/{}", item.session, item.run)),
                        review,
                    );
                }
            }
        }
    }

    fn workspace_selected(&self) -> bool {
        self.ivars()
            .activity
            .borrow()
            .as_ref()
            .is_some_and(|p| !p.scroll.isHidden())
    }

    fn workspace_reply_current(&self, epoch: u64) -> bool {
        if self.ivars().activity_epoch.get() != epoch
            || self.ivars().deferred_workspace_link.borrow().is_some()
        {
            return false;
        }
        self.ivars().activity.borrow().as_ref().is_some_and(|p| {
            p.visible()
                && p.link
                    .as_ref()
                    .is_none_or(|link| sessions::linked_activity(link).is_ok())
        })
    }

    fn leave_workspace_page(&self) {
        if let Some(panel) = self.ivars().activity.borrow_mut().as_mut() {
            if panel.scroll.isHidden() {
                return;
            }
            panel.actions.clear();
            panel.scroll.setHidden(true);
            panel.link = None;
            panel.signature.clear();
            self.bump_activity_epoch();
            self.ivars().sidebar.get().unwrap().setHidden(false);
            self.window().setTitle(&ns("DeskVM"));
            self.window().makeFirstResponder(None);
        }
    }

    fn bump_activity_epoch(&self) {
        let epoch = &self.ivars().activity_epoch;
        epoch.set(epoch.get().wrapping_add(1));
    }

    fn open_agent_section(&self, page: LibraryPage) {
        self.enter_workspace_at(None,None,page);
    }

    fn enter_workspace_page(&self, link: Option<String>, preferred_review: Option<i64>) {
        self.enter_workspace_at(link,preferred_review,LibraryPage::Live);
    }

    fn enter_workspace_at(&self, link: Option<String>, preferred_review: Option<i64>, page: LibraryPage) {
        let home = if link.is_none() && matches!(page, LibraryPage::Detail(_)) {
            personal_hub::home::location()
        } else {
            None
        };
        personal_hub::home::leave();
        let mtm = self.mtm();
        let window = self.window();
        let host = window.contentView().unwrap();
        let width = host.bounds().size.width;
        let x = if link.is_some() { 0.0 } else { SIDEBAR_W + 1.0 };
        let frame = rect(x, 0.0, width - x, host.bounds().size.height);
        if self.ivars().activity.borrow().is_none() {
            let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setDrawsBackground(true);
            scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
            scroll.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            let content = flipped(mtm, rect(0.0, 0.0, frame.size.width, frame.size.height));
            scroll.setDocumentView(Some(&content));
            host.addSubview(&scroll);
            *self.ivars().activity.borrow_mut() = Some(ActivityWindow {
                scroll,
                content,
                actions: ActivityActions::default(),
                signature: String::new(),
                page: LibraryPage::Live,
                home: None,
                more: false,
                link: None,
                preferred_review: None,
            });
        }
        self.ivars().detail.get().unwrap().setHidden(true);
        self.ivars().empty.get().unwrap().setHidden(true);
        self.ivars()
            .sidebar
            .get()
            .unwrap()
            .setHidden(link.is_some());
        {
            let mut panel = self.ivars().activity.borrow_mut();
            let p = panel.as_mut().unwrap();
            p.actions.clear();
            p.link = link;
            p.home = home;
            p.preferred_review = preferred_review;
            p.page = page;
            p.more = false;
            p.scroll.setFrame(frame);
            p.scroll.setHidden(false);
            p.signature.clear();
            p.content.scrollPoint(NSPoint::new(0.0, 0.0));
        }
        self.bump_activity_epoch();
        window.setTitle(&ns("DeskVM — Workspaces"));
        window.makeFirstResponder(None);
        window.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(mtm).activate();
        self.refresh_sidebar();
        self.refresh_activity();
    }

    fn navigate_workspaces(&self, page: LibraryPage) {
        {
            let mut panel = self.ivars().activity.borrow_mut();
            let Some(p) = panel.as_mut().filter(|p| p.visible() && p.link.is_none()) else {
                return;
            };
            if p.page == page {
                return;
            }
            p.page = page;
            p.home = None;
            p.actions.clear();
            p.more = false;
            p.signature.clear();
            p.content.scrollPoint(NSPoint::new(0.0, 0.0));
        }
        self.bump_activity_epoch();
        self.refresh_activity();
        self.refresh_navigation();
        self.refresh_workspace_switcher();
    }

    fn handoff_card(
        &self,
        panel: &mut ActivityWindow,
        s: &sessions::Session,
        prompt: &WorkspacePrompt<'_>,
        w: f64,
        y: f64,
    ) -> f64 {
        let width = w - 54.0;
        let text_width = width - 32.0;
        let message = NSTextField::wrappingLabelWithString(&ns(prompt.message), self.mtm());
        message.setFont(Some(&NSFont::systemFontOfSize(14.0)));
        let text_height = if prompt.message.is_empty() {
            0.0
        } else {
            message
                .cell()
                .map(|cell| {
                    cell.cellSizeForBounds(rect(0.0, 0.0, text_width, 10000.0))
                        .height
                        .ceil()
                })
                .unwrap_or(22.0)
                .max(20.0)
        };
        let height = 49.0 + text_height + if text_height > 0.0 { 12.0 } else { 0.0 };
        let bg = NSBox::initWithFrame(NSBox::alloc(self.mtm()), rect(27.0, y, width, height));
        bg.setBoxType(NSBoxType::Custom);
        bg.setTitlePosition(NSTitlePosition::NoTitle);
        bg.setCornerRadius(9.0);
        bg.setBorderWidth(1.0);
        bg.setBorderColor(&NSColor::controlAccentColor().colorWithAlphaComponent(0.4));
        bg.setFillColor(&NSColor::controlAccentColor().colorWithAlphaComponent(0.075));
        panel.content.addSubview(&bg);
        let action_width = if prompt.action.is_some() { 175.0 } else { 0.0 };
        self.workspace_label(
            panel,
            prompt.heading,
            16.0,
            true,
            false,
            43.0,
            y + 12.0,
            text_width - action_width,
            24.0,
        );
        if let Some((title, key)) = prompt.action {
            let button = self.workspace_button(
                panel,
                title,
                key,
                &s.session,
                s.version,
                w - 41.0 - action_width,
                y + 7.0,
                action_width,
            );
            button.setEnabled(!matches!(key, "review" | "return") || s.active.is_none());
            button.setBezelColor(Some(&NSColor::controlAccentColor()));
        }
        if text_height > 0.0 {
            message.setFrame(rect(43.0, y + 44.0, text_width, text_height));
            panel.content.addSubview(&message);
        }
        y + height + 18.0
    }

    fn workspace_label(
        &self,
        p: &ActivityWindow,
        title: &str,
        size: f64,
        bold: bool,
        muted: bool,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    ) -> Retained<NSTextField> {
        let l = label(title, size, bold, muted, self.mtm());
        l.setFrame(rect(x, y, w.max(1.0), h));
        l.setToolTip(Some(&ns(title)));
        p.content.addSubview(&l);
        l
    }
    fn workspace_button(
        &self,
        p: &mut ActivityWindow,
        title: &str,
        action: &'static str,
        id: &str,
        version: i64,
        x: f64,
        y: f64,
        w: f64,
    ) -> Retained<NSButton> {
        let b = make_button(title, sel!(workspaceAction:), self, self.mtm());
        b.setTag(p.actions.add((id.into(), version, action, None)));
        b.setFrame(rect(x, y, w, 29.0));
        p.content.addSubview(&b);
        b
    }
    fn workspace_rule(&self, p: &ActivityWindow, w: f64, y: f64) {
        let rule = NSBox::initWithFrame(NSBox::alloc(self.mtm()), rect(26.0, y, w - 52.0, 1.0));
        rule.setBoxType(NSBoxType::Separator);
        p.content.addSubview(&rule);
    }

    fn workspace_heading(
        &self,
        p: &mut ActivityWindow,
        w: f64,
        rows: &[sessions::Session],
        calls: &[sessions::disposable::Call],
    ) -> f64 {
        if p.link.is_some() || matches!(p.page, LibraryPage::Detail(_)) {
            let history = p.link.is_none()
                && rows.iter().any(|s| {
                    p.page == LibraryPage::Detail(s.session.clone()) && workspace_finished(s)
                });
            self.workspace_button(
                p,
                if p.home.is_some() { "‹  Workspaces" } else if history { "‹  History" } else { "‹  Activity" },
                if p.home.is_some() { "back_home" } else if history { "back_history" } else { "back_live" },
                "",
                0,
                22.0,
                18.0,
                134.0,
            );
            return 66.0;
        }
        self.workspace_label(
            p,
            if p.page==LibraryPage::Connections {"Agent connections"} else {"Activity"},
            27.0,
            true,
            false,
            26.0,
            21.0,
            w - 52.0,
            36.0,
        );
        let sub = match p.page {
            LibraryPage::Live => {
                let n = rows.iter().filter(|s| !workspace_finished(s)).count();
                let a = rows.iter().filter(|s| workspace_group(s) == 0).count();
                let c = calls.iter().filter(|c| c.finished.is_none()).count();
                let mut parts = vec![format!(
                    "{n} open {}",
                    if n == 1 { "run" } else { "runs" }
                )];
                if a > 0 {
                    parts.push(format!(
                        "{a} {} attention",
                        if a == 1 { "needs" } else { "need" }
                    ));
                }
                if c > 0 {
                    parts.push(format!(
                        "{c} running one-off {}",
                        if c == 1 { "job" } else { "jobs" }
                    ));
                }
                parts.join("  ·  ")
            }
            LibraryPage::History => "Recent ended workspaces and one-off jobs.".into(),
            _ => "Use a project once in chat or set up access you can reuse.".into(),
        };
        self.workspace_label(p, &sub, 13.0, false, true, 27.0, 62.0, w - 54.0, 22.0);
        if p.page == LibraryPage::Connections {
            self.workspace_rule(p,w,100.0);
            return 118.0;
        }
        let labels = ["Live", "History"].map(ns);
        let nav = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&labels),
                NSSegmentSwitchTracking::SelectOne,
                Some(self),
                Some(sel!(workspaceTab:)),
                self.mtm(),
            )
        };
        nav.setSelectedSegment(match p.page {
            LibraryPage::History => 1,
            _ => 0,
        });
        nav.setFrame(rect(24.0, 98.0, 217.0, 30.0));
        p.content.addSubview(&nav);
        if p.page == LibraryPage::History {
            self.workspace_button(
                p,
                "Saved results…",
                "saved_results",
                "",
                0,
                w - 168.0,
                98.0,
                140.0,
            );
        }
        self.workspace_rule(p, w, 144.0);
        163.0
    }

    fn workspace_list(
        &self,
        p: &mut ActivityWindow,
        rows: &[sessions::Session],
        calls: &[sessions::disposable::Call],
        w: f64,
        mut y: f64,
    ) -> f64 {
        let history = p.page == LibraryPage::History;
        let mut items = rows
            .iter()
            .filter(|s| workspace_finished(s) == history)
            .collect::<Vec<_>>();
        if !history {
            items.sort_by(|a, b| {
                workspace_group(a)
                    .cmp(&workspace_group(b))
                    .then(a.expires.cmp(&b.expires))
                    .then(a.project.cmp(&b.project))
                    .then(a.session.cmp(&b.session))
            });
        }
        let mut last = None;
        for s in &items {
            let group = workspace_group(s);
            if last != Some(group) {
                if last.is_some() {
                    y += 14.0
                }
                let heading = [
                    "Needs attention",
                    "In your control",
                    "Active runs",
                    "Parked",
                    "Recent workspaces",
                ][group as usize];
                self.workspace_label(p, heading, 17.0, true, false, 27.0, y, w - 54.0, 25.0);
                y += 31.0;
                last = Some(group);
            }
            let name = workspace_name(s);
            let state = workspace_state(s);
            let awaiting_review = s
                .task
                .as_ref()
                .is_some_and(|task| task.pending_review.is_some());
            let review_badge =
                awaiting_review && s.phase == "ready" && s.owner == "agent" && state == "Ready";
            let badge = if review_badge {
                "Review requested"
            } else {
                state
            };
            let title = if s.origin.as_ref().is_some_and(|o| !o.adopted) {
                format!("{} · Personal copy", s.project)
            } else {
                format!("{} · {}", s.label, s.project)
            };
            let detail = if s.phase == "lost" {
                "Saved files may be recoverable."
            } else if s.retained() {
                "Agent access has ended."
            } else {
                s.question.as_deref().or(s.active.as_deref()).unwrap_or("")
            };
            let task = reported_task(s);
            let mut lines: Vec<&str> = Vec::new();
            let last = if s.task.as_ref().is_some_and(|r| !r.fresh) {
                observed_task_operation(s)
            } else {
                None
            };
            if !detail.is_empty() {
                lines.push(detail);
            }
            if let Some(last) = last.as_deref() {
                lines.push(last);
            }
            if let Some(task) = task.as_deref() {
                lines.push(task);
            }
            if s.task.as_ref().is_some_and(|t| {
                t.pending_review.is_some() && t.state != sessions::TaskState::ReadyForReview
            }) {
                lines.push("A result is waiting for review");
            }
            let row_h = 68.0 + 21.0 * lines.len() as f64;
            let bg = NSBox::initWithFrame(NSBox::alloc(self.mtm()), rect(24.0, y, w - 48.0, row_h));
            bg.setBoxType(NSBoxType::Custom);
            bg.setTitlePosition(NSTitlePosition::NoTitle);
            bg.setCornerRadius(9.0);
            bg.setBorderWidth(1.0);
            bg.setBorderColor(&NSColor::separatorColor());
            bg.setFillColor(&NSColor::controlBackgroundColor());
            p.content.addSubview(&bg);
            self.workspace_label(p, name, 15.0, true, false, 42.0, y + 9.0, w - 275.0, 23.0);
            self.workspace_label(
                p,
                &title,
                12.0,
                false,
                true,
                42.0,
                y + 32.0,
                w - 215.0,
                22.0,
            );
            for (index, line) in lines.iter().enumerate() {
                self.workspace_label(
                    p,
                    line,
                    12.0,
                    false,
                    false,
                    42.0,
                    y + 56.0 + 21.0 * index as f64,
                    w - 92.0,
                    22.0,
                );
            }
            let status = self.workspace_label(
                p,
                badge,
                12.0,
                true,
                false,
                w - 202.0,
                y + 10.0,
                154.0,
                19.0,
            );
            status.setAlignment(objc2_app_kit::NSTextAlignment::Right);
            let color = if group == 0 {
                NSColor::systemOrangeColor()
            } else if group == 1 {
                NSColor::controlAccentColor()
            } else {
                NSColor::secondaryLabelColor()
            };
            status.setTextColor(Some(&color));
            let id = &s.session[..8];
            let vm_label = if review_badge {
                format!("VM {id} · Ready  ›")
            } else {
                format!("VM {id}  ›")
            };
            let subtitle = self.workspace_label(
                p,
                &vm_label,
                11.0,
                false,
                true,
                w - 179.0,
                y + 33.0,
                130.0,
                18.0,
            );
            subtitle.setAlignment(objc2_app_kit::NSTextAlignment::Right);
            let hit = self.workspace_button(
                p,
                &format!("Open {name}, {title}, {badge}, VM {id}"),
                "open_detail",
                &s.session,
                s.version,
                24.0,
                y,
                w - 48.0,
            );
            hit.setFrame(rect(24.0, y, w - 48.0, row_h));
            hit.setTransparent(true);
            y += row_h + 7.0;
        }
        if items.is_empty() && !calls.iter().any(|c| c.finished.is_some() == history) {
            self.workspace_label(
                p,
                if history {
                    "No recent workspaces"
                } else {
                    "No open workspaces"
                },
                19.0,
                true,
                false,
                28.0,
                y + 15.0,
                w - 56.0,
                29.0,
            );
            self.workspace_label(
                p,
                if history {
                    "Ended workspaces will appear here."
                } else {
                    "Ask your agent to start a DeskVM task in chat, or set up a project."
                },
                13.0,
                false,
                true,
                28.0,
                y + 53.0,
                w - 56.0,
                23.0,
            );
            if !history {
                self.workspace_button(
                    p,
                    "Agent connections…",
                    "open_connections",
                    "",
                    0,
                    24.0,
                    y + 87.0,
                    177.0,
                );
            }
            y += 130.0;
        }
        if !items.is_empty() {
            y += 12.0
        }
        self.render_disposable_calls(p, calls, !history, w, y) + 20.0
    }
}
