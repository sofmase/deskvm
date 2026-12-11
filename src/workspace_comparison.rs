#[derive(serde::Serialize, serde::Deserialize)]
enum ActivityReply {
    Review {
        session: String,
        version: i64,
        review: serde_json::Value,
    },
    Comparison(serde_json::Value),
    Alert {
        title: String,
        message: String,
    },
}

impl Manager {
    fn defer_activity_reply(&self, reply: ActivityReply) {
        let text = ns(&serde_json::to_string(&(self.ivars().activity_epoch.get(),reply)).unwrap());
        unsafe {
            self.performSelector_withObject_afterDelay(sel!(activityReply:), Some(&text), 0.0);
        }
    }

    fn receive_activity_reply(&self, text: &NSString) {
        let parsed=serde_json::from_str::<(u64,ActivityReply)>(&text.to_string());
        if let Ok((epoch,_))=&parsed && !self.workspace_reply_current(*epoch) {
            return;
        }
        match parsed.map(|(_,reply)|reply) {
            Ok(ActivityReply::Review {
                session,
                version,
                review,
            }) => {
                if sessions::captured_review_available(&session, version, &review) {
                    self.review_export(&session, version, &review);
                } else {
                    self.alert(
                        "Review is no longer available",
                        "Control changed or the workspace ended. Take control and review again.",
                    );
                }
            }
            Ok(ActivityReply::Comparison(comparison)) => self.show_comparison(comparison),
            Ok(ActivityReply::Alert { title, message }) => self.alert(&title, &message),
            Err(error) => self.alert("Workspace result unavailable", &error.to_string()),
        }
        self.refresh_activity();
    }

    fn choose_comparison(&self, session: &str, version: i64) -> Option<(String, i64)> {
        let all = sessions::library_workspaces().ok()?;
        let source = all
            .iter()
            .find(|s| s.session == session && s.version == version)?;
        if !sessions::review_available(session, version) {
            return None;
        }
        let choices = all
            .iter()
            .filter(|s| {
                source.comparable_to(s) && sessions::review_available(&s.session, s.version)
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            self.alert("No copy is ready to compare", "Take control of another workspace from this harness and the same approved project baseline. Both copies must be idle and available.");
            return None;
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Choose a workspace copy"));
        dialog.setInformativeText(&ns(&format!("Compare {} · VM {} with another captured copy of the same starting files. Each diff is against the approved baseline. No changes are applied to your source.", source.conversation, &source.session[..8])));
        let choice = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(self.mtm()),
            rect(0.0, 0.0, 560.0, 28.0),
            false,
        );
        choice.setTag(2101);
        for s in &choices {
            choice.addItemWithTitle(&ns(&format!(
                "{} · {} · VM {} · Run {}",
                s.label,
                s.conversation,
                &s.session[..8],
                &s.run[..8]
            )));
        }
        dialog.setAccessoryView(Some(&choice));
        dialog.addButtonWithTitle(&ns("Compare snapshots"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        if dialog.runModal() != 1000 {
            return None;
        }
        let selected = choices.get(choice.indexOfSelectedItem() as usize)?;
        Some((selected.session.clone(), selected.version))
    }

    fn show_comparison(&self, mut comparison: serde_json::Value) {
        // Capture and deferred presentation are separate moments. Never render
        // patch bytes whose human lease ended while the result was in flight.
        for key in ["left", "right"] {
            let side = &mut comparison[key];
            if let Some(id) = side["saved_result"].as_str() {
                *side = match sessions::human(OwnerCommand::SavedResult { result: id.into() }) {
                    Ok(current) => current,
                    Err(error) => serde_json::json!({"error":error}),
                };
                continue;
            }
            let s = &side["workspace"];
            if !sessions::review_available(
                s["session"].as_str().unwrap_or(""),
                s["version"].as_i64().unwrap_or(-1),
            ) {
                *side = serde_json::json!({"error":"Control changed or this workspace ended. Review it again after taking control."});
            }
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Compare workspace copies"));
        let complete = ["left", "right"]
            .iter()
            .all(|key| comparison[key].get("review").is_some());
        dialog.setInformativeText(&ns(&format!("{} Both diffs use baseline {}. Each patch represents its capture time. Saved results survive stopped VMs until their separate retention deadline. Live captures can change on another review. Operation outcomes are not test verdicts.",
            if complete { "Two snapshots captured." } else { "Comparison incomplete. Any available snapshot can still be saved." },
            comparison["baseline"].as_str().unwrap_or("").get(..12).unwrap_or("unknown"))));
        let content = flipped(self.mtm(), rect(0.0, 0.0, 1050.0, 455.0));
        let dates = objc2_foundation::NSDateFormatter::new();
        dates.setDateFormat(Some(&ns("dd MMM yyyy, HH:mm:ss")));
        let captured_time = |value: &serde_json::Value| {
            dates
                .stringFromDate(&objc2_foundation::NSDate::dateWithTimeIntervalSince1970(
                    value.as_f64().unwrap_or(0.0),
                ))
                .to_string()
        };
        for (key, title, x) in [("left", "A", 0.0), ("right", "B", 535.0)] {
            let side = &comparison[key];
            let s = &side["workspace"];
            let text = if s.is_null() {
                format!("{title} · Unavailable")
            } else {
                format!(
                    "{title} · {} · {}\nVM {} · Run {} · Control {}\nCapture {}–{}\n{}",
                    s["label"].as_str().unwrap_or(""),
                    s["conversation"].as_str().unwrap_or(""),
                    s["session"].as_str().unwrap_or(""),
                    s["run"].as_str().unwrap_or(""),
                    s["version"],
                    captured_time(&side["capture_started"]),
                    captured_time(&side["capture_finished"]),
                    match side.get("last_harness_result").filter(|v| !v.is_null()) {
                        Some(r) => format!(
                            "Last recorded harness operation: {} · {} · exit {}",
                            r["operation"].as_str().unwrap_or(""),
                            r["outcome"].as_str().unwrap_or(""),
                            r["exit_code"]
                        ),
                        None => "No recorded harness command result.".into(),
                    }
                )
            };
            let heading = NSTextField::wrappingLabelWithString(&ns(&text), self.mtm());
            heading.setFrame(rect(x, 0.0, 515.0, 112.0));
            heading.setToolTip(Some(&ns(&text)));
            content.addSubview(&heading);
            let body = match side.get("review") {
                Some(r) if r["files"].as_array().is_some_and(Vec::is_empty) => {
                    "No changes from the approved baseline.".to_string()
                }
                Some(r) => format!(
                    "{} changed files\nReview {}\n{}\n{}",
                    r["files"].as_array().map_or(0, Vec::len),
                    r["review"].as_str().unwrap_or(""),
                    if side["saved_result"].is_string() {
                        format!("Kept until {}", result_time(&side["retained_until"]))
                    } else {
                        String::new()
                    },
                    r["patch"].as_str().unwrap_or("")
                ),
                None => format!(
                    "Capture unavailable\n\n{}",
                    side["error"].as_str().unwrap_or("Unknown error")
                ),
            };
            let preview = self.pairing_text(&body, 335.0);
            preview.setFrame(rect(x, 120.0, 515.0, 335.0));
            content.addSubview(&preview);
        }
        dialog.setAccessoryView(Some(&content));
        for (key, title) in [("left", "Save A patch…"), ("right", "Save B patch…")] {
            let button = dialog.addButtonWithTitle(&ns(title));
            button.setEnabled(
                comparison[key]["review"]["files"]
                    .as_array()
                    .is_some_and(|f| !f.is_empty()),
            );
        }
        dialog.addButtonWithTitle(&ns("Close"));
        let key = match dialog.runModal() {
            1000 => "left",
            1001 => "right",
            _ => return,
        };
        let side = &comparison[key];
        self.save_review_patch(
            side["workspace"]["session"].as_str().unwrap_or(""),
            side["workspace"]["version"].as_i64().unwrap_or(-1),
            &side["review"],
        );
    }
}
