//! Prebuilt Debian image and the programs offered by Quick Launch.

use std::path::PathBuf;

pub(crate) const IMAGE: &str = "deskvm-debian13-arm64.qcow2";
/// Where the image is published; Quick Launch downloads it the first time it is needed.
pub(crate) const IMAGE_URL: &str = "https://github.com/sofmase/deskvm/releases/download/debian-template-1/deskvm-debian13-arm64.qcow2";
pub(crate) const IMAGE_SHA256: &str = "cc9ef3316af8e6c2e7b24366338a0be1d1c26a00850a63b0a908dbd13c9f4fb3";
pub(crate) const QUICK_RESOURCES: (usize, u64, u64) = (4, 6, 12);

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

/// Keeps the desktop session up: Apps mode and Quick Launch live in it, so a logout or a crash
/// starts it again inside the same login. Shutting down from the desktop still powers off.
pub(crate) const SESSION_LOOP: &str = r#"#!/bin/sh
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
    sudo -n install -m 755 /dev/stdin /usr/local/sbin/deskvm-install-plasma <<'DESKVM_INSTALL_PLASMA'
{installer}
DESKVM_INSTALL_PLASMA
    sudo -n systemd-run --quiet --unit=deskvm-plasma-install --collect --property=Type=exec \
        /usr/local/sbin/deskvm-install-plasma || systemctl is-active --quiet deskvm-plasma-install.service
fi
echo 'Installing KDE Plasma in the background.'
"#),
        std::time::Duration::from_secs(15),
    )
}

pub(crate) fn image() -> Result<PathBuf, String> {
    let cached = crate::vms_root().join(".cache").join(IMAGE);
    if cached.is_file() {
        return Ok(cached);
    }
    Err(format!("The Debian image is not downloaded yet ({}).", cached.display()))
}

pub(crate) fn have_image() -> bool {
    image().is_ok()
}

/// The image, downloaded into ~/vms/.cache if it is not there yet. `progress` gets a line like
/// "downloading Debian: 37% of 1.2 GB" about once a second. A cut download resumes.
pub(crate) fn fetch_image(progress: impl Fn(&str)) -> Result<PathBuf, String> {
    use std::process::{Command, Stdio};
    if let Ok(p) = image() {
        return Ok(p);
    }
    let cache = crate::vms_root().join(".cache");
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let img = cache.join(IMAGE);
    let part = cache.join(format!("{IMAGE}.part"));
    progress("downloading Debian (connecting)");
    // The size, for the percentage (redirects: the last Content-Length is the file's).
    let head = Command::new("curl").args(["-sIL", "--connect-timeout", "20", IMAGE_URL]).output().ok();
    let total: u64 = head
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse().ok()))
        .last()
        .unwrap_or(0);
    let mut child = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "--connect-timeout", "20", "-C", "-", "-o"])
        .arg(&part)
        .arg(IMAGE_URL)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9);
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if total > 0 {
            progress(&format!("downloading Debian: {}% of {}", (got * 100 / total).min(99), gb(total)));
        } else {
            progress(&format!("downloading Debian: {}", gb(got)));
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    };
    if !status.success() {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use std::io::Read;
            let _ = e.read_to_string(&mut err);
        }
        return Err(format!("Could not download the Debian image (try again; it resumes): {}", err.trim()));
    }
    progress("checking the Debian image");
    let out = Command::new("shasum").args(["-a", "256"]).arg(&part).output().map_err(|e| e.to_string())?;
    let sum = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or("").to_string();
    if sum != IMAGE_SHA256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The downloaded Debian image is damaged (checksum {sum}); try again."));
    }
    std::fs::rename(&part, &img).map_err(|e| e.to_string())?;
    Ok(img)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum App {
    Firefox,
    Terminal,
    Craterline,
}

impl App {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "firefox" => Some(Self::Firefox),
            "terminal" => Some(Self::Terminal),
            "craterline" => Some(Self::Craterline),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Terminal => "Terminal",
            Self::Craterline => "Craterline",
        }
    }

    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Firefox => "firefox-esr --new-window about:blank",
            Self::Terminal => "konsole --separate",
            Self::Craterline => "craterline",
        }
    }
}
