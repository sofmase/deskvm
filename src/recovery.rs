//! Preserve the files that belong together before explicitly booting a personal VM from disk.
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

pub(super) const STATE: &str = "suspended.vzvmsave";
pub(super) const ERROR: &str = "resume-error";

/// The VM must be stopped. Moving the original saved memory is the commit point:
/// until all its companion files have been copied, the original can still be retried.
pub(super) fn preserve(dir: &Path) -> Result<PathBuf, String> {
    let directory = dir.join(format!(
        "recovery-{:016x}",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(|e| e.to_string())?;
    let copy = || -> Result<(), String> {
        for file in ["disk", "efi-vars", "machine-id", "vm.conf"] {
            crate::ops::clone_file(&dir.join(file), &directory.join(file))?;
        }
        for file in [
            "seed.iso",
            "suspended.apps",
            "ssh_key",
            "ssh_key.pub",
            crate::debian::CHROME_KEYRING_FILE,
        ] {
            let source = dir.join(file);
            if source.try_exists().map_err(|e| e.to_string())? {
                let destination = directory.join(file);
                fs::create_dir_all(destination.parent().unwrap()).map_err(|e| e.to_string())?;
                crate::ops::clone_file(&source, &destination)?;
            }
        }
        fs::rename(dir.join(STATE), directory.join(STATE)).map_err(|e| e.to_string())
    };
    if let Err(error) = copy() {
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }
    clear_markers(dir);
    Ok(directory)
}

pub(super) fn clear_markers(dir: &Path) {
    for marker in [ERROR, "suspended.apps"] {
        if let Err(error) = fs::remove_file(dir.join(marker)) {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("Could not clear {}: {error}", dir.join(marker).display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_boot_preserves_a_matched_set_and_partial_copy_failure_permits_retry() {
        let dir = std::env::temp_dir().join(format!(
            "deskvm-recovery-{:016x}",
            getrandom::u64().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        for file in [
            "disk",
            "efi-vars",
            "vm.conf",
            STATE,
            ERROR,
            "suspended.apps",
        ] {
            fs::write(dir.join(file), file).unwrap();
        }
        assert!(preserve(&dir).is_err());
        assert_eq!(fs::read_to_string(dir.join(STATE)).unwrap(), STATE);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);
        fs::write(dir.join("machine-id"), "machine-id").unwrap();
        let saved = preserve(&dir).unwrap();
        fs::write(dir.join("disk"), "changed").unwrap();
        for file in [
            "disk",
            "efi-vars",
            "vm.conf",
            "machine-id",
            "suspended.apps",
            STATE,
        ] {
            assert_eq!(fs::read_to_string(saved.join(file)).unwrap(), file);
        }
        for file in [STATE, ERROR, "suspended.apps"] {
            assert!(!dir.join(file).exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
