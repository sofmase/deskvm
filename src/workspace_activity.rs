use crate::sandbox::sessions::{self, OwnerCommand};

type ActivityTarget = (String, i64, &'static str, Option<String>);

#[derive(Default)]
struct ActivityActions {
    first_tag: usize,
    targets: Vec<ActivityTarget>,
}

impl ActivityActions {
    fn clear(&mut self) {
        self.first_tag += self.targets.len();
        self.targets.clear();
    }

    fn add(&mut self, target: ActivityTarget) -> isize {
        let tag = self.first_tag + self.targets.len();
        self.targets.push(target);
        tag as isize
    }

    fn get(&self, tag: usize) -> Option<&ActivityTarget> {
        self.targets.get(tag.checked_sub(self.first_tag)?)
    }
}

struct ActivityWindow {
    window: Retained<NSWindow>,
    content: Retained<FlippedView>,
    actions: ActivityActions,
    signature: String,
    link: Option<String>,
}

impl Manager {
    fn configure_workspace_capacity(&self) {
        let snapshot = match sessions::human(OwnerCommand::Capacity { limits: None }) {
            Ok(value) => value,
            Err(error) => {
                self.alert("VM capacity unavailable", &error);
                return;
            }
        };
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Agent VM capacity"));
        dialog.setInformativeText(&ns(&format!(
            "This library uses {} VM(s) and {} GiB of guest RAM; {} workspace(s) are queued. These limits cover retained and disposable agent VMs. Personal VMs and other libraries are outside this pool. Guest RAM excludes host overhead. Waiting time counts toward each workspace's deadline.",
            snapshot["used_vms"], snapshot["used_memory_gib"], snapshot["queued"]
        )));
        dialog.addButtonWithTitle(&ns("Save limits"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        let content = flipped(self.mtm(), rect(0.0, 0.0, 460.0, 70.0));
        let choice = |title: &str, values: Vec<String>, selected: u64, tag: isize, y: f64| {
            let heading = label(title, 12.0, false, false, self.mtm());
            heading.setFrame(rect(0.0, y + 3.0, 170.0, 24.0));
            content.addSubview(&heading);
            let popup = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(self.mtm()),
                rect(175.0, y, 280.0, 28.0),
                false,
            );
            for value in values {
                popup.addItemWithTitle(&ns(&value));
            }
            popup.selectItemAtIndex(selected as isize);
            popup.setTag(tag);
            content.addSubview(&popup);
            popup
        };
        let count = choice(
            "Concurrent agent VMs",
            vec!["1".into(), "2".into()],
            snapshot["limits"]["max_vms"].as_u64().unwrap_or(2) - 1,
            2201,
            0.0,
        );
        let memory = choice(
            "Total guest RAM",
            (2..=snapshot["max_memory_gib"].as_u64().unwrap_or(2))
                .map(|n| format!("{n} GiB"))
                .collect(),
            snapshot["limits"]["memory_gib"].as_u64().unwrap_or(2) - 2,
            2202,
            35.0,
        );
        dialog.setAccessoryView(Some(&content));
        if dialog.runModal() != 1000 {
            return;
        }
        let result = sessions::human(OwnerCommand::Capacity {
            limits: Some(crate::sandbox::Limits {
                max_vms: count.indexOfSelectedItem() as u8 + 1,
                memory_gib: memory.indexOfSelectedItem() as u64 + 2,
            }),
        });
        if let Err(error) = result {
            self.alert("VM limits unchanged", &error);
        }
        self.refresh_activity();
    }

    pub(crate) fn show_activity(&self) {
        self.show_activity_for(None);
    }

    pub(crate) fn open_workspace_link(&self, url: &str) -> bool {
        self.ivars().opened_workspace_link.set(true);
        let valid = sessions::linked_activity(url).is_ok();
        // Invalid input is represented by a fixed unavailable view, never by a full list.
        let link = if sessions::links::parse(url).is_ok() {
            url
        } else {
            "unavailable"
        };
        self.show_activity_for(Some(link.into()));
        valid
    }

    fn show_activity_for(&self, link: Option<String>) {
        let mtm = self.mtm();
        if self.ivars().activity.borrow().is_none() {
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    rect(0.0, 0.0, 750.0, 510.0),
                    NSWindowStyleMask::Titled
                        | NSWindowStyleMask::Closable
                        | NSWindowStyleMask::Miniaturizable
                        | NSWindowStyleMask::Resizable,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe { window.setReleasedWhenClosed(false) };
            window.setTitle(&ns("Workspace Activity"));
            window.setContentMinSize(NSSize::new(640.0, 300.0));
            let scroll =
                NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, 750.0, 510.0));
            scroll.setDrawsBackground(true);
            scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            let content = flipped(mtm, rect(0.0, 0.0, 730.0, 500.0));
            scroll.setDocumentView(Some(&content));
            window.setContentView(Some(&scroll));
            window.center();
            *self.ivars().activity.borrow_mut() = Some(ActivityWindow {
                window,
                content,
                actions: ActivityActions::default(),
                signature: String::new(),
                link: None,
            });
        }
        {
            let mut panel = self.ivars().activity.borrow_mut();
            let panel = panel.as_mut().unwrap();
            panel.link = link;
            panel.signature.clear();
            panel.window.makeKeyAndOrderFront(None);
        }
        NSApplication::sharedApplication(mtm).activate();
        self.refresh_activity();
    }

    fn refresh_activity(&self) {
        let mut panel = self.ivars().activity.borrow_mut();
        let Some(panel) = panel.as_mut() else {
            return;
        };
        if !panel.window.isVisible() {
            return;
        }
        let w = panel.window.contentView().unwrap().bounds().size.width - 18.0;
        let personal = if panel.link.is_none() {
            self.ivars()
                .names
                .borrow()
                .iter()
                .map(|name| (name.clone(), self.state_text(name)))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let snapshot = if let Some(url) = &panel.link {
            sessions::linked_activity(url)
                .map(|s| (vec![s], Vec::new()))
                .map_err(|_| sessions::links::UNAVAILABLE.to_string())
        } else {
            sessions::activity_snapshot()
        };
        let (mut sessions, calls, error) = match snapshot {
            Ok((sessions, calls)) => (sessions, calls, None),
            Err(e) => (Vec::new(), Vec::new(), Some(e)),
        };
        let connections = if panel.link.is_none() {
            sessions::connections().unwrap_or_default()
        } else {
            Vec::new()
        };
        let saved_results = if panel.link.is_none() {
            sessions::human(OwnerCommand::SavedResults).ok()
        } else {
            Some(serde_json::json!([]))
        };
        sessions.sort_by(|a, b| a.project.cmp(&b.project).then(b.expires.cmp(&a.expires)));
        let signature = serde_json::to_string(&(
            &sessions,
            &calls,
            &personal,
            &error,
            &connections,
            &saved_results,
            &panel.link,
            w as i64,
            self.ivars().pairing.get(),
        ))
        .unwrap_or_default();
        if signature == panel.signature {
            return;
        }
        panel.signature = signature;
        for view in panel.content.subviews().to_vec() {
            view.removeFromSuperview();
        }
        panel.actions.clear();
        let content = panel.content.clone();
        let text =
            |value: &str, size: f64, bold: bool, secondary: bool, x: f64, y: f64, width: f64| {
                let field = label(value, size, bold, secondary, self.mtm());
                field.setFrame(rect(x, y, width, 23.0));
                field.setToolTip(Some(&ns(value)));
                content.addSubview(&field);
            };
        let mut y = 18.0;
        if panel.link.is_some() {
            let button = make_button("All activity", sel!(showActivity:), self, self.mtm());
            button.setFrame(rect(20.0, y, 108.0, 28.0));
            panel.content.addSubview(&button);
            y += 38.0;
        } else {
            let button = make_button(
                "Connect a harness…",
                sel!(workspaceAction:),
                self,
                self.mtm(),
            );
            button.setTag(panel.actions.add((String::new(), 0, "connect", None)));
            button.setEnabled(!self.ivars().pairing.get());
            button.setFrame(rect(20.0, y, 175.0, 28.0));
            panel.content.addSubview(&button);
            let runtime = make_button(
                "Install Firefox runtime…",
                sel!(workspaceAction:),
                self,
                self.mtm(),
            );
            runtime.setTag(
                panel
                    .actions
                    .add((String::new(), 0, "install_browser", None)),
            );
            runtime.setEnabled(!self.ivars().pairing.get());
            runtime.setFrame(rect(202.0, y, 196.0, 28.0));
            panel.content.addSubview(&runtime);
            let capacity = make_button("VM capacity…", sel!(workspaceAction:), self, self.mtm());
            capacity.setTag(panel.actions.add((String::new(), 0, "capacity", None)));
            capacity.setEnabled(!self.ivars().pairing.get());
            capacity.setFrame(rect(405.0, y, 130.0, 28.0));
            panel.content.addSubview(&capacity);
            if self.ivars().pairing.get() {
                text("Preparing…", 12.0, false, true, 540.0, y + 3.0, w - 550.0);
            }
            y += 34.0;
            let saved = make_button("Saved results…", sel!(workspaceAction:), self, self.mtm());
            saved.setTag(panel.actions.add((String::new(), 0, "saved_results", None)));
            saved.setFrame(rect(20.0, y, 140.0, 28.0));
            panel.content.addSubview(&saved);
            let storage = make_button(
                "Saved VM storage…",
                sel!(workspaceAction:),
                self,
                self.mtm(),
            );
            storage.setTag(
                panel
                    .actions
                    .add((String::new(), 0, "parking_storage", None)),
            );
            storage.setFrame(rect(167.0, y, 170.0, 28.0));
            panel.content.addSubview(&storage);
            y += 40.0;
        }
        if !connections.is_empty() {
            text("Connected harnesses", 17.0, true, false, 20.0, y, w - 40.0);
            y += 30.0;
            for client in &connections {
                let id = client["client"].as_str().unwrap_or("");
                let revoked = client["revoked"] == true;
                let description = format!(
                    "{} · {} · {}{}",
                    client["label"].as_str().unwrap_or(""),
                    client["project"].as_str().unwrap_or(""),
                    &id[..id.len().min(8)],
                    if revoked { " · Revoked" } else { "" }
                );
                text(&description, 12.0, false, revoked, 29.0, y, w - 350.0);
                for (title, key, x, width) in [
                    ("New copies…", "copies", w - 320.0, 118.0),
                    ("Settings…", "connection", w - 198.0, 93.0),
                    ("Revoke…", "disconnect", w - 102.0, 82.0),
                ] {
                    let button = make_button(title, sel!(workspaceAction:), self, self.mtm());
                    button.setTag(panel.actions.add((id.into(), 0, key, None)));
                    button.setFrame(rect(x, y - 3.0, width, 27.0));
                    button.setEnabled(
                        !revoked && (key != "copies" || client["baseline"].is_string()),
                    );
                    panel.content.addSubview(&button);
                }
                y += 32.0;
            }
            y += 10.0;
        }
        if !personal.is_empty() {
            text("Personal VMs", 17.0, true, false, 20.0, y, w - 40.0);
            y += 31.0;
            for (name, status) in &personal {
                text(name, 13.0, true, false, 29.0, y, w * 0.48);
                text(
                    &format!("Me · {status}"),
                    13.0,
                    false,
                    true,
                    w * 0.52,
                    y,
                    w * 0.45,
                );
                y += 24.0;
            }
            y += 14.0;
        }
        y = self.render_disposable_calls(panel, &calls, true, w, y);
        let mut project = String::new();
        for s in sessions {
            if project != s.project {
                project = s.project.clone();
                text(&project, 17.0, true, false, 20.0, y, w - 40.0);
                y += 30.0;
            }
            text(
                &if let Some(origin) = &s.origin {
                    format!(
                        "Me · {}{}",
                        origin.label,
                        if origin.adopted {
                            format!(" · {} · {}", s.label, s.conversation)
                        } else {
                            " · Not connected to a chat".into()
                        }
                    )
                } else {
                    format!("{}  ·  {}", s.label, s.conversation)
                },
                14.0,
                true,
                false,
                29.0,
                y,
                w - 60.0,
            );
            y += 22.0;
            let state = match (s.phase.as_str(), s.owner.as_str(), s.active.is_some()) {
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
            };
            text(
                &format!(
                    "{}  ·  VM {}  ·  {}  ·  {}",
                    state,
                    &s.session[..8],
                    if s.profile == "approved_https" {
                        "HTTPS by approval"
                    } else {
                        "Offline"
                    },
                    if s.policy.read_only {
                        "Read-only files"
                    } else {
                        "Writable copy"
                    }
                ),
                12.0,
                false,
                true,
                29.0,
                y,
                w - 60.0,
            );
            y += 22.0;
            if !matches!(s.phase.as_str(), "ended" | "expired" | "finalized") {
                let deadline = ops::when(s.expires as u64);
                text(
                    &format!("Run {}  ·  Deletes {deadline}", &s.run[..8]),
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if s.cleanup_pending {
                text(
                    "VM retirement or disk cleanup pending",
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if matches!(
                s.phase.as_str(),
                "parking" | "parked" | "resume_queued" | "restoring" | "recovery_pending"
            ) {
                let controller = match s.owner.as_str() {
                    "human" => "You retain control",
                    "waiting" => "Your answer is still pending",
                    _ => "The agent retains control",
                };
                text(controller, 12.0, false, true, 29.0, y, w - 60.0);
                y += 22.0;
                if let Some(lifecycle) = &s.lifecycle {
                    let status = format!(
                        "{} · {}",
                        lifecycle["action"].as_str().unwrap_or(""),
                        lifecycle["status"].as_str().unwrap_or("")
                    );
                    text(&status, 12.0, false, true, 29.0, y, w - 60.0);
                    y += 22.0;
                }
            }
            if s.phase == "finalized" {
                let kept = saved_results
                    .as_ref()
                    .and_then(|value| value.as_array())
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| row["workspace"]["session"] == s.session)
                    });
                let status = kept.map_or_else(
                    || {
                        if saved_results.is_none() {
                            "Saved-result status unavailable.".to_string()
                        } else {
                            "Saved result is no longer retained.".to_string()
                        }
                    },
                    |row| {
                        format!(
                            "Saved result available until {} · Open Saved results",
                            result_time(&row["retained_until"])
                        )
                    },
                );
                text(&status, 12.0, false, true, 29.0, y, w - 60.0);
                y += 22.0;
            }
            if let Some(position) = s.queue_position {
                text(
                    &format!("Queue position {position} · No VM started"),
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if let Some(offer) = s.origin.as_ref().and_then(|h| h.offer.as_ref()) {
                let status = if offer["state"] == "offered"
                    && offer["expires"].as_i64().unwrap_or(0)
                        <= std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs() as i64
                {
                    "expired"
                } else {
                    offer["state"].as_str().unwrap_or("unavailable")
                };
                text(
                    &format!(
                        "Offer to {} · {} · Expires {}",
                        offer["conversation"].as_str().unwrap_or(""),
                        status,
                        ops::when(offer["expires"].as_u64().unwrap_or(0))
                    ),
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if let Some(parent) = &s.parent {
                text(
                    &format!("Project copy from VM {}", &parent[..8]),
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if let Some(detail) = s
                .question
                .as_ref()
                .or(s.detail.as_ref())
                .or(s.active.as_ref())
            {
                let field = NSTextField::wrappingLabelWithString(&ns(detail), self.mtm());
                field.setFrame(rect(29.0, y, w - 70.0, 42.0));
                field.setToolTip(Some(&ns(detail)));
                panel.content.addSubview(&field);
                y += 45.0;
            }
            if s.question.is_some()
                && let Some(detail) = &s.detail
            {
                let field = NSTextField::wrappingLabelWithString(&ns(detail), self.mtm());
                field.setFrame(rect(29.0, y, w - 70.0, 42.0));
                field.setToolTip(Some(&ns(detail)));
                panel.content.addSubview(&field);
                y += 45.0;
            }
            if let Some(grant) = &s.network {
                let state = match grant.state.as_str() {
                    "requested" => "Approval requested",
                    "approved" => "Approved for one request",
                    "in_use" => "Downloading",
                    "revoking" => "Closing connection",
                    "revoked" => "Revoked",
                    "interrupted" => "Interrupted",
                    "completed" => "Completed",
                    "expired" => "Expired",
                    "denied" => "Denied",
                    _ => "Unavailable",
                };
                text(
                    &format!(
                        "{}  ·  GET https://{}:443  ·  Expires {}",
                        state,
                        grant.host,
                        ops::when(grant.expires as u64)
                    ),
                    12.0,
                    true,
                    false,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
                text(
                    &format!("Operation {}", grant.operation),
                    12.0,
                    false,
                    true,
                    29.0,
                    y,
                    w - 60.0,
                );
                y += 22.0;
            }
            if matches!(s.phase.as_str(), "queued" | "preparing") {
                let title = if s.phase == "queued" {
                    "Cancel queued workspace…"
                } else {
                    "Stop starting workspace…"
                };
                let button = make_button(title, sel!(workspaceAction:), self, self.mtm());
                button.setTag(panel.actions.add((
                    s.session.clone(),
                    s.version,
                    "cancel_queued",
                    None,
                )));
                button.setFrame(rect(24.0, y, 218.0, 28.0));
                panel.content.addSubview(&button);
                y += 34.0;
            }
            if matches!(
                s.phase.as_str(),
                "parking" | "parked" | "resume_queued" | "restoring" | "recovery_pending" | "lost"
            ) {
                let action = match s.phase.as_str() {
                    "lost" => Some(("Recover saved files…", "recover_review", 170.0)),
                    "parked" => Some(("Resume workspace", "resume", 160.0)),
                    "resume_queued" | "restoring" => {
                        Some(("Cancel resume", "cancel_resume", 130.0))
                    }
                    _ => None,
                };
                let mut x = 24.0;
                if let Some((title, key, width)) = action {
                    let button = make_button(title, sel!(workspaceAction:), self, self.mtm());
                    button.setTag(panel.actions.add((s.session.clone(), s.version, key, None)));
                    button.setFrame(rect(x, y, width, 28.0));
                    panel.content.addSubview(&button);
                    x += width + 6.0;
                }
                let end = make_button("End run…", sel!(workspaceAction:), self, self.mtm());
                end.setTag(
                    panel
                        .actions
                        .add((s.session.clone(), s.version, "end", None)),
                );
                end.setFrame(rect(x, y, 92.0, 28.0));
                panel.content.addSubview(&end);
                y += 34.0;
            }
            if s.phase == "ready" {
                let mut x = 24.0;
                let mut button = |title: &str, key: &'static str, width: f64, enabled: bool| {
                    if x > 24.0 && x + width > w - 8.0 {
                        x = 24.0;
                        y += 32.0;
                    }
                    let btn = make_button(title, sel!(workspaceAction:), self, self.mtm());
                    let tag = panel.actions.add((
                        s.session.clone(),
                        s.version,
                        key,
                        s.network.as_ref().map(|g| g.request.clone()),
                    ));
                    btn.setTag(tag);
                    btn.setEnabled(enabled);
                    btn.setFrame(rect(x, y, width, 28.0));
                    panel.content.addSubview(&btn);
                    x += width + 4.0;
                };
                if let Some(g) = &s.network
                    && s.version == g.version
                    && s.owner == "agent"
                {
                    match g.state.as_str() {
                        "requested" => {
                            button("Allow GET once", "allow", 138.0, true);
                            button("Deny", "deny", 65.0, true);
                        }
                        "approved" | "in_use" => button("Revoke HTTPS", "revoke", 129.0, true),
                        _ => {}
                    }
                }
                if s.policy.browser {
                    button("Open Firefox", "browser", 105.0, true);
                }
                if s.owner == "human" {
                    button("Run command…", "exec", 126.0, s.active.is_none());
                    button("Review patch…", "review", 116.0, s.active.is_none());
                    if s.baseline.is_some() {
                        button("Compare copies…", "compare", 141.0, s.active.is_none());
                    }
                    if s.baseline.is_some() {
                        button("Try on a copy…", "fork_copy", 128.0, s.active.is_none());
                    }
                    if s.origin.as_ref().is_some_and(|h| !h.adopted) {
                        button("Offer to harness…", "offer", 145.0, s.active.is_none());
                        if s.origin
                            .as_ref()
                            .and_then(|h| h.offer.as_ref())
                            .is_some_and(|o| o["state"] == "offered")
                        {
                            button("Cancel offer", "cancel_offer", 108.0, true);
                        }
                    } else {
                        button("Return to agent…", "return", 143.0, s.active.is_none());
                    }
                } else {
                    button("Take control", "take", 112.0, s.owner != "taking");
                    if s.owner == "waiting" {
                        button("Decline…", "decline", 90.0, true);
                    }
                }
                if s.profile == "offline" {
                    button(
                        "Park workspace",
                        "park",
                        136.0,
                        s.park_supported && s.active.is_none() && s.owner != "taking",
                    );
                }
                button("End run…", "end", 92.0, true);
                y += 34.0;
                if s.profile == "offline"
                    && let Some(error) = &s.park_unavailable
                {
                    text(
                        &format!("Parking unavailable: {error}"),
                        12.0,
                        false,
                        true,
                        29.0,
                        y,
                        w - 60.0,
                    );
                    y += 22.0;
                }
            }
            y += 12.0;
        }
        y = self.render_disposable_calls(panel, &calls, false, w, y);
        if let Some(e) = error {
            text(&e, 13.0, false, true, 20.0, y, w - 40.0);
            y += 30.0;
        } else if project.is_empty() && calls.is_empty() {
            text(
                "No agent workspaces yet",
                14.0,
                false,
                true,
                20.0,
                y,
                w - 40.0,
            );
            y += 30.0;
        }
        panel.content.setFrameSize(NSSize::new(w, y.max(80.0)));
    }

    fn render_disposable_calls(
        &self,
        panel: &mut ActivityWindow,
        calls: &[sessions::disposable::Call],
        live: bool,
        w: f64,
        mut y: f64,
    ) -> f64 {
        let mut rows = calls
            .iter()
            .filter(|call| call.finished.is_none() == live)
            .peekable();
        if rows.peek().is_none() {
            return y;
        }
        let text =
            |value: &str, tooltip: &str, x: f64, y: f64, width: f64, size: f64, bold: bool| {
                let field = label(value, size, bold, !bold, self.mtm());
                field.setFrame(rect(x, y, width, 22.0));
                field.setToolTip(Some(&ns(tooltip)));
                panel.content.addSubview(&field);
            };
        let title = if live {
            "Running disposable calls"
        } else {
            "Recent disposable calls"
        };
        text(title, title, 20.0, y, w - 40.0, 17.0, true);
        y += 29.0;
        let dates = objc2_foundation::NSDateFormatter::new();
        dates.setDateFormat(Some(&ns("dd MMM yyyy, HH:mm:ss")));
        for call in rows {
            let mut caller = match (&call.label, &call.client) {
                (Some(label), Some(id)) => format!("{label} ({})", &id[..8]),
                _ => "Unpaired local caller".into(),
            };
            if let Some(chat) = &call.conversation {
                caller.push_str(&format!("  ·  {chat}"));
            }
            text(
                &caller,
                &caller,
                29.0,
                y,
                w - if live { 130.0 } else { 60.0 },
                14.0,
                true,
            );
            if live {
                let btn = make_button("Stop", sel!(workspaceAction:), self, self.mtm());
                btn.setTag(panel.actions.add((
                    call.invocation_id.clone(),
                    0,
                    "stop_disposable",
                    None,
                )));
                btn.setEnabled(!call.stop_requested);
                btn.setFrame(rect(w - 90.0, y, 68.0, 25.0));
                panel.content.addSubview(&btn);
            }
            y += 23.0;
            let status = match call.state.as_str() {
                "starting" | "running" if call.stop_requested => "Stopping".into(),
                "starting" => "Starting VM".into(),
                "running" => "VM running".into(),
                "exited" => format!("Exited {}", call.exit_code.unwrap_or_default()),
                "timed_out" => "Timed out".into(),
                "canceled" => "Canceled".into(),
                "interrupted" => "Interrupted".into(),
                _ => "Runtime error".into(),
            };
            let date = objc2_foundation::NSDate::dateWithTimeIntervalSince1970(
                call.finished.unwrap_or(call.started) as f64,
            );
            let time = dates.stringFromDate(&date);
            let detail = format!(
                "{status}  ·  Offline  ·  {time}  ·  VM call {}",
                &call.invocation_id[..8]
            );
            let mut tooltip = format!("{detail}\nInvocation {}", call.invocation_id);
            if let Some(id) = &call.call_id {
                tooltip.push_str(&format!("\nHarness call {id}"));
            }
            text(&detail, &tooltip, 29.0, y, w - 60.0, 12.0, false);
            y += 33.0;
        }
        y + 7.0
    }

    fn act_on_workspace(&self, tag: usize) {
        let target = self
            .ivars()
            .activity
            .borrow()
            .as_ref()
            .and_then(|p| p.actions.get(tag))
            .cloned();
        let Some((session, version, action, network_request)) = target else {
            return;
        };
        if action == "saved_results" {
            self.show_saved_results();
            return;
        }
        if action == "connect" {
            self.connect_workspace();
            return;
        }
        if action == "capacity" {
            self.configure_workspace_capacity();
            return;
        }
        if action == "parking_storage" {
            match sessions::human(OwnerCommand::ParkingStorage { gib: None }) {
                Ok(snapshot) => {
                    let reserved = snapshot["reserved_bytes"].as_u64().unwrap_or(0) as f64
                        / (1u64 << 30) as f64;
                    let current = snapshot["limit_bytes"].as_u64().unwrap_or(128 << 30) >> 30;
                    let prompt = format!(
                        "This library reserves {reserved:.1} GiB for saved VMs, restore attempts and their working disks. Enter a budget of 1–1024 GiB. Parking preserves the original deletion deadline. This is separate from VM/RAM capacity and personal VMs."
                    );
                    if let Some(value) = self.ask(
                        "Saved VM storage budget",
                        &prompt,
                        "Save budget",
                        &current.to_string(),
                    ) {
                        let result = value
                            .trim()
                            .parse::<u64>()
                            .map_err(|_| "Enter a whole number of GiB.".to_string())
                            .and_then(|gib| {
                                sessions::human(OwnerCommand::ParkingStorage { gib: Some(gib) })
                            });
                        if let Err(error) = result {
                            self.alert("Storage budget unchanged", &error);
                        }
                    }
                }
                Err(error) => self.alert("Storage budget unavailable", &error),
            }
            return;
        }
        if action == "install_browser" {
            self.install_workspace_browser();
            return;
        }
        if action == "connection" {
            if let Some(client) = sessions::connections().ok().and_then(|all| {
                all.into_iter()
                    .find(|c| c["client"] == session && c["revoked"] == false)
            }) {
                self.show_connection(&client);
            }
            return;
        }
        if action == "browser" {
            if sessions::activity().is_ok_and(|rows| {
                rows.iter().any(|s| {
                    s.session == session
                        && s.version == version
                        && s.phase == "ready"
                        && s.policy.browser
                })
            }) {
                self.open_workspace_browser(&session);
            }
            return;
        }
        let max_seconds = sessions::activity()
            .ok()
            .and_then(|all| all.into_iter().find(|s| s.session == session))
            .map_or(60, |s| s.policy.max_command_seconds.min(60));
        let review_session = session.clone();
        let command = match action {
            "allow" | "deny" | "revoke" => {
                let Some(request) = network_request else {
                    return;
                };
                OwnerCommand::NetworkDecision {
                    session,
                    version,
                    request,
                    decision: action.into(),
                }
            }
            "stop_disposable" => OwnerCommand::StopDisposable {
                invocation_id: session,
            },
            "disconnect" => {
                if !self.confirm("Revoke this harness?", "Its key will stop working. DeskVM will end its retained workspaces and stop its disposable calls. Export or keep reviewed results first. Kept results remain on this Mac until their own retention deadline or deletion.", "Revoke access", true) { return; }
                OwnerCommand::Revoke { client: session }
            }
            "copies" => {
                let Some(command) = self.copy_form(&session, None) else {
                    return;
                };
                command
            }
            "fork_copy" => {
                let Some(source) = sessions::activity().ok().and_then(|all| {
                    all.into_iter()
                        .find(|s| s.session == session && s.version == version)
                }) else {
                    return;
                };
                let Some(command) = self.copy_form(&source.client, Some(&source)) else {
                    return;
                };
                command
            }
            "offer" => {
                let Some(s) = sessions::activity().ok().and_then(|all| {
                    all.into_iter()
                        .find(|s| s.session == session && s.version == version)
                }) else {
                    return;
                };
                let prompt = format!(
                    "Enter the exact chat ID configured in {} (connection {}). Acceptance shares this copy's current files and Firefox state, including your edits and signed-in sessions. Background services may still change files. You keep control until acceptance. Human input or commands cancel this offer. It expires within five minutes or at the workspace deadline.",
                    s.label,
                    &s.client[..8]
                );
                let Some(chat) = self.ask(
                    "Offer this copy to a harness chat",
                    &prompt,
                    "Offer copy",
                    "",
                ) else {
                    return;
                };
                OwnerCommand::Offer {
                    session,
                    version,
                    conversation: chat.trim().into(),
                    seconds: 300,
                }
            }
            "cancel_offer" => OwnerCommand::CancelOffer { session, version },
            "review" => OwnerCommand::Review { session, version },
            "recover_review" => {
                if !self.confirm("Recover saved project files?", "DeskVM will read a private copy of the interrupted disk in a clean VM. The original disk is preserved. This recovers saved project files only; memory, browser state and unflushed writes are absent. Interrupted commands remain unknown.", "Recover files", false) {
                    return;
                }
                OwnerCommand::RecoverReview { session, version }
            }
            "compare" => {
                let Some((right, right_version)) = self.choose_comparison(&session, version) else {
                    return;
                };
                OwnerCommand::Compare {
                    left: session,
                    left_version: version,
                    right,
                    right_version,
                }
            }
            "park" | "resume" | "cancel_resume" => {
                let Ok(id) = getrandom::u64() else {
                    return;
                };
                let operation = match action {
                    "park" => sessions::LifecycleAction::Park,
                    "resume" => sessions::LifecycleAction::Resume,
                    _ => sessions::LifecycleAction::CancelResume,
                };
                OwnerCommand::Lifecycle {
                    session,
                    version,
                    operation,
                    request_id: format!("human-{action}-{id:016x}"),
                }
            }
            "take" => OwnerCommand::Take { session, version },
            "return" | "decline" => {
                let title = if action == "return" {
                    "Return control to the agent"
                } else {
                    "Decline the agent’s request"
                };
                let Some(note) = self.ask(title, "Optional note for this conversation", "Send", "")
                else {
                    return;
                };
                if action == "return" {
                    OwnerCommand::Return {
                        session,
                        version,
                        note,
                    }
                } else {
                    OwnerCommand::Decline {
                        session,
                        version,
                        note,
                    }
                }
            }
            "end" => {
                if !self.confirm(
                    "End this workspace?",
                    "DeskVM will stop this run and delete its working disk, saved VM state and restore attempts.",
                    "End run",
                    true,
                ) {
                    return;
                }
                OwnerCommand::End { session, version }
            }
            "cancel_queued" => {
                if !self.confirm(
                    "Cancel this workspace?",
                    "Remove it from the queue or stop its startup. Other workspaces continue.",
                    "Cancel workspace",
                    true,
                ) {
                    return;
                }
                OwnerCommand::End { session, version }
            }
            "exec" => {
                let Some(cmd)=self.ask("Run a command in this Linux workspace","The output is shown to you. Files you change remain in the workspace when you return control.","Run","") else{return;};
                if cmd.is_empty() {
                    return;
                }
                let Ok(id) = getrandom::u64() else {
                    return;
                };
                OwnerCommand::Exec {
                    session,
                    version,
                    operation: format!("human-{id:016x}"),
                    argv: vec!["/bin/sh".into(), "-c".into(), cmd],
                    timeout: max_seconds,
                }
            }
            _ => return,
        };
        let show_result = action == "exec";
        std::thread::spawn(move || {
            let result = sessions::human(command);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    let Some(manager) = m.get() else {
                        return;
                    };
                    match result {
                        Ok(r) if matches!(action,"review"|"recover_review") => {
                            manager.defer_activity_reply(ActivityReply::Review {
                                session: review_session,
                                version,
                                review: r,
                            });
                        }
                        Ok(r) if action == "compare" => {
                            manager.defer_activity_reply(ActivityReply::Comparison(r));
                        }
                        Ok(r) if show_result => {
                            let out = format!(
                                "{}{}",
                                r["stdout"].as_str().unwrap_or(""),
                                r["stderr"].as_str().unwrap_or("")
                            );
                            manager.defer_activity_reply(ActivityReply::Alert {
                                title: format!("Guest command exited {}", r["exit_code"]),
                                message: out.chars().take(3000).collect::<String>(),
                            });
                        }
                        Err(e) => manager.defer_activity_reply(ActivityReply::Alert {
                            title: "Workspace action unavailable".into(),
                            message: e,
                        }),
                        _ => {}
                    }
                    manager.refresh_activity();
                })
            });
        });
    }
    fn review_export(&self, session: &str, version: i64, review: &serde_json::Value) {
        let files = review["files"].as_array().map_or(0, Vec::len);
        let panel = NSAlert::new(self.mtm());
        let saved = review["saved_result"].is_string();
        let recovered = review["recovered"] == true;
        panel.setMessageText(&ns(if saved {
            "Saved project result"
        } else if recovered {
            "Recovered project files"
        } else {
            "Review workspace changes"
        }));
        panel.setInformativeText(&ns(&format!(
            "{files} changed files. Captured {}. {} Last recorded harness operation: {}. This is not a test verdict.",
            result_time(&review["captured_at"]),
            if saved { format!("Kept until {}. Workspace access has ended.", result_time(&review["retained_until"])) } else if recovered { "Recovered saved files only. Memory, browser state and unflushed writes are absent. Interrupted operations remain unknown. The original disk is preserved until End or expiry.".into() } else { "You can keep this exact reviewed capture and stop the VM to free its slot. Later changes and browser/runtime state will be discarded.".into() },
            review["last_harness_result"]
        )));
        let preview = NSTextView::scrollableTextView(self.mtm());
        preview.setFrame(rect(0.0, 0.0, 560.0, 310.0));
        if let Some(text) = preview
            .documentView()
            .and_then(|d| d.downcast::<NSTextView>().ok())
        {
            text.setEditable(false);
            text.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
                11.0,
                unsafe { objc2_app_kit::NSFontWeightRegular },
            )));
            text.setString(&ns(review["patch"].as_str().unwrap_or("")));
        }
        panel.setAccessoryView(Some(&preview));
        panel
            .addButtonWithTitle(&ns("Save patch…"))
            .setEnabled(files > 0);
        if !saved && !recovered {
            panel.addButtonWithTitle(&ns("Keep reviewed result & stop…"));
        }
        panel.addButtonWithTitle(&ns("Close"));
        match panel.runModal() {
            1000 => self.save_review_patch(session, version, review),
            1001 if !saved && !recovered => self.keep_result(session, version, review),
            _ => {}
        }
    }

    fn save_review_patch(&self, session: &str, version: i64, review: &serde_json::Value) {
        let saved = review["saved_result"].as_str();
        let available = saved.map_or_else(
            || sessions::captured_review_available(session, version, review),
            |id| sessions::human(OwnerCommand::SavedResult { result: id.into() }).is_ok(),
        );
        if !available {
            self.alert(
                "Review is no longer available",
                "Control changed or the workspace ended. Take control and review again.",
            );
            return;
        }
        let dest = objc2_app_kit::NSSavePanel::savePanel(self.mtm());
        dest.setNameFieldStringValue(&ns(&format!("workspace-{}.patch", &session[..8])));
        if dest.runModal() != NSModalResponseOK {
            return;
        }
        let Some(path) = dest
            .URL()
            .and_then(|url| url.path())
            .map(|s| PathBuf::from(s.to_string()))
        else {
            return;
        };
        let digest = review["review"].as_str().unwrap_or("").to_owned();
        let command = if let Some(id) = saved {
            OwnerCommand::ExportResult {
                result: id.into(),
                review: digest,
                path,
            }
        } else {
            OwnerCommand::Export {
                session: session.into(),
                version,
                path,
                review: digest,
            }
        };
        std::thread::spawn(move || {
            let reply = match sessions::human(command) {
                Ok(saved) => ActivityReply::Alert {
                    title: "Patch saved".into(),
                    message: format!(
                        "Saved {} bytes to {}. The project source has not been changed.",
                        saved["bytes"],
                        saved["path"].as_str().unwrap_or("")
                    ),
                },
                Err(error) => ActivityReply::Alert {
                    title: "Could not save the patch".into(),
                    message: error,
                },
            };
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.defer_activity_reply(reply);
                    }
                })
            });
        });
    }
}

#[cfg(test)]
mod activity_action_tests {
    use super::ActivityActions;

    #[test]
    fn a_click_from_a_previous_render_cannot_authorize_the_new_row() {
        let mut actions = ActivityActions::default();
        let old = actions.add(("workspace-a".into(), 1, "allow", Some("request-a".into())));
        actions.clear();
        let current = actions.add(("workspace-b".into(), 1, "allow", Some("request-b".into())));
        assert!(actions.get(old as usize).is_none());
        let target = actions.get(current as usize).unwrap();
        assert_eq!(target.0, "workspace-b");
        assert_eq!(target.3.as_deref(), Some("request-b"));
        actions.clear();
        assert!(actions.get(current as usize).is_none());
    }
}
