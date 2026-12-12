// Included in the Library so setup can share the existing asynchronous
// pairing dialog lifecycle. Installing a plugin never grants project access.
impl Manager {
    fn offer_agent_setup(&self) {
        if std::env::var_os("DESKVM_ROOT").is_some()
            || std::env::args().len() != 1
            || !crate::cli::executable()
                .is_ok_and(|p| p == Path::new("/Applications/deskvm.app/Contents/MacOS/deskvm"))
            || sessions::agent::catalog::detected().is_empty()
        {
            return;
        }
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(vms_root().join(".agent-setup-offered"))
            .is_ok()
        {
            self.agent_setup();
        }
    }

    fn agent_setup(&self) {
        if self.ivars().pairing.get() {
            return;
        }
        let hosts = sessions::agent::catalog::detected();
        if hosts.is_empty() {
            self.alert("Connect a coding agent", "Install Codex or Claude Code first. For another MCP client, use the DeskVM executable with the argument mcp.");
            return;
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Use DeskVM from a coding agent?"));
        dialog.setInformativeText(&ns("Add the local DeskVM plugin, skill and MCP tools to one account. Your agent can start offline Linux VMs. Sharing a local project needs your approval. Optional hook trust stays in the host settings."));
        dialog.addButtonWithTitle(&ns("Later"));
        for host in &hosts {
            dialog.addButtonWithTitle(&ns(if *host == "codex" {
                "Add to Codex"
            } else {
                "Add to Claude Code"
            }));
        }
        let reply = dialog.runModal();
        if reply < 1001 {
            return;
        }
        let Some(&host) = hosts.get((reply - 1001) as usize) else {
            return;
        };
        self.ivars().pairing.set(true);
        self.refresh_activity();
        std::thread::spawn(move || {
            let (title,message)=match sessions::agent::catalog::install(host){
                Ok(_)=>("DeskVM plugin installed","Start a new chat and ask “Start the DeskVM handoff demo.” Check the tools in your host. No project has been shared.".to_owned()),
                Err(reason)=>("Could not finish plugin setup",reason)
            };
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(manager) = m.get() {
                        manager.defer_pairing_reply(PairingReply::Alert {
                            title: title.into(),
                            message,
                        });
                    }
                })
            });
        });
    }

    fn agent_guide(&self) {
        let mut guide = String::new();
        for row in sessions::agent::catalog::routes() {
            let strval = |key: &str| row[key].as_str().unwrap_or("");
            let values = |key: &str| {
                row[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            guide.push_str(&format!(
                "{}  ·  {}\n{}\n{}\nTerminal  deskvm {}\nAPI / MCP  {}\n\n",
                strval("title"),
                strval("authority"),
                strval("ui"),
                strval("skill"),
                values("cli"),
                values("api")
            ));
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("DeskVM feature guide"));
        dialog.setInformativeText(&ns("Find a control and its command. Only agent tools are available in a private chat. Owner permissions stay on this Mac."));
        dialog.setAccessoryView(Some(&self.pairing_text(&guide, 380.)));
        dialog.addButtonWithTitle(&ns("Done"));
        dialog.runModal();
    }
}
