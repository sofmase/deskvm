// Native review of project contents and policy before issuing a local harness key.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PairingSetup {
    label: String,
    project: String,
    repository: PathBuf,
    revision: String,
    policy: crate::sandbox::WorkspacePolicy,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum PairingReply {
    Review {
        setup: PairingSetup,
        review: serde_json::Value,
    },
    Connected(serde_json::Value),
    Alert {
        title: String,
        message: String,
    },
}

impl Default for PairingSetup {
    fn default() -> Self {
        Self {
            label: "Local harness".into(),
            project: "My project".into(),
            repository: PathBuf::new(),
            revision: "WORKTREE".into(),
            policy: crate::sandbox::WorkspacePolicy {
                max_command_seconds: 60,
                max_ttl_seconds: 3600,
                ..Default::default()
            },
        }
    }
}

impl Manager {
    fn defer_pairing_reply(&self, reply: PairingReply) {
        // A modal must not occupy the main dispatch queue: that prevents guest
        // callbacks and owner-local UI requests from running inside its loop.
        let text = ns(&serde_json::to_string(&(self.ivars().activity_epoch.get(),reply)).unwrap());
        unsafe {
            self.performSelector_withObject_afterDelay(sel!(pairingReply:), Some(&text), 0.0);
        }
    }

    fn receive_pairing_reply(&self, text: &NSString) {
        let parsed=serde_json::from_str::<(u64,PairingReply)>(&text.to_string());
        if let Ok((epoch,_))=&parsed && !self.workspace_reply_current(*epoch) {
            self.finish_pairing();return;
        }
        match parsed.map(|(_,reply)|reply) {
            Ok(PairingReply::Review { setup, review }) => self.review_pairing(setup, review),
            Ok(PairingReply::Connected(value)) => {
                self.finish_pairing();
                self.show_connection(&value);
            }
            Ok(PairingReply::Alert { title, message }) => {
                self.finish_pairing();
                self.alert(&title, &message);
            }
            Err(error) => {
                self.finish_pairing();
                self.alert("Connection result unavailable", &error.to_string());
            }
        }
    }
    fn pairing_form(&self) -> Option<PairingSetup> {
        let mut draft = PairingSetup::default();
        let browser_installed = sessions::browser_installed();
        loop {
            let dialog = NSAlert::new(self.mtm());
            dialog.setMessageText(&ns("Connect a local harness"));
            dialog.setInformativeText(&ns("Choose a Git project and limits for its VM copies. You will review the included files before granting access."));
            dialog.addButtonWithTitle(&ns("Review files"));
            dialog.addButtonWithTitle(&ns("Cancel"));
            dialog.addButtonWithTitle(&ns("Choose folder…"));
            let content = flipped(self.mtm(), rect(0.0, 0.0, 580.0, 352.0));
            let heading = |title: &str, y: f64| {
                let l = label(title, 12.0, false, false, self.mtm());
                l.setFrame(rect(0.0, y + 3.0, 160.0, 22.0));
                content.addSubview(&l);
            };
            let field = |title: &str, value: &str, tag: isize, y: f64| {
                heading(title, y);
                let f = NSTextField::textFieldWithString(&ns(value), self.mtm());
                f.setTag(tag);
                f.setFrame(rect(165.0, y, 410.0, 24.0));
                content.addSubview(&f);
                f
            };
            let choice = |title: &str, values: &[&str], selected: usize, tag: isize, y: f64| {
                heading(title, y);
                let p = NSPopUpButton::initWithFrame_pullsDown(
                    NSPopUpButton::alloc(self.mtm()),
                    rect(160.0, y - 2.0, 420.0, 28.0),
                    false,
                );
                for value in values {
                    p.addItemWithTitle(&ns(value));
                }
                p.selectItemAtIndex(selected as isize);
                p.setTag(tag);
                content.addSubview(&p);
                p
            };
            let client = field("Harness name", &draft.label, 2001, 0.0);
            let project = field("Project name", &draft.project, 2002, 32.0);
            let repository = field(
                "Repository folder",
                &draft.repository.to_string_lossy(),
                2003,
                64.0,
            );
            let source = choice(
                "Starting files",
                &["Saved tracked files", "Latest commit (HEAD)"],
                usize::from(draft.revision == "HEAD"),
                2004,
                96.0,
            );
            let access = choice(
                "File access",
                &["Writable copy", "Read-only files"],
                usize::from(draft.policy.read_only),
                2005,
                128.0,
            );
            let browser = choice(
                "Tools",
                if browser_installed {
                    &["Commands and files", "Commands, files and Firefox"]
                } else {
                    &["Commands and files"]
                },
                usize::from(draft.policy.browser),
                2006,
                160.0,
            );
            let cpus = choice(
                "CPUs per VM",
                &["1", "2", "3", "4"],
                draft.policy.cpus - 1,
                2007,
                192.0,
            );
            let memory = choice(
                "RAM per VM",
                &["2 GiB", "3 GiB", "4 GiB"],
                (draft.policy.memory_gib - 2) as usize,
                2008,
                224.0,
            );
            let command_values = [10, 30, 60, 120, 300, 600];
            let command = choice(
                "Command limit",
                &[
                    "10 seconds",
                    "30 seconds",
                    "1 minute",
                    "2 minutes",
                    "5 minutes",
                    "10 minutes",
                ],
                command_values
                    .iter()
                    .position(|v| *v == draft.policy.max_command_seconds)
                    .unwrap_or(2),
                2009,
                256.0,
            );
            let ttl_values = [300, 900, 1800, 3600, 14400, 86400];
            let ttl = choice(
                "Maximum VM lifetime",
                &[
                    "5 minutes",
                    "15 minutes",
                    "30 minutes",
                    "1 hour",
                    "4 hours",
                    "24 hours",
                ],
                ttl_values
                    .iter()
                    .position(|v| *v == draft.policy.max_ttl_seconds)
                    .unwrap_or(3),
                2010,
                288.0,
            );
            let offline = label(
                if browser_installed {
                    "Offline · No shared folders or clipboard"
                } else {
                    "Offline · To enable Firefox, install its runtime from Activity first."
                },
                12.0,
                false,
                true,
                self.mtm(),
            );
            offline.setFrame(rect(0.0, 326.0, 575.0, 23.0));
            content.addSubview(&offline);
            dialog.setAccessoryView(Some(&content));
            dialog.window().setInitialFirstResponder(Some(&client));
            let answer = dialog.runModal();
            if answer == 1001 {
                return None;
            }
            draft = PairingSetup {
                label: client.stringValue().to_string().trim().into(),
                project: project.stringValue().to_string().trim().into(),
                repository: PathBuf::from(repository.stringValue().to_string().trim()),
                revision: if source.indexOfSelectedItem() == 0 {
                    "WORKTREE"
                } else {
                    "HEAD"
                }
                .into(),
                policy: crate::sandbox::WorkspacePolicy {
                    cpus: cpus.indexOfSelectedItem() as usize + 1,
                    memory_gib: memory.indexOfSelectedItem() as u64 + 2,
                    read_only: access.indexOfSelectedItem() == 1,
                    browser: browser.indexOfSelectedItem() == 1,
                    max_command_seconds: command_values[command.indexOfSelectedItem() as usize],
                    max_ttl_seconds: ttl_values[ttl.indexOfSelectedItem() as usize],
                    outbound: None,
                },
            };
            if answer == 1002 {
                let panel = NSOpenPanel::openPanel(self.mtm());
                panel.setCanChooseFiles(false);
                panel.setCanChooseDirectories(true);
                panel.setAllowsMultipleSelection(false);
                panel.setMessage(Some(&ns("Choose the Git repository to copy into the VM")));
                if panel.runModal() == NSModalResponseOK {
                    if let Some(path) = panel.URL().and_then(|u| u.path()) {
                        draft.repository = PathBuf::from(path.to_string());
                    }
                }
                continue;
            }
            if answer != 1000 {
                return None;
            }
            if [&draft.label, &draft.project]
                .iter()
                .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
            {
                self.alert(
                    "Choose a name",
                    "Harness and project names need 1–128 printable bytes.",
                );
                continue;
            }
            if !draft.repository.is_absolute() || !draft.repository.is_dir() {
                self.alert(
                    "Choose a repository",
                    "Choose an existing Git folder or enter its full path.",
                );
                continue;
            }
            return Some(draft);
        }
    }

    fn finish_pairing(&self) {
        self.ivars().pairing.set(false);
        self.refresh_activity();
    }

    fn connect_workspace(&self) {
        if self.ivars().pairing.replace(true) {
            return;
        }
        self.refresh_activity();
        let Some(setup) = self.pairing_form() else {
            self.finish_pairing();
            return;
        };
        let epoch=self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let review =
                crate::sandbox::projects::prepare(&setup.repository, &setup.revision, None, &[]);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(manager) = m.get() {
                        if !manager.workspace_reply_current(epoch) { manager.finish_pairing(); return; }
                        match review {
                            Ok(review) => {
                                manager.defer_pairing_reply(PairingReply::Review { setup, review })
                            }
                            Err(error) => {
                                manager.defer_pairing_reply(PairingReply::Alert {
                                    title: "Could not review the project".into(),
                                    message: error,
                                });
                            }
                        }
                    }
                })
            });
        });
    }

    fn pairing_text(&self, text: &str, height: f64) -> Retained<NSScrollView> {
        let preview = NSTextView::scrollableTextView(self.mtm());
        preview.setFrame(rect(0.0, 0.0, 580.0, height));
        if let Some(view) = preview
            .documentView()
            .and_then(|d| d.downcast::<NSTextView>().ok())
        {
            view.setEditable(false);
            view.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
                11.0,
                unsafe { objc2_app_kit::NSFontWeightRegular },
            )));
            view.setString(&ns(text));
        }
        preview
    }

    fn review_pairing(&self, setup: PairingSetup, review: serde_json::Value) {
        let mut list = format!(
            "Harness: {}\nProject: {}\nRepository: {}\nSource: {}\n\nOffline; no shared folders or clipboard.\n{}; {} CPUs; {} GiB RAM per VM.\nCommand limit: {} seconds. VM lifetime ceiling: {} seconds.\nThe agent can set an earlier run or help deadline. You choose where to save patches before deletion.\nTools: {}.\n\nIncluded files ({} bytes):\n",
            setup.label,
            setup.project,
            review["repository"].as_str().unwrap_or(""),
            if setup.revision == "WORKTREE" {
                "saved tracked files"
            } else {
                "latest commit (HEAD)"
            },
            if setup.policy.read_only {
                "Read-only files"
            } else {
                "Writable project copy"
            },
            setup.policy.cpus,
            setup.policy.memory_gib,
            setup.policy.max_command_seconds,
            setup.policy.max_ttl_seconds,
            if setup.policy.browser {
                "commands, files and Firefox"
            } else {
                "commands and files"
            },
            review["bytes"]
        );
        if let Some(files) = review["files"].as_array() {
            for file in files {
                list.push_str(&format!(
                    "{}  ({} bytes)\n",
                    file["path"].as_str().unwrap_or(""),
                    file["bytes"]
                ));
            }
        }
        if let Some(skipped) = review["skipped"].as_array().filter(|a| !a.is_empty()) {
            list.push_str("\nSkipped paths:\n");
            for path in skipped {
                list.push_str(&format!("{}\n", path.as_str().unwrap_or("")));
            }
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Review harness access"));
        dialog.setInformativeText(&ns("This harness can read these files and guest results, and may send them to its model provider. Unsaved editor changes and untracked files are excluded. Each VM gets its own copy. The grant remains until you revoke it; each VM has the selected lifetime limit."));
        dialog.setAccessoryView(Some(&self.pairing_text(&list, 330.0)));
        dialog.addButtonWithTitle(&ns("Grant access"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        if dialog.runModal() != 1000 {
            self.finish_pairing();
            return;
        }
        let epoch=self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let result = (|| -> Result<serde_json::Value, String> {
                if setup.policy.browser && !sessions::browser_installed() {
                    return Err("The Firefox runtime is unavailable. Install it from Activity, then review the connection again.".into());
                }
                let id = review["baseline"]
                    .as_str()
                    .ok_or("Missing project review.")?;
                crate::sandbox::projects::prepare(
                    &setup.repository,
                    &setup.revision,
                    Some(id),
                    &[],
                )?;
                sessions::pair_local(&setup.label, &setup.project, id, &setup.policy)
            })();
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    let Some(manager) = m.get() else {
                        return;
                    };
                    if !manager.workspace_reply_current(epoch) { manager.finish_pairing(); return; }
                    match result {
                        Err(error) => manager.defer_pairing_reply(PairingReply::Alert {
                            title: "Harness was not connected".into(),
                            message: error,
                        }),
                        Ok(result) => {
                            manager.defer_pairing_reply(PairingReply::Connected(result));
                        }
                    }
                })
            });
        });
    }

    fn show_connection(&self, connection: &serde_json::Value) {
        let settings = serde_json::json!({
            "binary":std::env::current_exe().ok(), "client_key":connection["client_key"],
            "mcp_script": crate::cli::resource("integrations/mcp/deskvm_mcp.py"),
            "project":connection["project"], "DESKVM_ROOT":crate::vms_root(),
            "client":connection["client"], "baseline":connection["baseline"], "policy":connection["policy"],
            "mcp_args": ["--binary",std::env::current_exe().ok(),"--client-key",connection["client_key"],"--project",connection["project"],"--conversation","YOUR_CHAT_ID"],
        });
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Harness connection settings"));
        dialog.setInformativeText(&ns(if connection["client_key"].is_null() {
            "This connection was configured outside Activity. Use its original key file with the DeskVM adapter and this library."
        } else {
            "In your harness, launch Python with -B, the mcp_script path, and mcp_args. Replace YOUR_CHAT_ID with this chat's stable ID. For multiple chats, omit --conversation and supply io.deskvm/conversation metadata on each call. Deep Agents uses its Client.conversation setting. Keep the key file private. Manage this connection in the Library."
        }));
        dialog.setAccessoryView(Some(
            &self.pairing_text(&serde_json::to_string_pretty(&settings).unwrap(), 260.0),
        ));
        dialog.addButtonWithTitle(&ns("Done"));
        dialog.runModal();
    }

    fn install_workspace_browser(&self) {
        if self.ivars().pairing.replace(true) {
            return;
        }
        self.refresh_activity();
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setMessage(Some(&ns("Choose the DeskVM Firefox runtime archive. Its contents must match this app's pinned checksum.")));
        if panel.runModal() != NSModalResponseOK {
            self.finish_pairing();
            return;
        }
        let Some(path) = panel
            .URL()
            .and_then(|u| u.path())
            .map(|p| PathBuf::from(p.to_string()))
        else {
            self.finish_pairing();
            return;
        };
        let epoch=self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let result = sessions::install_browser(&path);
            DispatchQueue::main().exec_async(move || MANAGER.with(|m| {
                if let Some(manager) = m.get() {
                    if !manager.workspace_reply_current(epoch) { manager.finish_pairing(); return; }
                    match result {
                        Ok(()) => manager.defer_pairing_reply(PairingReply::Alert { title:"Firefox runtime installed".into(), message:"New harness connections can enable Firefox. Existing connection permissions remain unchanged.".into() }),
                        Err(error) => manager.defer_pairing_reply(PairingReply::Alert { title:"Could not install Firefox".into(), message:error }),
                    }
                }
            }));
        });
    }
}
