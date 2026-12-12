//! Local personal profiles contain no authority. The operator owns service enrollment.
use super::*;
use personal::profiles::{self, Guidance};

impl Screen<'_> {
    pub(super) fn starters(&mut self, top: f64) {
        for (i, (title, detail, action)) in [
            (
                "New Browser…",
                "Separate sign-in and files",
                Action::Browser,
            ),
            ("New Terminal…", "Persistent Linux shell", Action::Terminal),
            ("New Service Check…", "One enrolled service", Action::Check),
            (
                "Browse Profiles…",
                "Saved configurations",
                Action::Catalog(0),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let y = top + i as f64 * 66.;
            self.line(y);
            self.button(20., y + 17., 192., title, action);
            self.text(233., y + 21., 550., detail, 14., false, true);
        }
    }
}

impl Manager {
    pub(super) fn new_workspace(&self) {
        let mut s = Screen::new(self, "New workspace", "");
        s.button(646., 15., 162., "Workspaces", Action::List(0));
        s.text(24., 75., 500., "Personal", 16., true, false);
        s.starters(110.);
        s.text(24., 399., 500., "Agent", 16., true, false);
        s.line(433.);
        s.button(20., 451., 192., "Agent Workspaces…", Action::AgentProjects);
        s.text(
            233.,
            455.,
            550.,
            "Isolated project copies and connections",
            14.,
            false,
            true,
        );
        s.commit(None);
    }

    pub(super) fn catalog(&self, start: usize) -> Result<(), String> {
        let rows = profiles::list()?;
        let start = if start < rows.len() { start } else { 0 };
        let mut s = Screen::new(
            self,
            "Workspace profiles",
            "Profiles share settings only. Sign-ins and access stay separate.",
        );
        s.button(640., 14., 168., "Workspaces", Action::List(0));
        s.primary(19., 81., 146., "Import Profile…", Action::Import);
        s.button(
            174.,
            81.,
            148.,
            "New Browser…",
            Action::NewProfile("browser"),
        );
        s.button(
            329.,
            81.,
            144.,
            "New Terminal…",
            Action::NewProfile("terminal"),
        );
        s.button(482., 81., 145., "New Check…", Action::NewProfile("check"));
        s.button(637., 81., 171., "Agent Workspaces…", Action::AgentProjects);
        if rows.is_empty() {
            s.line(129.);
            s.text(24., 212., 696., "No saved profiles", 19., true, false);
            s.text(
                24.,
                248.,
                716.,
                "Import a profile or save a workspace from Details.",
                14.,
                false,
                true,
            );
        }
        for (i, t) in rows.iter().skip(start).take(PAGE).enumerate() {
            let y = 126. + 61. * i as f64;
            let pin = t.digest();
            s.line(y);
            s.text(
                24.,
                y + 6.,
                552.,
                &format!("{}   ·   {}   ·   v{}", t.label, t.kind(), t.revision()),
                15.,
                true,
                false,
            );
            let hint = t
                .guidance
                .as_ref()
                .map(|g| g.purpose.as_str())
                .unwrap_or_else(|| {
                    if t.site().is_empty() {
                        "Personal setup"
                    } else {
                        t.site()
                    }
                });
            s.text(24., y + 31., 554., hint, 12., false, true);
            s.button(
                585.,
                y + 14.,
                109.,
                "Details…",
                Action::ReviewProfile(pin.clone()),
            );
            if t.current_image() {
                s.button(696., y + 14., 112., "Create…", Action::StartProfile(pin));
            } else {
                s.button(696., y + 14., 112., "Update…", Action::ReviseProfile(pin));
            }
        }
        s.line(494.);
        s.text(
            24.,
            511.,
            522.,
            &format!("{} saved", rows.len()),
            12.,
            false,
            true,
        );
        s.page(start, rows.len() > start + PAGE, Action::Catalog);
        s.commit(None);
        Ok(())
    }

    pub(super) fn edit_personal_profile(
        &self,
        kind: &str,
        original: Option<Template>,
    ) -> Result<(), String> {
        let mut t = match original {
            Some(t) => t.next_revision()?,
            None => match kind {
                "browser" => Template::browser("Browser", None),
                "terminal" => Template::terminal("Terminal", None),
                "check" => Template::terminal("Service Check", Some(("", ""))),
                _ => return Err("Choose a supported personal profile.".into()),
            },
        };
        let mut specs = vec![("Profile name", t.label.as_str())];
        let browser = t.id() == "firefox";
        let check = t.binding().is_some();
        if browser {
            specs.push(("Start host (optional)", t.site()));
        }
        if let Some((alias, share)) = t.binding() {
            specs.extend([("Guest SSH alias", alias), ("Share name", share)])
        }
        let n = specs.len();
        let g = t.guidance.as_ref();
        specs.extend([
            ("Purpose", g.map_or("", |g| g.purpose.as_str())),
            ("Use when", g.map_or("", |g| g.use_when.as_str())),
            ("Stop when", g.map_or("", |g| g.stop_when.as_str())),
        ]);
        let Some(values) = form(
            self,
            "Workspace profile",
            "All three guidance fields are optional as a group. They describe the task and never grant access. Keep secrets out of this file.",
            &specs,
        ) else {
            return Ok(());
        };
        t.label = values[0].clone();
        if browser {
            let [cpu, ram, disk] = t.sizes();
            t.edit(&values[0], &values[1], [&cpu, &ram, &disk])?;
        }
        if check {
            t.set_binding(&values[1], &values[2]);
        }
        t.guidance = if values[n..].iter().all(String::is_empty) {
            None
        } else {
            Some(Guidance::new(&values[n], &values[n + 1], &values[n + 2])?)
        };
        self.offer_profile(t)
    }

    pub(super) fn offer_profile(&self, t: Template) -> Result<(), String> {
        t.validate()?;
        if t.is_vault() {
            return Err("The vault is private.".into());
        }
        if !t.current_image() {
            return Err(
                "This profile uses a different image. Ask the sender for an updated revision."
                    .into(),
            );
        }
        let pin = t.digest();
        let note = format!(
            "{}\n\nProfile SHA-256\n{pin}\n\nSaving does not grant access or create a VM. Confirm the site and guidance with the sender.",
            t.summary()
        );
        if let Some(i) = confirm(
            self,
            "Review profile",
            &note,
            &["Save Profile", "Save & Create"],
        ) {
            profiles::add(&t, &pin)?;
            if i == 1 {
                self.personal_list(0);
                mac_apps::start_personal(t, self.mtm())
            } else {
                self.profile_details(&pin)?
            }
        }
        Ok(())
    }
    pub(super) fn profile_details(&self, pin: &str) -> Result<(), String> {
        let t = profiles::get_profile(pin)?;
        let mut s = Screen::new(
            self,
            &t.label,
            &format!(
                "{}   ·   revision {}   ·   {}",
                t.kind(),
                t.revision(),
                if t.current_image() {
                    "Ready for review"
                } else {
                    "Update the base image before creating"
                }
            ),
        );
        s.button(658., 13., 149., "All Profiles", Action::Catalog(0));
        s.line(80.);
        let g = t.guidance.as_ref();
        let target = if let Some((a, n)) = t.binding() {
            format!("Check {n} via {a} · separate enrollment required")
        } else if !t.site().is_empty() {
            format!("https://{}", t.site())
        } else {
            t.kind().to_owned()
        };
        let values = [
            ("Purpose", g.map(|g| g.purpose.as_str())),
            ("Use when", g.map(|g| g.use_when.as_str())),
            ("Stop when", g.map(|g| g.stop_when.as_str())),
            ("Destination", Some(target.as_str())),
        ];
        for (i, (title, v)) in values.iter().enumerate() {
            let y = 95. + 47. * i as f64;
            s.text(24., y, 134., title, 14., true, false);
            let value = v.unwrap_or("Not specified");
            let field = NSTextField::wrappingLabelWithString(&ns(value), self.mtm());
            field.setFont(Some(&NSFont::systemFontOfSize(13.)));
            field.setFrame(rect(158., y, 640., 42.));
            field.setToolTip(Some(&ns(value)));
            s.body.addSubview(&field);
        }
        s.line(286.);
        let [cpu, ram, disk] = t.sizes();
        s.text(24.,300.,775.,&format!("Access policy   ·   Personal use   ·   {cpu} CPUs   ·   {ram} GiB RAM   ·   {disk} GiB disk"),14.,true,false);
        s.text(24.,330.,775.,"Network on. Mac folders, clipboard sync and agent pairing off. Guidance describes intent only.",13.,false,true);
        s.text(24.,355.,775.,"Creating makes a new disk. Removing this profile leaves running apps, website sessions and grants intact.",13.,false,true);
        s.text(
            24.,
            393.,
            775.,
            &format!("SHA-256   {pin}"),
            12.,
            false,
            true,
        );
        s.line(433.);
        if t.current_image() {
            s.primary(
                19.,
                456.,
                184.,
                "Create Workspace…",
                Action::StartProfile(pin.into()),
            );
        }
        s.button(
            216.,
            456.,
            161.,
            "New Revision…",
            Action::ReviseProfile(pin.into()),
        );
        s.button(
            389.,
            456.,
            155.,
            "Export Profile…",
            Action::ExportProfile(pin.into()),
        );
        s.button(
            651.,
            456.,
            157.,
            "Remove Profile…",
            Action::RemoveProfile(pin.into()),
        );
        s.commit(None);
        Ok(())
    }
    pub(super) fn remove_profile(&self, pin: &str) -> Result<(), String> {
        let t = profiles::get_profile(pin)?;
        if confirm(
            self,
            "Remove this local profile?",
            &format!(
                "{} · v{} · {}\n\nExisting workspaces and external grants stay unchanged.",
                t.label,
                t.revision(),
                pin
            ),
            &["Remove Profile"],
        )
        .is_some()
        {
            profiles::remove(pin)?;
            self.catalog(0)?
        }
        Ok(())
    }
    pub(super) fn start_profile(&self, pin: &str) -> Result<(), String> {
        let t = profiles::get_profile(pin)?;
        if !t.current_image() {
            return Err("Update this profile first.".into());
        }
        if confirm(
            self,
            "Create a separate workspace?",
            &format!(
                "{}\n\nProfile SHA-256\n{pin}\n\nA new disk and shortcut will be created.",
                t.summary()
            ),
            &["Create & Open"],
        )
        .is_some()
        {
            let checked = profiles::get_profile(pin)?;
            self.personal_list(0);
            mac_apps::start_personal(checked, self.mtm());
        }
        Ok(())
    }
}
