use super::*;

fn options(vm: &str) -> Vec<Identity> {
    let Ok(cfg) = Config::load(vm) else {
        return vec![];
    };
    if !cfg.supports_apps() {
        return vec![];
    }
    let mut apps = Vec::new();
    let mut ids = HashSet::new();
    if cfg.distro == "debian" {
        for id in ["firefox", "chrome", "foot", "dolphin", "craterline"] {
            if id == "craterline" && !cfg.games {
                continue;
            }
            apps.push(bundle::builtin(id).unwrap());
            ids.insert(id.to_string());
        }
    }
    let mut extra = bundle::installed(vm);
    extra.sort_by_key(|a| a.title.to_lowercase());
    apps.extend(extra.into_iter().filter(|a| ids.insert(a.id.clone())));
    apps
}

pub(crate) fn menu(owner: &AppsMenu, parent: &NSMenu, vm: &str, connected: bool) {
    if !Config::load(vm).is_ok_and(|c| c.supports_apps()) {
        return;
    }
    let mtm = owner.mtm();
    let root = owner.item(parent, "Mac Apps", None);
    root.setEnabled(true);
    if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &ns("macwindow.badge.plus"),
        None,
    ) {
        root.setImage(Some(&img));
    }
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    root.setSubmenu(Some(&menu));
    menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
        &ns("Add to Applications & Spotlight"),
        mtm,
    ));
    if Config::load(vm).is_ok_and(|c| c.personal.is_some()) {
        owner.item(
            &menu,
            "Export Workspace Profile…",
            Some(Action::SaveTemplate(vm.into())),
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    let choices = options(vm);
    if choices.is_empty() {
        owner.item(
            &menu,
            if connected {
                "Loading apps…"
            } else {
                "Start the VM to see installed apps"
            },
            None,
        );
    }
    for app in choices {
        let saved = bundle::saved(vm, &app.id);
        let name = saved.as_ref().map_or(&app.title, |s| &s.label);
        let item = owner.item(
            &menu,
            &format!("{name}…"),
            Some(Action::MacApp(vm.into(), app.id)),
        );
        if saved.is_some() {
            item.setState(objc2_app_kit::NSControlStateValueOn);
        }
        item.setToolTip(Some(&ns(
            "Choose a Mac name, then drag the app from Finder to the Dock.",
        )));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let auto = owner.item(
        &menu,
        "Suspend 10 Minutes After Last Window Closes",
        Some(Action::IdleSuspend(vm.into())),
    );
    if idle_path(vm).exists() {
        auto.setState(objc2_app_kit::NSControlStateValueOn);
    }
    auto.setToolTip(Some(&ns(
        "Apps mode only. Suspending also pauses background work.",
    )));
}

pub(crate) fn add(vm: &str, id: &str) {
    let Some(app) = options(vm).into_iter().find(|a| a.id == id) else {
        return;
    };
    let current = bundle::saved(vm, id);
    let label = current
        .as_ref()
        .map_or_else(|| format!("{} — {vm}", app.title), |l| l.label.clone());
    let name=MANAGER.with(|m|m.get()?.ask(
        &format!("{} on your Mac",app.title),
        &format!("Opens in {vm}. Choose a name for Applications and Spotlight. Drag the app from Finder to your Dock to keep it there."),
        if current.is_some(){"Save & Show"}else{"Add & Show"},&label));
    let Some(label) = name else { return };
    let vm = vm.to_string();
    std::thread::spawn(move || match bundle::prepare(&vm, &app, Some(&label)) {
        Ok(exe) => {
            if let Some(path) = exe.ancestors().nth(3) {
                let _ = Command::new("/usr/bin/open").arg("-R").arg(path).status();
            }
        }
        Err(e) => DispatchQueue::main().exec_async(move || error("Could not add this Mac app", &e)),
    });
}

fn error(title: &str, msg: &str) {
    MANAGER.with(|m| {
        if let Some(m) = m.get() {
            // An error for one VM must not stop the other VMs' launch timers.
            let a = NSAlert::new(m.mtm());
            a.setMessageText(&ns(title));
            a.setInformativeText(&ns(msg));
            m.window().makeKeyAndOrderFront(None);
            a.beginSheetModalForWindow_completionHandler(m.window(), None);
        }
    });
}
pub(crate) fn focus_command(vm: &str, cmd: &str) -> bool {
    bundle::installed(vm)
        .iter()
        .any(|a| a.command == cmd && front(vm, Some(&a.id)))
}

struct Pending {
    vm: String,
    app: Identity,
    started: Instant,
    ready: Option<Instant>,
    sent: Option<Instant>,
}
thread_local! {
    static PENDING:RefCell<HashMap<String,Pending>>=RefCell::new(HashMap::new());
    static IDLE:RefCell<HashMap<String,Option<Instant>>>=RefCell::new(HashMap::new());
}

pub(crate) fn cancel(vm: &str) {
    PENDING.with(|q| q.borrow_mut().retain(|_, p| p.vm != vm));
}

pub(crate) fn failed(vm: &str, msg: &str) {
    if PENDING.with(|q| q.borrow().values().any(|p| p.vm == vm && p.sent.is_some())) {
        cancel(vm);
        error(&format!("Cannot open app in {vm}"), msg);
    }
}

pub(super) fn open(m: &Manager, key: &str) -> Result<(), String> {
    let link = bundle::lookup(key)
        .ok_or("This shortcut is no longer registered. Add it again in DeskVM.")?;
    let mut vms = list_vms()
        .into_iter()
        .filter(|n| bundle::machine(n).as_ref() == Ok(&link.machine));
    let vm = vms
        .next()
        .ok_or("The original virtual machine could not be found.")?;
    if vms.next().is_some() {
        return Err("Multiple VMs have this machine identity. No app was opened.".into());
    }
    let cfg = Config::load(&vm)?;
    if !cfg.supports_apps() || (link.app.id == "craterline" && !cfg.games) {
        return Err("This app is disabled.".into());
    }
    if !ops::guest_screen_locked(&vm) && front(&vm, Some(&link.app.id)) {
        return Ok(());
    }
    if PENDING.with(|p| p.borrow().contains_key(key)) {
        return Ok(());
    }
    if link.app.command.is_empty() {
        return Err("No desktop entry found. Add this app from the Mac Apps menu.".into());
    }
    let state = m.start_vm_with_desktop(&vm, false);
    if !matches!(state.as_str(), "starting" | "already running") {
        return Err(state);
    }
    IDLE.with(|i| {
        i.borrow_mut().remove(&vm);
    });
    status_panel::expect_window(&vm, &link.app.title);
    let pending = Pending {
        vm: vm.clone(),
        app: link.app,
        started: Instant::now(),
        ready: None,
        sent: None,
    };
    PENDING.with(|p| {
        p.borrow_mut().insert(key.into(), pending);
    });
    if ready_for_quick_launch(&vm) {
        ready(m, &vm);
    }
    Ok(())
}

/// Wake only this VM on compositor readiness. The normal heartbeat remains
/// the fallback for older guests, metadata refresh and connection retries.
pub(crate) fn ready(m: &Manager, vm: &str) {
    if m.is_quitting() {
        return;
    }
    let keys = PENDING.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, entry)| entry.vm == vm && entry.sent.is_none())
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>()
    });
    for key in keys {
        let pending = PENDING.with(|p| p.borrow_mut().remove(&key));
        if let Some(p) = pending {
            drive(m, key, p);
        }
    }
}

fn drive(m: &Manager, key: String, mut p: Pending) {
    match advance(m, &mut p) {
        Ok(true) => (),
        Ok(false) => PENDING.with(|q| {
            q.borrow_mut().insert(key, p);
        }),
        Err(e) => error("Could not open Mac app", &e),
    }
}

fn advance(m: &Manager, p: &mut Pending) -> Result<bool, String> {
    let vm = &p.vm;
    if !ops::guest_screen_locked(vm) && front(vm, Some(&p.app.id)) {
        return Ok(true);
    }
    if let Some(sent) = p.sent {
        if m.quick_launch_vm().as_ref() == Some(vm) {
            p.sent = Some(Instant::now());
        } else if sent.elapsed() > Duration::from_secs(30) {
            if window_count(vm) == 0 {
                return Err(format!(
                    "{} did not open a window in {vm}. Check that it is installed and the session is unlocked.",
                    p.app.title
                ));
            }
            return Ok(true);
        }
        return Ok(false);
    }
    if p.started.elapsed() > Duration::from_secs(210) {
        return Err(format!(
            "{} did not become ready. Open its desktop to check the session.",
            vm
        ));
    }
    if ops::guest_screen_locked(vm) {
        let hidden = m
            .ivars()
            .running
            .borrow()
            .get(vm)
            .is_some_and(|w| w.apps_mode() || !w.window().isVisible());
        if hidden {
            show_desktop(vm, m.mtm());
        }
        p.started = Instant::now();
        return Ok(false);
    }
    let cfg = Config::load(vm)?;
    // On a new verified app fork there is no restored window to replay
    // and no package to install. Use the validated shortcut target, not
    // the contents of the first-open marker, to select the command.
    let first = cfg.dir.join(".first-app");
    if cfg
        .personal
        .as_ref()
        .is_some_and(|t| !t.is_vault() && t.id() == p.app.id)
        && std::fs::read_to_string(&first).ok().as_deref() == Some(p.app.id.as_str())
        && p.started.elapsed() < Duration::from_secs(20)
    {
        if !ready_for_quick_launch(vm) {
            return Ok(false);
        }
        if !vm_apps_mode(vm) {
            set_mode_inner(vm, true, m.mtm(), false);
        }
        let command = personal::launch_command(vm, &p.app.id, &p.app.command);
        let result = super::super::launch(vm, &command);
        if !result.starts_with("launched") {
            return Err(result);
        }
        let _ = std::fs::remove_file(first);
        status_panel::expect_window(vm, &p.app.title);
        p.sent = Some(Instant::now());
        return Ok(false);
    }
    let quick =
        debian::App::parse(&p.app.id).filter(|a| a.command().is_some() && cfg.distro == "debian");
    if ready_for_quick_launch(vm) || (quick.is_none() && connected(vm)) {
        // After resume or switching modes KWin first replays already-open windows.
        if p.ready.is_none() {
            if !vm_apps_mode(vm) {
                set_mode_inner(vm, true, m.mtm(), false);
            }
            p.ready = Some(Instant::now());
            return Ok(false);
        }
        if p.ready
            .is_some_and(|t| t.elapsed() < Duration::from_millis(750))
        {
            return Ok(false);
        }
    } else if quick.is_none() {
        return Ok(false);
    }
    let current = bundle::installed(vm).into_iter().find(|a| a.id == p.app.id);
    let installed = current.is_some() && ready_for_quick_launch(vm);
    // Known desktop entries launch directly over vsock. Installing a new app and
    // unlocking Chrome's per-VM keyring still go through the normal provisioner.
    if let Some(app) =
        quick.filter(|a| !installed || matches!(a, debian::App::Chrome | debian::App::Craterline))
    {
        if m.quick_launch_vm().is_some_and(|v| v != *vm) {
            p.started = Instant::now();
            return Ok(false);
        }
        if ops::guest_info(vm).is_none_or(|info| info.error.is_some()) {
            if !ready_for_quick_launch(vm) || p.started.elapsed() < Duration::from_secs(10) {
                return Ok(false);
            }
            if matches!(app, debian::App::Firefox | debian::App::Dolphin) {
                // A running, already provisioned desktop can be usable without SSH.
                let reply = super::super::launch(
                    vm,
                    &personal::launch_command(vm, &p.app.id, &p.app.command),
                );
                if !reply.starts_with("launched") {
                    return Err(reply);
                }
                p.sent = Some(Instant::now());
                return Ok(false);
            }
            return Ok(false);
        }
        m.open_quick_app(app, false, Some(vm))?;
    } else {
        let cmd = current.as_ref().map_or(&p.app.command, |a| &a.command);
        let result = super::super::launch(vm, &personal::launch_command(vm, &p.app.id, cmd));
        if !result.starts_with("launched") {
            return Err(result);
        }
        status_panel::expect_window(vm, &p.app.title);
    }
    p.sent = Some(Instant::now());
    Ok(false)
}

fn idle_path(vm: &str) -> PathBuf {
    vm_path(vm).join(".suspend-after-apps")
}
fn set_idle(vm: &str, on: bool) -> Result<(), String> {
    let path = idle_path(vm);
    if on {
        fs::write(path, b"600\n").map_err(err)?;
    } else if path.exists() {
        fs::remove_file(path).map_err(err)?;
    }
    IDLE.with(|i| {
        i.borrow_mut().remove(vm);
    });
    Ok(())
}
pub(crate) fn idle_toggle(vm: &str) {
    let on = !idle_path(vm).exists();
    if on && !MANAGER.with(|m|m.get().is_some_and(|m|m.confirm(&format!("Suspend {vm} when idle?"),
        "Ten minutes after the last app window closes, DeskVM will suspend this VM. This also pauses downloads, servers and other background work.","Enable",false))){return;}
    if let Err(e) = set_idle(vm, on) {
        error("Cannot change automatic suspend", &e);
    }
}

// Arm only after seeing a window. Never suspend a newly started VM, a disconnected
// compositor, an active desktop, or a session waiting for a launch.
fn idle_due(
    state: &mut HashMap<String, Option<Instant>>,
    vm: &str,
    enabled: bool,
    windows: usize,
    now: Instant,
) -> bool {
    if !enabled {
        state.remove(vm);
        return false;
    }
    if windows > 0 {
        state.insert(vm.into(), None);
        return false;
    }
    let Some(when) = state.get_mut(vm) else {
        return false;
    };
    let start = when.get_or_insert(now);
    now.duration_since(*start) >= Duration::from_secs(600)
}

pub(crate) fn tick(m: &Manager) {
    let pending = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for (key, p) in pending {
        drive(m, key, p);
    }
    let vms = m
        .ivars()
        .running
        .borrow()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    IDLE.with(|i| i.borrow_mut().retain(|vm, _| vms.contains(vm)));
    for vm in vms {
        let enable = idle_path(&vm).exists()
            && vm_apps_mode(&vm)
            && connected(&vm)
            && m.quick_launch_vm().as_ref() != Some(&vm)
            && !PENDING.with(|p| p.borrow().values().any(|p| p.vm == vm));
        if IDLE.with(|i| {
            idle_due(
                &mut i.borrow_mut(),
                &vm,
                enable,
                window_count(&vm),
                Instant::now(),
            )
        }) {
            let w = m.ivars().running.borrow().get(&vm).cloned();
            if let Some(w) = w.filter(|w| w.suspend_blocker().is_none()) {
                IDLE.with(|i| i.borrow_mut().remove(&vm));
                w.suspend();
            }
        }
    }
}

pub(crate) fn control(m: &Manager, line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    let cmd = parts.next()?;
    if !cmd.starts_with("mac-") {
        return None;
    }
    let vm = parts.next().unwrap_or("");
    if cmd == "mac-open" {
        return Some(
            open(m, vm)
                .map(|()| "ok\n".into())
                .unwrap_or_else(|e| format!("{e}\n")),
        );
    }
    if !list_vms().iter().any(|v| v == vm) {
        return Some("Unknown personal VM\n".into());
    }
    let id = parts.next().unwrap_or("");
    Some(match cmd {
        "mac-options" => options(vm)
            .into_iter()
            .map(|app| format!("{}\t{}\n", app.id, app.title))
            .collect(),
        "mac-apps" => clients(vm)
            .iter()
            .map(|c| format!("{}\t{}\t{}\n", c.app, c.pid, c.vm))
            .collect(),
        "mac-idle" if matches!(id, "on" | "off") => set_idle(vm, id == "on")
            .map(|()| "ok\n".into())
            .unwrap_or_else(|e| e),
        "mac-save" => {
            let Some(app) = options(vm).into_iter().find(|a| a.id == id) else {
                return Some("error: choose an app from mac-options\n".into());
            };
            let label = parts.collect::<Vec<_>>().join(" ");
            let label = if label.is_empty() {
                format!("{} — {vm}", app.title)
            } else {
                label
            };
            match bundle::prepare(vm, &app, Some(&label)) {
                Ok(path) => format!("{}\n", path.ancestors().nth(3)?.display()),
                Err(e) => format!("{e}\n"),
            }
        }
        "mac-action" => {
            let op = match parts.next()? {
                "show" => {
                    return Some(
                        if front(vm, Some(id)) {
                            "ok\n"
                        } else {
                            "Not running\n"
                        }
                        .into(),
                    );
                }
                key @ ("h" | "n" | "q" | "w" | "m") => Request::Shortcut(key.into()),
                _ => return None,
            };
            clients(vm)
                .into_iter()
                .find(|c| c.app == id)
                .and_then(|c| c.request(op))
                .unwrap_or_else(|| "No such running app\n".into())
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_only_after_last_window_and_resets_on_reopen_or_disconnect() {
        let mut clock = HashMap::new();
        let start = Instant::now();
        for (sec, enabled, windows, expected) in [
            (0, true, 0, false),
            (700, true, 0, false),
            (701, true, 2, false),
            (702, true, 0, false),
            (1301, true, 0, false),
            (1302, true, 0, true),
            (1303, true, 1, false),
            (1304, true, 0, false),
            (1700, false, 0, false),
            (2300, true, 0, false),
        ] {
            assert_eq!(
                idle_due(
                    &mut clock,
                    "test",
                    enabled,
                    windows,
                    start + Duration::from_secs(sec)
                ),
                expected
            );
        }
    }
}
