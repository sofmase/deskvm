//! Prebuilt Debian image and the programs offered by Quick Launch.

use std::path::PathBuf;
use std::time::Duration;
mod offline;
pub(crate) use offline::{import_image, image_command};

const QUICK_INSTALLER: &str = include_str!("../guest/debian-desktop/install-quick-app.sh");
const CHROME_LAUNCHER: &str = include_str!("../guest/debian-desktop/deskvm-chrome.sh");
pub(crate) const CHROME_KEYRING_FILE: &str = "guest/chrome-keyring";

struct Template {
    file: &'static str,
    url: &'static str,
    sha256: &'static str,
    bytes: u64,
}

// Intel: a locally built image (tools/build-debian-template.sh) that is not published, so it
// has no URL.
#[cfg(target_arch = "x86_64")]
const DESKTOP: Template = Template {
    file: "deskvm-debian13-desktop-v2-amd64.qcow2",
    url: "",
    sha256: "855a0f8f42ebe3aead367a72ba9d02e0abe396468077c38ca4e63fe6910d6752",
    bytes: 929_824_768,
};
#[cfg(not(target_arch = "x86_64"))]
const DESKTOP: Template = Template {
    file: "deskvm-debian13-desktop-v2-arm64.qcow2",
    url: "https://github.com/sofmase/deskvm/releases/download/debian-template-4/deskvm-debian13-desktop-v2-arm64.qcow2",
    sha256: "2e2758ad55d98004c1afa05fd4fcd56676d689bbe1236f7277e9e0b6bcd7da0b",
    bytes: 895_942_656,
};
const COMMAND_LINE: Template = Template {
    file: "deskvm-debian13-base-arm64.qcow2",
    url: "https://github.com/sofmase/deskvm/releases/download/debian-template-2/deskvm-debian13-base-arm64.qcow2",
    sha256: "823aa6046c15fb257d7ce962a7a720643f5d4165ce720f2c77aec8f74560284f",
    bytes: 408_223_744,
};
// The base and standalone KWin session are lighter than the optional full Plasma desktop.
pub(crate) const QUICK_RESOURCES: (usize, u64, u64) = (4, 4, 12);

/// greetd for DeskVM's Debian VMs: autologin into the session loop at boot; the stock text
/// greeter stays the default session (greetd runs `default_session` as its greeter, so it
/// cannot be the desktop session itself: that made greetd fail six times and give up).
pub(crate) fn greetd_config(user: &str) -> String {
    format!("[terminal]\nvt = 7\n[default_session]\ncommand = \"/usr/sbin/agreety --cmd {SESSION_LOOP_PATH}\"\nuser = \"_greetd\"\n[initial_session]\ncommand = \"{SESSION_LOOP_PATH}\"\nuser = \"{user}\"\n")
}

/// Plasma takes logind's power-key inhibitor and then ignores the key, so DeskVM's Shut Down and
/// Restart (the VM's power button) did nothing on Debian once Plasma was installed. With this
/// logind takes the key regardless (same as the Ubuntu and Fedora cloud-init file).
pub(crate) const POWER_KEY_CONF: &str = "# deskvm: Shut down / Restart in deskvm (the VM power button) powers off.\n[Login]\nHandlePowerKey=poweroff\nPowerKeyIgnoreInhibited=yes\n";

pub(crate) const SESSION_LOOP_PATH: &str = "/usr/local/bin/deskvm-session-loop";

/// The desktop login is a graphical session for logind (pam_systemd falls back to the process
/// environment for XDG_SESSION_TYPE; greetd has no setting for it). Without it logind can elect
/// deskvm's own long-lived SSH login as the user's display session; KWin then may not activate
/// its session (polkit) and finds no usable DRM device after greetd starts the desktop again.
pub(crate) const GREETD_SESSION_TYPE_PATH: &str = "/etc/systemd/system/greetd.service.d/deskvm-session-type.conf";
pub(crate) const GREETD_SESSION_TYPE: &str = "[Service]\nEnvironment=XDG_SESSION_TYPE=wayland\n";

/// Keeps the desktop session up: Apps mode and Quick Launch live in it, so a logout or a crash
/// starts it again inside the same login. Shutting down from the desktop still powers off.
/// With deskvm's own virtio-gpu (`gpu=virgl`, VIRTIO_GPU_F_VIRGL is feature bit 0) KWin draws
/// on that card, i.e. on the Mac GPU, instead of VZ's 2D display; the cursor is drawn into the
/// frames because the device has no cursor plane yet.
pub(crate) const SESSION_LOOP: &str = r#"#!/bin/sh
for d in /sys/bus/virtio/devices/virtio*; do
    [ "$(cat "$d/device" 2>/dev/null)" = 0x0010 ] || continue
    [ "$(cut -c1 "$d/features" 2>/dev/null)" = 1 ] || continue
    pci=$(basename "$(readlink -f "$d/..")")
    card=$(ls "/sys/bus/pci/devices/$pci/drm" 2>/dev/null | grep -m1 '^card')
    [ -n "$card" ] || continue
    export KWIN_DRM_DEVICES=/dev/dri/$card KWIN_FORCE_SW_CURSOR=1
    systemctl --user import-environment KWIN_DRM_DEVICES KWIN_FORCE_SW_CURSOR 2>/dev/null
    break
done
fails=0
while :; do
    started=$(date +%s)
    /usr/local/bin/deskvm-session
    if [ $(( $(date +%s) - started )) -lt 15 ]; then fails=$((fails + 1)); else fails=0; fi
    if [ "$fails" -ge 5 ]; then sleep 30; else sleep 2; fi
done
"#;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Plasma {
    #[default]
    Available,
    Installing,
    Restart,
    Running,
    Failed,
}

pub(crate) const PLASMA_STATS: &str = r#"
if grep -qx 'debian-13-base' /etc/deskvm-template 2>/dev/null; then echo debian_base=1; fi
if [ -f /etc/deskvm-craterline-runtime ]; then echo craterline_runtime=1; fi
export XDG_RUNTIME_DIR="/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
if locker=$(busctl --user --timeout=1 call org.freedesktop.DBus /org/freedesktop/DBus \
    org.freedesktop.DBus GetNameOwner s org.freedesktop.ScreenSaver 2>/dev/null); then
    echo "locker_owner=$locker"
    if [ "$(busctl --user --timeout=1 call org.freedesktop.ScreenSaver /org/freedesktop/ScreenSaver \
        org.freedesktop.ScreenSaver GetActive 2>/dev/null)" = 'b true' ]; then
        echo screen_locked=1
    fi
fi
if pgrep -x -u "$(id -u)" plasmashell >/dev/null; then
    echo plasma=running
elif [ -f /var/lib/deskvm/plasma-installed ]; then
    echo plasma=restart
elif systemctl is-active --quiet deskvm-plasma-install.service; then
    echo plasma=installing
elif [ -f /var/lib/deskvm/plasma-attempted ]; then
    echo plasma=failed
fi
"#;

pub(crate) fn install_plasma(cfg: &crate::Config) -> Result<String, String> {
    if cfg.distro != "debian" {
        return Err("KDE Plasma is available for DeskVM's Debian 13 VMs.".into());
    }
    let installer = include_str!("../guest/debian-desktop/install-plasma.sh");
    crate::ops::ssh_run(
        cfg,
        &format!(r#"set -e
test -f /etc/deskvm-template || {{ echo 'This Debian VM does not use the DeskVM template.' >&2; exit 1; }}
if [ -f /var/lib/deskvm/plasma-installed ]; then
    echo 'KDE Plasma is installed.'
    exit 0
fi
if ! systemctl is-active --quiet deskvm-plasma-install.service; then
    sudo -n install -m 755 /dev/stdin /usr/local/sbin/deskvm-install-quick-app <<'DESKVM_QUICK_INSTALLER'
{QUICK_INSTALLER}
DESKVM_QUICK_INSTALLER
    sudo -n install -m 755 /dev/stdin /usr/local/sbin/deskvm-install-plasma <<'DESKVM_INSTALL_PLASMA'
{installer}
DESKVM_INSTALL_PLASMA
    sudo -n systemd-run --quiet --unit=deskvm-plasma-install --collect --property=Type=exec \
        /usr/local/sbin/deskvm-install-plasma "$(id -un)" || systemctl is-active --quiet deskvm-plasma-install.service
fi
echo 'Installing KDE Plasma in the background.'
"#),
        Duration::from_secs(15),
    )
}

/// Install only what the selected graphical app needs. Runs on a worker, never on AppKit.
/// The Apps mode agent of this build goes in first, before the installer starts the session.
pub(crate) fn prepare_app(cfg: &crate::Config, app: App) -> Result<(), String> {
    let agent = crate::ops::debian_agent_install(false).unwrap_or_default();
    crate::ops::ssh_run(cfg, &prepare_script(app.id(), &agent), Duration::from_secs(1800))?;
    match app {
        App::Chrome => prepare_chrome(cfg),
        App::Craterline => crate::ops::install_craterline(cfg),
        _ => Ok(()),
    }
}

fn prepare_script(app: &str, agent: &str) -> String {
    format!(r#"set -e
sudo -n cloud-init status --wait >/dev/null 2>&1 || true
sh -s <<'DESKVM_AGENT' || echo "Apps mode agent not updated" >&2
{agent}
DESKVM_AGENT
sudo -n sh -s -- {} "$(id -un)" <<'DESKVM_QUICK_INSTALLER'
{QUICK_INSTALLER}
DESKVM_QUICK_INSTALLER
# An older image can start KWin before Qt Wayland is installed. Fit the live display
# as soon as the package is available, using the environment of the graphical session.
if systemctl --user is-active --quiet deskvm-coherence.service; then
    systemd-run --user --quiet --wait --pipe -p RuntimeMaxSec=5s /bin/sh -s -- --once <<'DESKVM_DISPLAY' || true
{display}DESKVM_DISPLAY
fi
"#, app, display = crate::DISPLAY_SCRIPT)
}

fn prepare_chrome(cfg: &crate::Config) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let path = cfg.dir.join(CHROME_KEYRING_FILE);
    {
        let _lock = crate::template_disk::lock_cache(&cfg.dir.join(".chrome-keyring"))
            .map_err(|e| format!("Could not lock the Chrome keyring key: {e}"))?;
        if !path.try_exists().map_err(|e| e.to_string())? {
            // This key stays outside the guest disk, on DeskVM's read-only settings share.
            crate::ops::ssh_run(cfg, r#"
if [ -e "$HOME/.local/share/deskvm/chrome/keyrings/login.keyring" ]; then
    echo "The encrypted Chrome keyring already exists. Restore its DeskVM key from a VM backup." >&2
    exit 1
fi
"#, Duration::from_secs(10))?;
            let mut random = [0; 32];
            getrandom::fill(&mut random).map_err(|e| e.to_string())?;
            let password: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            let temporary = path.with_extension("part");
            let mut file = std::fs::OpenOptions::new()
                .write(true).create(true).truncate(true).mode(0o600).open(&temporary)
                .map_err(|e| format!("Could not create the Chrome keyring key: {e}"))?;
            if let Err(error) = file.write_all(password.as_bytes()).and_then(|()| file.sync_all())
                .and_then(|()| std::fs::rename(&temporary, &path)) {
                let _ = std::fs::remove_file(&temporary);
                return Err(format!("Could not save the Chrome keyring key: {error}"));
            }
        }
    }
    let script = format!(r#"set -e
if ! cmp -s /usr/local/bin/deskvm-chrome - <<'DESKVM_CHROME'
{CHROME_LAUNCHER}DESKVM_CHROME
then
    sudo -n install -m 755 /dev/stdin /usr/local/bin/deskvm-chrome <<'DESKVM_CHROME'
{CHROME_LAUNCHER}DESKVM_CHROME
fi
/usr/local/bin/deskvm-chrome --prepare
"#);
    crate::ops::ssh_run(cfg, &script, Duration::from_secs(25))?;
    Ok(())
}

pub(crate) fn image() -> Result<PathBuf, String> {
    let cached = crate::vms_root().join(".cache").join(DESKTOP.file);
    if cached.is_file() {
        return Ok(cached);
    }
    Err(format!("The Debian image is not downloaded yet ({}).", cached.display()))
}

pub(crate) fn have_image() -> bool {
    image().is_ok()
}

/// The image, downloaded into ~/vms/.cache if it is not there yet. `progress` gets a line like
/// "downloading Debian: 37% of 408 MB" about once a second. A cut download resumes.
pub(crate) fn fetch_image(progress: impl Fn(&str)) -> Result<PathBuf, String> {
    fetch(&DESKTOP, progress)
}

pub(crate) fn desktop_image_sha256()->&'static str { DESKTOP.sha256 }

pub(crate) fn command_image_sha256()->&'static str { COMMAND_LINE.sha256 }

pub(crate) fn fetch_command_image(progress: impl Fn(&str)) -> Result<PathBuf, String> {
    fetch(&COMMAND_LINE, progress)
}

fn fetch(template: &Template, progress: impl Fn(&str)) -> Result<PathBuf, String> {
    let cache = crate::vms_root().join(".cache");
    let img = cache.join(template.file);
    if img.is_file() {
        return Ok(img);
    }
    if template.url.is_empty() {
        return Err(format!("This Debian image is not published. Build it with tools/build-debian-template.sh and save it as {}.", img.display()));
    }
    // The library and CLI can both be creating a VM. Only one may write the partial download.
    progress("preparing the Debian download");
    let _lock = crate::template_disk::lock_cache(&cache.join("debian-template-download"))
        .map_err(|e| format!("Could not lock the Debian template cache: {e}"))?;
    if img.is_file() {
        return Ok(img);
    }
    let part = cache.join(format!("{}.part", template.file));
    let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or_default();
    if size > template.bytes {
        std::fs::remove_file(&part).map_err(|e| format!("Could not clear the invalid Debian download: {e}"))?;
    }
    if size != template.bytes {
        download(&part, template, &progress)?;
    }
    progress("checking the Debian image");
    let out = std::process::Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&part)
        .output().map_err(|e| format!("Could not verify the Debian download: {e}"))?;
    if !out.status.success() {
        return Err(format!("Could not verify the Debian download: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if String::from_utf8_lossy(&out.stdout).split_whitespace().next() != Some(template.sha256) {
        std::fs::remove_file(&part).map_err(|e| format!("Could not clear the invalid Debian download: {e}"))?;
        return Err("The downloaded Debian image failed verification. Try downloading it again.".into());
    }
    std::fs::rename(&part, &img).map_err(|e| format!("Could not save the verified Debian image: {e}"))?;
    Ok(img)
}

fn download(part: &std::path::Path, template: &Template, progress: impl Fn(&str)) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--retry", "3", "--connect-timeout", "20", "--speed-time", "45",
               "--speed-limit", "1", "-C", "-", "-o"])
        .arg(part)
        .arg(template.url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        let got = std::fs::metadata(part).map(|m| m.len()).unwrap_or_default();
        let percent = (got.min(template.bytes) * 100 / template.bytes).min(99);
        let megabytes = (template.bytes + 500_000) / 1_000_000;
        progress(&format!("downloading Debian: {percent}% of {megabytes} MB"));
        std::thread::sleep(std::time::Duration::from_millis(700));
    };
    if !status.success() {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        if matches!(status.code(), Some(33 | 36)) {
            std::fs::remove_file(part).map_err(|e| format!("Could not reset the Debian download: {e}"))?;
            return Err("The server could not resume the Debian download. Try again to start a fresh download.".into());
        }
        if matches!(status.code(), Some(22 | 56)) && ["401", "403", "404"].iter().any(|s| err.contains(s)) {
            return Err(format!("Debian download unavailable. Get {} from the authorized GitHub release and use VMs → Install Debian Image… or deskvm debian-image import FILE. See deskvm debian-image list for links.", template.file));
        }
        return Err(format!("Could not download the Debian image (try again; it resumes): {}", err.trim()));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum App {
    Firefox,
    Chrome,
    Terminal,
    Dolphin,
    Craterline,
    Desktop,
}

impl App {
    pub(crate) const SHORTCUTS: [(Self, &'static str); 5] = [
        (Self::Firefox, "globe"),
        (Self::Chrome, "globe"),
        (Self::Terminal, "terminal"),
        (Self::Dolphin, "folder"),
        (Self::Craterline, "gamecontroller"),
    ];

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::SHORTCUTS.into_iter().map(|(app, _)| app).find(|app| app.id() == name)
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Firefox => "firefox",
            Self::Chrome => "chrome",
            Self::Terminal => "terminal",
            Self::Dolphin => "dolphin",
            Self::Craterline => "craterline",
            Self::Desktop => "desktop",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Google Chrome",
            Self::Terminal => "Terminal",
            Self::Dolphin => "Dolphin",
            Self::Craterline => "Craterline",
            Self::Desktop => "Debian desktop",
        }
    }

    pub(crate) fn command(self) -> Option<&'static str> {
        match self {
            Self::Firefox => Some("firefox-esr --new-window about:blank"),
            Self::Chrome => Some("/usr/local/bin/deskvm-chrome"),
            Self::Dolphin => Some("dolphin"),
            Self::Craterline => Some("craterline"),
            Self::Desktop | Self::Terminal => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prepare_script_parses_with_the_agent() {
        let agent = crate::ops::debian_agent_script("QUJD", "REVG", false);
        let s = super::prepare_script("chrome", &agent);
        assert!(s.find("DESKVM_AGENT_KEEP_RUNNING=1").unwrap() < s.find("DESKVM_QUICK_INSTALLER").unwrap());
        for script in [s, super::prepare_script("chrome", "")] {
            let out = std::process::Command::new("bash").args(["-n", "-c", &script]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
