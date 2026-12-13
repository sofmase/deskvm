//! AppKit projection of the same typed definition used by the owner CLI.
use super::*;
use crate::sandbox::templates::manifest::{Manifest, Plan, Target};

fn description(plan: &Plan) -> String {
    match &plan.target {
        Target::App(t) => format!(
            "{}\n\nNetwork    Standard outbound\nAccess     Personal only\nStorage    Separate persistent disk\n\nThe new instance starts without your files or sign-ins.",
            t.summary()
        ),
        Target::Project(p) => {
            let mut rows = vec![
                format!(
                    "Linux   ·   {} CPU   ·   {} GiB   ·   {}",
                    p.cpus,
                    p.memory_gib,
                    if p.lightweight { "Light" } else { "Standard" }
                ),
                format!(
                    "{}   ·   {}s per run   ·   {}s per command",
                    if p.read_only {
                        "Read-only copy"
                    } else {
                        "Editable copy"
                    },
                    p.max_ttl_seconds,
                    p.max_command_seconds
                ),
                if p.browser {
                    "Local browser available".into()
                } else {
                    "Commands and files".into()
                },
            ];
            if let Some(g) = &p.guidance {
                rows.push(format!(
                    "\nPurpose    {}\nUse when   {}\nStop when  {}",
                    g.purpose, g.use_when, g.stop_when
                ));
            }
            if let Some(route) = &p.outbound {
                rows.push(format!("\nNetwork    {}", route.hosts.join(", ")));
                if route.local_vault {
                    rows.push(format!(
                        "Vault      {} · select records at connection",
                        p.vault_provider
                            .as_deref()
                            .unwrap_or("Owner chooses provider")
                    ));
                } else {
                    rows.push("External gateway · check transport and trust settings".into());
                }
                for b in &route.bindings {
                    rows.push(format!("  {} → {}", b.name, b.destination));
                }
                for t in &route.tools {
                    let mode = if t.brokered.is_some() {
                        "Brokered read"
                    } else if t.direct.is_empty() {
                        "Mediated read"
                    } else {
                        "Direct · command can copy the value"
                    };
                    rows.push(format!(
                        "\n{}  ·  {}  ·  {mode}\n{:?}",
                        if t.approval == crate::sandbox::tool::Approval::Ask {
                            "Ask each time"
                        } else {
                            "Automatic"
                        },
                        t.connect.join(", "),
                        t.argv
                    ));
                    for d in t.deliveries() {
                        rows.push(format!(
                            "  {} → {}",
                            d.resource,
                            d.env
                                .as_ref()
                                .or(d.file.as_ref())
                                .map(String::as_str)
                                .unwrap_or("tool")
                        ));
                    }
                }
            } else {
                rows.push("\nNetwork    Offline\nSecrets    No vault access".into());
            }
            if !p.env.is_empty() {
                rows.push("\nPublic settings".into());
            }
            for (k, v) in &p.env {
                rows.push(format!("{k} = {v:?}"));
            }
            rows.join("\n")
        }
    }
}

impl Manager {
    fn manifest_file(&self, prompt: &str) -> Option<PathBuf> {
        let panel = NSOpenPanel::openPanel(self.mtm());
        panel.setMessage(Some(&ns(prompt)));
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if panel.runModal() != NSModalResponseOK {
            return None;
        }
        Some(panel.URL()?.path()?.to_string().into())
    }
    pub(super) fn import_setup(&self) -> Result<(), String> {
        let Some(path) = self.manifest_file("Choose a workspace manifest or a personal profile.")
        else {
            return Ok(());
        };
        match Manifest::load(&path) {
            Ok(m) => self.manifest_view(m),
            Err(why) => match personal::read(&path) {
                Ok(t) => self.offer_profile(t),
                Err(_) => Err(why),
            },
        }
    }
    fn choose_manifest(&self) -> Result<Option<Manifest>, String> {
        let mtm = self.mtm();
        let d = NSAlert::new(mtm);
        d.setMessageText(&ns("Workspace manifest"));
        d.setInformativeText(&ns(
            "Start a template or open a JSON file. Use vault references for credentials.",
        ));
        let area = flipped(mtm, rect(0., 0., 464., 40.));
        let kind = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(0., 5., 142., 27.),
            false,
        );
        for title in ["Agent", "Browser", "Terminal"] {
            kind.addItemWithTitle(&ns(title));
        }
        kind.setTag(2070);
        let name = NSTextField::textFieldWithString(&ns(""), mtm);
        name.setFrame(rect(152., 5., 310., 25.));
        name.setPlaceholderString(Some(&ns("Workspace name")));
        name.setTag(2071);
        area.addSubview(&kind);
        area.addSubview(&name);
        d.setAccessoryView(Some(&area));
        d.window().setInitialFirstResponder(Some(&name));
        for title in ["Create draft", "Cancel", "Open file…"] {
            d.addButtonWithTitle(&ns(title));
        }
        loop {
            let result = match d.runModal() {
                1000 => Manifest::init(
                    ["agent", "browser", "terminal"][kind.indexOfSelectedItem() as usize],
                    name.stringValue().to_string().trim(),
                ),
                1002 => {
                    let Some(path) = self.manifest_file("Choose a workspace manifest.") else {
                        continue;
                    };
                    Manifest::load(&path)
                }
                _ => return Ok(None),
            };
            match result {
                Ok(m) => return Ok(Some(m)),
                Err(e) => self.alert("Check the template", &e),
            }
        }
    }
    fn edit_manifest(&self, m: &mut Manifest) -> Result<(), String> {
        let d = NSAlert::new(self.mtm());
        d.setMessageText(&ns("Edit manifest"));
        d.setInformativeText(&ns(
            "Edits affect this draft only. Keep all values public. Use aliases for secrets.",
        ));
        let scroll = self.pairing_text(&m.text(), 352.);
        let view = scroll
            .documentView()
            .and_then(|d| d.downcast::<NSTextView>().ok())
            .ok_or("Editor unavailable.")?;
        view.setEditable(true);
        view.setRichText(false);
        view.setAutomaticQuoteSubstitutionEnabled(false);
        view.setAutomaticDashSubstitutionEnabled(false);
        view.setAutomaticTextReplacementEnabled(false);
        d.setAccessoryView(Some(&scroll));
        d.addButtonWithTitle(&ns("Review changes"));
        d.addButtonWithTitle(&ns("Cancel"));
        while d.runModal() == 1000 {
            match Manifest::parse(view.string().to_string().as_bytes())
                .and_then(|draft| draft.plan().map(|_| draft))
            {
                Ok(draft) => {
                    *m = draft;
                    break;
                }
                Err(e) => self.alert("Check the manifest", &e),
            }
        }
        Ok(())
    }
    fn instance_values(&self, m: &mut Manifest) -> Result<(), String> {
        let d = NSAlert::new(self.mtm());
        d.setMessageText(&ns("Instance values"));
        d.setInformativeText(&ns(
            "Use the template limits or lower them. Load a values file to replace these settings.",
        ));
        let profiles = m.profiles();
        let choices = m.choices();
        let mut labels = vec!["Instance".to_string(), "CPUs".into(), "Memory (GiB)".into()];
        let v = &m.values;
        let mut values = vec![
            v.name.clone(),
            v.cpus.map(|x| x.to_string()).unwrap_or_default(),
            v.memory_gib.map(|x| x.to_string()).unwrap_or_default(),
        ];
        let mut options = vec![];
        if !profiles.is_empty() {
            labels.push("Run limit (seconds)".into());
            values.push(v.max_ttl_seconds.map(|x| x.to_string()).unwrap_or_default());
            options.push(("Profile".to_string(), profiles, v.profile.clone()));
            for (k, opts) in choices {
                options.push((k.clone(), opts, v.env.get(&k).cloned()));
            }
        }
        let height = 35. * (values.len() + options.len()) as f64;
        let area = flipped(self.mtm(), rect(0., 0., 490., height));
        let mut fields = vec![];
        for (i, title) in labels
            .iter()
            .chain(options.iter().map(|x| &x.0))
            .enumerate()
        {
            let l = label(title, 13., false, false, self.mtm());
            l.setFrame(rect(0., i as f64 * 35. + 4., 182., 23.));
            l.setToolTip(Some(&ns(title)));
            area.addSubview(&l);
        }
        for (i, text) in values.iter().enumerate() {
            let f = NSTextField::textFieldWithString(&ns(text), self.mtm());
            f.setPlaceholderString(Some(&ns("Template default")));
            f.setFrame(rect(187., 35. * i as f64, 301., 24.));
            f.setTag(2080 + i as isize);
            area.addSubview(&f);
            fields.push(f);
        }
        let mut menus = vec![];
        for (i, (_, opts, selection)) in options.iter().enumerate() {
            let menu = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(self.mtm()),
                rect(185., 35. * (values.len() + i) as f64, 305., 27.),
                false,
            );
            if i > 0 {
                menu.addItemWithTitle(&ns("Template default"));
            }
            for (j, val) in opts.iter().enumerate() {
                menu.addItemWithTitle(&ns(&format!("{}. {}", j + 1, val)));
                if Some(val) == selection.as_ref() {
                    menu.selectItemAtIndex((j + usize::from(i > 0)) as isize);
                }
            }
            menu.setTag(2090 + i as isize);
            area.addSubview(&menu);
            menus.push(menu);
        }
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(self.mtm()),
            rect(0., 0., 518., height.min(320.)),
        );
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setDocumentView(Some(&area));
        d.setAccessoryView(Some(&scroll));
        for name in ["Review changes", "Cancel", "Load values…", "Save values…"] {
            d.addButtonWithTitle(&ns(name));
        }
        loop {
            let answer = d.runModal();
            let mut next = m.clone();
            let result = (|| -> Result<bool, String> {
                match answer {
                    1000 | 1003 => {
                        let v = &mut next.values;
                        let field =
                            |i: usize| fields[i].stringValue().to_string().trim().to_owned();
                        v.name = field(0);
                        macro_rules! number {
                            ($i:expr) => {{
                                let s = field($i);
                                if s.is_empty() {
                                    None
                                } else {
                                    Some(s.parse().map_err(|_| "Use whole numbers.")?)
                                }
                            }};
                        }
                        v.cpus = number!(1);
                        v.memory_gib = number!(2);
                        if fields.len() > 3 {
                            v.max_ttl_seconds = number!(3);
                        }
                        v.env.clear();
                        for (i, (k, opts, _)) in options.iter().enumerate() {
                            let j = menus[i].indexOfSelectedItem() as usize;
                            if i == 0 {
                                v.profile = opts.get(j).cloned();
                            } else if j > 0 {
                                v.env.insert(
                                    k.clone(),
                                    opts.get(j - 1).ok_or("Select a declared setting.")?.clone(),
                                );
                            }
                        }
                    }
                    1002 => {
                        let Some(path) = self.manifest_file("Choose an instance values JSON file.")
                        else {
                            return Ok(false);
                        };
                        next.replace_values(&path)?;
                    }
                    _ => return Ok(false),
                }
                next.plan()?;
                Ok(true)
            })();
            match result {
                Ok(true) => {
                    if answer == 1003 {
                        mac_apps::save_document(
                            "values.json",
                            &next.values,
                            "Save only the instance values. The reviewed project ID is local to this Mac.",
                            self.mtm(),
                        );
                    }
                    *m = next;
                    return Ok(());
                }
                Ok(false) => return Ok(()),
                Err(e) => self.alert("Check the instance values", &e),
            }
        }
    }
    pub(super) fn configure_manifest(&self, vm: Option<&str>) -> Result<(), String> {
        let m = if let Some(vm) = vm {
            let t = personal::get(vm)?;
            let mut m = Manifest::app(t);
            m.values.name = vm.to_owned();
            m
        } else if let Some(m) = self.choose_manifest()? {
            m
        } else {
            return Ok(());
        };
        self.manifest_view(m)
    }
    pub(super) fn definition_view(&self, id: &str) -> Result<(), String> {
        let m = if let Ok(t) = workspaces::resolve(id) {
            Manifest::app(t)
        } else {
            Manifest::connection(id)?
        };
        self.manifest_view(m)
    }
    fn manifest_view(&self, mut m: Manifest) -> Result<(), String> {
        loop {
            let plan = match m.plan() {
                Ok(plan) => plan,
                Err(e) => {
                    if let Some(i) = confirm(
                        self,
                        "Check the instance",
                        &e,
                        &["Edit JSON…", "Load values…"],
                    ) {
                        if i == 0 {
                            self.edit_manifest(&mut m)?
                        } else if let Some(path) = self.manifest_file("Choose a values file.") {
                            m.replace_values(&path)?
                        } else {
                            return Ok(());
                        }
                        continue;
                    }
                    return Ok(());
                }
            };
            let d = NSAlert::new(self.mtm());
            d.setMessageText(&ns(&m.values.name));
            let app = matches!(plan.target, Target::App(_));
            let exists = app && list_vms().contains(&m.values.name);
            d.setInformativeText(&ns(if exists {
                "This instance exists. Change its name in Values to create another."
            } else if app {
                "A fresh instance keeps its own files and sign-ins."
            } else {
                if m.values.baseline.is_some() { "Review files saves this setup as a new version. Granting access is a separate step." }
                else { "Review the project files before granting any access." }
            }));
            let body = flipped(self.mtm(), rect(0., 0., 580., 327.));
            let labels = ["Overview", "Manifest", "Resolved"].map(ns);
            let tabs = unsafe {
                NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                    &NSArray::from_retained_slice(&labels),
                    NSSegmentSwitchTracking::SelectOne,
                    Some(self),
                    Some(sel!(projectReviewTab:)),
                    self.mtm(),
                )
            };
            tabs.setTag(2060);
            tabs.setSelectedSegment(0);
            tabs.setFrame(rect(0., 0., 325., 28.));
            body.addSubview(&tabs);
            self.pairing_option_button(&body, "Values…", 1004, 352., 0., 104.);
            self.pairing_option_button(&body, "Edit JSON…", 1003, 459., 0., 121.);
            for (i, text) in [
                description(&plan),
                m.text(),
                serde_json::to_string_pretty(&plan.output).unwrap(),
            ]
            .iter()
            .enumerate()
            {
                let pane = self.pairing_text(text, 283.);
                pane.setFrame(rect(0., 40., 580., 283.));
                pane.setIdentifier(Some(&ns(&format!("review-{i}"))));
                pane.setHidden(i != 0);
                if i == 0
                    && let Some(view) = pane
                        .documentView()
                        .and_then(|v| v.downcast::<NSTextView>().ok())
                {
                    view.setFont(Some(&NSFont::systemFontOfSize(13.)));
                    view.setTextContainerInset(NSSize::new(12., 10.));
                }
                body.addSubview(&pane);
            }
            d.setAccessoryView(Some(&body));
            d.addButtonWithTitle(&ns("Close"));
            d.addButtonWithTitle(&ns(if exists {
                "New instance…"
            } else if app {
                "Create & Open"
            } else {
                "Review files…"
            }));
            d.addButtonWithTitle(&ns("Save JSON…"));
            match d.runModal() {
                1001 if exists => self.instance_values(&mut m)?,
                1001 => match plan.target {
                    Target::App(t) => {
                        self.select_filter(Filter::All);
                        mac_apps::start_named(t, m.values.name, self.mtm());
                        return Ok(());
                    }
                    Target::Project(policy) => {
                        let mut setup = PairingSetup {
                            project: m.values.name.clone(),
                            policy,
                            ..Default::default()
                        };
                        if self.ivars().pairing.get() {
                            return Err("Finish the current project review first.".into());
                        }
                        if m.values.baseline.is_some() {
                            let saved =
                                m.apply(plan.output["sha256"].as_str().ok_or("Review changed.")?)?;
                            setup.selection = Some((
                                saved["version"]
                                    .as_str()
                                    .ok_or("Version unavailable.")?
                                    .into(),
                                m.values.profile.clone().ok_or("Select a profile.")?,
                            ));
                        } else {
                            let roots = match crate::sandbox::projects::bundle::choose(self.mtm()) {
                                Ok(v) if !v.is_empty() => v,
                                Err(e) if !e.contains("canceled") => return Err(e),
                                _ => continue,
                            };
                            setup.repository = roots[0].clone();
                            if roots.len() > 1 {
                                setup.revision = "HEAD".into();
                                setup.repositories = roots;
                            }
                        }
                        self.open_agent_section(LibraryPage::Connections);
                        self.ivars().pairing.set(true);
                        self.refresh_activity();
                        self.preview_pairing(setup);
                        return Ok(());
                    }
                },
                1004 => self.instance_values(&mut m)?,
                1002 => mac_apps::save_document(
                    "workspace.json",
                    &m.document(),
                    "Save all profiles and values. Inspect commands and public settings before sharing.",
                    self.mtm(),
                ),
                1003 => self.edit_manifest(&mut m)?,
                _ => return Ok(()),
            }
        }
    }
}
