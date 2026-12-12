// Included in the Library so setup can share the existing asynchronous
// pairing dialog lifecycle. Installing a plugin never grants project access.
impl Manager {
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
        dialog.setMessageText(&ns("Add DeskVM to your coding agent"));
        dialog.setInformativeText(&ns("Choose where to install the plugin. The agent can start an offline workspace. You decide separately whether to share project files."));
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

    fn agent_prompts(&self) {
        let d=NSAlert::new(self.mtm());
        d.setMessageText(&ns("Try DeskVM in a new chat"));
        d.setInformativeText(&ns("After installing the plugin, copy one example to Codex or Claude Code. Requests appear in Workspaces."));
        d.setAccessoryView(Some(&self.pairing_text(
            "Try it without sharing files\n\nStart the DeskVM handoff demo. Ask me to pick a word in Firefox and wait until I return control.\n\nWork on my code\n\nCreate a reusable DeskVM workspace for this feature. Let me choose the Git folders. Review a copy of the latest commits, run the available offline tests and show me the results. Leave my originals alone.", 217.)));
        d.addButtonWithTitle(&ns("Done"));
        d.runModal();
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
