//! "Open deskvm at login": a LaunchAgent that opens deskvm.app when you log in. VMs marked
//! `autostart=1` start whenever deskvm opens.

use super::*;

const LABEL: &str = "io.github.sofmase.deskvm";

fn plist_path() -> PathBuf {
    home().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

pub(crate) fn enabled() -> bool {
    plist_path().exists()
}

/// The deskvm.app to open: the bundle we run from, else an installed one.
fn app_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    if let Some(app) = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")) {
        return Some(app.to_path_buf());
    }
    [PathBuf::from("/Applications/deskvm.app"), home().join("Applications/deskvm.app")]
        .into_iter()
        .find(|p| p.is_dir())
}

pub(crate) fn set(on: bool) -> Result<(), String> {
    let path = plist_path();
    if !on {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let app = app_path().ok_or("deskvm.app is not installed: run ./install.sh first")?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>/usr/bin/open</string><string>-a</string><string>{}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
        app.display()
    );
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, plist).map_err(|e| e.to_string())
}

/// VMs to start when deskvm opens.
pub(crate) fn autostart_vms() -> Vec<String> {
    list_vms().into_iter().filter(|n| Config::load(n).map(|c| c.autostart).unwrap_or(false)).collect()
}

pub(crate) fn set_autostart(name: &str, on: bool) -> Result<(), String> {
    let mut cfg = Config::load(name)?;
    cfg.autostart = on;
    cfg.save().map_err(|e| e.to_string())
}
