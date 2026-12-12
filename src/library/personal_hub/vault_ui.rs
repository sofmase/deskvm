//! Native entry points expose provider and destination, never a secret-returning command.
use super::*;
use vault::{Provider, Target};

fn main_thread<T: Send + 'static>(
    job: impl FnOnce(&Manager) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        MANAGER.with(|c| {
            if let Some(m) = c.get().filter(|m| !m.is_quitting()) {
                let _ = tx.send(job(m));
            }
        })
    });
    rx.recv_timeout(Duration::from_secs(300))
        .map_err(|_| "DeskVM is unavailable.")?
}

fn new_target(browser: bool) -> Result<Target, String> {
    let (name, t) = main_thread(move |m| {
        let fields = if browser {
            vec![("Workspace name", "Work Browser"), ("HTTPS hostname", "")]
        } else {
            vec![("Workspace name", "Work Terminal")]
        };
        let hint = if browser {
            "Enter the exact HTTPS hostname shown in the vault. Review the login again in the guest before sending."
        } else {
            "The terminal will receive the password field for one command you choose inside the guest."
        };
        let v = form(m, "New workspace from login", hint, &fields).ok_or("Canceled.")?;
        let t = if browser {
            Template::browser(&v[0], Some(&v[1]))
        } else {
            Template::terminal(&v[0], None)
        };
        t.validate()?;
        if confirm(
            m,
            "Create this workspace?",
            &t.summary(),
            &["Create & Open"],
        )
        .is_none()
        {
            return Err("Canceled.".into());
        }
        Ok((mac_apps::new_name(&t.label), t))
    })?;
    personal::provision(&name, &t)?;
    Target::load(&name)
}

fn receiver(target: &Target, sid: &str) -> Result<(), String> {
    let target = target.clone();
    let cmd = format!(
        r#"foot -T "DeskVM • Use once" /usr/bin/python3 -I "/run/user/$(id -u)/deskvm-{sid}/receive.py" {sid}"#
    );
    main_thread(move |_| {
        if !target.current() || !apps::ready_for_quick_launch(&target.name) {
            return Err("The destination is no longer available.".into());
        }
        if !apps::launch(&target.name, &cmd).starts_with("launched in ") {
            return Err("Unlock the destination and try again.".into());
        }
        Ok(())
    })
}

impl Manager {
    pub(in crate::library) fn show_vaults(&self, vm: Option<String>) {
        let mut s = Screen::new(
            self,
            "Personal vaults",
            "Find a login in a separate Linux VM. Review each use before sharing with a workspace.",
        );
        s.button(650., 16., 158., "All Workspaces", Action::List(0));
        s.line(86.);
        if vault::busy() {
            s.text(24., 118., 760., "A vault request is open", 19., true, false);
            s.text(24.,155.,770.,"Finish in the DeskVM Vault window. First setup downloads the selected client and can take several minutes.",13.,false,false);
            s.text(24.,186.,770.,"Cancel stops further delivery. Close the vault terminal to end any active sign-in.",13.,false,true);
            s.button(19., 224., 174., "Cancel Request", Action::CancelVault);
        } else {
            let title = vm
                .as_ref()
                .and_then(|v| Target::load(v).ok())
                .map(|t| {
                    format!(
                        "Choose a login for {}  ·  {}",
                        t.label,
                        if t.host.is_empty() { t.name } else { t.host }
                    )
                })
                .unwrap_or_else(|| "Choose a login, then open or create a workspace".into());
            s.text(24., 105., 776., &title, 17., true, false);
            for (i, (p, name, detail)) in [
                (
                    Provider::Bitwarden,
                    "Bitwarden",
                    "Personal API key on first use, then unlock in the VM.",
                ),
                (
                    Provider::Keeper,
                    "Keeper",
                    "Sign in through the Keeper Commander SDK.",
                ),
                (
                    Provider::Sample,
                    "Offline example",
                    "Try an example.org login without a vault account.",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let y = 158. + i as f64 * 66.;
                s.text(24., y, 155., name, 15., true, false);
                s.text(184., y + 1., 440., detail, 13., false, true);
                s.button(
                    635.,
                    y - 4.,
                    171.,
                    if p == Provider::Sample {
                        "Try Example"
                    } else {
                        "Connect…"
                    },
                    Action::BeginVault(vm.clone(), p),
                );
                s.line(y + 42.);
            }
        }
        s.text(24., 366., 772., "Before you connect", 16., true, false);
        for (i,line) in [
            "DeskVM creates a persistent vault VM. Connecting installs the selected provider client there.",
            "The client may sync your entire vault. Only the selected login fields go to the destination.",
            "Browser logins require a matching HTTPS start site. Terminal commands receive the password on stdin.",
            "Use a trusted Mac. Both VMs are administered by the Mac. Do not grant an agent control of either VM."
        ].iter().enumerate(){
            s.text(24.,402.+i as f64*27.,778.,line,13.,false,i==3);
        }
        s.commit(None);
    }

    pub(in crate::library) fn begin_vault(
        &self,
        vm: Option<String>,
        provider: Provider,
    ) -> Result<(), String> {
        let target = vm.as_deref().map(Target::load).transpose()?;
        let ticket = vault::Ticket::acquire()?;
        self.show_vaults(vm);
        std::thread::spawn(move || {
            let result = vault::start(ticket, provider, target, new_target, receiver);
            DispatchQueue::main().exec_async(move || {
                MANAGER.with(|c| {
                    if let Some(m) = c.get().filter(|m| !m.is_quitting()) {
                        m.rebuild();
                        if HUB.with(|cell| {
                            cell.borrow().as_ref().is_some_and(|hub| {
                                hub.actions
                                    .iter()
                                    .any(|(_, a, _)| matches!(a, Action::CancelVault))
                            })
                        }) {
                            m.personal_list(0)
                        }
                        if let Err(e) = result
                            && !matches!(
                                e.as_str(),
                                "Vault request closed." | "Vault request canceled." | "Canceled."
                            )
                        {
                            m.alert("Personal vaults", &e)
                        }
                    }
                })
            });
        });
        Ok(())
    }
}
