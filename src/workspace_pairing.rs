// Native review of project contents and policy before issuing a local harness key.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PairingSetup {
    #[serde(default)]
    source: Option<(crate::sandbox::templates::definitions::Pin, crate::sandbox::templates::manifest::Manifest)>,
    label: String,
    project: String,
    repository: PathBuf,
    #[serde(default)]
    repositories: Vec<PathBuf>,
    revision: String,
    selection: Option<(String, String)>,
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
            label: "Coding agent".into(),
            project: "My project".into(),
            repository: PathBuf::new(),
            repositories: vec![],
            revision: "WORKTREE".into(),
            selection: None,
            source: None,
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
        let text = ns(&serde_json::to_string(&(self.ivars().activity_epoch.get(), reply)).unwrap());
        unsafe {
            self.performSelector_withObject_afterDelay(sel!(pairingReply:), Some(&text), 0.0);
        }
    }

    fn receive_pairing_reply(&self, text: &NSString) {
        let parsed = serde_json::from_str::<(u64, PairingReply)>(&text.to_string());
        if let Ok((epoch, _)) = &parsed
            && !self.workspace_reply_current(*epoch)
        {
            self.finish_pairing();
            return;
        }
        match parsed.map(|(_, reply)| reply) {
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
    fn choose_template(&self, draft: &mut PairingSetup) -> bool {
        let choices = match crate::sandbox::templates::catalog() {
            Ok(choices) if !choices.is_empty() => choices,
            Ok(_) => {
                self.alert(
                    "No saved templates",
                    "Choose a project and Review files, then Save template.",
                );
                return false;
            }
            Err(reason) => {
                self.alert("Could not load templates", &reason);
                return false;
            }
        };
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Choose a template and profile"));
        dialog.setInformativeText(&ns(&format!(
            "Connect {} to {} using a saved project copy. Its reviewed files and limits replace the folder and settings in the previous form. You can check them before granting access.",
            draft.label, draft.project
        )));
        let menu = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(self.mtm()),
            rect(0.0, 0.0, 490.0, 28.0),
            false,
        );
        for (i, (name, id, profile)) in choices.iter().enumerate() {
            menu.addItemWithTitle(&ns(&format!(
                "{}. {} · {} · {}",
                i + 1,
                name,
                profile,
                &id[..12]
            )));
        }
        menu.setTag(2011);
        menu.selectItemAtIndex(0);
        let content = flipped(self.mtm(), rect(0.0, 0.0, 500.0, 32.0));
        content.addSubview(&menu);
        dialog.setAccessoryView(Some(&content));
        dialog.addButtonWithTitle(&ns("Review template"));
        dialog.addButtonWithTitle(&ns("Back"));
        dialog.addButtonWithTitle(&ns("Export setup…"));
        dialog.addButtonWithTitle(&ns("Compare…"));
        loop {
            let action=dialog.runModal();
            if action==1000 {break;}
            let Some((_,id,_))=choices.get(menu.indexOfSelectedItem() as usize) else {return false};
            let result=match action {
                1002=>self.export_setup(id),
                1003=>{
                    let picker=NSAlert::new(self.mtm());
                    picker.setMessageText(&ns("Compare saved versions"));
                    picker.setInformativeText(&ns(&format!("Compare {} with another version. Existing connections keep their settings.",&id[..12])));
                    let list=NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(self.mtm()),rect(0.,0.,490.,28.),false);
                    let mut versions=Vec::new();
                    for (name,key,_) in &choices{
                        if key!=id && !versions.contains(&key){
                            versions.push(key);
                            list.addItemWithTitle(&ns(&format!("{} · {}",name,&key[..12])));
                        }
                    }
                    if versions.is_empty(){self.alert("One version saved","Save another version to compare.");continue;}
                    picker.setAccessoryView(Some(&list));
                    picker.addButtonWithTitle(&ns("Compare"));
                    picker.addButtonWithTitle(&ns("Cancel"));
                    if picker.runModal()!=1000 {continue;}
                    let Some(other)=versions.get(list.indexOfSelectedItem() as usize) else {continue};
                    crate::sandbox::templates::portable::compare(id,other).map(|result|{
                        let d=NSAlert::new(self.mtm());
                        d.setMessageText(&ns("Changes between setups"));
                        let text=serde_json::to_string_pretty(&result).unwrap();
                        d.setAccessoryView(Some(&self.pairing_text(&text,320.)));
                        d.addButtonWithTitle(&ns("Done"));
                        d.runModal();
                    })
                }
                _=>return false,
            };
            if let Err(reason)=result{ self.alert("Cannot use this setup",&reason); }
        }
        let Some((_, id, profile)) = choices.get(menu.indexOfSelectedItem() as usize) else {
            return false;
        };
        draft.selection = Some((id.clone(), profile.clone()));
        true
    }

    fn export_setup(&self,id:&str)->Result<(),String>{
        use std::os::unix::fs::OpenOptionsExt;
        use std::io::Write;
        let spec=crate::sandbox::templates::portable::export(id)?;
        let text=serde_json::to_string_pretty(&spec).map_err(|e|e.to_string())?;
        let review=NSAlert::new(self.mtm());
        review.setMessageText(&ns("Review setup before sharing"));
        review.setInformativeText(&ns("All profiles in this version. Check names, commands, guidance and templates for private text. No project files, active connections or vault selections are included."));
        review.setAccessoryView(Some(&self.pairing_text(&text,300.)));
        review.addButtonWithTitle(&ns("Choose file…"));
        review.addButtonWithTitle(&ns("Cancel"));
        if review.runModal()!=1000{return Ok(());}
        let panel=objc2_app_kit::NSSavePanel::savePanel(self.mtm());
        panel.setNameFieldStringValue(&ns(&format!("setup-{}.json",&id[..12])));
        if panel.runModal()!=NSModalResponseOK{return Ok(());}
        let path=panel.URL().and_then(|u|u.path()).ok_or("Select a new file.")?;
        let mut f=std::fs::OpenOptions::new().mode(0o600).write(true).create_new(true)
            .open(path.to_string()).map_err(|_|"Choose a new filename. Existing files are preserved.")?;
        f.write_all(text.as_bytes()).and_then(|_|f.sync_all()).map_err(|_|"Could not save the setup.".into())
    }

    fn load_setup(&self,setup:&mut PairingSetup)->bool{
        let panel=NSOpenPanel::openPanel(self.mtm());
        panel.setMessage(Some(&ns("Choose a reviewed setup for your project copy.")));
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if panel.runModal()!=NSModalResponseOK{return false;}
        let Some(path)=panel.URL().and_then(|u|u.path()) else {return false;};
        let entries=match crate::sandbox::templates::portable::load(std::path::Path::new(&path.to_string())){
            Ok(v)=>v,Err(e)=>{self.alert("Check setup",&e);return false;}
        };
        let dialog=NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Choose a profile"));
        dialog.setInformativeText(&ns("Replace the draft limits for this project. Review files, tool hashes and permissions before granting access."));
        let list=NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(self.mtm()),rect(0.,0.,440.,28.),false);
        for (name,_) in &entries {list.addItemWithTitle(&ns(name));}
        dialog.setAccessoryView(Some(&list));
        dialog.addButtonWithTitle(&ns("Review changes"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        if dialog.runModal()!=1000{return false;}
        let Some((_,policy))=entries.get(list.indexOfSelectedItem() as usize) else {return false;};
        setup.policy=policy.clone();
        true
    }

    fn pairing_option_button(&self, view:&NSView, title:&str, code:isize, x:f64, y:f64, w:f64) {
        let b=make_button(title,sel!(pairingOption:),self,self.mtm());
        b.setFrame(rect(x,y,w,29.));
        b.setTag(code);
        view.addSubview(&b);
    }

    fn pairing_form(&self,from_vault:bool) -> Option<PairingSetup> {
        let mut draft = PairingSetup::default();
        let mut advanced=false;
        let mut configure_access=false;
        let browser_installed = sessions::browser_installed();
        let mut memory_choice = 0;
        let mut tool_choice = 0;
        let mut tools = vec![("Commands and files", false, false)];
        if browser_installed {
            tools.push(("Commands, files and Firefox", false, true));
        }
        if !from_vault {
            tools.push(("Light · Commands",true,false));
            if browser_installed {tools.push(("Light · Firefox on demand",true,true));}
        }
        let titles: Vec<_> = tools.iter().map(|entry| entry.0).collect();
        loop {
            let dialog = NSAlert::new(self.mtm());
            dialog.setMessageText(&ns(if from_vault {"1 of 3   ·   Choose project files"} else {"1 of 2   ·   Choose project files"}));
            dialog.setInformativeText(&ns("Choose one or more Git folders. Review the copy before sharing."));
            dialog.addButtonWithTitle(&ns(if from_vault {"Choose tool access"} else {"Review files"}));
            dialog.addButtonWithTitle(&ns("Cancel"));
            let content = flipped(self.mtm(),rect(0.,0.,580.,if advanced {402.} else {218.}));
            self.pairing_option_button(&content,"Choose folder…",1002,429.,0.,151.);
            if !from_vault {self.pairing_option_button(&content,"Use template…",1003,0.,139.,151.);}
            self.pairing_option_button(&content,if advanced {"Hide advanced"}else{"Advanced…"},1004,if from_vault {0.} else {164.},139.,151.);
            let access_now=unsafe{NSButton::checkboxWithTitle_target_action(&ns("Set up secrets and network"),None,None,self.mtm())};
            if !from_vault{
                access_now.setFrame(rect(334.,142.,245.,24.));
                access_now.setState(if configure_access {1}else{0});
                access_now.setTag(2011);
                content.addSubview(&access_now);
            }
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
            let project = field("Workspace name", &draft.project, 2002, 36.0);
            let repository = field(
                "Git folder",
                &draft.repository.to_string_lossy(),
                2003,
                2.,
            );
            repository.setFrame(rect(165.,2.,257.,24.));
            repository.setPlaceholderString(Some(&ns("Choose a folder or paste its path")));
            let multiple = !draft.repositories.is_empty();
            if multiple {
                repository.setEditable(false);
                repository.setStringValue(&ns(&format!("{} Git folders selected", draft.repositories.len())));
            }
            let source = choice(
                "Starting files",
                &["Saved tracked files", "Latest commit (HEAD)"],
                usize::from(draft.revision == "HEAD"),
                2004,
                68.0,
            );
            if multiple { source.setEnabled(false); }
            let access = choice(
                "File access",
                &["Writable copy", "Read-only files"],
                usize::from(draft.policy.read_only),
                2005,
                100.0,
            );
            // Unmounted advanced fields retain the selected policy on Back.
            let before=content.subviews().len();
            let client = field("Agent name", &draft.label, 2001, 182.);
            let browser = choice("Tools", &titles, tool_choice, 2006, 214.);
            let cpus = choice(
                "CPUs per VM",
                &["1", "2", "3", "4"],
                draft.policy.cpus - 1,
                2007,
                246.,
            );
            let memory = choice(
                "RAM per VM",
                &["Automatic · 1 GiB for Light, 2 GiB otherwise", "2 GiB", "3 GiB", "4 GiB"],
                memory_choice,
                2008,
                278.,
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
                310.,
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
                342.,
            );
            if !advanced {
                for v in content.subviews().to_vec().into_iter().skip(before) {
                    v.removeFromSuperview();
                }
            }
            let note = if from_vault {"Choose tools and secrets next. Multiple folders use their latest commits."} else if multiple {"Multiple folders use their latest commits. Originals stay on your Mac."}
                else if advanced && !browser_installed {"For Firefox, install the runtime in Agent connections → Advanced."}
                else {"Offline by default. You can review all files before granting access."};
            let info=label(note,12.,false,true,self.mtm());
            info.setFrame(rect(2.,if advanced {379.} else {182.},573.,22.));
            content.addSubview(&info);
            dialog.setAccessoryView(Some(&content));
            dialog.window().setInitialFirstResponder(Some(&repository));
            let answer = dialog.runModal();
            if answer == 1001 {
                return None;
            }
            configure_access=access_now.state()==1;
            tool_choice = browser.indexOfSelectedItem() as usize;
            memory_choice = memory.indexOfSelectedItem() as usize;
            let &(_, lightweight, firefox) = tools.get(tool_choice)?;
            let memory_gib = match memory_choice {
                0 if lightweight => 1,
                0 => 2,
                n => n as u64 + 1,
            };
            draft = PairingSetup {
                label: client.stringValue().to_string().trim().into(),
                project: project.stringValue().to_string().trim().into(),
                repository: if multiple { draft.repository.clone() } else { PathBuf::from(repository.stringValue().to_string().trim()) },
                repositories: draft.repositories,
                selection: None,
                source: None,
                revision: if source.indexOfSelectedItem() == 0 {
                    "WORKTREE"
                } else {
                    "HEAD"
                }
                .into(),
                policy: crate::sandbox::WorkspacePolicy {
                    cpus: cpus.indexOfSelectedItem() as usize + 1,
                    memory_gib,
                    read_only: access.indexOfSelectedItem() == 1,
                    browser: firefox,
                    lightweight,
                    max_command_seconds: command_values[command.indexOfSelectedItem() as usize],
                    max_ttl_seconds: ttl_values[ttl.indexOfSelectedItem() as usize],
                    outbound: None,
                    template: None,
                    guidance: None,
                    ..Default::default()
                },
            };
            if answer == 1004 {
                advanced=!advanced;
                continue;
            }
            if answer == 1002 {
                match crate::sandbox::projects::bundle::choose(self.mtm()) {
                    Ok(paths) => {
                        if draft.project=="My project"
                            && let Some(name)=paths[0].file_name().and_then(|s|s.to_str())
                            && name.len()<=128 && !name.chars().any(char::is_control) {
                            draft.project=name.to_owned();
                        }
                        draft.repository = paths[0].clone();
                        draft.repositories.clear();
                        if paths.len() > 1 {
                            draft.revision = "HEAD".into();
                            draft.repositories = paths;
                        }
                    }
                    Err(e) if !e.contains("canceled") => self.alert("Choose Git folders", &e),
                    _ => (),
                }
                continue;
            }
            if !matches!(answer, 1000 | 1003) {
                return None;
            }
            if [&draft.label, &draft.project]
                .iter()
                .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
            {
                self.alert(
                    "Choose a name",
                    "Agent and project names need 1–128 printable bytes.",
                );
                continue;
            }
            if answer == 1003 && !from_vault {
                if self.choose_template(&mut draft) {
                    return Some(draft);
                }
                continue;
            }
            if !draft.repository.is_absolute() || !draft.repository.is_dir() {
                self.alert(
                    "Choose a repository",
                    "Choose an existing Git folder or enter its full path.",
                );
                continue;
            }
            if !from_vault && configure_access {
                if draft.policy.lightweight {
                    self.alert("Light runs offline","Choose standard tools in Advanced to connect a vault or allow HTTPS.");
                    advanced=true;
                    continue;
                }
                if !self.edit_resources(&mut draft,false){continue;}
            }
            return Some(draft);
        }
    }

    fn finish_pairing(&self) {
        self.ivars().pairing.set(false);
        self.refresh_activity();
    }

    fn connect_workspace(&self) {
        self.start_project(false);
    }

    fn start_project(&self,from_vault:bool) {
        if self.ivars().pairing.replace(true) {
            return;
        }
        self.refresh_activity();
        let mut next=self.pairing_form(from_vault);
        if from_vault && let Some(setup)=next.as_mut() && !self.edit_resources(setup,true) {
            next=None;
        }
        if let Some(setup)=next {
            self.preview_pairing(setup);
        } else {
            self.finish_pairing();
            if from_vault {self.show_personal_hub(); self.vault_start();}
        }
    }

    fn preview_pairing(&self, mut setup: PairingSetup) {
        let epoch = self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let review = match &setup.selection {
                Some((id, profile)) => {
                    crate::sandbox::templates::selection(id, profile).map(|(policy, review)| {
                        setup.policy = policy;
                        review
                    })
                }
                None if !setup.repositories.is_empty() => {
                    crate::sandbox::projects::bundle::preview(&setup.repositories).and_then(|(packed, review)|
                        crate::sandbox::templates::preview_with_policy(&setup.project, &setup.policy, packed, review))
                }
                None => crate::sandbox::templates::project_preview(
                    &setup.project,
                    &setup.policy,
                    &setup.repository,
                    &setup.revision,
                ),
            };
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    if let Some(manager) = m.get() {
                        if !manager.workspace_reply_current(epoch) {
                            manager.finish_pairing();
                            return;
                        }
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

    fn template_description(id: &crate::sandbox::templates::Identity) -> String {
        let mut list = String::new();
        list.push_str(&format!(
            "Template: {} · {}\nVersion: {}\nBaseline: {}\nEnvironment: {}\nImage: {}\n",
            id.name, id.profile, id.version, id.baseline, id.environment, id.image_sha256
        ));
        if let Some(sha) = &id.browser_sha256 {
            list.push_str(&format!("Managed Firefox: {sha}\n"));
        }
        for dep in &id.dependencies {
            list.push_str(&format!(
                "Dependency: {} · {} · SHA-256 {}\n",
                dep.path, dep.version, dep.sha256
            ));
        }
        list
    }

    fn guidance_summary(g: &crate::sandbox::templates::Guidance) -> String {
        format!(
            "\nProfile guidance shared with the agent\nPurpose: {}\nUse when: {}\nStop when: {}\nThese notes do not grant access or enforce a stop.\n\n",
            g.purpose, g.use_when, g.stop_when
        )
    }

    fn edit_profile(&self, setup: &mut PairingSetup) -> bool {
        use crate::sandbox::templates::Guidance;
        let profile = if setup.policy.read_only { "inspect" } else { "work" };
        let mut draft = setup.policy.guidance.clone().unwrap_or_else(|| Guidance {
            purpose: String::new(),
            use_when: String::new(),
            stop_when: String::new(),
        });
        loop {
            let dialog = NSAlert::new(self.mtm());
            dialog.setMessageText(&ns(&format!("Describe the {profile} profile")));
            dialog.setInformativeText(&ns("Help the agent decide when to use this project and when to ask you. These notes are visible to the harness. Leave out secrets. Only the reviewed limits control access."));
            let content = flipped(self.mtm(), rect(0.0, 0.0, 568.0, 136.0));
            let field = |name: &str, value: &str, hint: &str, tag: isize, y: f64| {
                let heading = label(name, 13.0, true, false, self.mtm());
                heading.setFrame(rect(0.0, y + 3.0, 98.0, 22.0));
                content.addSubview(&heading);
                let input = NSTextField::textFieldWithString(&ns(value), self.mtm());
                input.setTag(tag);
                input.setFrame(rect(100.0, y, 464.0, 24.0));
                input.setPlaceholderString(Some(&ns(hint)));
                input.setToolTip(Some(&ns(name)));
                content.addSubview(&input);
                input
            };
            let purpose = field("Purpose", &draft.purpose, "Review a change to checkout", 2012, 0.0);
            let use_when = field("Use when", &draft.use_when, "Tests can run with local fixtures", 2013, 35.0);
            let stop_when = field("Stop when", &draft.stop_when, "A test needs a real account or network access", 2014, 70.0);
            let hint = label("Use one line per field, up to 160 characters. Clear all three to remove guidance.", 12.0, false, true, self.mtm());
            hint.setFrame(rect(0.0, 106.0, 568.0, 22.0));
            content.addSubview(&hint);
            dialog.setAccessoryView(Some(&content));
            dialog.window().setInitialFirstResponder(Some(&purpose));
            dialog.addButtonWithTitle(&ns("Review changes"));
            dialog.addButtonWithTitle(&ns("Cancel"));
            if dialog.runModal() != 1000 {
                return false;
            }
            draft = Guidance {
                purpose: purpose.stringValue().to_string().trim().into(),
                use_when: use_when.stringValue().to_string().trim().into(),
                stop_when: stop_when.stringValue().to_string().trim().into(),
            };
            if draft.purpose.is_empty() && draft.use_when.is_empty() && draft.stop_when.is_empty() {
                setup.policy.guidance = None;
            } else if let Err(reason) = draft.validate() {
                self.alert("Check the profile", &reason);
                continue;
            } else {
                setup.policy.guidance = Some(draft);
            }
            return true;
        }
    }

    fn update_resource_fields(&self, source: &NSPopUpButton) {
        let Some(form) = (unsafe { source.superview() }) else {return;};
        let local = source.indexOfSelectedItem()==1;
        for view in form.subviews().iter() {
            let Some(field)=view.downcast_ref::<NSTextField>() else {continue;};
            match field.tag() {
                2015 | 2045 => field.setHidden(local),
                2046 => field.setHidden(!local),
                2047 => field.setStringValue(&ns(if local {"The vault signs in for reads. Your tool gets a placeholder."} else {"Choose Local vault to use Brokered reads."})),
                2017 => field.setPlaceholderString(Some(&ns(if local {"Optional · blank uses the Mac network"} else {"Local CONNECT proxy"}))),
                _=>{}
            }
        }
    }

    fn update_broker_auth(&self,auth:&NSPopUpButton){
        let Some(form)=(unsafe{auth.superview()}) else{return;};
        let basic=auth.indexOfSelectedItem()==2;
        for view in form.subviews().iter(){
            let Some(field)=view.downcast_ref::<NSTextField>() else{continue;};
            if matches!(field.tag(),2041|2051){field.setHidden(!basic);}
        }
    }

    fn update_direct_fields(&self, delivery: &NSPopUpButton) {
        // AppKit owns the popup and its accessory view throughout this main-thread callback.
        let Some(form) = (unsafe { delivery.superview() }) else {
            return;
        };
        let file = delivery.indexOfSelectedItem() == 1;
        for view in form.subviews().iter() {
            let Some(field) = view.downcast_ref::<NSTextField>() else {
                continue;
            };
            match field.tag() {
                2024 | 2027 | 2034 | 2037 => field.setHidden(!file),
                2033 => field.setStringValue(&ns(if file { "File name" } else { "Variable name" })),
                _ => {}
            }
        }
    }

    // Stage only names and independent digests. Import still verifies the selected bytes.
    fn direct_tool_pin(&self, pins: &mut std::collections::BTreeMap<String, String>) {
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Guest tools"));
        dialog.setInformativeText(&ns("Use a trusted SHA-256 for each Linux ARM64 tool or script. Import matching files after adding the rule."));
        let content = flipped(self.mtm(), rect(0., 0., 530., 109.));
        let input = |title: &str, tag: isize, y: f64| {
            let caption = label(title, 12., false, false, self.mtm());
            caption.setFrame(rect(0., y + 3., 110., 22.));
            content.addSubview(&caption);
            let field = NSTextField::textFieldWithString(&ns(""), self.mtm());
            field.setTag(tag);
            field.setFrame(rect(115., y, 410., 24.));
            content.addSubview(&field);
            field
        };
        let name = input("Tool name", 2040, 0.);
        let sha = input("SHA-256", 2041, 36.);
        let names = pins.keys().cloned().collect::<Vec<_>>().join(", ");
        let summary = label(
            &format!(
                "Pinned tools · {}",
                if names.is_empty() { "None" } else { &names }
            ),
            12.,
            false,
            true,
            self.mtm(),
        );
        summary.setToolTip(Some(&ns(&names)));
        summary.setFrame(rect(0., 75., 524., 22.));
        content.addSubview(&summary);
        dialog.setAccessoryView(Some(&content));
        dialog.window().setInitialFirstResponder(Some(&name));
        dialog.addButtonWithTitle(&ns("Add tool"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        if !pins.is_empty() {
            dialog.addButtonWithTitle(&ns("Clear draft tools"));
        }
        loop {
            match dialog.runModal() {
                1000 => {}
                1002 => {
                    pins.clear();
                    return;
                }
                _ => return,
            }
            let key = name.stringValue().to_string().trim().to_owned();
            let digest = sha.stringValue().to_string().trim().to_owned();
            if let Err(e) = crate::sandbox::tool::validate_pin(&key, &digest) {
                self.alert("Check tool", &e);
            } else if pins.contains_key(&key) || pins.len() >= 12 {
                self.alert("Check tool", "Choose distinct names for up to 12 tools.");
            } else {
                pins.insert(key, digest);
                return;
            }
        }
    }

    fn direct_editor(&self, policy: &crate::sandbox::WorkspacePolicy, broker: bool) -> Option<String> {
        let Some(route) = &policy.outbound else {
            self.alert(
                "Add a resource first",
                "Enter a gateway, a resource name and the local proxy port.",
            );
            return None;
        };
        let names: Vec<_> = route.bindings.iter().map(|b| b.name.as_str()).collect();
        if names.is_empty() {
            return None;
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns(if broker {"Brokered access"} else {"Direct access"}));
        dialog.setInformativeText(&ns(if broker {
            "The tool gets a placeholder. The vault authenticates GET requests to one trusted service."
        } else {"The command and its children can read and copy the actual secret."}));
        let content = flipped(self.mtm(), rect(0., 0., 580., if broker {398.} else {290.}));
        let heading = |title: &str, tag: isize, y: f64| {
            let l = label(title, 12.0, false, false, self.mtm());
            l.setTag(tag + 10);
            l.setFrame(rect(0.0, y + 3.0, 160.0, 22.0));
            content.addSubview(&l);
        };
        let field = |title: &str, value: &str, tag: isize, y: f64| {
            heading(title, tag, y);
            let f = NSTextField::textFieldWithString(&ns(value), self.mtm());
            f.setTag(tag);
            f.setFrame(rect(165.0, y, 410.0, 24.0));
            content.addSubview(&f);
            f
        };
        let choice = |title: &str, values: &[&str], selected: usize, tag: isize, y: f64| {
            heading(title, tag, y);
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
        let resource = choice("Resource", &names, 0, 2020, 0.);
        let command = field("Exact command", "", 2021, 36.);
        command.setPlaceholderString(Some(&ns("Executable and arguments, separated by spaces")));
        let delivery = choice(
            "Deliver as",
            &["Environment variable", "Temporary file in home"],
            0,
            2022,
            72.,
        );
        let target = field("Variable name", "", 2023, 108.);
        let template = field("File template", "", 2024, if broker {288.} else {216.});
        template.setPlaceholderString(Some(&ns(
            r"Optional · {{secret}} for the value and \n for a new line",
        )));
        let connect = field(if broker {"Service host"} else {"Destinations"}, "", 2025, 144.);
        connect.setPlaceholderString(Some(&ns("Optional hostnames, separated by commas")));
        let consent = choice(
            if broker {"On each GET"} else {"On each run"},
            &["Ask me", "Allow automatically"],
            0,
            2026,
            180.,
        );
        let path_var = field("File path variable", "", 2027, if broker {324.} else {252.});
        path_var.setPlaceholderString(Some(&ns("Optional · give the tool the path to this file")));
        let fields = broker.then(|| {
            connect.setPlaceholderString(Some(&ns("One DNS name, HTTPS only")));
            template.setPlaceholderString(Some(&ns(r"{{endpoint}} · {{authority}} · {{secret}} · \n")));
            let auth=choice("Authentication",&["Bearer","X-API-Key","Basic"],0,2040,216.);
            let user=field("Basic username","",2041,360.);
            user.setPlaceholderString(Some(&ns("Basic only")));
            unsafe{auth.setTarget(Some(self));auth.setAction(Some(sel!(brokerAuth:)));}
            self.update_broker_auth(&auth);
            let endpoint=field("Endpoint variable","",2042,252.);
            endpoint.setPlaceholderString(Some(&ns("Or use {{endpoint}} in the file")));
            (auth,user,endpoint)
        });
        unsafe {
            delivery.setTarget(Some(self));
            delivery.setAction(Some(sel!(directDelivery:)));
        }
        self.update_direct_fields(&delivery);
        dialog.setAccessoryView(Some(&content));
        dialog.window().setInitialFirstResponder(Some(&command));
        dialog.addButtonWithTitle(&ns("Add rule"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        let tools_button = dialog.addButtonWithTitle(&ns("Guest tools…"));
        let mut pins = std::collections::BTreeMap::new();
        loop {
            match dialog.runModal() {
                1000 => {}
                1002 => {
                    self.direct_tool_pin(&mut pins);
                    let title = if pins.is_empty() {
                        "Guest tools…".to_string()
                    } else {
                        format!("Guest tools ({})…", pins.len())
                    };
                    tools_button.setTitle(&ns(&title));
                    continue;
                }
                _ => return None,
            }
            let mut rules = route.tools.clone();
            let mut draft = policy.clone();
            let r = draft.outbound.as_mut()?;
            let file = delivery.indexOfSelectedItem() == 1;
            let name = target.stringValue().to_string().trim().to_owned();
            let layout = template.stringValue().to_string();
            let path_name = path_var.stringValue().to_string().trim().to_owned();
            let hosts: Vec<String> = connect
                .stringValue()
                .to_string()
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect();
            for h in &hosts {
                if !r.hosts.contains(h) {
                    r.hosts.push(h.clone());
                }
            }
            let argv: Vec<_> = command
                .stringValue()
                .to_string()
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect();
            let selection = resource.indexOfSelectedItem() as usize;
            use crate::sandbox::tool::{Approval, Direct, Tool};
            let d = Direct {
                resource: names.get(selection)?.to_string(),
                env: (!file).then_some(name.clone()),
                file: file.then_some(name),
                path_env: (file && !path_name.is_empty()).then_some(path_name),
                template: (file && !layout.is_empty()).then(|| layout.replace("\\n", "\n")),
            };
            let approval = if consent.indexOfSelectedItem() == 0 {
                Approval::Ask
            } else {
                Approval::Automatic
            };
            if let Some(existing) = rules.iter_mut().find(|t| t.argv == argv) {
                if broker || existing.direct.is_empty()
                    || existing.approval != approval
                    || existing.connect != hosts
                {
                    self.alert(
                        "This command already has a rule",
                        "Use the same destinations and approval, or edit the rule in Advanced.",
                    );
                    continue;
                }
                if pins
                    .iter()
                    .any(|(key, hash)| existing.binaries.get(key).is_some_and(|old| old != hash))
                {
                    self.alert(
                        "Check tools",
                        "A tool with that name already has a different SHA-256.",
                    );
                    continue;
                }
                existing.binaries.extend(pins.clone());
                existing.direct.push(d);
            } else {
                let brokered = fields.as_ref().map(|(auth,user,endpoint)| {
                    let value=|f:&NSTextField|{
                        let s=f.stringValue().to_string().trim().to_owned();
                        (!s.is_empty()).then_some(s)
                    };
                    crate::sandbox::tool::Brokered {
                        auth: ["bearer","api_key","basic"][auth.indexOfSelectedItem() as usize].to_owned(),
                        username:if auth.indexOfSelectedItem()==2 {value(user)} else {None},endpoint_env:value(endpoint),delivery:d.clone(),
                    }
                });
                rules.push(Tool {
                    argv,
                    approval,
                    connect: hosts,
                    brokered,
                    direct: if broker {vec![]} else {vec![d]},
                    endpoints: Default::default(),
                    routes: Default::default(),
                    binaries: pins.clone(),
                    json_links: Default::default(),
                });
            }
            r.tools = rules.clone();
            if let Err(e) = draft.validate() {
                self.alert(if broker {"Check Brokered access"} else {"Check Direct access"}, &e);
                continue;
            }
            return serde_json::to_string(&rules).ok();
        }
    }

    fn edit_resources(&self, setup:&mut PairingSetup, from_vault:bool) -> bool {
        let mut advanced = false;
        let mut values: [String; 4] = Default::default();
        let mut local=true;
        if let Some(route) = &setup.policy.outbound {
            local=route.local_vault;
            if !local { values[0]=route.bindings.first().and_then(|b|b.destination.split('/').next()).unwrap_or("").to_owned(); }
            values[1] = route.hosts.iter().filter(|h|h.contains('/')).map(|entry| {
                let alias = entry.rsplit('/').next().unwrap_or("");
                match route.binding_name(entry) {
                    Some(name) if name != alias => format!("{name}={alias}"),
                    _ => alias.to_owned(),
                }
            }).collect::<Vec<_>>().join(", ");
            values[2] = route.proxy.map(|a|a.port().to_string()).unwrap_or_default();
            if !route.tools.is_empty() { values[3] = serde_json::to_string(&route.tools).unwrap_or_default(); }
        }
        loop {
            let dialog = NSAlert::new(self.mtm());
            dialog.setMessageText(&ns(if from_vault {"2 of 3   ·   Give a tool access"}else{"Give a tool access"}));
            dialog.setInformativeText(&ns("Name the secret, then choose how the command should use it. Never paste the secret itself."));
            let content = flipped(self.mtm(), rect(0.0, 0.0, 560.0, if advanced {347.} else {305.}));
            let title=label("Source",13.0,true,false,self.mtm());
            title.setFrame(rect(0.,3.,100.,22.));
            content.addSubview(&title);
            let source=NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(self.mtm()),rect(100.,-2.,460.,28.),false);
            source.addItemWithTitle(&ns("Access gateway"));
            source.addItemWithTitle(&ns("Local vault"));
            source.selectItemAtIndex(if local {1} else {0});
            source.setTag(2040);
            unsafe { source.setTarget(Some(self)); source.setAction(Some(sel!(vaultSource:))); }
            content.addSubview(&source);
            let note=label("Select the actual records later, in the vault for this run.",12.0,false,true,self.mtm());
            note.setTag(2046);
            note.setFrame(rect(0.,38.,555.,22.));
            content.addSubview(&note);
            let mut fields = Vec::new();
            for (i, (title, hint)) in [("Gateway", "Hostname"), ("Names", "For example, packages or packages, logs"), ("Proxy port", "Required for a gateway"), ("Tool rules", "JSON array")].iter().take(if advanced {4} else {3}).enumerate() {
                let y = 35.0 * (i+1) as f64;
                let caption = label(title, 13.0, true, false, self.mtm());
                if i==0 { caption.setTag(2045); }
                caption.setFrame(rect(0.0, y + 3.0, 102.0, 22.0));
                content.addSubview(&caption);
                let field = NSTextField::textFieldWithString(&ns(&values[i]), self.mtm());
                field.setFrame(rect(104.0, y, 454.0, 24.0));
                field.setTag(2015 + i as isize);
                field.setPlaceholderString(Some(&ns(hint)));
                content.addSubview(&field);
                fields.push(field);
            }
            let rules = serde_json::from_str::<Vec<crate::sandbox::tool::Tool>>(&values[3]).unwrap_or_default();
            let has_pins = rules.iter().any(|r| !r.binaries.is_empty());
            let start=if advanced {180.} else {145.};
            let line=|text:&str,x:f64,y:f64,width:f64|{
                let l=label(text,12.,false,true,self.mtm());
                l.setFrame(rect(x,y,width,23.));
                content.addSubview(&l);
                l
            };
            self.pairing_option_button(&content,"Add Brokered…",1003,0.,start,147.);
            self.pairing_option_button(&content,"Add Direct…",1002,0.,start+37.,147.);
            line("The vault signs in for reads. Your tool gets a placeholder.",155.,start+6.,405.).setTag(2047);
            line("The command and its children can read the real secret.",155.,start+43.,405.);
            let status=if advanced {"Clear all fields to return to offline mode.".to_owned()}
                else if rules.is_empty() {"No commands added yet".to_owned()}
                else {format!("{} configured  ·  {}",rules.len(),rules.iter().map(|r|r.argv.first().cloned().unwrap_or_default()).collect::<Vec<_>>().join(", "))};
            let info=line(&status,0.,start+84.,550.);
            info.setToolTip(Some(&ns(&status)));
            self.pairing_option_button(&content,if advanced {"Basic"} else {"Advanced…"},1004,0.,start+114.,143.);
            if advanced || has_pins {self.pairing_option_button(&content,"Import executable…",1005,154.,start+114.,188.);}
            self.update_resource_fields(&source);
            dialog.setAccessoryView(Some(&content));
            dialog.window().setInitialFirstResponder(Some(&fields[usize::from(local)]));
            dialog.addButtonWithTitle(&ns("Review resources"));
            dialog.addButtonWithTitle(&ns("Cancel"));
            let broker_button=1003;
            let action = dialog.runModal();
            if !matches!(action,1000|1002|1003|1004|1005) {return false;}
            for (v, f) in values.iter_mut().zip(fields) {
                *v = f.stringValue().to_string().trim().to_owned();
            }
            local=source.indexOfSelectedItem()==1;
            if action == 1004 {advanced = !advanced; continue;}
            let mut draft = setup.policy.clone();
            let host = if local && !values[1].is_empty() {crate::sandbox::LOCAL_VAULT}
                else if local {""} else {&values[0]};
            if !local && host == crate::sandbox::LOCAL_VAULT {
                self.alert("Check the source","Select Local vault to use the vault VM."); continue;
            }
            let validated = draft.development_resources(host, &values[1], &values[2]).and_then(|_| {
                if !values[3].is_empty() {
                    let route = draft.outbound.as_mut().ok_or("Tool rules need a gateway and resources.")?;
                    route.tools = serde_json::from_str(&values[3]).map_err(|_| "Check the tool rules JSON array.")?;
                    for host in route.tools.iter().flat_map(|t|&t.connect) {
                        if !route.hosts.contains(host){ route.hosts.push(host.clone()); }
                    }
                }
                draft.validate()
            });
            if let Err(e)=validated {self.alert("Check the development resources", &e);continue;}
            if action==1000 && ((local && draft.outbound.as_ref().is_some_and(|r|r.tools.is_empty())) || (from_vault && draft.outbound.is_none())) {
                self.alert("Add a command","Choose Add Direct… or Add Brokered… to link a resource to a command.");
                continue;
            }
            if action==1002 || action==broker_button {
                if action==broker_button && !local {
                    self.alert("Choose Local vault","Brokered reads use the local vault VM.");continue;
                }
                if let Some(data)=self.direct_editor(&draft,action==broker_button){values[3]=data;}
                continue;
            }
            if action==1005 {
                let pins:std::collections::BTreeSet<_>=draft.outbound.iter().flat_map(|r|&r.tools)
                    .flat_map(|t| t.binaries.values()).collect();
                if pins.is_empty(){self.alert("No pinned executables","Choose Add Direct… or Add Brokered… → Guest tools… to pin a guest name and SHA-256 first.");continue;}
                let panel=NSOpenPanel::openPanel(self.mtm());
                panel.setCanChooseFiles(true);
                panel.setCanChooseDirectories(false);
                panel.setAllowsMultipleSelection(false);
                panel.setMessage(Some(&ns("Choose a Linux ARM64 tool or script. DeskVM caches only files matching a SHA-256 in these rules. The cache survives cancellation.")));
                if panel.runModal()==NSModalResponseOK
                    && let Some(path)=panel.URL().and_then(|u|u.path()).map(|p|PathBuf::from(p.to_string())) {
                    let result = crate::sandbox::tool::import_reviewed(&path,pins);
                    match result {
                        Ok(v)=>self.alert("Guest executable cached",&format!("Verified SHA-256 {}",v["sha256"])),
                        Err(e)=>self.alert("Could not import tool",&e),
                    }
                }
                continue;
            }
            setup.policy=draft;
            return true;
        }
    }

    fn review_pairing(&self, mut setup: PairingSetup, review: serde_json::Value) {
        let mut list = format!("Agent: {}\nProject: {}\n", setup.label, setup.project);
        if let Some(g) = &setup.policy.guidance {
            list.push_str(&Self::guidance_summary(g));
        }
        if let Some(id) = &setup.policy.template {
            list.push_str(&Self::template_description(id));
        } else {
            list.push_str(&format!(
                "Repository: {}\nSource: {}\n",
                review["repository"].as_str().unwrap_or(""),
                if setup.revision == "WORKTREE" {
                    "saved tracked files"
                } else {
                    "latest commit (HEAD)"
                }
            ));
        }
        if let Some(route) = &setup.policy.outbound {
            if route.local_vault {
                list.push_str("\nLocal vault · Connect separately for each run.\n");
            } else {list.push_str("\nNetwork access · Explicit reads require approval.\n");}
            for (name, sha) in route.tools.iter().flat_map(|t| &t.binaries).collect::<std::collections::BTreeMap<_,_>>() {
                list.push_str(&format!("Guest tool {name} · SHA-256 {sha} (workspace-wide)\n"));
            }
            for t in &route.tools {
                if let Some(b)=&t.brokered {
                    let decision=if t.approval==crate::sandbox::tool::Approval::Ask {"Confirm each GET"} else {"Automatic reads"};
                    list.push_str(&format!("\nBROKERED · {} · {decision}\n{} → GET https://{} · {} · placeholder only\n",
                        t.argv.join(" "), b.delivery.resource,t.connect[0],b.auth));
                    if let Some(user)=&b.username {list.push_str(&format!("Basic user · {user}\n"));}
                    if let Some(key)=&b.endpoint_env {list.push_str(&format!("Endpoint variable · {key}\n"));}
                    if let Some(key)=&b.delivery.env {list.push_str(&format!("Placeholder variable · {key}\n"));}
                    if let Some(file)=&b.delivery.file {
                        list.push_str(&format!("Temporary file · ~/{file}\n"));
                        if let Some(key)=&b.delivery.path_env {list.push_str(&format!("File path variable · {key}\n"));}
                        if let Some(layout)=&b.delivery.template {list.push_str(&format!("Template · {layout:?}\n"));}
                    }
                    continue;
                }
                if !t.direct.is_empty() {
                    let decision=match t.approval {
                        crate::sandbox::tool::Approval::Automatic=>"Automatic · every matching run",
                        crate::sandbox::tool::Approval::Ask=>"Confirm each credential before launch",
                    };
                    list.push_str(&format!("\nDIRECT · {} · {decision}\nThe command and its children can read and copy real secrets.\n",t.argv.join(" ")));
                    for d in &t.direct {
                        if let Some(key)=&d.env {list.push_str(&format!("{} → environment {key}\n",d.resource));}
                        if let Some(file)=&d.file {
                            list.push_str(&format!("{} → temporary ~/{file}", d.resource));
                            if let Some(key) = &d.path_env {
                                list.push_str(&format!(" · path in {key}"));
                            }
                            list.push('\n');
                            if let Some(text)=&d.template { list.push_str(&format!("Template: {text:?}\n")); }
                        }
                    }
                    for host in &t.connect { list.push_str(&format!("CONNECT {host}:443 · all paths and methods\n")); }
                    continue;
                }
                let mode = match t.approval {
                    crate::sandbox::tool::Approval::Automatic => "Automatic reads · no prompt",
                    crate::sandbox::tool::Approval::Ask => "Ask before the first read of each path",
                };
                list.push_str(&format!("\n{}  ·  {mode}\n", t.argv.join(" ")));
                for (key, path) in &t.endpoints {
                    list.push_str(&format!("{key} → http://127.0.0.1:4873{path}\n"));
                }
                for (path, resource) in &t.routes {
                    list.push_str(&format!("GET {path} → {resource}\n"));
                }
                for (document, links) in &t.json_links {
                    for (url, path) in links {
                        list.push_str(&format!("In {document} · {url} → {path}\n"));
                    }
                }
            }
            for entry in &route.hosts {
                let scope = if entry.contains('/') { "Only this resource" } else { "Any path on this host" };
                if let Some(name) = route.binding_name(entry) {
                    list.push_str(&format!("Resource {name} · "));
                }
                if route.local_resource(entry) {
                    list.push_str(&format!("Local vault · {}\n", entry.rsplit('/').next().unwrap_or("")));
                } else {
                    list.push_str(&format!("{scope} · https://{entry}\n"));
                }
            }
            if let Some(proxy)=route.proxy {
                list.push_str(&format!("CONNECT proxy: {proxy}. No shared folders or clipboard.\n"));
            } else {
                list.push_str("Built-in transport · Public destinations on port 443 through the Mac network. No external proxy.\n");
            }
            if !route.trusted_ca.is_empty() {
                list.push_str(&format!(
                    "Additional CA (PEM SHA-256): {}\n",
                    sessions::digest(route.trusted_ca.as_bytes())
                ));
            }
        } else {
            list.push_str("\nOffline; no shared folders or clipboard.\n");
        }
        list.push_str(&format!(
            "{}; {} CPUs; {} GiB RAM per VM.\nCommand limit: {} seconds. VM lifetime ceiling: {} seconds.\nThe agent can set an earlier run or help deadline. You choose where to save patches before deletion.\nTools: {}.\n\nIncluded files ({} bytes):\n",
            if setup.policy.read_only {
                "Read-only files"
            } else {
                "Writable project copy"
            },
            setup.policy.cpus,
            setup.policy.memory_gib,
            setup.policy.max_command_seconds,
            setup.policy.max_ttl_seconds,
            if setup.policy.lightweight && setup.policy.browser {
                "Light · commands and files, Firefox on first view"
            } else if setup.policy.lightweight {
                "Light · commands and files, no browser"
            } else if setup.policy.browser {
                "commands, files and Firefox"
            } else {
                "commands and files"
            },
            review["bytes"]
        ));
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
        let can_save = setup.source.is_none() && review["save_template"].is_object() && setup.selection.is_none();
        if can_save {
            let pin = &review["save_template"];
            if setup.policy.guidance.is_some() && !setup.policy.read_only {
                list.push_str("\nGuidance applies only to work. The extra read-only inspect profile has no guidance.\n");
            }
            if setup.policy.outbound.is_some() && !setup.policy.read_only {
                list.push_str("\nResource requests apply to work only. The extra inspect profile stays offline.\n");
            }
            let profiles = if setup.policy.read_only {
                "inspect (read-only)"
            } else {
                "inspect (read-only) and work (writable)"
            };
            list.push_str(&format!("\nSave template stores these files and limits under {} with {}. It grants no access.\nEnvironment: {}\nVersion: {}\n",
                setup.project, profiles, pin["environment"].as_str().unwrap_or(""), pin["version"].as_str().unwrap_or("")));
            for dep in pin["dependencies"].as_array().into_iter().flatten() {
                list.push_str(&format!(
                    "{} · {}\n",
                    dep["path"].as_str().unwrap_or(""),
                    dep["version"].as_str().unwrap_or("")
                ));
            }
        } else if let Some(reason) = review["template_unavailable"].as_str() {
            list.push_str(&format!("\nCannot save as a template. {reason}\n"));
        }
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Review project access"));
        let access=if setup.policy.read_only {"Read-only copy"}else{"Editable copy"};
        let connection=match &setup.policy.outbound {
            None=>"Offline",
            Some(route) if route.local_vault=>"Connect your vault for each run",
            Some(_)=>"Network rules below",
        };
        dialog.setInformativeText(&ns("Your agent can send files and results to its model provider. Access lasts until revoked. Your original files stay on your Mac."));
        let content=flipped(self.mtm(),rect(0.,0.,580.,395.));
        let header=label(&format!("{access}   ·   {connection}"),14.,true,false,self.mtm());
        header.setFrame(rect(0.,0.,580.,23.));
        content.addSubview(&header);
        let info=label("Unsaved edits and untracked files are excluded. Check the file list and limits below.",12.,false,true,self.mtm());
        info.setFrame(rect(0.,25.,580.,22.));
        content.addSubview(&info);
        let entries=review["files"].as_array().map(Vec::as_slice).unwrap_or_default();
        let files=entries.iter().map(|f|format!("{}   ·   {} bytes",f["path"].as_str().unwrap_or(""),f["bytes"])).collect::<Vec<_>>().join("\n");
        let mut summary=format!("{}   ·   {}\n\n",setup.project,setup.label);
        if let Some((_,profile))=&setup.selection {
            summary.push_str(&format!("Saved project   ·   {profile}\n"));
        } else {
            summary.push_str(&format!("{}\n{}\n",review["repository"].as_str().unwrap_or(""),if setup.revision=="HEAD" {"Latest commits"}else{"Saved tracked files"}));
        }
        let omitted=review["skipped"].as_array().map_or(0,Vec::len);
        summary.push_str(&format!("{} files included   ·   {omitted} skipped   ·   Up to {} minutes per run\n",entries.len(),setup.policy.max_ttl_seconds/60));
        summary.push_str(if setup.policy.browser {"Commands, files and Firefox\n"}else{"Commands and files\n"});
        if let Some(route)=&setup.policy.outbound {
            summary.push_str("\nTool permissions\n");
            for t in &route.tools {
                let ask=t.approval==crate::sandbox::tool::Approval::Ask;
                let note=if t.brokered.is_some(){
                    if ask {"Ask on each GET. The tool gets a placeholder."}else{"Automatic GETs. The tool gets a placeholder."}
                } else if !t.direct.is_empty(){
                    if ask {"Ask before launch. The tool and its children can copy the secret."}else{"Automatic delivery. The tool and its children can copy the secret."}
                } else if ask {"Ask before the first read of each path."}else{"Automatic reads of configured paths."};
                summary.push_str(&format!("{}   ·   {note}\n",t.argv.join(" ")));
                for host in &t.connect {summary.push_str(&format!("    {host}   ·   {}\n",if t.brokered.is_some() {"GET on supported paths"}else{"All paths and methods"}));}
            }
            if !route.local_vault {summary.push_str("Network access includes the destinations listed under Full details.\n");}
            if !route.trusted_ca.is_empty() {summary.push_str("Includes a custom trust certificate. Check its fingerprint in Full details.\n");}
        } else {
            summary.push_str("\nNo network access, shared folders or clipboard.\n");
        }
        summary.push_str("\nReview files and permissions before granting. Saving a template alone grants no access.");
        if let Some(provider)=&setup.policy.vault_provider {
            summary.push_str(&format!("\nRequired vault · {provider}"));
        }
        for (name,value) in &setup.policy.env {
            list.push_str(&format!("\nPublic environment   {name} = {value:?}"));
        }
        if !setup.policy.env.is_empty(){summary.push_str(&format!("\n{} public settings in Full details",setup.policy.env.len()));}
        use crate::sandbox::templates::manifest::Manifest;
        let mut document=setup.source.as_ref().map(|(_,m)|m.clone())
            .or_else(||setup.selection.as_ref().and_then(|(id,p)| Manifest::saved(id,Some(p)).ok()))
            .unwrap_or_else(||Manifest::policy(&setup.project,&setup.policy));
        document.values.baseline=review["baseline"].as_str().map(str::to_owned);
        let manifest=document.text();
        let labels=["Summary","Files","Full details","Manifest"].map(ns);
        let tabs=unsafe{NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&labels),NSSegmentSwitchTracking::SelectOne,Some(self),Some(sel!(projectReviewTab:)),self.mtm())};
        tabs.setSelectedSegment(0);
        tabs.setTag(2060);
        tabs.setFrame(rect(0.,51.,474.,28.));
        content.addSubview(&tabs);
        for (i,text) in [summary.as_str(),files.as_str(),list.as_str(),manifest.as_str()].into_iter().enumerate() {
            let pane=self.pairing_text(text,243.);
            pane.setFrame(rect(0.,88.,580.,243.));
            pane.setIdentifier(Some(&ns(&format!("review-{i}"))));
            pane.setHidden(i!=0);
            if i==0 && let Some(view)=pane.documentView().and_then(|v|v.downcast::<NSTextView>().ok()) {
                view.setFont(Some(&NSFont::systemFontOfSize(13.)));
                view.setTextContainerInset(NSSize::new(7.,7.));
            }
            content.addSubview(&pane);
        }
        // Keep approval an explicit decision. Auxiliary actions cannot grant access.
        dialog.addButtonWithTitle(&ns("Cancel"));
        dialog.addButtonWithTitle(&ns("Grant access"));
        if can_save {self.pairing_option_button(&content,"Save template",1002,447.,350.,133.);}
        if setup.source.is_none() && setup.selection.is_none() {
            let guidance=if can_save {1003} else {1002};
            let action=if setup.policy.guidance.is_some() {"Edit guidance…"}else{"Add guidance…"};
            self.pairing_option_button(&content,action,guidance,143.,350.,147.);
            if !setup.policy.lightweight {
                self.pairing_option_button(&content,"Tool access…",guidance+1,0.,350.,135.);
            }
            self.pairing_option_button(&content,"Load setup…",guidance+if setup.policy.lightweight {1}else{2},300.,350.,137.);
        }
        dialog.setAccessoryView(Some(&content));
        let answer = dialog.runModal();
        let guidance = if can_save { 1003 } else { 1002 };
        let resources = !setup.policy.lightweight && answer == guidance + 1;
        let load = answer == guidance + if setup.policy.lightweight {1} else {2};
        if setup.source.is_none() && setup.selection.is_none() && (answer == guidance || resources || load) {
            let changed = if load { self.load_setup(&mut setup) } else if resources { self.edit_resources(&mut setup,false) } else { self.edit_profile(&mut setup) };
            if changed {
                // Recompute both the file review and template digest after an edit.
                self.preview_pairing(setup);
            } else {
                self.defer_pairing_reply(PairingReply::Review { setup, review });
            }
            return;
        }
        let save = can_save && answer == 1002;
        if !save && answer != 1001 {
            self.finish_pairing();
            return;
        }
        let epoch = self.ivars().activity_epoch.get();
        std::thread::spawn(move || {
            let result = (|| -> Result<serde_json::Value, String> {
                if setup.policy.browser && !sessions::browser_installed() {
                    return Err("The Firefox runtime is unavailable. Install it from Agent connections → Advanced…, then review the connection again.".into());
                }
                let id = review["baseline"]
                    .as_str()
                    .ok_or("Missing project review.")?;
                if let Some((version, profile)) = &setup.selection {
                    let (policy, _) = crate::sandbox::templates::selection(version, profile)?;
                    return sessions::pair_local(setup.source.as_ref(),&setup.label, &setup.project, id, &policy);
                }
                if setup.repositories.is_empty() {
                    crate::sandbox::projects::prepare(&setup.repository, &setup.revision, Some(id), &[])?;
                } else {
                    crate::sandbox::projects::bundle::prepare(&setup.repositories, Some(id))?;
                }
                if save {
                    let reviewed = review["save_template"]["version"]
                        .as_str()
                        .ok_or("Missing template version.")?;
                    crate::sandbox::templates::save_native(
                        &setup.project,
                        &setup.policy,
                        id,
                        reviewed,
                    )?;
                    return Ok(serde_json::Value::Null);
                }
                sessions::pair_local(setup.source.as_ref(),&setup.label, &setup.project, id, &setup.policy)
            })();
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|m| {
                    let Some(manager) = m.get() else {
                        return;
                    };
                    if !manager.workspace_reply_current(epoch) { manager.finish_pairing(); return; }
                    match result {
                        Err(error) => manager.defer_pairing_reply(PairingReply::Alert {
                            title: if save { "Could not save the template" } else { "Project was not connected" }.into(),
                            message: error,
                        }),
                        Ok(_) if save => manager.defer_pairing_reply(PairingReply::Alert {
                            title: "Template saved".into(),
                            message: format!("{} is ready. Choose Add project, then Use template to review a new connection. No access was granted.", setup.project),
                        }),
                        Ok(result) => {
                            manager.defer_pairing_reply(PairingReply::Connected(result));
                        }
                    }
                })
            });
        });
    }

    fn copy_chat_request(&self,name:&str,id:&str,https:bool){
        let dialog=NSAlert::new(self.mtm());
        dialog.setMessageText(&ns(&format!("Use {name} in chat")));
        dialog.setInformativeText(&ns("Copy a request, add your task in Codex or Claude Code and confirm on this Mac. The request contains a workspace ID only. Each new instance needs your approval."));
        dialog.addButtonWithTitle(&ns("Cancel"));
        dialog.addButtonWithTitle(&ns("Copy offline request"));
        if https{dialog.addButtonWithTitle(&ns("Copy with approved HTTPS"));}
        let profile=match dialog.runModal(){1001=>"offline",1002 if https=>"approved_https",_=>return};
        copy_text(&format!("Use DeskVM acquire_workspace with source workspace, workspace_id {id}, profile {profile} and a new request_id. Wait for my approval. My task is "));
    }

    fn show_connection(&self, connection: &serde_json::Value) {
        let summary=NSAlert::new(self.mtm());
        summary.setMessageText(&ns("Project access"));
        let name=connection["project"].as_str().unwrap_or("Project");
        let paired=connection["client_key"].is_string();
        let chat=connection["label"]=="Chat workspace" && !paired;
        let tip=if paired {"Use in chat with the DeskVM plugin, or choose Connection settings for a paired MCP client."}
            else if chat {"Start another instance from the original chat. Disconnect here to revoke access."}
            else {"Use the paired MCP client that created this connection."};
        summary.setInformativeText(&ns(&format!("{name}\n\n{tip}")));
        summary.addButtonWithTitle(&ns("Done"));
        if !chat {summary.addButtonWithTitle(&ns("Connection settings…"));}
        if paired {summary.addButtonWithTitle(&ns("Use in chat…"));}
        let selected=summary.runModal();
        if paired && selected==1002 {
            if let Some(client)=connection["client"].as_str(){
                self.copy_chat_request(name,&sessions::workspace_id(client,name,None),connection["policy"]["outbound"].is_object());
            }
            return;
        }
        if chat || selected!=1001 {return;}
        let settings = serde_json::json!({
            "binary":std::env::current_exe().ok(), "client_key":connection["client_key"],
            "mcp_script": crate::cli::resource("integrations/mcp/deskvm_mcp.py"),
            "project":connection["project"], "DESKVM_ROOT":crate::vms_root(),
            "client":connection["client"], "baseline":connection["baseline"], "policy":connection["policy"],
            "mcp_args": ["--binary",std::env::current_exe().ok(),"--client-key",connection["client_key"],"--project",connection["project"],"--conversation","YOUR_CHAT_ID"],
        });
        let dialog = NSAlert::new(self.mtm());
        dialog.setMessageText(&ns("Connection settings"));
        dialog.setInformativeText(&ns(if connection["client_key"].is_null() {
            "This connection was configured outside Agent connections. Use its original key file with the DeskVM adapter and this library."
        } else {
            "In your MCP client, launch Python with -B, the mcp_script path, and mcp_args. Replace YOUR_CHAT_ID with this chat's stable ID. For multiple chats, omit --conversation and supply io.deskvm/conversation metadata on each call. Deep Agents uses its Client.conversation setting. Keep the key file private. Manage this connection in the Library."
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
        let epoch = self.ivars().activity_epoch.get();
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
