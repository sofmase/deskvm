//! Guest names are used only in quoted patch headers. Diff input files on the Mac
//! always have fixed names in a newly created private directory.
use super::*;
use flate2::read::GzDecoder;
use std::collections::BTreeMap;

#[derive(PartialEq)]
struct Contents {
    executable: bool,
    data: Vec<u8>,
}
type Files = BTreeMap<String, Contents>;

fn unpack(source: impl Read) -> Result<Files, String> {
    let mut src = GzDecoder::new(source);
    let mut magic = [0; 8];
    src.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != b"DVMBASE1" {
        return Err("Invalid project archive.".into());
    }
    let mut files = Files::new();
    let mut total = 0usize;
    let mut len = [0u8; 4];
    while src.read(&mut len[..1]).map_err(|e| e.to_string())? != 0 {
        src.read_exact(&mut len[1..]).map_err(|e| e.to_string())?;
        let name_size = u32::from_be_bytes(len) as usize;
        if !(1..=2048).contains(&name_size) || files.len() >= COUNT {
            return Err("Invalid project file list.".into());
        }
        let mut name = vec![0; name_size];
        src.read_exact(&mut name).map_err(|e| e.to_string())?;
        let path = String::from_utf8(name).map_err(|_| "Invalid project path.")?;
        if !safe_path(&path) || files.contains_key(&path) {
            return Err("Invalid or duplicate project path.".into());
        }
        let mut mode = [0];
        src.read_exact(&mut mode).map_err(|e| e.to_string())?;
        src.read_exact(&mut len).map_err(|e| e.to_string())?;
        let size = u32::from_be_bytes(len) as usize;
        total = total.checked_add(size).ok_or("Oversized project.")?;
        if mode[0] > 1 || size > 4 * 1024 * 1024 || total > LIMIT {
            return Err("Invalid workspace file.".into());
        }
        let mut data = vec![0; size];
        src.read_exact(&mut data).map_err(|e| e.to_string())?;
        files.insert(
            path,
            Contents {
                executable: mode[0] == 1,
                data,
            },
        );
    }
    Ok(files)
}

pub(super) fn entries(
    bytes: &[u8],
) -> Result<impl Iterator<Item = (String, bool, Vec<u8>)> + use<>, String> {
    Ok(unpack(bytes)?
        .into_iter()
        .map(|(path, file)| (path, file.executable, file.data)))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn quoted(prefix: &str, path: &str) -> String {
    let mut name = format!("\"{prefix}/");
    for byte in path.bytes() {
        match byte {
            b'"' | b'\\' => {
                name.push('\\');
                name.push(byte as char);
            }
            32..=126 => name.push(byte as char),
            _ => name.push_str(&format!("\\{byte:03o}")),
        }
    }
    name.push('"');
    name
}

fn input(dir: &Path, name: &str, file: Option<&Contents>) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let Some(contents) = file else {
        return Ok("/dev/null".into());
    };
    let path = dir.join(name);
    fs::write(&path, &contents.data)
        .and_then(|_| {
            fs::set_permissions(
                &path,
                fs::Permissions::from_mode(if contents.executable { 0o700 } else { 0o600 }),
            )
        })
        .map_err(|e| e.to_string())?;
    Ok(name.into())
}

fn diff_file(
    dir: &Path,
    path: &str,
    old: Option<&Contents>,
    new: Option<&Contents>,
) -> Result<Vec<u8>, String> {
    let left = input(dir, "before", old)?;
    let right = input(dir, "after", new)?;
    let result = Command::new("/usr/bin/git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .args([
            "-c",
            "core.fileMode=true",
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "--full-index",
            "--",
            &left,
            &right,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if result.status.code() != Some(1) {
        return Err("Could not generate a complete file patch.".into());
    }
    let a = quoted("a", path);
    let b = quoted("b", path);
    let mut patch = Vec::new();
    let mut content = false;
    for line in result.stdout.split_inclusive(|v| *v == b'\n') {
        if line.starts_with(b"@@") || line.starts_with(b"GIT binary patch") {
            content = true;
        }
        if content {
            patch.extend_from_slice(line);
            continue;
        }
        if line.starts_with(b"diff --git ") {
            writeln!(patch, "diff --git {a} {b}").unwrap();
        } else if line.starts_with(b"--- ") {
            writeln!(
                patch,
                "--- {}",
                if old.is_some() { &a } else { "/dev/null" }
            )
            .unwrap();
        } else if line.starts_with(b"+++ ") {
            writeln!(
                patch,
                "+++ {}",
                if new.is_some() { &b } else { "/dev/null" }
            )
            .unwrap();
        } else {
            patch.extend_from_slice(line);
        }
    }
    Ok(patch)
}

pub(crate) struct Review {
    pub patch: Vec<u8>,
    pub paths: Vec<String>,
}
pub(in crate::sandbox) fn template_files(baseline: &str) -> Result<Vec<super::super::templates::ProjectFile>, String> {
    template_contents(File::open(checked_path(baseline)?).map_err(|e| e.to_string())?)
}

pub(in crate::sandbox) fn template_contents(source: impl Read) -> Result<Vec<super::super::templates::ProjectFile>, String> {
    let files = unpack(source)?;
    Ok(files.into_iter().map(|(path, contents)| super::super::templates::ProjectFile {
        path, bytes: contents.data.len(), executable: contents.executable, sha256: digest(&contents.data),
    }).collect())
}

pub(crate) fn manifest(baseline: &str) -> Result<String, String> {
    let files = unpack(File::open(checked_path(baseline)?).map_err(|e| e.to_string())?)?;
    Ok(files
        .iter()
        .map(|(path, contents)| format!("{path}  ({} bytes)", contents.data.len()))
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(crate) fn build(baseline: Option<&str>, hex: &str) -> Result<Review, String> {
    let before = match baseline {
        Some(id) => unpack(File::open(checked_path(id)?).map_err(|e| e.to_string())?)?,
        None => Files::new(),
    };
    let hex = hex.trim().as_bytes();
    if hex.len() % 2 != 0 || hex.len() > 12 * 1024 * 1024 {
        return Err("Invalid workspace archive size.".into());
    }
    let mut packed = Vec::with_capacity(hex.len() / 2);
    for byte in hex.chunks_exact(2) {
        let part = std::str::from_utf8(byte).map_err(|_| "Invalid archive encoding.")?;
        packed.push(u8::from_str_radix(part, 16).map_err(|_| "Invalid archive encoding.")?);
    }
    let after = unpack(packed.as_slice())?;
    let dir = std::env::temp_dir().join(format!(
        "deskvm-compare-{:016x}",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let _cleanup = Scratch(dir.clone());
    let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let mut patch = Vec::new();
    let mut paths = Vec::new();
    for path in names {
        let old = before.get(path);
        let new = after.get(path);
        if old != new {
            patch.extend_from_slice(&diff_file(&dir, path, old, new)?);
            if patch.len() > 16 * 1024 * 1024 {
                return Err("Patch exceeds the 16 MiB review limit.".into());
            }
            paths.push(path.clone());
        }
    }
    Ok(Review { patch, paths })
}

// A new named patch becomes visible only after all bytes have reached the filesystem.
// Never overwrite a pre-existing destination, including one created during export.
pub(crate) struct StagedPatch {
    path: PathBuf,
    // Detect replacement or mutation between verification and publication.
    verified: Option<(u64, u64, u64, i64, i64)>,
}

fn file_identity(meta: &fs::Metadata) -> (u64, u64, u64, i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}

impl Drop for StagedPatch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl StagedPatch {
    pub(crate) fn commit(&self, path: &Path) -> Result<(), String> {
        let meta = fs::symlink_metadata(&self.path).map_err(|e| e.to_string())?;
        if !meta.is_file() || self.verified != Some(file_identity(&meta)) {
            return Err("The staged patch changed before it could be saved.".into());
        }
        fs::hard_link(&self.path, path).map_err(|e| e.to_string())
    }
}

pub(crate) fn stage(path: &Path, data: &[u8]) -> Result<StagedPatch, String> {
    if !path.is_absolute() {
        return Err("Choose an absolute output path.".into());
    }
    let parent = path.parent().ok_or("Choose a patch filename.")?;
    let tmp = parent.join(format!(
        ".deskvm-export-{:016x}",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .read(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let mut staged = StagedPatch {
        path: tmp,
        verified: None,
    };
    file.write_all(data)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    // Verify the exact bytes before reacquiring the broker lock. A slow
    // destination should not delay a deadline, handoff or revocation.
    use std::io::{Read, Seek};
    let meta = file.metadata().map_err(|e| e.to_string())?;
    file.rewind().map_err(|e| e.to_string())?;
    let mut buffer = [0u8; 16384];
    for chunk in data.chunks(buffer.len()) {
        let part = &mut buffer[..chunk.len()];
        file.read_exact(part).map_err(|e| e.to_string())?;
        if part != chunk {
            return Err("The staged patch could not be verified.".into());
        }
    }
    if meta.len() != data.len() as u64 {
        return Err("The staged patch has an unexpected size.".into());
    }
    staged.verified = Some(file_identity(&meta));
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncommitted_export_removes_staging_and_never_overwrites_an_existing_file() {
        let dir = std::env::temp_dir().join(format!(
            "deskvm-export-test-{:016x}",
            getrandom::u64().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        let _cleanup = Scratch(dir.clone());
        let path = dir.join("selected.patch");
        drop(stage(&path, b"unapproved").unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let damaged = stage(&path, b"original").unwrap();
        fs::write(&damaged.path, b"short").unwrap();
        assert!(damaged.commit(&path).is_err());
        assert!(!path.exists());
        let first = stage(&path, b"first").unwrap();
        let second = stage(&path, b"second").unwrap();
        first.commit(&path).unwrap();
        assert!(second.commit(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"first");
    }
}
