//! Prebuilt Debian image and the programs offered by Quick Launch.

use std::path::PathBuf;

pub(crate) const IMAGE: &str = "deskvm-debian13-arm64.qcow2";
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
    let exe = std::env::current_exe().and_then(|path| path.canonicalize());
    if let Some(contents) = exe.as_ref().ok().and_then(|path| path.parent()?.parent()) {
        let bundled = contents.join("Resources").join(IMAGE);
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    Err(format!("Install the Debian template at {} or use a DeskVM build that bundles it.", cached.display()))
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
