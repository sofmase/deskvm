//! File drag between the Mac and a VM: copying files over the VM's management SSH channel and
//! file URIs. Debian VMs get a helper that can drag from the agent bundled with DeskVM (OPS-07).
//!
//! The windows' side (drop targets, the drag out of a window) is in apps.rs and main.rs; the
//! guest side is guest/deskvm-coherence/src/wl/dnd.rs. docs/INTEGRATION-POLICY.md describes it.

use std::collections::{BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
/// the path; it cannot choose where the copy goes or what kind of file it makes. A folder comes
/// as a tar that DeskVM reads itself (`untar`): plain files and folders only, under the copy's
/// own folder, within `Budget`. The copy is made in a private folder beside `dest` and moved to
/// `dest` only when it is complete, so a failed copy leaves nothing behind. A VM that sends no
/// data for a minute, or does not end the copy, is cut off.
pub(crate) fn copy_from_guest(cfg: &Config, guest_path: &str, dest: &Path) -> Result<(), String> {
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("no destination folder")?;
    if dest.symlink_metadata().is_ok() {
        return Err(format!("{} exists already", dest.display()));
    }
    let stage = Stage::new(parent)?;
    let item = stage.0.join("item");
    let script = format!(
        r#"p={q}
if [ -d "$p" ]; then printf D; exec tar --format=gnu --hard-dereference -C "$p" -cf - .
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
    let ssh_err = drain(ssh.stderr.take());
    let mut out = Timed(ssh.stdout.take().ok_or("ssh: no output")?);
    let mut budget = Budget::new(parent);
    let mut kind = [0u8; 1];
    let result = match out.read_exact(&mut kind) {
        Err(e) => Err(why_read(e, "the VM sent nothing")),
        Ok(()) if kind[0] == b'F' => std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&item)
            .map_err(|e| e.to_string())
            .and_then(|mut f| budget.copy(&mut out, &mut f, u64::MAX).and_then(|()| f.flush().map_err(|e| e.to_string()))),
        Ok(()) if kind[0] == b'D' => std::fs::create_dir(&item).map_err(|e| e.to_string()).and_then(|()| untar(&mut out, &item, &mut budget)),
        Ok(()) => Err("the VM sent something unexpected".to_string()),
    };
    drop(out);
    // The child is ours and not reaped until finish() returns: killing it never hits another
    // process. A sender that keeps running after its data ended is stopped after a grace time.
    let (status, cut) = finish(&mut ssh, result.is_err());
    let why = ssh_err.join().unwrap_or_default().trim().to_string();
    match result {
        Err(e) => Err(if why.is_empty() || e.starts_with("the VM stopped") { e } else { why }),
        Ok(()) if cut => Err("the VM did not end the copy".into()),
        Ok(()) if !status.is_some_and(|s| s.success()) => Err(format!("copy from the VM: {}", if why.is_empty() { "failed".into() } else { why })),
        Ok(()) => publish(&item, dest),
    }
}

/// A private folder (mode 700) beside the destination, removed with what is left in it.
struct Stage(PathBuf);

impl Stage {
    fn new(parent: &Path) -> Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        let template = parent.join(".deskvm-drag-XXXXXXXX");
        let mut buf = std::ffi::CString::new(template.as_os_str().as_bytes()).map_err(|e| e.to_string())?.into_bytes_with_nul();
        let p = unsafe { libc::mkdtemp(buf.as_mut_ptr() as *mut libc::c_char) };
        if p.is_null() {
            return Err(format!("cannot write in {}: {}", parent.display(), std::io::Error::last_os_error()));
        }
        buf.pop();
        Ok(Stage(PathBuf::from(std::ffi::OsStr::from_bytes(&buf))))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Move the finished copy to `dest`, which must still not exist.
fn publish(item: &Path, dest: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (from, to) = (c(item)?, c(dest)?);
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(format!("{}: {}", dest.display(), std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Wait for the copy's ssh: killed first when `kill`, and after a grace time when it does not
/// end by itself. Returns its status and whether it had to be cut off.
fn finish(child: &mut std::process::Child, kill: bool) -> (Option<std::process::ExitStatus>, bool) {
    if kill {
        let _ = child.kill();
    }
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return (Some(st), false),
            Ok(None) if start.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return (child.wait().ok(), !kill);
            }
        }
    }
}

/// A child's output that gives up after STALL without data.
struct Timed(std::process::ChildStdout);

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        let mut fds = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        loop {
            match unsafe { libc::poll(&mut fds, 1, STALL.as_millis() as libc::c_int) } {
                0 => return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the VM stopped sending data")),
                n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => continue,
                n if n < 0 => return Err(std::io::Error::last_os_error()),
                _ => return self.0.read(buf),
            }
        }
    }
}

fn why_read(e: std::io::Error, eof: &str) -> String {
    match e.kind() {
        std::io::ErrorKind::UnexpectedEof => eof.to_string(),
        std::io::ErrorKind::TimedOut => "the VM stopped sending data".to_string(),
        _ => e.to_string(),
    }
}

/// Limits of one copy out of the VM: entries, and the Mac disk's free space.
struct Budget {
    parent: PathBuf,
    entries: u32,
    since_check: u64,
}

/// The most files and folders one copy out of the VM makes.
const MAX_ENTRIES: u32 = 100_000;
/// A copy stops when the Mac disk would have less than this left.
const KEEP_FREE: u64 = 2 << 30;

impl Budget {
    fn new(parent: &Path) -> Self {
        Budget { parent: parent.into(), entries: 0, since_check: u64::MAX }
    }

    /// One more file or folder made; the disk is checked every 256 of them too.
    fn entry(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(format!("more than {MAX_ENTRIES} files"));
        }
        if self.entries % 256 == 1 {
            self.since_check = u64::MAX;
            self.room(0)?;
        }
        Ok(())
    }

    fn room(&mut self, n: u64) -> Result<(), String> {
        use std::os::unix::ffi::OsStrExt;
        self.since_check = self.since_check.saturating_add(n);
        if self.since_check < 64 << 20 {
            return Ok(());
        }
        self.since_check = 0;
        let path = std::ffi::CString::new(self.parent.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(path.as_ptr(), &mut st) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if (st.f_bavail as u64).saturating_mul(st.f_bsize as u64) < KEEP_FREE + (64 << 20) {
            return Err("the Mac disk is almost full".into());
        }
        Ok(())
    }

    /// Copy up to `limit` bytes (all, for u64::MAX; exactly `limit` otherwise).
    fn copy(&mut self, from: &mut impl Read, to: &mut impl Write, limit: u64) -> Result<(), String> {
        let mut buf = vec![0u8; 256 << 10];
        let mut left = limit;
        while left > 0 {
            let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = match from.read(&mut buf[..want]) {
                Ok(0) if limit == u64::MAX => return Ok(()),
                Ok(0) => return Err("the VM's tar ended early".into()),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(why_read(e, "the VM's data ended early")),
            };
            self.room(n as u64)?;
            to.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            if limit != u64::MAX {
                left -= n as u64;
            }
        }
        Ok(())
    }
}

/// Read a tar from the VM into the folder `root`: plain files and folders, by relative paths
/// without "..", never through anything but folders this copy made. Links, devices, pipes and
/// metadata are skipped. GNU long names and pax paths are understood.
fn untar(r: &mut impl Read, root: &Path, budget: &mut Budget) -> Result<(), String> {
    let mut long: Option<Vec<u8>> = None;
    let mut zeros = 0;
    let mut h = [0u8; 512];
    loop {
        // Only two zero blocks end the archive: anything shorter is a copy cut off.
        r.read_exact(&mut h).map_err(|e| why_read(e, "the VM's tar ended early"))?;
        if h.iter().all(|&b| b == 0) {
            zeros += 1;
            if long.is_some() {
                return Err("the VM's tar names an entry it does not have".into());
            }
            if zeros == 2 {
                // Read what follows, so the sender ends normally.
                return budget.copy(r, &mut std::io::sink(), u64::MAX);
            }
            continue;
        }
        zeros = 0;
        let sum: u64 = h.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { 32 } else { b as u64 }).sum();
        if octal(&h[148..156]) != Some(sum) {
            return Err("the VM sent something that is not a tar".into());
        }
        let size = number(&h[124..136]).ok_or("the VM's tar has a bad size")?;
        let pad = size.div_ceil(512) * 512 - size;
        let kind = h[156];
        // Layouts this reader would copy incompletely are refused, never published in part.
        match kind {
            b'1' => return Err("the VM's tar has a hard link (its tar must copy them as files)".into()),
            b'S' | b'M' => return Err("the VM's tar uses a layout DeskVM does not read (sparse or multi-volume)".into()),
            _ => (),
        }
        if matches!(kind, b'L' | b'x') {
            if size > 64 << 10 {
                return Err("the VM's tar has a name over 64 KB".into());
            }
            let mut data = Vec::new();
            budget.copy(r, &mut data, size)?;
            budget.copy(r, &mut std::io::sink(), pad)?;
            if kind == b'L' {
                long = Some(data.split(|&b| b == 0).next().unwrap_or(&[]).to_vec());
            } else {
                if pax_has(&data, |k| k == b"size" || k.starts_with(b"GNU.sparse")) {
                    return Err("the VM's tar uses a layout DeskVM does not read (pax size or sparse)".into());
                }
                if let Some(path) = pax_path(&data) {
                    long = Some(path);
                }
            }
            continue;
        }
        let name = long.take().unwrap_or_else(|| {
            let field = |f: &[u8]| f.split(|&b| b == 0).next().unwrap_or(&[]).to_vec();
            let (name, prefix) = (field(&h[..100]), field(&h[345..500]));
            // POSIX ustar only: in GNU headers these bytes are other fields.
            if &h[257..263] == b"ustar\0" && !prefix.is_empty() { [prefix, b"/".to_vec(), name].concat() } else { name }
        });
        let skip = |r: &mut _, budget: &mut Budget| budget.copy(r, &mut std::io::sink(), size + pad);
        let Some(rel) = relative(&name)? else {
            skip(r, budget)?;
            continue;
        };
        match kind {
            b'0' | 0 | b'7' => {
                if let Some(dir) = rel.parent() {
                    make_dirs(root, dir, budget)?;
                }
                budget.entry()?;
                let path = root.join(&rel);
                use std::os::unix::fs::OpenOptionsExt;
                let exec = octal(&h[100..108]).is_some_and(|m| m & 0o111 != 0);
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(if exec { 0o755 } else { 0o644 })
                    .open(&path)
                    .map_err(|e| format!("{}: {e}", rel.display()))?;
                budget.copy(r, &mut f, size)?;
                budget.copy(r, &mut std::io::sink(), pad)?;
            }
            b'5' => {
                make_dirs(root, &rel, budget)?;
                skip(r, budget)?;
            }
            _ => skip(r, budget)?,
        }
    }
}

/// A tar name as a path under the copy's folder; None for the folder itself; an error for an
/// absolute path or "..".
fn relative(name: &[u8]) -> Result<Option<PathBuf>, String> {
    use std::os::unix::ffi::OsStrExt;
    if name.first() == Some(&b'/') {
        return Err("the VM's tar has an absolute path".into());
    }
    let mut out = PathBuf::new();
    for part in name.split(|&b| b == b'/') {
        match part {
            b"" | b"." => (),
            b".." => return Err("the VM's tar has a \"..\" path".into()),
            p => out.push(std::ffi::OsStr::from_bytes(p)),
        }
    }
    Ok((!out.as_os_str().is_empty()).then_some(out))
}

/// An octal tar field (spaces and NULs around it allowed).
fn octal(f: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(f).ok()?.trim_matches(|c| c == ' ' || c == '\0');
    if s.is_empty() { Some(0) } else { u64::from_str_radix(s, 8).ok() }
}

/// A tar size field: octal, or GNU base-256 for large files.
fn number(f: &[u8]) -> Option<u64> {
    if f[0] & 0x80 != 0 {
        f[1..].iter().try_fold(0u64, |n, &b| n.checked_mul(256)?.checked_add(b as u64)).filter(|_| f[0] == 0x80)
    } else {
        octal(f)
    }
}

/// Make each missing folder of `rel` under `root`, one at a time and each counted: only folders
/// this copy made are ever walked through.
fn make_dirs(root: &Path, rel: &Path, budget: &mut Budget) -> Result<(), String> {
    let mut path = root.to_path_buf();
    for part in rel.components() {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => (),
            Ok(_) => return Err(format!("{} is a file and a folder in the VM's tar", rel.display())),
            Err(_) => {
                budget.entry()?;
                std::fs::create_dir(&path).map_err(|e| format!("{}: {e}", rel.display()))?;
            }
        }
    }
    Ok(())
}

/// Whether a pax header has a record whose key passes `key`.
fn pax_has(data: &[u8], key: impl Fn(&[u8]) -> bool) -> bool {
    let mut rest = data;
    while let Some(sp) = rest.iter().position(|&b| b == b' ') {
        let Some(len) = std::str::from_utf8(&rest[..sp]).ok().and_then(|s| s.parse::<usize>().ok()) else { return true };
        let Some(rec) = rest.get(sp + 1..len) else { return true };
        // Each record is "LEN KEY=VALUE\n"; anything else is not read.
        let Some(eq) = rec.iter().position(|&b| b == b'=') else { return true };
        if rec.last() != Some(&b'\n') || key(&rec[..eq]) {
            return true;
        }
        rest = &rest[len..];
    }
    !rest.is_empty()
}

/// The `path` record of a pax header.
fn pax_path(data: &[u8]) -> Option<Vec<u8>> {
    let mut rest = data;
    while !rest.is_empty() {
        let sp = rest.iter().position(|&b| b == b' ')?;
        let len: usize = std::str::from_utf8(&rest[..sp]).ok()?.parse().ok()?;
        let rec = rest.get(sp + 1..len)?;
        if let Some(v) = rec.strip_prefix(b"path=") {
            return Some(v.strip_suffix(b"\n").unwrap_or(v).to_vec());
        }
        rest = rest.get(len..)?;
    }
    None
}

/// Read a child's stderr to the end on a thread of its own.
fn drain(pipe: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        // At most 64 KB is kept; the rest is read and dropped so the child never blocks.
        let mut kept = Vec::new();
        if let Some(mut p) = pipe {
            let mut buf = [0u8; 8192];
            while let Ok(n) = p.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let room = (64usize << 10).saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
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

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("deskvm-drag-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_folder_from_the_vm_keeps_plain_files_and_folders_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("hostile");
        let (dest, outside) = (root.join("dest"), root.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"mine").unwrap();
        std::fs::create_dir(&dest).unwrap();
        let o = outside.display().to_string();
        let mut tar = Vec::new();
        tar.extend(entry("./", b'5', "", 0o755, b""));
        tar.extend(entry("./ok.txt", b'0', "", 0o644, b"hello"));
        tar.extend(entry("./sub/", b'5', "", 0o755, b""));
        tar.extend(entry("./sub/run", b'0', "", 0o4755, b"#!/bin/sh"));
        tar.extend(entry("./out", b'2', &o, 0o777, b""));
        tar.extend(entry("./pipe", b'6', "", 0o644, b""));
        tar.extend(entry("././@LongLink", b'L', "", 0o644, format!("./{}/deep.txt\0", "d".repeat(150)).as_bytes()));
        tar.extend(entry("./trunc", b'0', "", 0o644, b"long"));
        tar.extend(vec![0u8; 1024]);
        untar(&mut &tar[..], &dest, &mut Budget::new(&root)).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        names.sort();
        assert_eq!(names, ["d".repeat(150), "ok.txt".into(), "sub".into()]);
        assert_eq!(std::fs::read(dest.join("ok.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(dest.join("d".repeat(150)).join("deep.txt")).unwrap(), b"long");
        assert_eq!(std::fs::metadata(dest.join("sub/run")).unwrap().permissions().mode() & 0o7777, 0o755);
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"mine");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_tar_that_would_be_copied_in_part_is_refused() {
        let root = scratch("partial");
        let ok = entry("./a", b'0', "", 0o644, b"x");
        let end = vec![0u8; 1024];
        let pax = |rec: &str| entry("./pax", b'x', "", 0o644, format!("{} {rec}\n", rec.len() + 2 + (rec.len() + 2).to_string().len()).as_bytes());
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("no end", ok.clone()),
            ("half a header", [ok.clone(), vec![1u8; 100]].concat()),
            ("nothing", Vec::new()),
            ("hard link", [entry("./h", b'1', "a", 0o644, b""), end.clone()].concat()),
            ("sparse", [entry("./s", b'S', "", 0o644, b""), end.clone()].concat()),
            ("pax size", [pax("size=5"), ok.clone(), end.clone()].concat()),
            ("dangling long name", entry("././@LongLink", b'L', "", 0o644, b"./x\0")),
            ("long name before the end", [entry("././@LongLink", b'L', "", 0o644, b"./x\0"), end.clone()].concat()),
            ("pax without =", [pax("nokey"), ok.clone(), end.clone()].concat()),
        ];
        for (what, tar) in cases {
            let dest = root.join(what.replace(' ', "-"));
            std::fs::create_dir(&dest).unwrap();
            assert!(untar(&mut &tar[..], &dest, &mut Budget::new(&root)).is_err(), "{what}");
        }
        let dest = root.join("whole");
        std::fs::create_dir(&dest).unwrap();
        untar(&mut &[ok, end].concat()[..], &dest, &mut Budget::new(&root)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_folder_made_counts() {
        let root = scratch("count");
        let dest = root.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let mut tar = entry("./a/b/c/d/f", b'0', "", 0o644, b"x");
        tar.extend(vec![0u8; 1024]);
        let mut budget = Budget::new(&root);
        untar(&mut &tar[..], &dest, &mut budget).unwrap();
        assert_eq!(budget.entries, 5);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A tar made by GNU tar in a Debian guest the way DeskVM asks for it:
    /// DESKVM_GNU_TAR=file.tar cargo test --release filedrag::tests::gnu -- --ignored
    #[test]
    #[ignore]
    fn gnu_tar_from_a_guest() {
        let tar = std::fs::read(std::env::var("DESKVM_GNU_TAR").expect("DESKVM_GNU_TAR")).unwrap();
        let root = scratch("gnu");
        let dest = root.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let mut budget = Budget::new(&root);
        untar(&mut &tar[..], &dest, &mut budget).unwrap();
        let out = Command::new("find").arg(&dest).args(["-type", "f", "-exec", "shasum", "{}", ";"]).output().unwrap();
        println!("{} entries\n{}", budget.entries, String::from_utf8_lossy(&out.stdout));
    }

    #[test]
    fn a_tar_that_leaves_its_folder_is_refused() {
        let root = scratch("escape");
        for name in ["../escape", "/abs", "./a/../../b"] {
            let dest = root.join("dest");
            let _ = std::fs::remove_dir_all(&dest);
            std::fs::create_dir(&dest).unwrap();
            let mut tar = entry(name, b'0', "", 0o644, b"evil");
            tar.extend(vec![0u8; 1024]);
            assert!(untar(&mut &tar[..], &dest, &mut Budget::new(&root)).is_err(), "{name}");
            let pax = format!("path={name}\n");
            let mut tar = entry("./pax", b'x', "", 0o644, format!("{} {pax}", pax.len() + 3).as_bytes());
            tar.extend(entry("./safe", b'0', "", 0o644, b"evil"));
            tar.extend(vec![0u8; 1024]);
            assert!(untar(&mut &tar[..], &dest, &mut Budget::new(&root)).is_err(), "pax {name}");
        }
        assert!(!root.join("escape").exists() && !Path::new("/abs").exists() && !root.join("b").exists());
        let dest = root.join("bad");
        std::fs::create_dir(&dest).unwrap();
        let mut tar = entry("./x", b'0', "", 0o644, b"x");
        tar[148] = b'7';
        assert!(untar(&mut &tar[..], &dest, &mut Budget::new(&root)).is_err(), "bad checksum");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_macs_own_tar_reads_back_the_same() {
        let root = scratch("roundtrip");
        let src = root.join("src");
        let deep = src.join("a b").join("שלום").join("x".repeat(120));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("f.txt"), b"deep").unwrap();
        std::fs::write(src.join("big.bin"), vec![7u8; 3 << 20]).unwrap();
        std::fs::create_dir(src.join("empty")).unwrap();
        let tar = Command::new("/usr/bin/tar").env("COPYFILE_DISABLE", "1").args(["-C"]).arg(&src).args(["-cf", "-", "."]).output().unwrap();
        assert!(tar.status.success());
        let dest = root.join("dest");
        std::fs::create_dir(&dest).unwrap();
        untar(&mut &tar.stdout[..], &dest, &mut Budget::new(&root)).unwrap();
        assert_eq!(std::fs::read(dest.join("a b").join("שלום").join("x".repeat(120)).join("f.txt")).unwrap(), b"deep");
        assert_eq!(std::fs::read(dest.join("big.bin")).unwrap(), vec![7u8; 3 << 20]);
        assert!(dest.join("empty").is_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_copy_is_published_once_and_staging_goes_away() {
        let root = scratch("publish");
        let stage = Stage::new(&root).unwrap();
        let staged = stage.0.clone();
        std::fs::write(stage.0.join("item"), b"one").unwrap();
        publish(&stage.0.join("item"), &root.join("out")).unwrap();
        std::fs::write(stage.0.join("item"), b"two").unwrap();
        assert!(publish(&stage.0.join("item"), &root.join("out")).is_err());
        assert_eq!(std::fs::read(root.join("out")).unwrap(), b"one");
        drop(stage);
        assert!(!staged.exists());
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
