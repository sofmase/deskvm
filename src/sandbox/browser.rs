//! Optional browser assets for an offline managed workspace.
use super::*;
use std::os::unix::fs::OpenOptionsExt;

const PACK: &str = "deskvm-workspace-browser-v1.tar";
const SHA256: &str = "132be15a1e69f98add47e44a66726664219d3c89b87118e1ae055c97aa3cf6e7";

fn pack_path() -> PathBuf {
    vms_root().join(".cache").join(PACK)
}

fn checked_copy(src: &Path, dst: &Path) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let mut source = File::open(src).map_err(|_|"Install the matching Firefox runtime with deskvm workspace install-browser-runtime FILE.".to_string())?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let copy = (|| {
        loop {
            let count = source.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
            output
                .write_all(&buffer[..count])
                .map_err(|e| e.to_string())?;
        }
        let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if digest != SHA256 {
            return Err("This browser runtime does not match the DeskVM build.".into());
        }
        output.sync_all().map_err(|e| e.to_string())
    })();
    if copy.is_err() {
        let _ = fs::remove_file(dst);
    }
    copy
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
        .map_err(|e| e.to_string())
}
pub(super) fn write_seed(seed: &Path, data: &mut String) -> Result<(), String> {
    checked_copy(&pack_path(), &seed.join("browser.tar"))?;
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
    Ok(())
}
