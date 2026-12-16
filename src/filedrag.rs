//! File drag between the Mac and a VM: copying files over the VM's management SSH channel and
//! file URIs. Debian VMs get a helper that can drag from the agent bundled with DeskVM (OPS-07).
//!
//! The windows' side (drop targets, the drag out of a window) is in apps.rs and main.rs; the
//! guest side is guest/deskvm-coherence/src/wl/dnd.rs. docs/INTEGRATION-POLICY.md describes it.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Config;

/// `path` as a file URI (RFC 8089): every byte but unreserved characters and `/` escaped.
pub(crate) fn file_uri(path: &str) -> String {
    let mut s = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// The absolute paths in a text/uri-list (RFC 2483): file URIs only, comments skipped.
pub(crate) fn parse_uri_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
        let Some(rest) = line.strip_prefix("file://") else { continue };
        // file:///path or file://host/path: the path starts at the first slash.
        let Some(slash) = rest.find('/') else { continue };
        let host = &rest[..slash];
        if !host.is_empty() && host != "localhost" && !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
            continue;
        }
        let Some(path) = unescape(&rest[slash..]) else { continue };
        if path.starts_with('/') && !path.contains('\0') && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |c: u8| (c as char).to_digit(16);
            let (h, l) = (hex(*b.get(i + 1)?)?, hex(*b.get(i + 2)?)?);
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file name a guest path gets on the Mac; None if it has no usable last component.
pub(crate) fn mac_name(guest_path: &str) -> Option<String> {
    let name = guest_path.trim_end_matches('/').rsplit('/').next()?;
    (!name.is_empty() && name != "." && name != ".." && name.len() <= 255 && !name.contains('\0')).then(|| name.to_string())
}

/// One shell word.
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn stamp() -> String {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Copy Mac files and folders into a new folder `~/Downloads/DeskVM/<time>` in the guest.
/// Returns the guest folder and a text/uri-list of the copies.
pub(crate) fn copy_into_guest(cfg: &Config, files: &[PathBuf]) -> Result<(String, String), String> {
    let mut names = BTreeSet::new();
    let mut tar = Command::new("tar");
    // No AppleDouble files, extended attributes or ACLs: plain files and folders.
    tar.env("COPYFILE_DISABLE", "1").args(["-cf", "-", "--no-mac-metadata", "--no-xattrs", "--no-acls", "--no-fflags"]);
    for f in files {
        let (Some(parent), Some(name)) = (f.parent(), f.file_name().and_then(|n| n.to_str())) else {
            return Err(format!("cannot copy {}", f.display()));
        };
        if !names.insert(name.to_string()) {
            return Err(format!("two of the files are named {name}"));
        }
        // "./name": a name that starts with "-" is not taken for an option.
        tar.arg("-C").arg(parent).arg(format!("./{name}"));
    }
    if names.is_empty() {
        return Err("no files".into());
    }
    let script = format!(
        r#"set -e
d="$HOME/Downloads/DeskVM/{s}"; n=1
while [ -e "$d" ]; do n=$((n+1)); d="$HOME/Downloads/DeskVM/{s}-$n"; done
mkdir -p "$d"
tar -xf - -C "$d" --no-same-owner --warning=no-unknown-keyword
printf '%s\n' "$d""#,
        s = stamp()
    );
    let mut tar = tar.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("tar: {e}"))?;
    let pipe = tar.stdout.take().ok_or("tar: no output")?;
    // Read tar's complaints while it runs: a full stderr pipe would stall the copy.
    let tar_err = drain(tar.stderr.take());
    let ssh = Command::new("ssh")
        .args(crate::ops::ssh_args(cfg))
        .arg(script)
        .stdin(Stdio::from(pipe))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let out = ssh.wait_with_output().map_err(|e| e.to_string())?;
    let tar_status = tar.wait().map_err(|e| e.to_string())?;
    if !tar_status.success() {
        return Err(format!("tar: {}", tar_err.join().unwrap_or_default().trim()));
    }
    if !out.status.success() {
        return Err(format!("copy into the VM: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let dir = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or("").to_string();
    if !dir.starts_with('/') {
        return Err("copy into the VM: no folder".into());
    }
    let uris: String = names.iter().map(|n| format!("{}\r\n", file_uri(&format!("{dir}/{n}")))).collect();
    Ok((dir, uris))
}

/// Copy a guest file or folder to `dest` on the Mac (which must not exist yet). The guest names
/// the path; it cannot choose where the copy goes: a folder comes as a tar that bsdtar extracts
/// with its safe defaults (no absolute paths, no "..", no writes through symlinks).
pub(crate) fn copy_from_guest(cfg: &Config, guest_path: &str, dest: &Path) -> Result<(), String> {
    let script = format!(
        r#"p={q}
if [ -d "$p" ]; then printf D; exec tar -C "$p" -cf - .
elif [ -f "$p" ]; then printf F; exec cat -- "$p"
else echo "no such file: $p" >&2; exit 3; fi"#,
        q = shell_quote(guest_path)
    );
    let mut ssh = Command::new("ssh")
        .args(crate::ops::ssh_args(cfg))
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let mut out = ssh.stdout.take().ok_or("ssh: no output")?;
    let ssh_err = drain(ssh.stderr.take());
    let mut kind = [0u8; 1];
    let result = if out.read_exact(&mut kind).is_err() {
        Err("the VM sent nothing".to_string())
    } else if kind[0] == b'F' {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .and_then(|mut f| {
                std::io::copy(&mut out, &mut f)?;
                f.flush()
            })
            .map_err(|e| e.to_string())
    } else if kind[0] == b'D' {
        std::fs::create_dir(dest).map_err(|e| e.to_string()).and_then(|()| {
            let st = Command::new("tar")
                .arg("-xf")
                .arg("-")
                .arg("-C")
                .arg(dest)
                .stdin(Stdio::from(out))
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| e.to_string())?;
            if st.status.success() { Ok(()) } else { Err(format!("tar: {}", String::from_utf8_lossy(&st.stderr).trim())) }
        })
    } else {
        Err("the VM sent something unexpected".to_string())
    };
    let status = ssh.wait().map_err(|e| e.to_string())?;
    let why = ssh_err.join().unwrap_or_default().trim().to_string();
    match result {
        Err(e) => Err(if why.is_empty() { e } else { why }),
        Ok(()) if !status.success() => Err(format!("copy from the VM: exit {status}")),
        Ok(()) => Ok(()),
    }
}

/// Read a child's stderr to the end on a thread of its own.
fn drain(pipe: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_string(&mut text);
        }
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_round_trip_through_a_uri_list() {
        let paths = ["/home/u/Downloads/DeskVM/1/a b.txt", "/home/u/שלום/%x#?;'\".pdf", "/tmp/-dash"];
        let list: String = paths.iter().map(|p| format!("{}\r\n", file_uri(p))).collect();
        assert!(!list.contains(' ') && !list.contains('#') && !list.contains('?'));
        assert_eq!(parse_uri_list(&list), paths);
    }

    #[test]
    fn a_uri_list_keeps_only_local_absolute_file_paths() {
        let text = "# comment\r\nhttps://example.com/a\r\nfile:///ok\r\nfile://localhost/also%20ok\r\nfile://host.lan/x\r\n\
                    file://bad host/y\r\nfile:///nul%00byte\r\nfile:///bad%zz\r\nfile:///ok\r\nfile://nopath\r\n";
        assert_eq!(parse_uri_list(text), ["/ok", "/also ok", "/x"]);
    }

    #[test]
    fn a_mac_name_is_one_safe_path_component() {
        assert_eq!(mac_name("/home/u/report.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(mac_name("/home/u/folder/").as_deref(), Some("folder"));
        for bad in ["/", "", "/home/..", "/home/.", &format!("/{}", "x".repeat(256))] {
            assert_eq!(mac_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn shell_quoting_survives_quotes() {
        let out = Command::new("sh").arg("-c").arg(format!("printf %s {}", shell_quote("it's $HOME `x` \"y\""))).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "it's $HOME `x` \"y\"");
    }
}
