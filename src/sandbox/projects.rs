//! Review an immutable Git revision before giving its regular files to a guest.
use super::sessions::digest;
use super::*;
pub(super) mod review;
pub(crate) use review::manifest;
pub(crate) mod bundle;
mod working;
use flate2::{Compression, write::GzEncoder};
use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::process::Stdio;

const LIMIT: usize = 32 * 1024 * 1024;
const COUNT: usize = 4096;

fn store() -> PathBuf {
    vms_root().join(".project-baselines")
}

fn git(repo: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/git");
    cmd.args([
        "--no-optional-locks",
        "--no-pager",
        "--no-replace-objects",
        "-C",
    ])
    .arg(repo)
    .env("GIT_NO_LAZY_FETCH", "1")
    .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

fn git_output(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git(repo).args(args).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(output.stdout)
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 2048
        && !path.chars().any(|c| c.is_control() || c == '\\')
        && path.split('/').all(|p| {
            !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".git") && p.len() <= 255
        })
}

#[derive(Serialize)]
struct Entry {
    path: String,
    executable: bool,
    bytes: usize,
    #[serde(skip)]
    oid: String,
}

fn check_size(count: usize, bytes: usize, total: &mut usize) -> Result<(), String> {
    *total = total.checked_add(bytes).ok_or("Oversized project.")?;
    if count >= COUNT || bytes > 4 * 1024 * 1024 || *total > LIMIT {
        return Err("Select fewer files (4096 files, 4 MiB per file and 32 MiB total).".into());
    }
    Ok(())
}

fn write_entry(
    packed: &mut impl Write,
    path: &str,
    executable: bool,
    bytes: usize,
    input: &mut impl Read,
) -> io::Result<()> {
    packed.write_all(&(path.len() as u32).to_be_bytes())?;
    packed.write_all(path.as_bytes())?;
    packed.write_all(&[u8::from(executable)])?;
    packed.write_all(&(bytes as u32).to_be_bytes())?;
    if io::copy(&mut input.take(bytes as u64), packed)? != bytes as u64 {
        return Err(io::Error::other("Incomplete project file."));
    }
    Ok(())
}

fn capture(
    repo: &Path,
    revision: &str,
    selection: &[String],
) -> Result<(Vec<u8>, serde_json::Value), String> {
    let revision_spec = format!("{revision}^{{commit}}");
    let oid = git_output(
        repo,
        &["rev-parse", "--verify", "--end-of-options", &revision_spec],
    )?;
    let commit = std::str::from_utf8(&oid).map_err(|e| e.to_string())?.trim();
    let tree = git_output(repo, &["ls-tree", "-r", "-l", "-z", "--full-tree", commit])?;
    let mut requested = selection
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    let mut total = 0usize;
    for line in tree.split(|&b| b == 0).filter(|l| !l.is_empty()) {
        let (header, path) = std::str::from_utf8(line)
            .map_err(|_| "Select a revision with UTF-8 path names.")?
            .split_once('\t')
            .ok_or("Invalid Git tree record.")?;
        if !selection.is_empty() && !requested.remove(path) {
            continue;
        }
        let columns: Vec<_> = header.split_whitespace().collect();
        if columns.len() != 4 {
            return Err("Invalid Git tree entry.".into());
        }
        if !safe_path(path) || !matches!(columns[0], "100644" | "100755") || columns[1] != "blob" {
            skipped.push(path);
            continue;
        }
        let bytes: usize = columns[3].parse().map_err(|_| "Invalid Git blob size.")?;
        check_size(entries.len(), bytes, &mut total)?;
        entries.push(Entry {
            path: path.into(),
            executable: columns[0] == "100755",
            bytes,
            oid: columns[2].into(),
        });
    }
    if !requested.is_empty() {
        return Err(format!(
            "Paths outside the selected revision: {requested:?}"
        ));
    }
    if entries.is_empty() {
        return Err("Select at least one regular file.".into());
    }
    let mut child = git(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let encoded = (|| -> Result<Vec<u8>, String> {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(b"DVMBASE1").map_err(|e| e.to_string())?;
        for entry in &entries {
            writeln!(input, "{}", entry.oid).map_err(|e| e.to_string())?;
            let mut header = String::new();
            output.read_line(&mut header).map_err(|e| e.to_string())?;
            if header.trim() != format!("{} blob {}", entry.oid, entry.bytes) {
                return Err("Git object changed during capture.".into());
            }
            let write = (|| -> io::Result<()> {
                write_entry(
                    &mut packed,
                    &entry.path,
                    entry.executable,
                    entry.bytes,
                    &mut output,
                )?;
                let mut newline = [0];
                output.read_exact(&mut newline)?;
                if newline != [b'\n'] {
                    return Err(io::Error::other("Invalid Git blob."));
                }
                Ok(())
            })();
            write.map_err(|e| e.to_string())?;
        }
        packed.finish().map_err(|e| e.to_string())
    })();
    drop(input);
    if encoded.is_err() {
        let _ = child.kill();
    }
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("Could not read the Git project.".into());
    }
    let packed = encoded?;
    let baseline = digest(&packed);
    let review = serde_json::json!({"commit":commit,"baseline":baseline,"files":entries,"skipped":skipped,"bytes":total});
    Ok((packed, review))
}

/// Synthetic starting files compiled into DeskVM. No Git repository or host path is read.
pub(super) fn starter(demo: bool) -> Result<String, String> {
    let mut archive = GzEncoder::new(Vec::new(), Compression::fast());
    archive.write_all(b"DVMBASE1").map_err(|e| e.to_string())?;
    if demo {
        let page = include_bytes!("../../assets/handoff/index.html");
        let receipt = include_bytes!("../../assets/handoff/receipt.txt");
        for (name, bytes) in [("index.html", page.as_slice()), ("receipt.txt", receipt.as_slice())] {
            write_entry(&mut archive, name, false, bytes.len(), &mut &bytes[..])
                .map_err(|e| e.to_string())?;
        }
    }
    let bytes = archive.finish().map_err(|e| e.to_string())?;
    let id = digest(&bytes);
    publish(&bytes, &id)?;
    checked_path(&id)?;
    Ok(id)
}

fn publish(packed: &[u8], id: &str) -> Result<(), String> {
    let dir = store();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let nonce = getrandom::u64().map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".capture-{nonce:016x}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| -> io::Result<()> {
        file.write_all(packed)?;
        file.sync_all()?;
        match fs::hard_link(&tmp, dir.join(id)) {
            Ok(()) => File::open(&dir)?.sync_all(),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        }
    })();
    let _ = fs::remove_file(tmp);
    result.map_err(|e| e.to_string())
}

pub(super) fn checked_path(id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("Invalid project baseline reference.".into());
    }
    let path = store().join(id);
    let file = File::open(&path).map_err(|e| format!("Unavailable project baseline: {e}"))?;
    let mut bytes = Vec::new();
    file.take(44 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 44 * 1024 * 1024 || digest(&bytes) != id {
        return Err("Project baseline checksum changed.".into());
    }
    Ok(path)
}

pub(crate) fn prepare(
    repo: &Path,
    rev: &str,
    reviewed: Option<&str>,
    paths: &[String],
) -> Result<serde_json::Value, String> {
    let (packed, review) = preview(repo, rev, paths)?;
    if let Some(reviewed) = reviewed {
        if review["baseline"].as_str() != Some(reviewed) {
            return Err("The selected files changed. Preview them again.".into());
        }
        publish(&packed, reviewed)?;
    }
    Ok(review)
}

pub(super) fn preview(
    repo: &Path, rev: &str, paths: &[String],
) -> Result<(Vec<u8>, serde_json::Value), String> {
    let top = git_output(repo, &["rev-parse", "--show-toplevel"])?;
    let top = std::str::from_utf8(&top)
        .map_err(|_| "Unsupported repository path.")?
        .strip_suffix('\n')
        .ok_or("Invalid repository path.")?;
    let repo = Path::new(top);
    let (packed, mut review) = if rev == "WORKTREE" {
        working::capture(repo, paths)?
    } else {
        capture(repo, rev, paths)?
    };
    review["repository"] = serde_json::json!(repo);
    Ok((packed, review))
}

pub(crate) fn cli(args: &[String]) -> Result<(), String> {
    if matches!(args.first().map(String::as_str), Some("bundle-preview" | "bundle-save")) {
        return bundle::cli(args);
    }
    let (repo,rev,reviewed,paths)=match args {
        [cmd,repo,rev,paths @ ..] if cmd=="preview"=>(repo,rev,None,paths),
        [cmd,repo,rev,id,paths @ ..] if cmd=="save"=>(repo,rev,Some(id),paths),
        _=>return Err("usage: deskvm project preview REPO REV [PATH ...] | save REPO REV REVIEWED_BASELINE [PATH ...] | bundle-preview ROOT... | bundle-save REVIEWED_BASELINE ROOT...".into())
    };
    let review = prepare(Path::new(repo), rev, reviewed.map(String::as_str), paths)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&review).map_err(|e| e.to_string())?
    );
    Ok(())
}
