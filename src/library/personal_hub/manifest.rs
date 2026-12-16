//! AppKit projection of the same typed definition used by the owner CLI.
use super::*;
use crate::sandbox::templates::manifest::{Manifest, Plan, Target};

fn description(plan: &Plan) -> String {
    match &plan.target {
        Target::App(t) => format!(
            "{}\n\nNetwork    {}\nAccess     Personal only\nStorage    Separate persistent disk\n\nThe new instance starts without your files or sign-ins.",
            t.summary(),
            match t.integrations() {
                Ok(s) if s.egress_limited && s.egress_allow.is_empty() => "Limited, nothing allowed".to_string(),
                Ok(s) if s.egress_limited => format!("Limited to {}", s.get("egress_allow")),
                _ => "Standard outbound".to_string(),
            }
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
    pub(crate) fn import_setup(&self) -> Result<(), String> {
        let Some(path) = self.manifest_file("Choose a workspace manifest or a personal profile.")
        else {
            return Ok(());
        };
        match Manifest::load(&path) {
            Ok(m) => self.manifest_view(m, None),
            Err(why) => match personal::read(&path) {
                Ok(t) => self.manifest_view(Manifest::app(t), None),
                Err(_) => Err(why),
            },
        }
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
    pub(crate) fn new_draft(&self, kind: &str, title: &str) -> Result<(), String> {
        let mut m = Manifest::init(kind, title)?;
        m.values.name = mac_apps::new_name(title);
        self.manifest_view(m, None)
    }

    pub(super) fn configure_manifest(&self, vm: &str) -> Result<(), String> {
        let id = match personal::binding(vm)? {
            Some(p) => p.id,
            None => personal::get(vm)?.digest(),
        };
        self.definition_view(&id)
    }

    pub(super) fn definition_view(&self, id: &str) -> Result<(), String> {
        let (pin, m) = workspaces::source(id)?;
        self.manifest_view(m, Some(pin))
    }

    pub(super) fn manifest_view(
        &self,
        mut m: Manifest,
        source: Option<crate::sandbox::templates::definitions::Pin>,
    ) -> Result<(), String> {
        use crate::sandbox::templates::definitions;
        let mut expanded = false;
        let mut page = if m.plan().is_ok() { 1004 } else { 1005 };
        loop {
            let d = NSAlert::new(self.mtm());
            let app = m.kind() != "Agent";
            let existing = app && list_vms().contains(&m.values.name);
            d.setMessageText(&ns(if source.is_some() {
                "Edit workspace"
            } else {
                "New workspace"
            }));
            d.setInformativeText(&ns(if page==1005{
                "Use public values and vault references only. Never paste credentials."
            }else if source.is_some(){
                "Changes apply to new instances. Existing instances and grants keep their reviewed settings."
            }else if app{
                "Choose a name and open a private window. Each instance keeps its own files and sign-ins."
            }else{
                "Save this setup or review a project. Access requires a separate decision."
            }));
            let body = flipped(self.mtm(), rect(0., 0., 580., 354.));
            for (i, (title, x, width)) in [
                ("Visual", 0., 90.),
                ("Code", 91., 82.),
                ("Resolved", 174., 107.),
                ("Values…", 354., 102.),
                ("Export…", 458., 122.),
            ]
            .into_iter()
            .enumerate()
            {
                self.pairing_option_button(&body, title, 1004 + i as isize, x, 0., width);
                if page == 1004 + i as isize
                    && let Some(b) = body
                        .subviews()
                        .lastObject()
                        .and_then(|b| b.downcast::<NSButton>().ok())
                {
                    b.setEnabled(false);
                }
            }
            let mut fields = vec![];
            let mut code = None;
            if page == 1004 {
                let plan = m.plan()?;
                let mut row = 0;
                for (i, (title, text)) in m.form().iter().enumerate() {
                    let hidden = !expanded && i >= 2 && !(i == 5 && app);
                    let y = 44. + row as f64 * 32.;
                    if !hidden {
                        row += 1;
                    }
                    let l = label(title, 13., false, false, self.mtm());
                    l.setFrame(rect(3., y + 3., 184., 23.));
                    if !hidden {
                        body.addSubview(&l);
                    }
                    let f = NSTextField::textFieldWithString(&ns(text), self.mtm());
                    f.setFrame(rect(192., y, 383., 24.));
                    if i == 5 && app {
                        f.setPlaceholderString(Some(&ns("example.com")));
                    }
                    f.setTag(2070 + i as isize);
                    if !hidden {
                        body.addSubview(&f);
                    }
                    fields.push(f);
                }
                let y = 46. + row as f64 * 32.;
                let pane = self.pairing_text(&description(&plan), 314. - y);
                pane.setFrame(rect(0., y, 580., 314. - y));
                if let Some(view) = pane
                    .documentView()
                    .and_then(|v| v.downcast::<NSTextView>().ok())
                {
                    view.setFont(Some(&NSFont::systemFontOfSize(12.)));
                    view.setTextContainerInset(NSSize::new(6., 5.));
                }
                body.addSubview(&pane);
                self.pairing_option_button(
                    &body,
                    if expanded {
                        "Hide limits"
                    } else {
                        "Show limits"
                    },
                    1010,
                    442.,
                    322.,
                    138.,
                );
                self.pairing_option_button(&body, "Guidance…", 1003, 0., 322., 138.);
                if let Target::Project(p) = plan.target {
                    if !p.lightweight {
                        self.pairing_option_button(&body, "Tool access…", 1009, 142., 322., 142.);
                    }
                }
            } else {
                let text = if page == 1005 {
                    m.text()
                } else {
                    serde_json::to_string_pretty(&m.plan()?.output).unwrap()
                };
                let pane = self.pairing_text(&text, 308.);
                pane.setFrame(rect(0., 42., 580., 308.));
                if page == 1005 {
                    let view = pane
                        .documentView()
                        .and_then(|d| d.downcast::<NSTextView>().ok())
                        .ok_or("Editor unavailable.")?;
                    view.setIdentifier(Some(&ns("workspace-code")));
                    view.setEditable(true);
                    view.setRichText(false);
                    view.setAutomaticQuoteSubstitutionEnabled(false);
                    view.setAutomaticDashSubstitutionEnabled(false);
                    view.setAutomaticTextReplacementEnabled(false);
                    code = Some(view);
                }
                body.addSubview(&pane);
            }
            d.setAccessoryView(Some(&body));
            d.addButtonWithTitle(&ns("Cancel"));
            d.addButtonWithTitle(&ns(if !app {
                "Review files…"
            } else if existing {
                "New instance…"
            } else {
                "Create & Open"
            }));
            d.addButtonWithTitle(&ns("Save workspace"));
            let action = loop {
                let action = d.runModal();
                if !(1001..=1010).contains(&action) {
                    return Ok(());
                }
                let update = (|| -> Result<Manifest, String> {
                    let mut next = m.clone();
                    if let Some(ref view) = code {
                        next = Manifest::parse(view.string().to_string().as_bytes())?;
                    } else if !fields.is_empty() {
                        next.update_form(
                            &fields
                                .iter()
                                .map(|f| f.stringValue().to_string().trim().to_owned())
                                .collect::<Vec<_>>(),
                        )?;
                    }
                    if next.kind() != m.kind() {
                        return Err(
                            "Choose the workspace type when creating a new workspace.".into()
                        );
                    }
                    next.plan()?;
                    Ok(next)
                })();
                match update {
                    Ok(next) => {
                        m = next;
                        break action;
                    }
                    Err(e) => self.alert("Check the workspace", &e),
                }
            };
            match action {
                1004..=1006 => page = action,
                1007 => self.instance_values(&mut m)?,
                1008 => mac_apps::save_document(
                    "workspace.json",
                    &m.document(),
                    "Export the template and values. Check public settings before sharing.",
                    self.mtm(),
                ),
                1010 => expanded = !expanded,
                1003 if app => {
                    let t = m.app_target()?;
                    let g = t.guidance.as_ref();
                    let mut fields = vec![
                        ("Purpose", g.map_or("", |v| v.purpose.as_str())),
                        ("Use when", g.map_or("", |v| v.use_when.as_str())),
                        ("Stop when", g.map_or("", |v| v.stop_when.as_str())),
                    ];
                    if let Some((a, s)) = t.binding() {
                        fields.extend([("Guest SSH alias", a), ("Share name", s)]);
                    }
                    if let Some(notes) = form(
                        self,
                        "Workspace guidance",
                        "Use public text. Leave all three guidance fields blank to clear them.",
                        &fields,
                    ) {
                        let mut next = m.clone();
                        match next.app_notes(&notes) {
                            Ok(()) => m = next,
                            Err(e) => self.alert("Check the guidance", &e),
                        }
                    }
                }
                1003 | 1009 => {
                    let mut setup = PairingSetup {
                        policy: m.project_target()?,
                        project: m.values.name.clone(),
                        ..Default::default()
                    };
                    let changed = if action == 1003 {
                        self.edit_profile(&mut setup)
                    } else {
                        self.edit_resources(&mut setup, false)
                    };
                    if changed {
                        let mut next = m.clone();
                        match next.edit_policy(setup.policy, action == 1009) {
                            Ok(()) => m = next,
                            Err(e) => self.alert("Check the profile", &e),
                        }
                    }
                }
                1001 if page == 1005 => page = 1004,
                1001 if app && list_vms().contains(&m.values.name) => {
                    m.values.name = mac_apps::new_name(m.label());
                    self.instance_values(&mut m)?;
                }
                1001 | 1002 => {
                    let mut setup = PairingSetup::default();
                    if action == 1001 && !app {
                        if self.ivars().pairing.get() {
                            return Err("Finish the current project review first.".into());
                        }
                        if m.values.baseline.is_none() {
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
                    }
                    let pin = if let Some(old) = source.as_ref() {
                        definitions::save(&old.id, &m, &old.revision)?
                    } else {
                        definitions::save(&definitions::fresh_id()?, &m, "-")?
                    };
                    self.select_filter(Filter::All);
                    if action == 1002 {
                        return Ok(());
                    }
                    if app {
                        let name = m.values.name.clone();
                        mac_apps::start_manifest(m, pin.id, Some(name), self.mtm(), false);
                    } else {
                        setup.project = m.values.name.clone();
                        setup.policy = m.project_target()?;
                        if m.values.baseline.is_some() {
                            let plan = m.plan()?;
                            let saved = m.apply_to(
                                plan.output["sha256"].as_str().ok_or("Review changed.")?,
                                Some(&pin.id),
                            )?;
                            setup.selection = Some((
                                saved["version"]
                                    .as_str()
                                    .ok_or("Version unavailable.")?
                                    .into(),
                                m.values.profile.clone().ok_or("Select a profile.")?,
                            ));
                        }
                        setup.source = Some((pin, m));
                        self.open_agent_section(LibraryPage::Connections);
                        self.ivars().pairing.set(true);
                        self.refresh_activity();
                        self.preview_pairing(setup);
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }
    }
}
