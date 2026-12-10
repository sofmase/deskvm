//! Prebuilt Debian image and the programs offered by Quick Launch.

use std::path::PathBuf;

pub(crate) const IMAGE: &str = "deskvm-debian13-arm64.qcow2";
/// Where the image is published; Quick Launch downloads it the first time it is needed.
pub(crate) const IMAGE_URL: &str = "https://github.com/sofmase/deskvm/releases/download/debian-template-1/deskvm-debian13-arm64.qcow2";
pub(crate) const IMAGE_SHA256: &str = "cc9ef3316af8e6c2e7b24366338a0be1d1c26a00850a63b0a908dbd13c9f4fb3";
const IMAGE_SIZE: u64 = 1_248_722_944;
pub(crate) const QUICK_RESOURCES: (usize, u64, u64) = (2, 3, 12);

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
    if let Ok(p) = image() {
        return Ok(p);
    }
    let cache = crate::vms_root().join(".cache");
    // The library and CLI can both be creating a VM. Only one may write the partial download.
    progress("preparing the Debian download");
    let _lock = crate::template_disk::lock_cache(&cache.join("debian-template-download"))
        .map_err(|e| format!("Could not lock the Debian template cache: {e}"))?;
    if let Ok(p) = image() {
        return Ok(p);
    }
    let img = cache.join(IMAGE);
    let part = cache.join(format!("{IMAGE}.part"));
    let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or_default();
    if size > IMAGE_SIZE {
        std::fs::remove_file(&part).map_err(|e| format!("Could not clear the invalid Debian download: {e}"))?;
    }
    if size != IMAGE_SIZE {
        download(&part, &progress)?;
    }
    progress("checking the Debian image");
    let out = std::process::Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&part)
        .output().map_err(|e| format!("Could not verify the Debian download: {e}"))?;
    if !out.status.success() {
        return Err(format!("Could not verify the Debian download: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if String::from_utf8_lossy(&out.stdout).split_whitespace().next() != Some(IMAGE_SHA256) {
        std::fs::remove_file(&part).map_err(|e| format!("Could not clear the invalid Debian download: {e}"))?;
        return Err("The downloaded Debian image failed verification. Try downloading it again.".into());
    }
    std::fs::rename(&part, &img).map_err(|e| format!("Could not save the verified Debian image: {e}"))?;
    Ok(img)
}

fn download(part: &std::path::Path, progress: impl Fn(&str)) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--retry", "3", "--connect-timeout", "20", "--speed-time", "45",
               "--speed-limit", "1", "-C", "-", "-o"])
        .arg(part)
        .arg(IMAGE_URL)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        let got = std::fs::metadata(part).map(|m| m.len()).unwrap_or_default();
        progress(&format!("downloading Debian: {}% of 1.25 GB", (got.min(IMAGE_SIZE) * 100 / IMAGE_SIZE).min(99)));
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
        return Err(format!("Could not download the Debian image (try again; it resumes): {}", err.trim()));
    }
    Ok(())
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
