//! Personal apps use the regular signed launcher. Nothing is installed in the Dock automatically.
use super::*;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSTextField};

pub(crate) fn save_personal(vm: &str, t: &personal::Template) -> Result<PathBuf, String> {
    let app = bundle::builtin(t.id()).ok_or("Unknown personal app")?;
    let mut label = personal_label(vm, t);
    if bundle::saved(vm, t.id()).is_none() {
        for i in 2..10000 {
            if !bundle::folder()
                .join(format!("{label}.app"))
                .try_exists()
                .map_err(err)?
            {
                break;
            }
            label = format!("{} ({i})", t.label);
        }
    }
    let exe = bundle::prepare(vm, &app, Some(&label))?;
    exe.ancestors()
        .nth(3)
        .map(Path::to_path_buf)
        .ok_or("Missing app bundle".into())
}
pub(crate) fn open_personal(vm: &str, id: &str) -> Result<(), String> {
    let link =
        bundle::saved(vm, id).ok_or("Rebuild this shortcut with deskvm personal shortcut NAME.")?;
    bundle::open(&link)
}

fn show_error(mtm: MainThreadMarker, msg: &str) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns("Could not open the personal workspace"));
    alert.setInformativeText(&ns(msg));
    alert.runModal();
}
fn make_browser(mtm: MainThreadMarker) -> Option<personal::Template> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns("New browser workspace"));
    alert.setInformativeText(&ns("Reopen it from the Dock with its own files and sign-ins. Clipboard and folder sharing are off."));
    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0., 0.), NSSize::new(340., 106.)),
    );
    let label = NSTextField::textFieldWithString(&ns("Browser"), mtm);
    label.setTag(2161);
    let host = NSTextField::textFieldWithString(&ns(""), mtm);
    host.setTag(2162);
    host.setPlaceholderString(Some(&ns("example.org")));
    for (text, y, field) in [
        ("Workspace name", 55., &label),
        ("Start site (optional)", 0., &host),
    ] {
        let l = NSTextField::labelWithString(&ns(text), mtm);
        l.setFrame(NSRect::new(
            NSPoint::new(0., y + 27.),
            NSSize::new(340., 20.),
        ));
        field.setFrame(NSRect::new(NSPoint::new(0., y), NSSize::new(340., 24.)));
        content.addSubview(&l);
        content.addSubview(field);
    }
    alert.setAccessoryView(Some(&content));
    alert.window().setInitialFirstResponder(Some(&label));
    alert.addButtonWithTitle(&ns("Create & Open"));
    alert.addButtonWithTitle(&ns("Cancel"));
    while alert.runModal() == 1000 {
        let value = host.stringValue().to_string();
        let site = browser_site(&value);
        let t = personal::Template::browser(label.stringValue().to_string().trim(), site);
        match t.validate() {
            Ok(()) => return Some(t),
            Err(e) => alert.setInformativeText(&ns(&e)),
        }
    }
    None
}

// Accept a pasted HTTPS origin, without silently dropping a path, port or login.
// All values still go through Template::validate, including an empty URL.
fn browser_site(value: &str) -> Option<&str> {
    let s = value.trim();
    if s.is_empty() {
        return None;
    }
    let host = s.strip_prefix("https://").unwrap_or(s);
    Some(host.strip_suffix('/').unwrap_or(host))
}

#[cfg(test)]
mod input_tests {
    use super::*;
    #[test]
    fn pasted_start_site_must_be_an_origin() {
        assert_eq!(browser_site("  https://example.org/ "), Some("example.org"));
        assert_eq!(browser_site("  "), None);
        for text in [
            "https://",
            "https://example.org/path",
            "http://example.org",
            "user@example.org",
            "example.org:443",
            "example.org/?q=a",
        ] {
            assert!(
                personal::Template::browser("Browser", browser_site(text))
                    .validate()
                    .is_err(),
                "{text}"
            );
        }
    }
}
pub(crate) fn choose_template(mtm: MainThreadMarker) -> Option<personal::Template> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(false);
    panel.setPrompt(Some(&ns("Review")));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let file = PathBuf::from(panel.URL()?.path()?.to_string());
    let t = match personal::read(&file) {
        Ok(t) => t,
        Err(e) => {
            show_error(mtm, &e);
            return None;
        }
    };
    Some(t)
}
fn import_template(mtm: MainThreadMarker) -> Option<personal::Template> {
    let t = choose_template(mtm)?;
    if !t.current_image() {
        show_error(
            mtm,
            "This profile pins a different Debian image. Review an updated profile.",
        );
        return None;
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns("Create a new personal workspace?"));
    alert.setInformativeText(&ns(&format!("{}\n\nProfile SHA-256\n{}\n\nReview the start site before signing in. This creates a fresh disk and a Mac shortcut.",t.summary(),t.digest())));
    alert.addButtonWithTitle(&ns("Create & Open"));
    alert.addButtonWithTitle(&ns("Cancel"));
    (alert.runModal() == 1000).then_some(t)
}
pub(crate) fn new_name(label: &str) -> String {
    let slug = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let slug = slug.get(..30).unwrap_or(&slug);
    let stem = if slug.is_empty() { "personal" } else { slug };
    std::iter::once(stem.into())
        .chain((2..).map(|i| format!("{stem}-{i}")))
        .find(|n| !vm_path(n).exists())
        .unwrap()
}

pub(crate) fn personal_label(vm: &str, t: &personal::Template) -> String {
    bundle::saved(vm, t.id()).map_or_else(|| t.label.clone(), |l| l.label)
}
pub(crate) fn menu_command(vm: &str, cmd: &str) -> String {
    if let Some(app) = bundle::installed(vm).into_iter().find(|a| a.command == cmd) {
        personal::launch_command(vm, &app.id, cmd)
    } else {
        cmd.to_string()
    }
}

struct Setup {
    vm: String,
    label: String,
    open: bool,
}
thread_local! {static SETUP:RefCell<Option<Setup>>=const{RefCell::new(None)};}
pub(crate) fn creating() -> bool {
    SETUP.with(|s| s.borrow().is_some())
}
pub(crate) fn preparing() -> Option<(String, String)> {
    SETUP.with(|s| {
        let setup = s.borrow();
        let current = setup.as_ref().filter(|s| s.open)?;
        let detail = PREPARING
            .lock()
            .unwrap()
            .get(&current.vm)
            .cloned()
            .unwrap_or_else(|| "Preparing Mac shortcut…".into());
        Some((current.label.clone(), detail))
    })
}
pub(crate) fn skip_open() {
    SETUP.with(|s| {
        if let Some(f) = s.borrow_mut().as_mut() {
            f.open = false
        }
    });
}
pub(crate) fn personal_dialog(import: bool, mtm: MainThreadMarker) {
    if creating()
        || MANAGER.with(|m| {
            m.get()
                .is_none_or(|m| m.is_quitting() || m.quick_launch_vm().is_some())
        })
    {
        show_error(mtm, "Wait for the current launch to finish.");
        return;
    }
    let Some(t) = (if import {
        import_template(mtm)
    } else {
        make_browser(mtm)
    }) else {
        return;
    };
    start_personal(t, mtm)
}
pub(crate) fn start_personal(t: personal::Template, mtm: MainThreadMarker) {
    create_personal(t, mtm, false, None);
}
pub(crate) fn prepare_personal(t: personal::Template, mtm: MainThreadMarker) {
    create_personal(t, mtm, true, None);
}
pub(crate) fn start_named(t: personal::Template, name: String, mtm: MainThreadMarker) {
    create_personal(t, mtm, false, Some(name));
}
fn create_personal(t: personal::Template, mtm: MainThreadMarker, warm: bool, name: Option<String>) {
    if creating()
        || MANAGER.with(|m| {
            m.get()
                .is_none_or(|m| m.is_quitting() || m.quick_launch_vm().is_some())
        })
    {
        show_error(mtm, "Wait for the current launch to finish.");
        return;
    }
    if let Err(e) = t.validate() {
        show_error(mtm, &e);
        return;
    }
    let vm = name.unwrap_or_else(|| new_name(&t.label));
    SETUP.with(|s| {
        s.replace(Some(Setup {
            vm: vm.clone(),
            label: t.label.clone(),
            open: true,
        }))
    });
    status_panel::refresh();
    std::thread::spawn(move || {
        let result = personal::provision(&vm, &t);
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().unwrap();
            let open = SETUP.with(|s| s.take().is_some_and(|p| p.open));
            status_panel::hide_progress();
            if MANAGER.with(|m| m.get().is_none_or(|m| m.is_quitting())) {
                return;
            }
            let opened = result.and_then(|path| {
                MANAGER.with(|m| {
                    let m = m.get().ok_or("Open DeskVM to finish setup.")?;
                    m.rebuild();
                    m.refresh_personal_hub();
                    if !open {
                        return Ok(());
                    }
                    if warm {
                        m.warm_workspace(&vm, &personal::instance(&vm)?)?;
                        return Ok(());
                    }
                    let link = bundle::saved(&vm, t.id()).ok_or("Missing personal shortcut")?;
                    launch::open(m, &link.key)
                })?;
                if open && !warm {
                    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
                }
                Ok(())
            });
            if let Err(e) = opened {
                status_panel::hide_progress();
                show_error(mtm, &e)
            }
        });
    });
}

pub(crate) fn save_template_dialog(vm: &str, mtm: MainThreadMarker) {
    let Ok(cfg) = Config::load(vm) else { return };
    let Some(t) = cfg.personal else { return };
    save_definition(vm, &t, mtm);
}
pub(crate) fn save_definition(vm: &str, t: &personal::Template, mtm: MainThreadMarker) {
    save_document(
        &format!("{vm}.json"),
        t,
        "Save the setup and image pin. Check site and share names before sharing. Files, logins and keys stay in the VM.",
        mtm,
    );
}
pub(crate) fn save_document<T: serde::Serialize>(
    filename: &str,
    t: &T,
    detail: &str,
    mtm: MainThreadMarker,
) {
    let panel = objc2_app_kit::NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&ns(filename));
    panel.setMessage(Some(&ns(detail)));
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel
        .URL()
        .and_then(|u| u.path())
        .map(|s| PathBuf::from(s.to_string()))
    else {
        return;
    };
    let mut bytes = serde_json::to_vec_pretty(&t).unwrap();
    bytes.push(b'\n');
    let save = || -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(path)?;
        f.write_all(&bytes)?;
        f.sync_all()
    };
    if let Err(e) = save() {
        show_error(mtm, &format!("Choose an unused filename. {e}"))
    }
}
pub(crate) fn reopen(vm: &str, mtm: MainThreadMarker) {
    let Some(t) = Config::load(vm).ok().and_then(|c| c.personal) else {
        return;
    };
    let opened = MANAGER.with(|m| {
        let m = m.get().ok_or("Open DeskVM to continue.")?;
        let link = bundle::saved(vm, t.id()).ok_or("Recreate this shortcut in Mac Apps.")?;
        launch::open(m, &link.key)
    });
    if let Err(e) = opened {
        show_error(mtm, &e)
    }
}
