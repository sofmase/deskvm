//! Prebuilt Debian image and the programs offered by Quick Launch.

use std::path::PathBuf;

pub(crate) const IMAGE: &str = "deskvm-debian13-arm64.qcow2";
pub(crate) const QUICK_RESOURCES: (usize, u64, u64) = (2, 3, 12);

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
