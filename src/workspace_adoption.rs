// Native creation stays under owner control until a chat explicitly accepts.
impl Manager {
    fn copy_form(&self, client: &str, source: Option<&sessions::Session>) -> Option<OwnerCommand> {
        let connection = sessions::connections()
            .ok()?
            .into_iter()
            .find(|c| c["client"] == client && c["revoked"] == false)?;
        let baseline = connection["baseline"].as_str()?;
        let files = match crate::sandbox::projects::manifest(baseline) {
            Ok(files) => files,
            Err(error) => {
                self.alert("Project files unavailable", &error);
                return None;
            }
        };
        let policy = &connection["policy"];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let max_ttl = policy["max_ttl_seconds"]
            .as_u64()
            .unwrap_or(600)
            .min(source.map_or(u64::MAX, |s| (s.expires as u64).saturating_sub(now)));
        if max_ttl < 10 {
            self.alert("Source expires too soon","This source has less than ten seconds left. Create from the connection's approved baseline for an independent lifetime.");
            return None;
        }
        let deadline=source.map_or("The selected lifetime begins at creation and includes queue time.".to_owned(),|s|format!("All copies are deleted no later than the source deadline: {}. Time spent in this dialog reduces what remains; the selected lifetime is a maximum.",crate::run(std::process::Command::new("/bin/date").args(["-r",&s.expires.to_string(),"+%d %b %Y, %H:%M:%S %Z"])).unwrap_or_else(|_|ops::when(s.expires as u64)).trim()));
        let network = if source.is_some_and(|s| s.profile == "approved_https") {
            format!(
                "HTTPS GET by owner approval; eligible destinations: {}",
                policy["outbound"]["hosts"]
            )
        } else {
            "Offline".to_owned()
        };
        let lifetimes = [10, 30, 60, 300, 900, 1800, 3600, 86400]
            .into_iter()
            .filter(|v| *v <= max_ttl)
            .collect::<Vec<u64>>();
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Create project copies"));
        dialog.setInformativeText(&ns("Create one or two private copies of the approved starting files. You control them first. Offer each to a specific harness chat when ready. Leave the second name empty for one copy."));
        dialog.addButtonWithTitle(&ns("Create copies"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        let content = flipped(self.mtm(), rect(0.0, 0.0, 580.0, 360.0));
        let field = |title: &str, value: &str, tag: isize, y: f64| {
            let heading = label(title, 12.0, false, false, self.mtm());
            heading.setFrame(rect(0.0, y + 3.0, 150.0, 24.0));
            content.addSubview(&heading);
            let field = NSTextField::textFieldWithString(&ns(value), self.mtm());
            field.setTag(tag);
            field.setFrame(rect(155.0, y, 420.0, 24.0));
            content.addSubview(&field);
            field
        };
        let first = field("First copy", "Approach A", 2301, 0.0);
        let second = field("Second copy (optional)", "", 2302, 32.0);
        let lifetime = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(self.mtm()),
            rect(155.0, 64.0, 420.0, 28.0),
            false,
        );
        lifetime.setTag(2303);
        for seconds in &lifetimes {
            lifetime.addItemWithTitle(&ns(&format!(
                "Up to {seconds} seconds, including queue time"
            )));
        }
        lifetime.selectItemAtIndex(lifetimes.iter().rposition(|v| *v <= 900).unwrap_or(0) as isize);
        content.addSubview(&lifetime);
        let title = label("Maximum lifetime", 12.0, false, false, self.mtm());
        title.setFrame(rect(0.0, 67.0, 150.0, 24.0));
        content.addSubview(&title);
        let capacity = sessions::human(OwnerCommand::Capacity { limits: None }).unwrap_or_default();
        let mut environment = match policy.get("template") {
            Some(record) => match serde_json::from_value(record.clone()) {
                Ok(id) => Self::template_description(&id),
                Err(_) => {
                    self.alert("Template unavailable", "The saved environment details are invalid.");
                    return None;
                }
            },
            None => format!("Approved baseline: {baseline}\n"),
        };
        if let Some(notes) = policy.get("guidance") {
            let Ok(guidance) = serde_json::from_value(notes.clone()) else {
                self.alert("Profile unavailable", "The saved guidance is invalid.");
                return None;
            };
            environment.push_str(&Self::guidance_summary(&guidance));
        }
        let description = format!(
            "Project: {}\nPolicy connection: {} · {}\n{environment}Debian 13, fresh identity; {} CPUs and {} GiB RAM per copy; {}.\nNetwork: {network}. Command limit: {} seconds.\n{deadline}\nTools: {}. Source workspace edits, browser profiles and installed packages are outside this baseline.\nThis connection's revocation ends these copies, including unadopted copies. Export needed work before revoking.\nPool: {} VM(s), {} GiB guest RAM; currently {} VM(s) reserved. {}\n\nIncluded starting files:\n{files}",
            connection["project"].as_str().unwrap_or(""),
            connection["label"].as_str().unwrap_or(""),
            client,
            policy["cpus"],
            policy["memory_gib"],
            if policy["read_only"] == true {
                "read-only project"
            } else {
                "writable project copy"
            },
            policy["max_command_seconds"],
            if policy["browser"] == true {
                "commands, files and Firefox"
            } else {
                "commands and files"
            },
            capacity["limits"]["max_vms"],
            capacity["limits"]["memory_gib"],
            capacity["used_vms"],
            if source.is_some() {
                "The source stays running. A parent plus two new copies cannot all run in the two-VM pool; one waits until you explicitly end another workspace."
            } else {
                "Copies may queue. Live comparison requires room for both; completion alone does not release a VM."
            }
        );
        let preview = self.pairing_text(&description, 255.0);
        preview.setFrame(rect(0.0, 100.0, 580.0, 255.0));
        content.addSubview(&preview);
        dialog.setAccessoryView(Some(&content));
        if dialog.runModal() != 1000 {
            return None;
        }
        let mut names = vec![first.stringValue().to_string().trim().to_owned()];
        let second = second.stringValue().to_string();
        if !second.trim().is_empty() {
            names.push(second.trim().into());
        }
        let request_id = format!("native-{:016x}", getrandom::u64().ok()?);
        Some(OwnerCommand::CreateCopies {
            request_id,
            client: client.into(),
            names,
            ttl_seconds: *lifetimes.get(lifetime.indexOfSelectedItem() as usize)? as u32,
            from_baseline_of: source.map(|s| sessions::ForkSource {
                session: s.session.clone(),
                run: s.run.clone(),
                version: s.version,
            }),
        })
    }
}
