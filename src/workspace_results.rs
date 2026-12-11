fn result_time(value: &serde_json::Value) -> String {
    let dates = objc2_foundation::NSDateFormatter::new();
    dates.setDateFormat(Some(&ns("dd MMM yyyy, HH:mm:ss z")));
    dates
        .stringFromDate(&objc2_foundation::NSDate::dateWithTimeIntervalSince1970(
            value.as_f64().unwrap_or(0.0),
        ))
        .to_string()
}

impl Manager {
    fn keep_result(&self, session: &str, version: i64, review: &serde_json::Value) {
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Keep reviewed result and stop this VM?"));
        dialog.setInformativeText(&ns("Keep only the displayed project patch, its baseline and recorded operation outcome on this Mac. Changes after capture, installed packages, browser state and running processes will be discarded. The VM cannot resume from this result. It remains private to you even if the harness is revoked. Choose when the stored result is deleted; export it sooner if needed."));
        let duration = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(self.mtm()),
            rect(0.0, 0.0, 420.0, 28.0),
            false,
        );
        for title in ["1 hour", "24 hours", "7 days", "30 days"] {
            duration.addItemWithTitle(&ns(title));
        }
        duration.selectItemAtIndex(1);
        duration.setTag(2401);
        dialog.setAccessoryView(Some(&duration));
        dialog.addButtonWithTitle(&ns("Keep result & stop"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        if dialog.runModal() != 1000 {
            return;
        }
        let seconds = [3600, 86400, 7 * 86400, 30 * 86400][duration.indexOfSelectedItem() as usize];
        self.run_saved_action(OwnerCommand::Finalize {
            session: session.into(),
            version,
            capture: review["capture"].as_str().unwrap_or("").into(),
            review: review["review"].as_str().unwrap_or("").into(),
            retention_seconds: seconds,
        });
    }

    fn run_saved_action(&self, command: OwnerCommand) {
        let epoch=self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let reply = match sessions::human(command) {
                Ok(result) => ActivityReply::Alert {
                    title: "Result kept; workspace access ended".into(),
                    message: format!(
                        "Result {} is {}. Kept until {}. Open Saved results to review, compare, export or delete it.{}",
                        result["result"].as_str().unwrap_or(""),
                        result["state"].as_str().unwrap_or("unavailable"),
                        result_time_string(&result["expires"]),
                        if result["cleanup_pending"] == true {
                            " Disk cleanup is pending and will retry."
                        } else {
                            ""
                        }
                    ),
                },
                Err(error) => ActivityReply::Alert {
                    title: "Result was not kept".into(),
                    message: error,
                },
            };
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(manager) = m.get() {
                        if manager.workspace_reply_current(epoch) {manager.defer_activity_reply(reply);}
                    }
                })
            });
        });
    }

    fn show_saved_results(&self) {
        let rows = match sessions::human(OwnerCommand::SavedResults) {
            Ok(rows) => rows.as_array().cloned().unwrap_or_default(),
            Err(error) => {
                self.alert("Saved results unavailable", &error);
                return;
            }
        };
        if rows.is_empty() {
            self.alert("No saved results", "Take control of a project workspace, choose Review patch, then Keep reviewed result & stop. Its patch remains available after the VM stops.");
            return;
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Saved project results"));
        dialog.setInformativeText(&ns("Choose A to review or delete, or A and B to compare. These are private captured results, not resumable VMs. They survive source expiry and harness revocation until their retention deadline. Up to 32 results and 64 MiB are kept; exported files have their own lifetime."));
        let content = flipped(self.mtm(), rect(0.0, 0.0, 740.0, 70.0));
        let chooser = |tag, y| {
            let choice = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(self.mtm()),
                rect(0.0, y, 740.0, 28.0),
                false,
            );
            choice.setTag(tag);
            for row in &rows {
                let s = &row["workspace"];
                choice.addItemWithTitle(&ns(&format!(
                    "{} · {} · {} · VM {} · until {}",
                    if tag == 2402 { "A" } else { "B" },
                    s["project"].as_str().unwrap_or(""),
                    s["origin"]["label"]
                        .as_str()
                        .or(s["conversation"].as_str())
                        .unwrap_or(""),
                    s["session"].as_str().unwrap_or("").get(..8).unwrap_or(""),
                    result_time(&row["retained_until"])
                )));
            }
            content.addSubview(&choice);
            choice
        };
        let left = chooser(2402, 0.0);
        let right = chooser(2403, 35.0);
        right.selectItemAtIndex(if rows.len() > 1 { 1 } else { 0 });
        dialog.setAccessoryView(Some(&content));
        dialog.addButtonWithTitle(&ns("Review A"));
        dialog
            .addButtonWithTitle(&ns("Compare A and B"))
            .setEnabled(rows.len() > 1);
        dialog.addButtonWithTitle(&ns("Delete A…"));
        dialog.addButtonWithTitle(&ns("Close"));
        let action = dialog.runModal();
        let a = &rows[left.indexOfSelectedItem() as usize];
        let id = a["saved_result"].as_str().unwrap_or("").to_owned();
        match action {
            1000 => match sessions::human(OwnerCommand::SavedResult { result:id }) {
                Ok(side) => {
                    let mut review = side["review"].clone();
                    review["retained_until"] = side["retained_until"].clone();
                    self.review_export(side["workspace"]["session"].as_str().unwrap_or(""),side["workspace"]["version"].as_i64().unwrap_or(-1),&review);
                }
                Err(error) => self.alert("Saved result unavailable", &error),
            },
            1001 => {
                let b = &rows[right.indexOfSelectedItem() as usize];
                match sessions::human(OwnerCommand::CompareSaved { left:id, right:b["saved_result"].as_str().unwrap_or("").into() }) {
                    Ok(comparison) => self.show_comparison(comparison),
                    Err(error) => self.alert("Comparison unavailable", &error),
                }
            }
            1002 => if self.confirm("Delete this saved result?", "Its retained patch and review metadata will be removed. Exported files and other results are unchanged.", "Delete result", true) {
                if let Err(error) = sessions::human(OwnerCommand::DeleteResult { result:id }) { self.alert("Could not delete result", &error); }
            },
            _ => {},
        }
        self.refresh_activity();
    }
}

// This formatter runs off the AppKit thread and avoids constructing UI objects.
fn result_time_string(value: &serde_json::Value) -> String {
    std::process::Command::new("/bin/date")
        .args([
            "-r",
            &value.as_i64().unwrap_or(0).to_string(),
            "+%d %b %Y, %H:%M:%S %Z",
        ])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_else(|| value.to_string())
}
