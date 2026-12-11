use super::*;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStrExt;

pub(super) const EXECUTABLE: &str = "DeskVM Guest";
static BUILD: Mutex<()> = Mutex::new(());
static CATALOG: LazyLock<Mutex<HashMap<String, Vec<Identity>>>> = LazyLock::new(Default::default);

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(super) struct Identity {
    pub id: String,
    pub title: String,
    pub command: String,
    pub icon: String,
    class: String,
}

fn canonical(raw: &str) -> String {
    let id = raw
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_end_matches(".desktop")
        .to_lowercase();
    match id.as_str() {
        "firefox" | "firefox-esr" | "org.mozilla.firefox" | "mozilla firefox" => "firefox".into(),
        "google-chrome" | "google-chrome-stable" | "com.google.chrome" | "google chrome" | "deskvm-chrome" => {
            "chrome".into()
        }
        "org.kde.dolphin" => "dolphin".into(),
        _ => id,
    }
}
pub(super) fn builtin(id: &str) -> Option<Identity> {
    let id = canonical(id);
    let (title, command, icon) = match id.as_str() {
        "foot" => ("Terminal", "foot", "foot"),
        "firefox" => ("Firefox", "firefox-esr --new-window about:blank", "firefox-esr"),
        "chrome" => ("Google Chrome", "/usr/local/bin/deskvm-chrome", "google-chrome"),
        "dolphin" => ("Dolphin", "dolphin", "org.kde.dolphin"),
        "craterline" => ("Craterline", "craterline", "craterline"),
        _ => return None,
    };
    Some(Identity {
        id,
        title: title.into(),
        command: command.into(),
        icon: icon.into(),
        class: String::new(),
    })
}

pub(crate) fn catalog(vm: &str, output: &str) {
    let entries = output
        .lines()
        .filter_map(|l| {
            let mut fields = l.split('\t');
            let title = fields.next()?.trim();
            let command = strip_field_codes(fields.next()?);
            let id = canonical(fields.next()?);
            if title.is_empty() || id.is_empty() || command.is_empty() {
                return None;
            }
            let icon = fields.next().unwrap_or_default().trim();
            let class = canonical(fields.next().unwrap_or_default());
            Some(Identity {
                id: id.clone(),
                title: title.into(),
                command,
                icon: if icon.is_empty() { id } else { icon.into() },
                class,
            })
        })
        .collect();
    CATALOG.lock().unwrap().insert(vm.into(), entries);
}

pub(super) fn installed(vm: &str) -> Vec<Identity> {
    CATALOG.lock().unwrap().get(vm).cloned().unwrap_or_default()
}

pub(super) fn resolve(vm: &str, raw: &str, title: &str) -> Identity {
    let id = canonical(raw);
    let all = installed(vm);
    let candidate = all.iter().find(|a| a.id == id).or_else(|| {
        all.iter().find(|a| {
            !id.is_empty()
                && (a.class == id || canonical(a.command.split_whitespace().next().unwrap_or_default()) == id)
        })
    });
    if let Some(a) = candidate {
        let mut a = a.clone();
        if let Some(default) = builtin(&a.id) {
            a.title = default.title;
        }
        return a;
    }
    if let Some(a) = builtin(&id) {
        return a;
    }
    // Never execute the title or the app_id. A missing desktop entry still gets a window.
    let title = if !raw.is_empty() {
        raw
    } else if !title.is_empty() {
        title
    } else {
        "Linux App"
    };
    let id = if id.is_empty() {
        format!("unknown-{}", digest(title.as_bytes()))
    } else {
        id
    };
    Identity {
        icon: id.clone(),
        id,
        title: title.into(),
        command: String::new(),
        class: String::new(),
    }
}

pub(super) fn root() -> PathBuf {
    vms_root().join(".mac-apps")
}
pub(super) fn folder() -> PathBuf {
    let base = if vms_root() == home().join("vms") {
        home()
    } else {
        root()
    };
    base.join("Applications/DeskVM Apps")
}
fn digest(data: &[u8]) -> String {
    Sha256::digest(data)[..16].iter().map(|b| format!("{b:02x}")).collect()
}
pub(super) fn machine(vm: &str) -> Result<String, String> {
    let id = fs::read(vm_path(vm).join("machine-id")).map_err(err)?;
    if id.is_empty() {
        return Err("Missing machine identity".into());
    }
    Ok(digest(&id))
}
fn key(machine: &str, id: &str) -> String {
    key_for_root(&vms_root(), machine, id)
}
fn key_for_root(root: &Path, machine: &str, id: &str) -> String {
    digest(format!("{}\0{machine}\0{id}", root.display()).as_bytes())
}
pub(super) fn safe_label(title: &str) -> String {
    let label = title
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'/'|':'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(58)
        .collect::<String>();
    label.trim().trim_matches('.').trim().into()
}
fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Link {
    pub key: String,
    pub machine: String,
    pub app: Identity,
    pub label: String,
    pub path: PathBuf,
    pub pinned: bool,
    root: PathBuf,
    host: PathBuf,
    version: String,
    has_icon: bool,
}

pub(super) fn lookup(k: &str) -> Option<Link> {
    if k.len() != 32 || !k.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let link: Link = serde_json::from_slice(&fs::read(root().join(k).join("link.json")).ok()?).ok()?;
    (link.key == k && key(&link.machine, &link.app.id) == k && link.root == vms_root()).then_some(link)
}
pub(super) fn saved(vm: &str, id: &str) -> Option<Link> {
    lookup(&key(&machine(vm).ok()?, id)).filter(|link| link.pinned && link.path.is_dir())
}

fn guest_icon(vm: &str, icon: &str) -> Option<Vec<u8>> {
    let cfg = Config::load(vm).ok()?;
    if icon.len() > 512 || icon.is_empty() {
        return None;
    }
    let hex = icon.as_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>();
    let script = format!("python3 - {hex} <<'PY'\n{}\nPY\n", include_str!("icon.py"));
    let text = ops::ssh_run(&cfg, &script, Duration::from_secs(2)).ok()?;
    let s = text.trim();
    if !s.is_ascii() || s.len() > 48000 || s.len() % 2 != 0 || !s.starts_with("89504e470d0a1a0a") {
        return None;
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    (width <= 256 && height <= 256).then_some(bytes)
}

fn artwork(png: Option<&[u8]>) -> Option<Vec<u8>> {
    let badge = NSImage::initWithData(
        NSImage::alloc(),
        &NSData::with_bytes(include_bytes!("../../../assets/icon.png")),
    )?;
    let base = png.and_then(|b| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(b)));
    let canvas = NSImage::initWithSize(NSImage::alloc(), NSSize::new(512., 512.));
    let draw = |img: &NSImage, x: f64, y: f64, w: f64| {
        let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(w, w));
        unsafe {
            let _: () = msg_send![img,drawInRect:rect];
        }
    };
    unsafe {
        let _: () = msg_send![&*canvas, lockFocus];
    }
    if let Some(icon) = base {
        draw(&icon, 28., 28., 456.);
        draw(&badge, 333., 0., 179.);
    } else {
        draw(&badge, 0., 0., 512.);
    }
    unsafe {
        let _: () = msg_send![&*canvas, unlockFocus];
    }
    let rep = NSBitmapImageRep::imageRepWithData(&*canvas.TIFFRepresentation()?)?;
    let props = objc2_foundation::NSDictionary::new();
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?.to_vec();
    let tag = match rep.pixelsWide() {
        512 => b"ic09",
        1024 => b"ic10",
        _ => return None,
    };
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(data.len() as u32 + 16).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&data);
    Some(out)
}

fn sign(staging: &Path, link: &Link, icon: Option<&[u8]>) -> Result<(), String> {
    let contents = staging.join("Contents");
    let resources = contents.join("Resources");
    fs::create_dir_all(contents.join("MacOS")).map_err(err)?;
    fs::create_dir_all(&resources).map_err(err)?;
    fs::copy(&link.host, contents.join("MacOS").join(EXECUTABLE)).map_err(err)?;
    fs::write(resources.join("Link.json"), serde_json::to_vec(link).map_err(err)?).map_err(err)?;
    let icns = objc2::rc::autoreleasepool(|_| artwork(icon)).ok_or("Could not draw Mac app icon")?;
    fs::write(resources.join("App.icns"), icns).map_err(err)?;
    let title = xml(&link.label);
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.sofmase.deskvm.guest.{}</string>
<key>CFBundleName</key><string>{title}</string>
<key>CFBundleDisplayName</key><string>{title}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>{EXECUTABLE}</string>
<key>CFBundleIconFile</key><string>App.icns</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>{}</string>
</dict></plist>"#,
        link.key,
        env!("CARGO_PKG_VERSION")
    );
    fs::write(contents.join("Info.plist"), plist).map_err(err)?;
    let result = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(staging)
        .output()
        .map_err(err)?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into());
    }
    Ok(())
}

fn owned(path: &Path, k: &str) -> bool {
    !path.is_symlink()
        && fs::read(path.join("Contents/Resources/Link.json"))
            .ok()
            .and_then(|data| serde_json::from_slice::<Link>(&data).ok())
            .is_some_and(|link| link.key == k && link.path == path)
}

fn publish(staging: &Path, path: &Path, key: &str) -> Result<(), String> {
    let exists = path.try_exists().map_err(err)?;
    if exists && !owned(path, key) {
        return Err(format!("{} already exists. Choose another name.", path.display()));
    }
    let from = std::ffi::CString::new(staging.as_os_str().as_bytes()).map_err(err)?;
    let to = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(err)?;
    let flags = if exists { libc::RENAME_SWAP } else { libc::RENAME_EXCL };
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}

/// All guest-derived names are data. No shell, user-supplied executable, or modifications
/// to Dock preferences. Stage on the same volume and atomically exchange our own bundles.
pub(super) fn prepare(vm: &str, app: &Identity, pin: Option<&str>) -> Result<PathBuf, String> {
    let machine = machine(vm)?;
    let k = key(&machine, &app.id);
    let dir = root().join(&k);
    fs::create_dir_all(&dir).map_err(err)?;
    let cache = dir.join("icon.png");
    if !cache.exists() && (pin.is_none() || ops::guest_info(vm).is_some()) {
        if let Some(png) = guest_icon(vm, &app.icon) {
            let _ = fs::write(&cache, png);
        }
    }
    let _guard = BUILD.lock().unwrap();
    let old = lookup(&k);
    let keep = old.as_ref().filter(|l| l.pinned && l.path.is_dir());
    let pinned = pin.is_some() || keep.is_some();
    let default = format!("{} — {vm}", app.title);
    let mut label = safe_label(pin.or_else(|| keep.map(|l| l.label.as_str())).unwrap_or(&default));
    if !pinned && label.is_empty() {
        label = format!("Linux App — {vm}");
    }
    if label.is_empty() {
        return Err("Enter a name for this Mac app.".into());
    }
    let parent = if pinned { folder() } else { dir.clone() };
    fs::create_dir_all(&parent).map_err(err)?;
    let path = parent.join(format!("{label}.app"));
    let exe = path.join("Contents/MacOS").join(EXECUTABLE);
    let host = std::env::current_exe().map_err(err)?;
    let m = fs::metadata(&host).map_err(err)?;
    let version = format!("{}:{}:{}", m.ino(), m.mtime(), m.size());
    let icon = fs::read(cache).ok();
    let mut app = app.clone();
    if let Some(prev) = &old {
        if app.command.is_empty() {
            app.command = prev.app.command.clone();
        }
        if prev.path == path
            && prev.pinned == pinned
            && prev.version == version
            && prev.host == host
            && prev.has_icon == icon.is_some()
            && prev.app.command == app.command
            && exe.is_file()
            && owned(&path, &k)
        {
            return Ok(exe);
        }
    }
    let link = Link {
        key: k.clone(),
        machine,
        app,
        label,
        pinned,
        path: path.clone(),
        host,
        version,
        root: vms_root(),
        has_icon: icon.is_some(),
    };
    let stage = parent.join(format!(".deskvm-{k}-{}.app", std::process::id()));
    fs::create_dir(&stage).map_err(err)?;
    let result = sign(&stage, &link, icon.as_deref()).and_then(|()| publish(&stage, &path, &k));
    let _ = fs::remove_dir_all(&stage);
    result?;
    let tmp = dir.join("new.json");
    fs::write(&tmp, serde_json::to_vec(&link).map_err(err)?).map_err(err)?;
    fs::rename(tmp, dir.join("link.json")).map_err(err)?;
    if let Some(old) = old {
        if old.path != path
            && (old.path.parent() == Some(dir.as_path()) || old.path.parent() == Some(folder().as_path()))
            && owned(&old.path, &k)
        {
            let _ = fs::remove_dir_all(old.path);
        }
    }
    Ok(exe)
}

fn manager_bundle(host: &Path) -> Option<&Path> {
    let app = host.ancestors().nth(3)?;
    (app.extension()?.to_str()? == "app" && host.strip_prefix(app).ok()? == Path::new("Contents/MacOS/deskvm"))
        .then_some(app)
}

pub(super) fn open(link: &Link) -> Result<(), String> {
    if key_for_root(&link.root, &link.machine, &link.app.id) != link.key {
        return Err("Invalid shortcut identity. Add the app again in DeskVM.".into());
    }
    let socket = link.root.join(".deskvm.sock");
    let request = || -> Result<(), String> {
        let mut s = UnixStream::connect(&socket).map_err(err)?;
        s.set_read_timeout(Some(Duration::from_secs(12))).map_err(err)?;
        writeln!(s, "mac-open {}", link.key).map_err(err)?;
        s.shutdown(std::net::Shutdown::Write).ok();
        let mut out = String::new();
        s.read_to_string(&mut out).map_err(err)?;
        if out.starts_with("ok") { Ok(()) } else { Err(out) }
    };
    if !link.root.is_dir() {
        return Err("This VM library is no longer available.".into());
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(link.root.join(".mac-apps/start.lock"))
        .map_err(err)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    if UnixStream::connect(&socket).is_err() {
        let mut hosts = vec![link.host.clone()];
        if link.root == home().join("vms") {
            for dir in [PathBuf::from("/Applications"), home().join("Applications")] {
                hosts.push(dir.join("deskvm.app/Contents/MacOS/deskvm"));
            }
        }
        let host = hosts
            .into_iter()
            .find(|p| p.is_file() && p.file_name() == Some(std::ffi::OsStr::new("deskvm")))
            .ok_or("Open DeskVM and add this application again.")?;
        // A direct spawn from a Finder/Dock-launched shortcut can give the VM manager
        // the shortcut's Dock tile. Launch the exact bundle via Launch Services so
        // the manager receives its own activation identity. The root lock above
        // prevents simultaneous cold launches, even across different shortcuts.
        let mut child = if let Some(app) = manager_bundle(&host) {
            let result = Command::new("/usr/bin/open")
                .args(["-g", "-n", "--env"])
                .arg(format!("DESKVM_ROOT={}", link.root.display()))
                .arg(app)
                .args(["--args", "gui", "--from-mac-app"])
                .output()
                .map_err(err)?;
            if !result.status.success() {
                return Err(format!(
                    "Could not start DeskVM. {}",
                    String::from_utf8_lossy(&result.stderr).trim()
                ));
            }
            None
        } else {
            // The standalone CLI has no .app for Launch Services to resolve.
            Some(
                Command::new(host)
                    .args(["gui", "--from-mac-app"])
                    .env("DESKVM_ROOT", &link.root)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(err)?,
            )
        };
        for _ in 0..120 {
            if UnixStream::connect(&socket).is_ok() {
                break;
            }
            if let Some(host) = child.as_mut() {
                if host.try_wait().map_err(err)?.is_some() {
                    return Err("DeskVM exited before opening the app.".into());
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    request()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manager_bundle_resolves_only_the_exact_app_containing_the_host() {
        let path = Path::new("/Users/test/My Apps/DeskVM Preview.app/Contents/MacOS/deskvm");
        assert_eq!(
            manager_bundle(path),
            Some(Path::new("/Users/test/My Apps/DeskVM Preview.app"))
        );
        for cli in [
            "/usr/local/bin/deskvm",
            "/test/demo.app/bin/mac/deskvm",
            "/tmp/DeskVM.app/Contents/MacOS/DeskVM Guest",
        ] {
            assert_eq!(manager_bundle(Path::new(cli)), None);
        }
    }
    #[test]
    fn same_desktop_entry_across_wayland_and_launch_services() {
        for raw in [
            "Firefox",
            "org.mozilla.firefox.desktop",
            "/usr/share/applications/firefox-esr.desktop",
        ] {
            assert_eq!(canonical(raw), "firefox");
        }
        assert_eq!(canonical("org.kde.dolphin"), "dolphin");
        assert_eq!(canonical("Google-chrome"), "chrome");
        assert_eq!(canonical("chromium"), "chromium");
    }
    #[test]
    fn shortcut_identity_uses_machine_and_library_not_display_names() {
        let path = Path::new("/qa/one");
        let initial = key_for_root(path, "machine-a", "firefox");
        assert_eq!(initial.len(), 32);
        assert_eq!(initial, key_for_root(path, "machine-a", "firefox"));
        assert_ne!(initial, key_for_root(path, "machine-b", "firefox"));
        assert_ne!(initial, key_for_root(path, "machine-a", "dolphin"));
        assert_ne!(initial, key_for_root(Path::new("/qa/two"), "machine-a", "firefox"));
        assert!(lookup("../../elsewhere").is_none());
    }
    #[test]
    fn labels_cannot_escape_folder_or_inject_plist() {
        assert_eq!(safe_label(" ../Demo:\n\\doc/ "), "Demodoc");
        assert_eq!(safe_label("..."), "");
        assert_eq!(safe_label("דפדפן — אישי"), "דפדפן — אישי");
        assert_eq!(xml("A&B<>"), "A&amp;B&lt;&gt;");
        assert!(safe_label(&"😀".repeat(90)).len() <= 232);
    }
    #[test]
    fn desktop_class_resolves_and_a_window_title_is_never_a_command() {
        let vm = "test-catalog-only";
        catalog(
            vm,
            "My Editor\t/bin/editor %U\torg.example.Editor.desktop\teditor-icon\tEditorWayland\n",
        );
        let app = resolve(vm, "EditorWayland", "Untitled");
        assert_eq!(app.id, "org.example.editor");
        assert_eq!(app.command, "/bin/editor");
        assert_eq!(app.icon, "editor-icon");
        assert!(resolve(vm, "", "a title").command.is_empty());
        assert!(resolve(vm, "mystery", "some other title").command.is_empty());
    }
}
