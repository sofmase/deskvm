//! Optional browser assets for an offline managed workspace.
use super::*;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

const PACK: &str = "deskvm-workspace-browser-v1.tar";
const PACK_BYTES: u64 = 77_967_360;
const LEGACY_SHA256: &str = "132be15a1e69f98add47e44a66726664219d3c89b87118e1ae055c97aa3cf6e7";
pub(super) const CURRENT_SHA256: &str = "4cdf14bea9d81bf6c0037675bd9d8adeabdb19b110f839b212909960479df4e8";

fn pack_path() -> PathBuf {
    vms_root().join(".cache").join(PACK)
}

pub(super) fn installed() -> bool {
    inspect(&pack_path())
        .is_ok_and(|digest| matches!(digest.as_str(), CURRENT_SHA256 | LEGACY_SHA256))
}

fn inspect(path: &Path) -> Result<String, String> {
    let mut src = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    template_disk::sha256(&mut src)
}

pub(super) fn checked_copy(src: &Path, dst: &Path) -> Result<String, String> {
    let input = File::open(src).map_err(|_| "Install the matching Firefox runtime with deskvm workspace install-browser-runtime FILE.".to_string())?;
    let info = input.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.len() != PACK_BYTES {
        return Err("This browser runtime does not match the DeskVM build.".into());
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        io::copy(&mut input.take(PACK_BYTES + 1), &mut out).map_err(|e| e.to_string())?;
        let digest = inspect(dst)?;
        if !matches!(digest.as_str(), CURRENT_SHA256 | LEGACY_SHA256) {
            return Err("This browser runtime does not match the DeskVM build.".into());
        }
        out.sync_all().map_err(|e| e.to_string())?;
        Ok(digest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(dst);
    }
    result
}

pub(super) fn install(src: &Path) -> Result<(), String> {
    let dst = pack_path();
    fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = dst.with_extension(format!(
        "{}.tmp",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    checked_copy(src, &tmp)?;
    fs::rename(&tmp, &dst)
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
        .map_err(|e| e.to_string())?;
    prepare_volume(None, None)
}

pub(super) fn version() -> Result<String, String> {
    let sha = inspect(&pack_path()).map_err(|_| "Install the managed Firefox runtime before reviewing this template.".to_owned())?;
    if !matches!(sha.as_str(), CURRENT_SHA256 | LEGACY_SHA256) {
        return Err("Unrecognized managed Firefox runtime.".into());
    }
    Ok(sha)
}

pub(super) fn prepare_volume(dest: Option<&Path>, expected: Option<&str>) -> Result<(), String> {
    let pack = pack_path();
    if !pack.is_file() {
        return Err("Install the matching Firefox runtime with deskvm workspace install-browser-runtime FILE.".into());
    }
    let pack_digest = inspect(&pack)?;
    if expected.is_some_and(|v| v != pack_digest) {
        return Err("The managed Firefox runtime changed since template review.".into());
    }
    if !matches!(pack_digest.as_str(), CURRENT_SHA256 | LEGACY_SHA256) {
        return Err("Installed browser pack differs from its pinned checksum.".into());
    }
    let cache = pack
        .parent()
        .unwrap()
        .join(format!("browser-volume-v3-{pack_digest}"));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cache)
        .map_err(|e| e.to_string())?;
    let _lock = template_disk::lock_cache(&cache).map_err(|e| e.to_string())?;
    let image = cache.join("runtime.iso");
    let receipt = cache.join("sha256");
    let reusable = fs::read_to_string(&receipt).is_ok_and(|expected| {
        expected.len() == 64 && inspect(&image).is_ok_and(|digest| digest == expected)
    });
    if !reusable {
        rebuild(&cache, &pack, &pack_digest, &image, &receipt)?;
    }
    if let Some(path) = dest {
        // Give each VM its own inode while sharing immutable APFS blocks.
        crate::ops::clone_file(&image, path)?;
    }
    Ok(())
}

fn rebuild(
    cache: &Path,
    pack: &Path,
    expected: &str,
    image: &Path,
    receipt: &Path,
) -> Result<(), String> {
    // Only verified distribution files enter this cache. A guest never contributes a
    // disk, browser profile, machine identity or project file. The lock also recovers
    // a builder interrupted before either of the two atomic renames.
    let scratch = cache.join("building");
    if scratch.exists() {
        fs::remove_dir_all(&scratch).map_err(|e| e.to_string())?;
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&scratch)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        if checked_copy(pack, &scratch.join("browser.tar"))? != expected {
            return Err("The browser pack changed while preparing the runtime.".into());
        }
        crate::run(
            Command::new("/bin/sh")
                .arg("-ec")
                .arg(include_str!(
                    "../../guest/sandbox/prepare-browser-volume.sh"
                ))
                .current_dir(&scratch),
        )?;
        let built = scratch.join("volume.iso");
        let digest = inspect(&built)?;
        fs::set_permissions(&built, fs::Permissions::from_mode(0o444))
            .map_err(|e| e.to_string())?;
        File::open(&built)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        let record = scratch.join("sha256");
        fs::write(&record, digest).map_err(|e| e.to_string())?;
        fs::rename(built, image).map_err(|e| e.to_string())?;
        fs::rename(record, receipt).map_err(|e| e.to_string())
    })();
    let cleanup = fs::remove_dir_all(&scratch);
    result?;
    cleanup.map_err(|e| e.to_string())
}

pub(super) fn write_seed(seed: &Path, data: &mut String, expected: Option<&str>) -> Result<(), String> {
    prepare_volume(Some(&seed.parent().unwrap().join("browser-runtime.iso")), expected)?;
    write_boot_files(data);
    Ok(())
}

pub(super) fn write_boot_files(data: &mut String) {
    let greetd = "[terminal]\nvt = 7\n[default_session]\ncommand = \"/usr/sbin/agreety\"\nuser = \"_greetd\"\n[initial_session]\ncommand = \"/usr/local/lib/deskvm/browser-start\"\nuser = \"deskvm-screen\"\n";
    for (path, mode, body) in [
        (
            "/etc/xdg/menus/applications.menu",
            "0644",
            include_str!("../../guest/deskvm-coherence/applications.menu"),
        ),
        ("/etc/greetd/config.toml", "0644", greetd),
        (
            "/usr/local/lib/deskvm/browser-start",
            "0755",
            include_str!("../../guest/sandbox/browser-start.sh"),
        ),
        (
            "/usr/local/lib/deskvm/browser-provision",
            "0755",
            include_str!("../../guest/sandbox/browser-provision.sh"),
        ),
        (
            "/usr/local/lib/deskvm/browser-preview.py",
            "0644",
            include_str!("../../guest/sandbox/browser-preview.py"),
        ),
        (
            "/etc/systemd/system/deskvm-preview.service",
            "0644",
            include_str!("../../guest/sandbox/deskvm-preview.service"),
        ),
    ] {
        data.push_str(&format!(
            "  - path: {path}\n    permissions: '{mode}'\n    content: |\n{}",
            crate::indent(body)
        ));
    }
}
