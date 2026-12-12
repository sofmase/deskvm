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
            "Vaults",
            "Review each delivery in the vault VM.",
        );
        s.section=2;
        s.button(650., 16., 158., "Workspaces", Action::List(0));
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
                .unwrap_or_else(|| "Choose a vault".into());
            s.text(24., 105., 776., &title, 17., true, false);
            for (i, (p, name, detail)) in [
                (
                    Provider::Bitwarden,
                    "Bitwarden",
                    "Personal API key",
                ),
                (
                    Provider::Keeper,
                    "Keeper",
                    "Commander SDK",
                ),
                (
                    Provider::Sample,
                    "Offline example",
                    "Sample data only",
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
        s.text(24., 378., 772., "Access", 15., true, false);
        s.text(24., 413., 772., "The client can sync the entire vault into a persistent VM. The Mac manages both VMs.", 13., false, false);
        s.text(24., 440., 772., "Only approved fields go to the chosen workspace. Keep agents out of both VMs.", 13., false, false);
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

impl Manager {
    /// The owner CLI and Run details both open this chooser. A handoff cannot
    /// select a provider or approve a delivery.
    pub(in crate::library) fn queue_local_vault(&self, id:&str, version:i64)->bool {
        use crate::sandbox::sessions;
        let Ok(s)=sessions::library_session(id) else {return false};
        if vault::busy() || s.version!=version || !vault::local::eligible(&s) {return false}
        // Present from AppKit's run loop. A modal started inside a main-queue
        // block prevents subsequent owner control-socket messages from running.
        let target=ns(&format!("{id} {version}"));
        unsafe{self.performSelector_withObject_afterDelay(sel!(localVaultReply:),Some(&target),0.0);}
        true
    }
    pub(in crate::library) fn present_local_vault(&self,value:&NSString) {
            let m=self;
            let text=value.to_string();
            let Some((id,v))=text.split_once(' ') else{return};
            let Ok(s)=crate::sandbox::sessions::library_session(id) else{return};
            if m.is_quitting() || vault::busy() || v.parse::<i64>()!=Ok(s.version) || !vault::local::eligible(&s) {return;}
            let dialog=NSAlert::new(m.mtm());
            dialog.setMessageText(&ns("Connect vault for this run"));
            dialog.setInformativeText(&ns(&format!("{} · {} · {} control\nRun {}\n\nChoose records in the vault VM. The commands you authorize and their children can copy real values. Access ends within 15 minutes or when control changes. Use sample data assigns a test value to all configured resources.",s.label,s.project,s.owner,s.run)));
            for item in ["Cancel","Bitwarden","Keeper","Use sample data"] {
                dialog.addButtonWithTitle(&ns(item));
            }
            let provider=match dialog.runModal(){
                1001=>Provider::Bitwarden,1002=>Provider::Keeper,1003=>Provider::Sample,_=>return
            };
            let Ok(ticket)=vault::Ticket::acquire() else {return};
            std::thread::spawn(move||{
                let result=vault::local::start(ticket,provider,s);
                DispatchQueue::main().exec_async(move||MANAGER.with(|c| {
                    if let Some(m)=c.get().filter(|m|!m.is_quitting()) {
                        m.rebuild();
                        if let Err(e)=result && !matches!(e.as_str(),"Vault request canceled."|"Vault request closed.") {
                            m.alert("Local vault",&e);
                        }
                    }
                }));
            });
    }
}
