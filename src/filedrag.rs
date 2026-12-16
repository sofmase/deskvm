//! File drag between the Mac and a VM: copying files over the VM's management SSH channel and
//! file URIs. Debian VMs get a helper that can drag from the agent bundled with DeskVM (OPS-07).
//!
//! The windows' side (drop targets, the drag out of a window) is in apps.rs and main.rs; the
//! guest side is guest/deskvm-coherence/src/wl/dnd.rs. docs/INTEGRATION-POLICY.md describes it.

use std::collections::{BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// The most files one drag carries.
pub(crate) const MAX_FILES: usize = 256;
/// A copy out of the VM stops after this long without data.
const STALL: Duration = Duration::from_secs(60);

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

/// The absolute paths in a text/uri-list (RFC 2483): file URIs only, comments skipped, at most
/// MAX_FILES of them.
pub(crate) fn parse_uri_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        if out.len() >= MAX_FILES {
            break;
        }
        let line = line.trim_end_matches('\r').trim();
        let Some(rest) = line.strip_prefix("file://") else { continue };
        // file:///path or file://host/path: the path starts at the first slash.
        let Some(slash) = rest.find('/') else { continue };
        let host = &rest[..slash];
        if !host.is_empty() && host != "localhost" && !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
            continue;
        }
        let Some(path) = unescape(&rest[slash..]) else { continue };
        if path.starts_with('/') && !path.contains('\0') && seen.insert(path.clone()) {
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
mkdir -p "$HOME/Downloads/DeskVM"
d="$HOME/Downloads/DeskVM/{s}"; n=1
until mkdir "$d" 2>/dev/null; do
  n=$((n+1)); [ "$n" -le 100 ] || {{ echo "no new folder in ~/Downloads/DeskVM" >&2; exit 1; }}
  d="$HOME/Downloads/DeskVM/{s}-$n"
done
trap 'rm -rf -- "$d"' EXIT
tar -xf - -C "$d" --no-same-owner --warning=no-unknown-keyword
trap - EXIT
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
/// the path; it cannot choose where the copy goes. A folder comes as a tar that the Mac's bsdtar
/// extracts with its safe defaults (no absolute paths, no "..", no writes through symlinks) and
/// without owners, permissions or metadata; then everything but plain files and folders is
/// removed from it. A copy that stops sending data for a minute is ended, and a failed copy
/// leaves nothing behind.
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
    let (moved, done) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let stalled = Arc::new(AtomicBool::new(false));
    {
        let (moved, done, stalled, pid) = (moved.clone(), done.clone(), stalled.clone(), ssh.id() as i32);
        std::thread::spawn(move || {
            let (mut last, mut since) = (u64::MAX, std::time::Instant::now());
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                let now = moved.load(Ordering::Relaxed);
                if now != last {
                    (last, since) = (now, std::time::Instant::now());
                } else if since.elapsed() >= STALL && !done.load(Ordering::Relaxed) {
                    stalled.store(true, Ordering::Relaxed);
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                    return;
                }
            }
        });
    }
    let mut kind = [0u8; 1];
    let mut created = false;
    let result = if out.read_exact(&mut kind).is_err() {
        Err("the VM sent nothing".to_string())
    } else if kind[0] == b'F' {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(dest) {
            Err(e) => Err(e.to_string()),
            Ok(mut f) => {
                created = true;
                pump(&mut out, &mut f, &moved).and_then(|()| f.flush()).map_err(|e| e.to_string())
            }
        }
    } else if kind[0] == b'D' {
        match std::fs::create_dir(dest) {
            Err(e) => Err(e.to_string()),
            Ok(()) => {
                created = true;
                extract(&mut out, dest, &moved).and_then(|()| keep_plain(dest).map_err(|e| e.to_string()))
            }
        }
    } else {
        Err("the VM sent something unexpected".to_string())
    };
    done.store(true, Ordering::Relaxed);
    if result.is_err() {
        // Stop the sender before waiting: it may still be writing into a pipe nobody reads.
        let _ = ssh.kill();
    }
    drop(out);
    let status = ssh.wait().map_err(|e| e.to_string());
    let why = ssh_err.join().unwrap_or_default().trim().to_string();
    let result = match (result, status) {
        (Err(e), _) => Err(if stalled.load(Ordering::Relaxed) {
            "the VM stopped sending data".to_string()
        } else if why.is_empty() {
            e
        } else {
            why
        }),
        (Ok(()), Err(e)) => Err(e),
        (Ok(()), Ok(st)) if !st.success() => Err(format!("copy from the VM: exit {st}")),
        (Ok(()), Ok(_)) => Ok(()),
    };
    if result.is_err() && created {
        let _ = if kind[0] == b'D' { std::fs::remove_dir_all(dest) } else { std::fs::remove_file(dest) };
    }
    result
}

/// Copy `from` into `to`, counting the bytes in `moved`.
fn pump(from: &mut impl Read, to: &mut impl Write, moved: &AtomicU64) -> std::io::Result<()> {
    let mut buf = vec![0u8; 256 << 10];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        moved.fetch_add(n as u64, Ordering::Relaxed);
    }
}

/// Extract a tar from the VM into `dest` with the Mac's own bsdtar.
fn extract(from: &mut impl Read, dest: &Path, moved: &AtomicU64) -> Result<(), String> {
    let mut tar = Command::new("/usr/bin/tar")
        .args(["-x", "-f", "-", "--no-same-owner", "--no-same-permissions", "--no-xattrs", "--no-acls", "--no-fflags", "--no-mac-metadata", "-C"])
        .arg(dest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar: {e}"))?;
    let tar_err = drain(tar.stderr.take());
    let mut stdin = tar.stdin.take().ok_or("tar: no input")?;
    let fed = pump(from, &mut stdin, moved);
    drop(stdin);
    if fed.is_err() {
        let _ = tar.kill();
    }
    let st = tar.wait().map_err(|e| e.to_string())?;
    let why = tar_err.join().unwrap_or_default();
    fed.map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err(format!("tar: {}", why.trim())) }
}

/// Remove everything under `dir` that is not a plain file or folder (links, pipes, sockets,
/// devices), and the set-id bits of what stays.
fn keep_plain(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let mode = meta.permissions().mode();
        if meta.is_dir() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode((mode & 0o755) | 0o700))?;
            keep_plain(&path)?;
        } else if meta.is_file() {
            if mode & 0o7000 != 0 {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))?;
            }
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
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

    /// One ustar entry: name, type ('0' file, '1' hard link, '2' symlink, '5' folder, '6' fifo).
    fn entry(name: &str, kind: u8, link: &str, mode: u32, data: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let octal = |h: &mut Vec<u8>, at: usize, len: usize, v: u64| {
            let s = format!("{v:0w$o}\0", w = len - 1);
            h[at..at + len].copy_from_slice(s.as_bytes());
        };
        octal(&mut h, 100, 8, mode as u64);
        octal(&mut h, 108, 8, 0);
        octal(&mut h, 116, 8, 0);
        octal(&mut h, 124, 12, data.len() as u64);
        octal(&mut h, 136, 12, 0);
        h[156] = kind;
        h[157..157 + link.len()].copy_from_slice(link.as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut out = h;
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
        out
    }

    #[test]
    fn a_folder_from_the_vm_stays_inside_its_destination_and_plain() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("deskvm-drag-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dest, outside) = (root.join("dest"), root.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"mine").unwrap();
        std::fs::create_dir(&dest).unwrap();
        let o = outside.display().to_string();
        let mut tar = Vec::new();
        tar.extend(entry("./ok.txt", b'0', "", 0o644, b"hello"));
        tar.extend(entry("./sub/", b'5', "", 0o755, b""));
        tar.extend(entry("./sub/run", b'0', "", 0o4755, b"#!/bin/sh"));
        tar.extend(entry("./out", b'2', &o, 0o777, b""));
        tar.extend(entry("./out/keep", b'0', "", 0o644, b"evil"));
        tar.extend(entry("./out/new", b'0', "", 0o644, b"evil"));
        tar.extend(entry("../escape", b'0', "", 0o644, b"evil"));
        tar.extend(entry(&format!("{o}/abs"), b'0', "", 0o644, b"evil"));
        tar.extend(entry("./hard", b'1', &format!("{o}/keep"), 0o644, b""));
        tar.extend(entry("./pipe", b'6', "", 0o644, b""));
        tar.extend(vec![0u8; 1024]);
        let moved = AtomicU64::new(0);
        let _ = extract(&mut &tar[..], &dest, &moved);
        keep_plain(&dest).unwrap();
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"mine");
        let mut left: Vec<String> = std::fs::read_dir(&outside).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["keep"]);
        assert!(!root.join("escape").exists());
        assert_eq!(std::fs::read(dest.join("ok.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::metadata(dest.join("sub/run")).unwrap().permissions().mode() & 0o7000, 0);
        for name in ["out", "pipe"] {
            assert!(std::fs::symlink_metadata(dest.join(name)).is_err(), "{name} was kept");
        }
        if let Ok(m) = std::fs::symlink_metadata(dest.join("hard")) {
            assert!(m.is_file());
            assert_ne!(std::fs::read(dest.join("hard")).unwrap(), b"mine", "a hard link reached a Mac file");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_uri_list_holds_at_most_max_files() {
        let text: String = (0..1000).map(|i| format!("file:///f{i}\r\nfile:///f{i}\r\n")).collect();
        let paths = parse_uri_list(&text);
        assert_eq!(paths.len(), MAX_FILES);
        assert_eq!(paths[1], "/f1");
    }

    #[test]
    fn shell_quoting_survives_quotes() {
        let out = Command::new("sh").arg("-c").arg(format!("printf %s {}", shell_quote("it's $HOME `x` \"y\""))).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "it's $HOME `x` \"y\"");
    }
}
