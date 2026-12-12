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
    scroll: Retained<NSScrollView>,
    page: LibraryPage,
    home: Option<(personal_hub::home::Filter, usize)>,
    more: bool,
    content: Retained<FlippedView>,
    actions: ActivityActions,
    signature: String,
    link: Option<String>,
    preferred_review: Option<i64>,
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
        self.route_workspace(WorkspaceDestination::Link(link.into()));
        valid
    }

    fn show_activity_for(&self, link: Option<String>) {
        self.enter_workspace_page(link, None);
    }

    fn refresh_activity(&self) {
        let mut panel = self.ivars().activity.borrow_mut();
        let Some(panel) = panel.as_mut() else { return };
        if !panel.visible() { return; }
        let w = panel.scroll.contentSize().width.max(300.0);
        let snapshot = if let Some(url) = &panel.link {
            sessions::linked_activity(url)
                .map(|s| (vec![s], Vec::new()))
                .map_err(|_| sessions::links::UNAVAILABLE.to_string())
        } else if panel.page == LibraryPage::Connections {
            Ok((Vec::new(), Vec::new()))
        } else if let LibraryPage::Detail(id) = &panel.page {
            sessions::library_session(id).map(|s| (vec![s], Vec::new()))
        } else {
            sessions::activity_snapshot(panel.page == LibraryPage::History)
        };
        let (sessions, calls, mut error) = match snapshot {
            Ok((sessions, calls)) => (sessions, calls, None),
            Err(e) => (Vec::new(), Vec::new(), Some(e)),
        };
        let connections = if panel.page == LibraryPage::Connections && panel.link.is_none() {
            sessions::connections().unwrap_or_else(|e| { error=Some(e); Vec::new() })
        } else {
            Vec::new()
        };
        let saved_results = if matches!(panel.page, LibraryPage::Detail(_)) && panel.link.is_none() {
            sessions::human(OwnerCommand::SavedResults).ok()
        } else {
            Some(serde_json::json!([]))
        };
        // The warning can become visible while all journal rows are unchanged.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let warning_boundaries: Vec<_> = sessions
            .iter()
            .map(|s| (s.expires <= now + 60, s.deadlines.cutoff() <= now + 60))
            .collect();
        let signature = serde_json::to_string(&(
            &warning_boundaries,
            (crate::personal::vault::busy(),sessions.iter().map(crate::personal::vault::local::connected).collect::<Vec<_>>()),
            &sessions,
            &calls,
            &panel.page,
            panel.more,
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
        // Rebuilding the document must not move a keyboard user to another
        // session or reset a scrolled list when the broker updates in the background.
        let origin = panel.scroll.contentView().bounds().origin;
        let responder = self.window().firstResponder();
        let focused_action = responder.as_ref().and_then(|r| r.downcast_ref::<NSButton>())
            .filter(|b| b.isDescendantOf(&panel.content))
            .and_then(|b| panel.actions.get(b.tag() as usize)).cloned();
        let focused_tabs = responder.as_ref().and_then(|r| r.downcast_ref::<NSSegmentedControl>())
            .is_some_and(|t| t.isDescendantOf(&panel.content));
        for view in panel.content.subviews().to_vec() {
            view.removeFromSuperview();
        }
        panel.actions.clear();
        (|| {
        let content = panel.content.clone();
        let text =
            |value: &str, size: f64, bold: bool, secondary: bool, x: f64, y: f64, width: f64| {
                let field = label(value, size, bold, secondary, self.mtm());
                field.setFrame(rect(x, y, width, 23.0));
                field.setToolTip(Some(&ns(value)));
                content.addSubview(&field);
            };
        let mut y = self.workspace_heading(panel, w, &sessions, &calls);
        if error.is_some() && panel.link.is_some() {
            text("Workspace unavailable", 23.0, true, false, 28.0, y, w-56.0);
            text("This link has expired.", 13.0, false, true, 28.0, y+36.0, w-56.0);
            panel.content.setFrameSize(NSSize::new(w,y+100.0));
            return;
        }
        if panel.link.is_none() && panel.page == LibraryPage::Connections {
            if let Some(err)=&error { text(err,13.0,false,true,28.0,y,w-56.0); y+=38.0; }
            text("Start in a chat",17.,true,false,27.,y,w-54.);
            text("Install the plugin once. In a new chat, ask for a task and approve the files to copy.",13.,false,true,27.,y+28.,w-54.);
            let setup=self.workspace_button(panel,"Install plugin…","agent_setup","",0,24.,y+57.,143.);
            setup.setEnabled(!self.ivars().pairing.get());
            self.workspace_button(panel,"Try a prompt…","starter_prompts","",0,177.,y+57.,151.);
            y+=111.;
            self.workspace_rule(panel,w,y);
            y+=21.;
            text("Create a workspace",17.,true,false,27.,y,w-54.);
            text("Choose Git folders, review a copy and decide which tools can use a vault.",13.,false,true,27.,y+28.,w-54.);
            let action=self.workspace_button(panel,"Add project…","connect","",0,24.,y+57.,143.);
            action.setEnabled(!self.ivars().pairing.get());
            text("Use with the plugin or a paired agent.",12.,false,true,180.,y+62.,w-207.);
            y+=106.;
        }
        if !connections.is_empty() {
            text("Project access", 15.0, true, false, 20.0, y, w - 40.0);
            y += 30.0;
            for client in &connections {
                let id = client["client"].as_str().unwrap_or("");
                let revoked = client["revoked"] == true;
                let description = format!(
                    "{} · {} · {}{}",
                    client["project"].as_str().unwrap_or(""),
                    client["label"].as_str().unwrap_or(""),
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
                if let Some(purpose) = client["policy"]["guidance"]["purpose"].as_str() {
                    text(&format!("Purpose · {purpose}"), 12.0, false, revoked, 29.0, y - 6.0, w - 58.0);
                    y += 21.0;
                }
                if let Some(template) = client["policy"].get("template") {
                    let detail = format!("{}  ·  {}  ·  {}",
                        template["profile"].as_str().unwrap_or(""),
                        template["name"].as_str().unwrap_or(""),
                        template["version"].as_str().and_then(|s| s.get(..12)).unwrap_or(""));
                    text(&detail, 12.0, false, true, 29.0, y - 6.0, w - 58.0);
                    y += 21.0;
                }
            }
            y += 10.0;
        }
        if panel.link.is_none() && matches!(panel.page, LibraryPage::Live | LibraryPage::History) {
            if let Some(e) = error {
                text(&e, 13.0, false, true, 28.0, y, w-56.0);
                y+=44.0;
            } else {
                y=self.workspace_list(panel,&sessions,&calls,w,y);
            }
            panel.content.setFrameSize(NSSize::new(w,y.max(100.0)));
            return;
        }
        if panel.page == LibraryPage::Connections {
            self.workspace_rule(panel,w,y);
            y+=19.;
            self.workspace_button(panel,if panel.more {"Hide advanced"} else {"Advanced…"},"more_actions","",0,24.,y,143.);
            if !panel.more {
                panel.content.setFrameSize(NSSize::new(w,y+57.));
                return;
            }
            self.workspace_button(panel,"Feature guide…","feature_guide","",0,177.,y,151.);
            y+=55.;
            for (name,desc,title,key) in [
                ("Firefox runtime","Enable Firefox for new workspace connections.","Install runtime…","install_browser"),
                ("VM capacity","Limit the number of agent VMs and their total memory.","VM capacity…","capacity"),
                ("Saved VM storage","Set the disk budget for parked workspaces.","Storage budget…","parking_storage"),
            ]{
                text(name,14.0,true,false,28.0,y,w-214.0);text(desc,12.0,false,true,28.0,y+22.0,w-214.0);
                self.workspace_button(panel,title,key,"",0,w-177.0,y+4.0,150.0).setEnabled(!self.ivars().pairing.get()); y+=57.0;
            }
            panel.content.setFrameSize(NSSize::new(w,y));
            return;
        }
        let mut found = false;
        for s in sessions {
            if let LibraryPage::Detail(ref id) = panel.page {
                if &s.session != id { continue; }
            }
            found = true;
            let origin = if s.origin.as_ref().is_some_and(|o| !o.adopted) {
                format!("Your copy  ·  {}", s.project)
            } else {
                format!("{}  ·  {}", s.label, s.project)
            };
            self.workspace_label(panel, workspace_name(&s), 25.0, true, false, 27.0, y, w-54.0, 36.0);
            y += 40.0;
            text(&origin, 14.0, false, true, 29.0, y, w-58.0);
            y += 34.0;
            let prompt = workspace_prompt(&s, panel.preferred_review);
            let promoted = prompt.as_ref().and_then(|p| p.action).map(|(_,key)| key);
            if let Some(prompt) = &prompt {
                y = self.handoff_card(panel, &s, prompt, w, y);
            } else {
                self.workspace_rule(panel, w, y);
                y += 19.0;
            }
            let state = workspace_state(&s);
            let focused=prompt.as_ref().is_some_and(|p|p.question) && !panel.more;
            if !focused {
                text(if state == "Ready" { "Ready" } else { state }, 15.0, true, false, 29.0, y, w-58.0);
                y += 27.0;
            }
            if let Some(task) = &s.task {
                let repeats_prompt = prompt.as_ref().is_some_and(|p| !p.question && p.message == task.summary);
                let report = if repeats_prompt && task.fresh {
                    format!("Agent status · {}", task.state.label())
                } else {
                    reported_task(&s).unwrap_or_default()
                };
                let field = NSTextField::wrappingLabelWithString(&ns(&report), self.mtm());
                let width = w - 58.0;
                let height = field.cell().map(|cell| cell.cellSizeForBounds(rect(0.0,0.0,width,10000.0)).height.ceil()).unwrap_or(24.0).max(24.0);
                field.setFrame(rect(29.0,y,width,height));
                panel.content.addSubview(&field);
                y += height;
                text(&format!("Reported {}",ops::when(task.reported_at as u64)),12.0,false,true,29.0,y,width);
                y += 23.0;
                if let Some(observed) = observed_task_operation(&s) {
                    text(&observed,12.0,false,true,29.0,y,width);
                    y += 23.0;
                }
                if let Some(review) = &task.pending_review
                    && !prompt.as_ref().is_some_and(|p| !p.question)
                    && (task.state != sessions::TaskState::ReadyForReview
                        || review.summary != task.summary || !task.fresh)
                {
                    let message = if review.summary.is_empty() {
                        "Result ready for review".to_owned()
                    } else {
                        format!("Result ready for review · {}", review.summary)
                    };
                    self.workspace_label(panel, &message, 13.0, true, false, 29.0, y, width, 24.0);
                    y += 25.0;
                }
            }
            // Access and lifetime are relevant to a handoff; the run ID is
            // useful only for disambiguation or troubleshooting.
            if panel.more || workspace_finished(&s) {
                text(&format!("VM {}  ·  Run {}", &s.session[..8], &s.run[..8]), 12.0, false, true, 29.0, y, w-58.0);
                y += 21.0;
            }
            if let Some(template) = &s.policy.template {
                let detail = format!("Template {}  ·  {}  ·  {}", template.name, template.profile,
                    template.version.get(..12).unwrap_or(""));
                text(&detail, 12.0, false, true, 29.0, y, w-58.0);
                y += 21.0;
            }
            if !focused && let Some(g) = &s.policy.guidance {
                let job = format!("Purpose · {}\nUse when · {}\nStop when · {}", g.purpose, g.use_when, g.stop_when);
                let notes = NSTextField::wrappingLabelWithString(&ns(&job), self.mtm());
                notes.setFont(Some(&NSFont::systemFontOfSize(13.0)));
                let width = w - 58.0;
                let height = notes.cell().map(|c| c.cellSizeForBounds(rect(0.0, 0.0, width, 10000.0)).height.ceil()).unwrap_or(60.0);
                notes.setFrame(rect(29.0, y, width, height));
                notes.setToolTip(Some(&ns(&job)));
                content.addSubview(&notes);
                y += height + 8.0;
            }
            let network = if s.profile != "approved_https" { "Offline" }
                else if crate::personal::vault::local::eligible(&s) {
                    if crate::personal::vault::local::connected(&s) { "Local vault connected" }
                    else { "Local vault disconnected" }
                }
                else if s.policy.outbound.as_ref().is_some_and(|r| r.tools.iter().any(|t|t.approval==crate::sandbox::tool::Approval::Automatic)) {
                    "HTTPS · preapproved tool reads"
                } else { "HTTPS by approval" };
            let files = if s.policy.read_only { "Read-only files" } else { "Writable copy" };
            let runtime = if s.policy.lightweight {
                format!("Light · {} GiB  ·  ", s.policy.memory_gib)
            } else {
                String::new()
            };
            text(&format!("{runtime}{network}  ·  {files}"), 12.0, false, true, 29.0, y, w-58.0);
            y += 25.0;
            if !workspace_finished(&s) {
                let warning = if s.expires <= now + 60 {
                    Some("Deletes within a minute. Save your work now.")
                } else if !s.retained() && s.deadlines.cutoff() <= now + 60 {
                    Some("Agent access ends within a minute.")
                } else {
                    None
                };
                if let Some(warning) = warning {
                    text(warning, 13.0, true, false, 29.0, y, w - 58.0);
                    y += 24.0;
                }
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
                    _ if s.retained() => "Restores for you only",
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
                .as_ref().filter(|_| !s.retained())
                .or(s.detail.as_ref())
                .or(s.active.as_ref())
                && !prompt.as_ref().is_some_and(|p| p.question && p.message == detail)
            {
                let field = NSTextField::wrappingLabelWithString(&ns(detail), self.mtm());
                let width = w - 60.0;
                let height = field.cell().map(|cell| cell.cellSizeForBounds(rect(0.0, 0.0, width, 10000.0)).height.ceil()).unwrap_or(40.0).max(24.0);
                field.setFrame(rect(29.0, y, width, height));
                field.setToolTip(Some(&ns(detail)));
                panel.content.addSubview(&field);
                y += height + 9.0;
            }
            if s.question.is_some() && !s.retained()
                && let Some(detail) = &s.detail
            {
                let field = NSTextField::wrappingLabelWithString(&ns(detail), self.mtm());
                let width = w - 60.0;
                let height = field.cell().map(|cell| cell.cellSizeForBounds(rect(0.0, 0.0, width, 10000.0)).height.ceil()).unwrap_or(40.0).max(24.0);
                field.setFrame(rect(29.0, y, width, height));
                field.setToolTip(Some(&ns(detail)));
                panel.content.addSubview(&field);
                y += height + 9.0;
            }
            if let Some(grant) = &s.network && (panel.more || matches!(grant.state.as_str(),"requested"|"approved"|"in_use"|"revoking")) {
                let state = match grant.state.as_str() {
                    "requested" => "Approval requested",
                    "approved" => "Approved for one request",
                    "in_use" => "In use",
                    "revoking" => "Closing connection",
                    "revoked" => "Revoked",
                    "interrupted" => "Interrupted",
                    "completed" => "Completed",
                    "expired" => "Expired",
                    "denied" => "Denied",
                    _ => "Unavailable",
                };
                let scope = if grant.request.trim_start_matches("owner-tool-").starts_with("broker-") {
                    "BROKERED · one read through the vault"
                } else if grant.request.starts_with("direct-") || grant.request.starts_with("owner-tool-direct-") {
                    "DIRECT · command and children receive the real secret"
                } else if grant.host.contains('/') { "Only this resource" } else { "Any path on this host" };
                let name = s.policy.outbound.as_ref().and_then(|r| r.binding_name(&grant.host))
                    .map(|n| format!("Resource {n}  ·  ")).unwrap_or_default();
                let target = if s.policy.outbound.as_ref().is_some_and(|r|r.local_resource(&grant.host)) {
                    format!("Local vault · {}",grant.host.rsplit('/').next().unwrap_or(""))
                } else {format!("GET https://{}",grant.host)};
                let mut detail = format!("{state}  ·  {scope}  ·  Expires {}\n{name}{target}", ops::when(grant.expires as u64));
                if let Some(route)=&s.policy.outbound
                    && let Some(review)=route.direct_summary(&grant.request,&grant.host) {
                    detail.push_str(&format!("\n{review}"));
                }
                let field = NSTextField::wrappingLabelWithString(&ns(&detail), self.mtm());
                let width = w - 60.0;
                let height = field.cell().map(|cell| cell.cellSizeForBounds(rect(0.0, 0.0, width, 10000.0)).height.ceil()).unwrap_or(44.0).max(38.0);
                field.setFrame(rect(29.0, y, width, height));
                field.setToolTip(Some(&ns(&detail)));
                panel.content.addSubview(&field);
                y += height + 5.0;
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
            let show_more = panel.more;
            let global_view = panel.link.is_none();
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
                if show_more {
                let end = make_button("End run…", sel!(workspaceAction:), self, self.mtm());
                end.setTag(
                    panel
                        .actions
                        .add((s.session.clone(), s.version, "end", None)),
                );
                end.setFrame(rect(x, y, 92.0, 28.0));
                panel.content.addSubview(&end);
                }
                y += 34.0;
            }
            if s.phase == "ready" {
                let mut x = 24.0;
                let mut button = |title: &str, key: &'static str, width: f64, enabled: bool| {
                    if Some(key) == promoted { return; }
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
                    if enabled && ((key=="take" && s.owner=="waiting") || key=="return") {
                        btn.setBezelColor(Some(&NSColor::controlAccentColor()));
                    }
                    btn.setFrame(rect(x, y, width, 28.0));
                    panel.content.addSubview(&btn);
                    x += width + 4.0;
                };
                if let Some(g) = &s.network
                    && s.version == g.version
                    && (s.owner == "agent" || (s.owner=="human" && g.request.starts_with("owner-tool-")))
                {
                    match g.state.as_str() {
                        "requested" => {
                            let direct = g.request.starts_with("direct-") || g.request.starts_with("owner-tool-direct-");
                            button(if direct {"Send secret once"} else {"Allow GET once"}, "allow", 152.0, true);
                            button("Deny", "deny", 65.0, true);
                        }
                        "approved" | "in_use" => button("Revoke HTTPS", "revoke", 129.0, true),
                        _ => {}
                    }
                }
                if global_view && crate::personal::vault::local::eligible(&s) {
                    if crate::personal::vault::local::connected(&s) {
                        button("Disconnect vault", "vault_off", 151.0, true);
                    } else {
                        button("Connect vault…", "vault_on", 143.0, !crate::personal::vault::busy());
                    }
                }
                if s.policy.browser {
                    button("Open Firefox", "browser", 105.0, true);
                }
                if s.owner == "human" {
                    button("Run command…", "exec", 126.0, s.active.is_none());
                    button("Review patch…", "review", 116.0, s.active.is_none());
                    if global_view && show_more && s.baseline.is_some() {
                        button("Compare copies…", "compare", 141.0, s.active.is_none());
                    }
                    if show_more && s.baseline.is_some() && !s.retained() {
                        button("Try on a copy…", "fork_copy", 128.0, s.active.is_none());
                    }
                    if !s.retained() && s.origin.as_ref().is_some_and(|h| !h.adopted) {
                        button("Offer to agent…", "offer", 145.0, s.active.is_none());
                        if s.origin
                            .as_ref()
                            .and_then(|h| h.offer.as_ref())
                            .is_some_and(|o| o["state"] == "offered")
                        {
                            button("Cancel offer", "cancel_offer", 108.0, true);
                        }
                    } else if !s.retained() {
                        button("Return to agent…", "return", 143.0, s.active.is_none());
                    }
                } else {
                    if s.owner == "agent" && s.task.as_ref().is_some_and(|t| t.pending_review.is_some()) {
                        button("Take control to review", "take", 170.0, true);
                    } else {
                        button("Take control", "take", 112.0, s.owner != "taking");
                    }
                    if s.owner == "waiting" {
                        button("Decline…", "decline", 90.0, true);
                    }
                }
                if show_more && s.profile == "offline" {
                    button(
                        "Park workspace",
                        "park",
                        136.0,
                        s.park_supported && s.active.is_none() && s.owner != "taking",
                    );
                }
                if show_more {
                    if s.retained() { button("Delete workspace…", "delete_private", 160.0, true); }
                    else { button("End run…", "end", 92.0, true); }
                }
                y += 34.0;
                if show_more && s.profile == "offline"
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
            if let Some(review) = s.task.as_ref().and_then(|t| t.pending_review.as_ref()) {
                let dismiss = make_button("Dismiss review notice", sel!(workspaceAction:), self, self.mtm());
                dismiss.setTag(panel.actions.add((
                    s.session.clone(), review.revision, "ack_review", Some(s.run.clone()),
                )));
                dismiss.setFrame(rect(24.0, y, 175.0, 28.0));
                panel.content.addSubview(&dismiss);
                y += 34.0;
            }
            if matches!(s.phase.as_str(),"ready"|"parked"|"parking"|"resume_queued"|"restoring"|"recovery_pending"|"lost") {
                self.workspace_button(panel,if show_more {"Fewer actions"} else {"More actions…"},"more_actions",&s.session,s.version,24.0,y,120.0);
                y+=34.0;
            }
            if s.policy.outbound.as_ref().is_some_and(|r|!r.tools.is_empty()) {
                self.workspace_button(panel,"Access history…","access_history",&s.session,s.version,24.,y,154.);
                y+=34.;
            }
            if !workspace_finished(&s) {
                y = self.workspace_times(panel, &s, w, y + 12.0);
            }
            y += 12.0;
        }
        if let Some(e) = error {
            text(&e, 13.0, false, true, 20.0, y, w - 40.0);
            y += 30.0;
        } else if !found {
            text(
                "This workspace is no longer available.",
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
        })();
        for v in panel.content.subviews().iter() {
            if let Some(b) = v.downcast_ref::<NSButton>()
                && let Some(target) = focused_action.as_ref()
                && b.isEnabled() && panel.actions.get(b.tag() as usize) == Some(target)
            {
                self.window().makeFirstResponder(Some(b));
                break;
            }
            if focused_tabs && let Some(tabs) = v.downcast_ref::<NSSegmentedControl>() {
                self.window().makeFirstResponder(Some(tabs));
                break;
            }
        }
        panel.content.scrollPoint(origin);
    }

    fn workspace_times(
        &self,
        panel: &mut ActivityWindow,
        s: &sessions::Session,
        w: f64,
        mut y: f64,
    ) -> f64 {
        self.workspace_rule(panel, w, y);
        y += 16.0;
        let dates = objc2_foundation::NSDateFormatter::new();
        dates.setDateFormat(Some(&ns("dd MMM, HH:mm:ss")));
        let clock = |t: i64| {
            dates
                .stringFromDate(&objc2_foundation::NSDate::dateWithTimeIntervalSince1970(
                    t as f64,
                ))
                .to_string()
        };
        let d = &s.deadlines;
        let mut times = Vec::new();
        if s.retained() {
            let reason = match d.run_stopped.as_deref() {
                Some("help_expired") => "Help timed out. Only you can use this workspace.",
                Some("kept") => "You ended agent access.",
                _ => "Run time ended. Only you can use this workspace.",
            };
            self.workspace_label(panel, reason, 13.0, true, false, 29.0, y, w - 58.0, 22.0);
            y += 23.0;
        } else if s.origin.as_ref().is_none_or(|h| h.adopted) {
            if let Some(help) = d.help_expires.filter(|h| *h != d.run_expires) {
                times.push(format!("Answer by {}", clock(help)));
            }
            if d.run_expires != s.expires {
                times.push(format!("Run ends {}", clock(d.run_expires)));
            }
        }
        let combined = d.run_expires == s.expires
            && !s.retained()
            && s.origin.as_ref().is_none_or(|h| h.adopted);
        let label = if combined {
            "Run ends and VM is deleted at"
        } else {
            "Deletion"
        };
        times.push(format!("{label} {}", clock(s.expires)));
        let field = NSTextField::wrappingLabelWithString(&ns(&times.join("   ·   ")), self.mtm());
        field.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        let width = w - 58.0;
        let height = field
            .cell()
            .map(|cell| {
                cell.cellSizeForBounds(rect(0.0, 0.0, width, 10000.0))
                    .height
                    .ceil()
            })
            .unwrap_or(22.0)
            .max(20.0);
        field.setFrame(rect(29.0, y, width, height));
        field.setToolTip(Some(&ns(&format!(
            "Workspace deletion at {}",
            result_time(&serde_json::json!(s.expires))
        ))));
        panel.content.addSubview(&field);
        y += height + 6.0;
        let mut x = 24.0;
        for (allowed, title, key, width) in [
            (s.can_extend(), "Extend…", "extend", 100.0),
            (s.can_keep(), "Keep workspace…", "keep", 155.0),
        ] {
            if allowed {
                self.workspace_button(panel, title, key, &s.session, s.version, x, y, width);
                x += width + 6.0;
            }
        }
        if x > 24.0 {
            y += 34.0;
        }
        y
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
            .filter(|p| p.visible())
            .and_then(|p| p.actions.get(tag))
            .cloned();
        let Some((session, version, action, network_request)) = target else {
            return;
        };
        match action {
            "access_history" => {
                match sessions::human(OwnerCommand::AccessHistory{session}) {
                    Err(e)=>self.alert("Access history unavailable",&e),
                    Ok(log)=>{
                        let mut lines=String::new();
                        for e in log["entries"].as_array().into_iter().flatten(){
                            let val=|k:&str|e[k].as_str().unwrap_or("");
                            lines.push_str(&format!("{} · {} · {} · {}\n{} → {}  {}\n\n",
                                ops::when(e["at"].as_u64().unwrap_or(0)),val("actor"),val("mode"),val("resource"),
                                val("decision"),val("state"),val("service")));
                        }
                        if lines.is_empty(){lines.push_str("No tool access recorded for this run.");}
                        let d=NSAlert::new(self.mtm());
                        d.setMessageText(&ns("Access history"));
                        d.setInformativeText(&ns("Newest first. Completed means delivery to the workspace. It does not confirm a command succeeded."));
                        d.setAccessoryView(Some(&self.pairing_text(&lines,280.)));
                        d.addButtonWithTitle(&ns("Done"));
                        d.runModal();
                    }
                }
                return;
            }
            "vault_on" => {self.queue_local_vault(&session,version); return;}
            "vault_off" => {
                if sessions::library_session(&session).is_ok_and(|s|s.version==version && crate::personal::vault::local::connected(&s)) {
                    crate::personal::vault::cancel();
                }
                return;
            }
            "agent_setup" => { self.agent_setup(); return; }
            "starter_prompts" => { self.agent_prompts(); return; }
            "feature_guide" => { self.agent_guide(); return; }
            "ack_review" => {
                if let Some(run) = network_request {
                    if let Err(e) = sessions::human(OwnerCommand::AcknowledgeReview {session,run,review_revision:version}) {
                        self.alert("Review notice changed", &e);
                    }
                }
                self.refresh_activity();
                return;
            }
            "open_detail" => { self.navigate_workspaces(LibraryPage::Detail(session)); return; }
            "back_home" => {
                let home = self.ivars().activity.borrow().as_ref()
                    .filter(|p| p.visible() && p.link.is_none()).and_then(|p| p.home);
                if let Some((filter, offset)) = home {
                    self.restore_home(filter, offset);
                }
                return;
            }
            "back_live" => { self.show_activity(); return; }
            "back_history" => { self.navigate_workspaces(LibraryPage::History); return; }
            "open_connections" => { self.navigate_workspaces(LibraryPage::Connections); return; }
            "more_actions" => {
                if let Some(p)=self.ivars().activity.borrow_mut().as_mut() {p.more=!p.more;}
                self.refresh_activity();
                return;
            }
            _=>()
        }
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
            if sessions::library_session(&session).is_ok_and(|s| s.version == version && s.phase == "ready" && s.policy.browser) {
                self.open_workspace_browser(&session);
            }
            return;
        }
        let max_seconds = sessions::library_session(&session)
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
                if !self.confirm("Revoke this agent’s access?", "Its key will stop working. DeskVM will end its retained workspaces and stop its disposable calls. Export or keep reviewed results first. Kept results remain on this Mac until their own retention deadline or deletion.", "Revoke access", true) { return; }
                OwnerCommand::Revoke { client: session }
            }
            "copies" => {
                let Some(command) = self.copy_form(&session, None) else {
                    return;
                };
                command
            }
            "fork_copy" => {
                let Some(source) = sessions::library_session(&session).ok().filter(|s| s.version == version) else {
                    return;
                };
                let Some(command) = self.copy_form(&source.client, Some(&source)) else {
                    return;
                };
                command
            }
            "offer" => {
                let Some(s) = sessions::library_session(&session).ok().filter(|s| s.version == version) else {
                    return;
                };
                let prompt = format!(
                    "Enter the exact chat ID configured in {} (connection {}). Acceptance shares this copy's current files and Firefox state, including your edits and signed-in sessions. Background services may still change files. You keep control until acceptance. Human input or commands cancel this offer. It expires within five minutes or at the workspace deadline.",
                    s.label,
                    &s.client[..8]
                );
                let Some(chat) = self.ask(
                    "Offer this copy to an agent chat",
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
            "extend" => {
                let Some(s) = sessions::library_session(&session)
                    .ok()
                    .filter(|s| s.version == version && s.can_extend())
                else {
                    return;
                };
                let d = &s.deadlines;
                let (kind, current, limit) = if s.retained() {
                    ("Workspace deletion", s.expires, d.extend_until)
                } else if let Some(help) = d.help_expires {
                    ("Help deadline", help, d.run_ceiling)
                } else {
                    ("Run deadline", d.run_expires, d.run_ceiling)
                };
                let seconds = (limit - current).min(900) as u32;
                let next = current + i64::from(seconds);
                let clock = |t: i64| result_time(&serde_json::json!(t));
                let run = if s.retained() {
                    "Agent access stays closed.".to_owned()
                } else {
                    format!("Run ends {}.", clock(d.run_expires.max(next)))
                };
                let message = format!(
                    "{kind} moves to {}. {run} Workspace deletes {}. The original limit is {}. Network grants keep their original deadlines.",
                    clock(next),
                    clock(s.expires.max(next)),
                    clock(limit)
                );
                if !self.confirm("Extend time?", &message, "Extend", false) {
                    return;
                }
                OwnerCommand::Extend {
                    session,
                    version,
                    seconds,
                }
            }
            "keep" => {
                let Some(s) = sessions::library_session(&session)
                    .ok()
                    .filter(|s| s.version == version && s.can_keep())
                else {
                    return;
                };
                let message = format!(
                    "End this agent’s access permanently. You keep the same VM, including its running apps, until {}. Reopen it in Workspaces. Save a patch before deletion. Revoking the connection still ends the workspace.",
                    result_time(&serde_json::json!(s.expires))
                );
                if !self.confirm(
                    "Keep this workspace for yourself?",
                    &message,
                    "Keep workspace",
                    false,
                ) {
                    return;
                }
                OwnerCommand::Keep { session, version }
            }
            "take" => OwnerCommand::Take { session, version },
            "return" | "decline" => {
                let title = if action == "return" {
                    "Return control to the agent"
                } else {
                    "Decline the agent’s request"
                };
                let hint=if action=="return" && sessions::library_session(&session).is_ok_and(|s|s.policy.browser){
                    "The agent can use this session and files. Optional note, no passwords."
                }else{"Optional note for this conversation"};
                let Some(note) = self.ask(title, hint, "Send", "")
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
            "end" | "delete_private" => {
                let private = action == "delete_private";
                if !self.confirm(
                    if private { "Delete this private workspace?" } else { "End this workspace?" },
                    "DeskVM will stop the VM and delete its working disk, saved VM state and restore attempts.",
                    if private { "Delete workspace" } else { "End run" },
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
                let Some(cmd)=self.ask("Run a command in this Linux workspace","Exact configured tool commands use their reviewed access rules. Output is shown to you. File changes remain in the workspace.","Run","") else{return;};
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
        let open_on_take=action=="take" && sessions::library_session(&review_session)
            .is_ok_and(|s|s.policy.browser && s.question.is_some());
        let show_result = action == "exec";
        let epoch=self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let result = sessions::human(command);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    let Some(manager) = m.get() else {
                        return;
                    };
                    if !manager.workspace_reply_current(epoch) { return; }
                    match result {
                        Ok(_) if open_on_take => {
                            if sessions::library_session(&review_session).is_ok_and(|s|s.phase=="ready" && s.owner=="human" && s.policy.browser){
                                manager.open_workspace_browser(&review_session);
                            }
                        }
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
        let epoch=self.ivars().activity_epoch.get();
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
                        if m.workspace_reply_current(epoch) {m.defer_activity_reply(reply);}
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
