//! Capture exactly the working-tree paths in the owner's preview. Resolve each
//! component through an open directory so concurrent symlink changes cannot
//! redirect a file read outside the selected repository.
use super::*;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn file_in(dir: &File, path: &str) -> io::Result<File> {
    let mut parent = dir.try_clone()?;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part)?;
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        parent = unsafe { File::from_raw_fd(fd) };
    }
    Ok(parent)
}

fn names(repo: &Path, args: &[&str]) -> Result<BTreeSet<String>, String> {
    let files = git_output(repo, args)?;
    files
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| {
            String::from_utf8(s.to_vec()).map_err(|_| "A project path is not valid UTF-8.".into())
        })
        .collect()
}

pub(super) fn capture(
    repo: &Path,
    selection: &[String],
) -> Result<(Vec<u8>, serde_json::Value), String> {
    let top = git_output(repo, &["rev-parse", "--show-toplevel"])?;
    let top = std::str::from_utf8(&top)
        .map_err(|_| "Unsupported repository path.")?
        .strip_suffix('\n')
        .ok_or("Invalid repository path.")?;
    let repo = Path::new(top);
    let tracked = names(repo, &["ls-files", "--cached", "-z"])?;
    let paths = if selection.is_empty() {
        tracked
    } else {
        let other = names(
            repo,
            &[
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
            ],
        )?;
        let selected = selection.iter().cloned().collect::<BTreeSet<_>>();
        if selected
            .iter()
            .any(|p| !tracked.contains(p) && !other.contains(p))
        {
            return Err(
                "Choose tracked paths or explicitly selected untracked, unignored files.".into(),
            );
        }
        selected
    };
    let root = File::open(repo).map_err(|e| e.to_string())?;
    let mut archive = GzEncoder::new(Vec::new(), Compression::fast());
    archive.write_all(b"DVMBASE1").map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    let mut total = 0;
    let mut skipped = Vec::new();
    for path in paths {
        if !safe_path(&path) {
            skipped.push(path);
            continue;
        }
        let mut input = match file_in(&root, &path) {
            Ok(f) => f,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) =>
            {
                skipped.push(path);
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let prior = input.metadata().map_err(|e| e.to_string())?;
        if !prior.is_file() {
            skipped.push(path);
            continue;
        }
        check_size(
            files.len(),
            prior.len().try_into().map_err(|_| "Oversized file.")?,
            &mut total,
        )?;
        let bytes = prior.len() as usize;
        let executable = prior.permissions().mode() & 0o111 != 0;
        write_entry(&mut archive, &path, executable, bytes, &mut input)
            .map_err(|e| e.to_string())?;
        let after = input.metadata().map_err(|e| e.to_string())?;
        if prior.mtime() != after.mtime()
            || prior.mtime_nsec() != after.mtime_nsec()
            || prior.len() != after.len()
        {
            return Err("A selected file changed during capture. Preview it again.".into());
        }
        files.push(serde_json::json!({"path":path,"bytes":bytes,"executable":executable}));
    }
    if files.is_empty() {
        return Err("Select at least one regular file.".into());
    }
    let packed = archive.finish().map_err(|e| e.to_string())?;
    let review = serde_json::json!({"source":"working_tree","baseline":digest(&packed),"files":files,"skipped":skipped,"bytes":total});
    Ok((packed, review))
}
