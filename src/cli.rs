//! Install the command from a drag-to-Applications copy of DeskVM.

use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::mem::MaybeUninit;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const PATH_SETUP: &str = r#"
# DeskVM command-line tools
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) export PATH="${PATH:+$PATH:}$HOME/.local/bin" ;;
esac
"#;

pub(crate) fn executable() -> io::Result<PathBuf> {
    std::env::current_exe()?.canonicalize()
}

/// Locate a companion to this executable in the app bundle or a Cargo build.
pub(crate) fn resource(relative: &str) -> Option<PathBuf> {
    let executable = executable().ok()?;
    let bin = executable.parent()?;
    if bin.ends_with("Contents/MacOS") {
        return bin.join("../Resources").join(relative).canonicalize().ok();
    }
    let bundled = bin.join("deskvm.app/Contents/Resources").join(relative);
    bundled.canonicalize().ok().or_else(|| {
        let target = bin.parent()?;
        if !target.ends_with("target") { return None; }
        target.parent()?.join(relative).canonicalize().ok()
    })
}

fn read_only_volume(path: &Path) -> io::Result<bool> {
    let path = CString::new(path.as_os_str().as_encoded_bytes())?;
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let flags = unsafe { info.assume_init() }.f_flags;
    Ok(flags & libc::MNT_RDONLY as u32 != 0)
}

pub(crate) fn install() -> Result<String, String> {
    let executable = executable().map_err(|e| e.to_string())?;
    if read_only_volume(&executable).map_err(|e| e.to_string())? || executable.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Err("Move deskvm.app to Applications and reopen it before installing the command.".into());
    }

    let home = crate::home();
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let link = bin.join("deskvm");
    match symlink(&executable, &link) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists && link.is_symlink() && link.canonicalize().is_ok_and(|p| p == executable) => {}
        Err(e) => return Err(format!("{}: {e}", link.display())),
    }

    let success = "Open a new Terminal window and run deskvm list. To add DeskVM to an agent harness, run deskvm skill install --global.";
    if std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|p| p == bin)) {
        return Ok(success.into());
    }

    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let profile = match Path::new(&shell).file_name().and_then(|n| n.to_str()) {
        Some("zsh") => std::env::var_os("ZDOTDIR").filter(|v| !v.is_empty()).map_or(home, PathBuf::from).join(".zshenv"),
        Some("bash") => [".bash_profile", ".bash_login", ".profile"].into_iter()
            .map(|name| home.join(name)).find(|path| path.exists()).unwrap_or_else(|| home.join(".profile")),
        _ => return Ok(format!("Installed at {}. Add {} to your shell's PATH.", link.display(), bin.display())),
    };
    let body = match fs::read_to_string(&profile) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", profile.display())),
    };
    if !body.contains(PATH_SETUP) {
        OpenOptions::new().create(true).append(true).open(&profile)
            .and_then(|mut file| file.write_all(PATH_SETUP.as_bytes()))
            .map_err(|e| format!("{}: {e}", profile.display()))?;
    }
    Ok(success.into())
}
