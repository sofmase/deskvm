//! Local personal profiles contain no authority. The operator owns service enrollment.
use super::*;
use personal::profiles::{self, Guidance};

impl Screen<'_> {
    pub(super) fn symbol(&self, x:f64, y:f64, size:f64, name:&str, color:&NSColor) {
        use objc2_app_kit::{NSImage, NSImageView, NSImageSymbolConfiguration};
        if let Some(icon)=NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name),Some(&ns(""))) {
            let view=NSImageView::imageViewWithImage(&icon,self.m.mtm());
            let style=NSImageSymbolConfiguration::configurationWithPointSize_weight(size,0.);
            view.setSymbolConfiguration(Some(&style));
            view.setContentTintColor(Some(color));
            view.setFrame(rect(x,y,42.,34.));
            self.body.addSubview(&view);
        }
    }

    pub(super) fn group(&self, y:f64, height:f64) {
        let bg=NSBox::initWithFrame(NSBox::alloc(self.m.mtm()),rect(24.,y,W-48.,height));
        bg.setBoxType(NSBoxType::Custom);
        bg.setTitlePosition(NSTitlePosition::NoTitle);
        bg.setCornerRadius(12.);
        bg.setFillColor(&NSColor::controlBackgroundColor());
        bg.setBorderColor(&NSColor::separatorColor());
        bg.setBorderWidth(0.5);
        self.body.addSubview(&bg);
    }

    /// One native action covers the complete row, including the chevron.
    pub(super) fn task(&mut self, y:f64, icon:&str, color:&NSColor, name:&str, detail:&str, action:Action) {
        self.symbol(44.,y+22.,22.,icon,color);
        self.text(105.,y+15.,616.,name,15.,true,false);
        self.text(105.,y+39.,626.,detail,13.,false,true);
        self.symbol(744.,y+22.,13.,"chevron.right",&NSColor::secondaryLabelColor());
        self.button(25.,y+2.,778.,name,action);
        let b=&self.buttons.last().unwrap().0;
        b.setFrame(rect(25.,y+2.,778.,73.));
        b.setTransparent(true);
        b.setToolTip(Some(&ns(detail)));
    }

    pub(super) fn starters(&mut self) {
        self.group(100.,234.);
        self.task(100., "globe",&NSColor::systemBlueColor(),"Browser",
            "Open a separate window with its own sign-in.",Action::Browser);
        self.line(178.);
        self.task(178., "terminal",&NSColor::systemGreenColor(),"Terminal",
            "Keep your tools and files between visits.",Action::Terminal);
        self.line(256.);
        self.task(256., "folder.badge.person.crop",&NSColor::systemPurpleColor(),"Agent",
            "Choose a project and decide what the agent can use.",Action::NewAgent);
        self.button(19.,358.,183.,"Import setup…",Action::Import);
        self.button(210.,358.,156.,"Manifest…",Action::Manifest(None));
        self.button(370.,358.,105.,"More…",Action::Extras);
        self.button(567.,358.,242.,"Install agent plugin…",Action::Plugin);
    }
}

impl Manager {
    pub(super) fn new_workspace(&self) {
        let mut s = Screen::new(self, "New Workspace", "Choose how to start.");
        s.button(646., 15., 162., "Cancel", Action::List(0));
        s.starters();
        s.commit(None);
    }

    pub(super) fn more_starters(&self) {
        let mut s=Screen::new(self,"More options","Start from a vault, a shared file or an existing service.");
        s.button(646.,15.,162.,"Back",Action::New);
        s.group(100.,234.);
        s.task(100.,"key",&NSColor::systemOrangeColor(),"Use a vault login",
            "Pick a record, then choose where to use it.", Action::Vaults(None));
        s.line(178.);
        s.task(178.,"square.and.arrow.down",&NSColor::systemBlueColor(),"Import a profile",
            "Review someone’s app settings before creating your own copy.",Action::Import);
        s.line(256.);
        s.task(256.,"waveform.path.ecg",&NSColor::systemGreenColor(),"Check a service",
            "Requires an existing service share and SSH alias.",Action::Check);
        s.commit(None);
    }

    pub(in crate::library) fn catalog(&self, start: usize) -> Result<(), String> {
        let rows = profiles::list()?;
        let start = if start < rows.len() { start } else { 0 };
        let mut s = Screen::new(
            self,
            "Saved setups",
            "Reuse app settings. Sign in separately in each new workspace.",
        );
        s.section = 1;
        s.button(640., 14., 168., "Workspaces", Action::List(0));
        s.primary(19.,81.,172.,"Import Profile…",Action::Import);
        s.button(201.,81.,177.,"New profile…",Action::NewProfile(""));
        s.button(626.,81.,182.,"Agent connections",Action::Connections);
        if rows.is_empty() {
            s.line(129.);
            s.symbol(24.,173.,23.,"square.grid.2x2",&NSColor::systemBlueColor());
            s.text(81.,170.,690.,"No app profiles yet",17.,true,false);
            s.text(81.,201.,690.,"Open a workspace’s Details to save its settings, or import a profile.",13.,false,true);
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
        s.section = 1;
        s.button(658., 13., 149., "Saved setups", Action::Catalog(0));
        if t.current_image(){s.button(520.,13.,135.,"Manifest…",Action::Definition(pin.into()));}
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
        s.text(24.,355.,775.,"Removing this setup keeps existing apps, sign-ins and permissions.",13.,false,true);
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
