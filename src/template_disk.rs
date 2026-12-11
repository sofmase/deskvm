//! Prepare one raw disk per QCOW2 template and clone it for new VMs.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

fn image_key(input: &File) -> io::Result<String> {
    let m = input.metadata()?;
    // A replacement changes the file identity. An in-place update changes its change time,
    // even when the replacement has the same length and retains the old modification time.
    Ok(format!(
        "{:x}-{:x}-{:x}-{:x}-{:x}",
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec()
    ))
}

pub(crate) fn lock_cache(cache: &Path) -> io::Result<File> {
    fs::create_dir_all(cache)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("lock"))?;
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == -1 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(lock)
}

pub(crate) fn create(
    image: &Path,
    cache_root: &Path,
    disk: &Path,
    min_size: u64,
    progress: impl Fn(&str),
) -> Result<(), String> {
    create_selected(image, cache_root, disk, min_size, progress, None)
}

pub(crate) fn create_pinned(
    image: &Path,
    cache_root: &Path,
    disk: &Path,
    min_size: u64,
    sha256: &str,
) -> Result<(), String> {
    create_selected(image, cache_root, disk, min_size, |_| {}, Some(sha256))
}

pub(crate) fn sha256(input: &mut impl io::Read) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let count = input.read(&mut buf).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        sha.update(&buf[..count]);
    }
    Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn verify_input(input: &mut File, expected: Option<&str>) -> Result<(), String> {
    use std::io::Seek;
    let Some(expected) = expected else {
        return Ok(());
    };
    let actual = sha256(input)?;
    if actual != expected {
        return Err("The cached sandbox image differs from its pinned checksum.".into());
    }
    input.rewind().map_err(|e| e.to_string())
}

fn create_selected(
    image: &Path,
    cache_root: &Path,
    disk: &Path,
    min_size: u64,
    progress: impl Fn(&str),
    expected: Option<&str>,
) -> Result<(), String> {
    let name = image.file_name().ok_or("Template image has no filename")?;
    let cache = cache_root.join(name);
    // `deskvm create` can run in multiple processes. Keep extraction and cloning under the
    // same lock so a newer template cannot remove the cached base while another VM clones it.
    let Ok(_lock) = lock_cache(&cache) else {
        progress("unpacking the disk image");
        let mut input = File::open(image).map_err(|e| e.to_string())?;
        verify_input(&mut input, expected)?;
        return crate::qcow2::convert_open_image(&mut input, disk, min_size);
    };

    let mut input = File::open(image).map_err(|e| format!("{}: {e}", image.display()))?;
    let key = image_key(&input).map_err(|e| e.to_string())?;
    let base = match expected {
        Some(pin) => cache.join(format!("{key}-{pin}.raw")),
        None => cache.join(format!("{key}.raw")),
    };
    if !base.is_file() {
        progress("unpacking the template for first use");
        verify_input(&mut input, expected)?;
        if let Err(error) = crate::qcow2::convert_open_image(&mut input, &base, 0) {
            let _ = fs::remove_file(base.with_extension("part"));
            return Err(error);
        }
        if image_key(&input).ok().as_deref() != Some(key.as_str()) {
            let _ = fs::remove_file(&base);
            return Err(
                "The template image changed while it was being unpacked. Try again.".into(),
            );
        }
    }

    progress("cloning the template disk");
    crate::ops::clone_file(&base, disk)?;
    let output = OpenOptions::new()
        .write(true)
        .open(disk)
        .map_err(|e| e.to_string())?;
    if output.metadata().map_err(|e| e.to_string())?.len() < min_size {
        output.set_len(min_size).map_err(|e| e.to_string())?;
    }

    // Finished VMs own their clones, so removing an outdated base leaves their disks intact.
    // An interrupted extraction leaves only a temporary file.
    if let Ok(entries) = fs::read_dir(&cache) {
        for entry in entries.flatten() {
            let path = entry.path();
            let extension = path.extension().and_then(|ext| ext.to_str());
            if path != base && matches!(extension, Some("raw" | "part")) {
                let _ = fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Workspace(PathBuf);

    impl Workspace {
        fn new() -> Self {
            let test_dir = std::env::temp_dir().join(format!(
                "deskvm-template-{:016x}",
                getrandom::u64().unwrap()
            ));
            fs::create_dir(&test_dir).unwrap();
            Self(test_dir)
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rejects_an_unverified_cached_image_before_creating_a_disk() {
        let temp = Workspace::new();
        let source = temp.0.join("fixture.qcow2");
        write_image(&source, 1);
        let output = temp.0.join("disk");
        let error =
            create_pinned(&source, &temp.0.join("cache"), &output, 0, &"0".repeat(64)).unwrap_err();
        assert!(error.contains("pinned checksum"));
        assert!(!output.exists());
    }

    fn write_image(path: &Path, first_byte: u8) {
        // Header, L1 table, L2 table and one mapped data cluster, with a 1 KiB virtual disk.
        let mut image = [0u8; 2048];
        image[..4].copy_from_slice(b"QFI\xfb");
        image[4..8].copy_from_slice(&2u32.to_be_bytes());
        image[20..24].copy_from_slice(&9u32.to_be_bytes());
        image[24..32].copy_from_slice(&1024u64.to_be_bytes());
        image[36..40].copy_from_slice(&1u32.to_be_bytes());
        image[40..48].copy_from_slice(&512u64.to_be_bytes());
        image[512..520].copy_from_slice(&1024u64.to_be_bytes());
        image[1024..1032].copy_from_slice(&1536u64.to_be_bytes());
        image[1536] = first_byte;
        fs::write(path, image).unwrap();
    }

    #[test]
    fn concurrent_creates_share_a_base_but_have_independent_disks() {
        let workspace = Workspace::new();
        let cache = workspace.0.join("cache");
        let image = workspace.0.join("template.qcow2");
        let first = workspace.0.join("first");
        let second = workspace.0.join("second");
        write_image(&image, b'a');

        let conversions = AtomicUsize::new(0);
        let progress = |message: &str| {
            if message.starts_with("unpacking") {
                conversions.fetch_add(1, Ordering::Relaxed);
            }
        };
        std::thread::scope(|threads| {
            threads.spawn(|| create(&image, &cache, &first, 2048, progress).unwrap());
            threads.spawn(|| create(&image, &cache, &second, 0, progress).unwrap());
        });
        assert_eq!(conversions.load(Ordering::Relaxed), 1);
        assert_eq!(fs::metadata(&first).unwrap().len(), 2048);
        assert_eq!(fs::metadata(&second).unwrap().len(), 1024);

        use std::os::unix::fs::FileExt;
        OpenOptions::new()
            .write(true)
            .open(first)
            .unwrap()
            .write_all_at(b"b", 0)
            .unwrap();
        assert_eq!(fs::read(&second).unwrap()[0], b'a');
        let third = workspace.0.join("third");
        create(&image, &cache, &third, 0, progress).unwrap();
        assert_eq!(fs::read(third).unwrap()[0], b'a');
        assert_eq!(conversions.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn replacing_template_refreshes_cache_without_changing_existing_disks() {
        let workspace = Workspace::new();
        let cache = workspace.0.join("cache");
        let image = workspace.0.join("template.qcow2");
        let first = workspace.0.join("first");
        let second = workspace.0.join("second");
        write_image(&image, b'a');
        create(&image, &cache, &first, 0, |_| {}).unwrap();

        let replacement = workspace.0.join("replacement");
        write_image(&replacement, b'b');
        fs::rename(replacement, &image).unwrap();
        create(&image, &cache, &second, 0, |_| {}).unwrap();
        assert_eq!(fs::read(first).unwrap()[0], b'a');
        assert_eq!(fs::read(second).unwrap()[0], b'b');
        let cache = cache.join(image.file_name().unwrap());
        let names: Vec<_> = fs::read_dir(cache)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            names.len(),
            2,
            "one base disk and the lock should remain: {names:?}"
        );
    }

    #[test]
    fn a_missing_cache_directory_does_not_prevent_creation() {
        let workspace = Workspace::new();
        let image = workspace.0.join("template.qcow2");
        let disk = workspace.0.join("disk");
        // A read-only or otherwise inaccessible cache must still permit the old direct path.
        let unavailable_cache = workspace.0.join("regular-file");
        fs::write(&unavailable_cache, []).unwrap();
        write_image(&image, b'a');
        create(&image, &unavailable_cache, &disk, 2048, |_| {}).unwrap();
        assert_eq!(fs::metadata(&disk).unwrap().len(), 2048);
        assert_eq!(fs::read(disk).unwrap()[0], b'a');
    }
}
