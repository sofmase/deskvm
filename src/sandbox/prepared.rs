//! Sealed offline command and browser images; no tenant state enters this cache.
use super::*;
pub(crate) mod desktop;
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

// The pinned base image has an 8 GiB virtual disk; a requested minimum cannot shrink it.
const DISK_BYTES: u64 = 8 << 30;
const HEADROOM: u64 = 2 << 30;
const FORMAT: u32 = 1;

const FILES: &[(&str, &str)] = &[
    (
        "/usr/local/lib/deskvm/import_project.py",
        include_str!("../../guest/sandbox/import_project.py"),
    ),
    (
        "/usr/local/lib/deskvm/runner.py",
        include_str!("../../guest/sandbox/runner.py"),
    ),
    (
        "/usr/local/lib/deskvm/prepared_start.py",
        include_str!("../../guest/sandbox/prepared_start.py"),
    ),
    (
        "/usr/local/lib/deskvm/prepared_seal.py",
        include_str!("../../guest/sandbox/prepared_seal.py"),
    ),
    (
        "/etc/systemd/system/deskvm-run.socket",
        include_str!("../../guest/sandbox/deskvm-run.socket"),
    ),
    (
        "/etc/systemd/system/deskvm-run@.service",
        include_str!("../../guest/sandbox/deskvm-run@.service"),
    ),
    (
        "/etc/systemd/system/deskvm-workspace-prepare.service",
        include_str!("../../guest/sandbox/deskvm-workspace-prepare.service"),
    ),
    (
        "/etc/systemd/journald.conf.d/deskvm.conf",
        "[Journal]\nStorage=volatile\n",
    ),
    (
        "/etc/systemd/system.conf.d/50-deskvm-prepared.conf",
        include_str!("../../guest/sandbox/prepared-system.conf"),
    ),
];

pub(super) fn enabled(policy: &WorkspacePolicy, outbound: bool) -> bool {
    !outbound && (policy.lightweight
        || (!policy.browser && std::env::var("DESKVM_PREPARED_OS").as_deref() == Ok("1")))
}

fn browser_files() -> String {
    let mut data = String::new();
    browser::write_boot_files(&mut data);
    for (path, content) in [
        ("deskvm-browser.socket", include_str!("../../guest/sandbox/deskvm-browser.socket")),
        ("deskvm-browser@.service", include_str!("../../guest/sandbox/deskvm-browser@.service")),
    ] {
        data.push_str(&format!(
            "  - path: /etc/systemd/system/{path}\n    permissions: '0644'\n    content: |\n{}",
            crate::indent(content)
        ));
    }
    data
}

fn recipe(image_sha: &str, graphical: bool) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"deskvm-prepared-command-v1\0");
    hash.update(image_sha.as_bytes());
    // Bind the builder, bootstrap and validation recipe, not just the guest files.
    hash.update(include_bytes!("prepared.rs"));
    for (path, bytes) in FILES {
        hash.update(path.as_bytes());
        hash.update([0]);
        hash.update(bytes.as_bytes());
        hash.update([0]);
    }
    if graphical {
        hash.update(browser_files().as_bytes());
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn private_dir(path: &Path) -> Result<(), String> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Prepared OS directory must not be a link.".into());
    }
    Ok(())
}

fn sync_dir(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}

fn open_regular(path: &Path, limit: u64) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > limit {
        return Err("Invalid prepared OS component.".into());
    }
    Ok(file)
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    ctime: i64,
    nanos: i64,
}
fn identity(file: &File) -> Result<Identity, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    Ok(Identity {
        dev: meta.dev(),
        ino: meta.ino(),
        size: meta.len(),
        ctime: meta.ctime(),
        nanos: meta.ctime_nsec(),
    })
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    format: u32,
    recipe: String,
    sha256: String,
    identity: Identity,
}

fn clone_verified(current: &Path, expected: &str, destination: &Path) -> Result<(), String> {
    if !fs::symlink_metadata(current)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Prepared OS artifact must be a directory, not a link.".into());
    }
    let mut bytes = Vec::new();
    open_regular(&current.join("receipt.json"), 4096)?
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if receipt.format != FORMAT
        || receipt.recipe != expected
        || receipt.identity.size != DISK_BYTES
        || receipt.sha256.len() != 64
        || !receipt.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Prepared OS recipe or verification receipt changed.".into());
    }
    let mut source = open_regular(&current.join("disk"), DISK_BYTES)?;
    let before = identity(&source)?;
    if before != receipt.identity && template_disk::sha256(&mut source)? != receipt.sha256 {
        return Err("Prepared OS disk checksum changed; no VM was launched.".into());
    }
    if before.size != DISK_BYTES || identity(&source)? != before {
        return Err("Prepared OS disk changed during validation.".into());
    }
    let output = CString::new(destination.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, output.as_ptr(), 0) } != 0 {
        return Err(format!("Prepared OS clone: {}", io::Error::last_os_error()));
    }
    if identity(&source)? != before {
        let _ = fs::remove_file(destination);
        return Err("Prepared OS disk changed while cloning.".into());
    }
    fs::set_permissions(destination, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())
}

fn iso(dir: &Path) -> Result<(), String> {
    crate::run(
        Command::new("hdiutil")
            .args([
                "makehybrid",
                "-quiet",
                "-iso",
                "-joliet",
                "-default-volume-name",
                "cidata",
                "-o",
            ])
            .arg(dir.join("seed.iso"))
            .arg(dir.join("seed")),
    )
    .map(|_| ())
}

pub(super) fn launch_seed(
    dir: &Path,
    baseline: Option<&str>,
    policy: &WorkspacePolicy,
    recipe: &str,
) -> Result<(), String> {
    let seed = dir.join("seed");
    private_dir(&seed)?;
    if let Some(baseline) = baseline {
        fs::hard_link(projects::checked_path(baseline)?, seed.join("baseline.gz"))
            .map_err(|e| e.to_string())?;
    }
    let data =
        serde_json::json!({"schema":1,"recipe":recipe,"read_only":policy.read_only,"env":policy.env,"baseline":baseline});
    fs::write(
        seed.join("launch.json"),
        serde_json::to_vec(&data).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    iso(dir)
}

fn builder_seed(dir: &Path, mac: &str, recipe: &str, nonce: &str, graphical: bool) -> Result<(), String> {
    let seed = dir.join("seed");
    private_dir(&seed)?;
    let mut data = String::from("#cloud-config\nusers:\n  - name: deskvm-runner\n    lock_passwd: true\n    shell: /bin/sh\nssh_pwauth: false\ndisable_root: true\nwrite_files:\n");
    if graphical {
        data = data.replace("ssh_pwauth:", "  - name: deskvm-screen\n    lock_passwd: true\n    shell: /bin/sh\nssh_pwauth:");
        data.push_str(&browser_files());
    }
    let service = format!("[Unit]\nDescription=Seal pristine DeskVM workspace image\nAfter=cloud-final.service\n[Service]\nType=oneshot\nExecStart=/usr/bin/python3 -I /usr/local/lib/deskvm/prepared_seal.py {recipe} {nonce}\nTimeoutStartSec=60\nStandardOutput=tty\nStandardError=tty\nTTYPath=/dev/hvc0\n");
    for (path, content) in FILES.iter().copied().chain([
        ("/usr/local/lib/deskvm/prepared-recipe", recipe),
        ("/etc/systemd/system/deskvm-prepared-seal.service", &service),
    ]) {
        data.push_str(&format!(
            "  - path: {path}\n    permissions: '0644'\n    content: |\n{}",
            crate::indent(content)
        ));
    }
    data.push_str("runcmd:\n  - [systemctl, daemon-reload]\n  - [systemctl, --no-block, start, deskvm-prepared-seal.service]\n");
    for (path, content) in [
        ("user-data", data),
        ("meta-data", format!("instance-id: builder-{nonce}\nlocal-hostname: deskvm-workspace\n")),
        ("network-config", format!("version: 2\nethernets:\n  offline0:\n    match:\n      macaddress: '{mac}'\n    set-name: offline0\n    renderer: networkd\n    dhcp4: false\n    dhcp6: false\n    link-local: []\n    addresses: [192.0.2.1/32]\n")),
    ] {
        fs::write(seed.join(path), content).map_err(|e| e.to_string())?;
    }
    iso(dir)
}

fn confirm_seal(receipt: &str, recipe: &str, nonce: &str) -> Result<(), String> {
    // Require a complete line from this build. Reject mixed, partial, stale
    // and repeated markers even if one marker happens to match.
    let expected = format!("DESKVM-PREPARED {recipe} {nonce}");
    let mut records = receipt
        .split_inclusive('\n')
        .filter(|line| line.contains("DESKVM-PREPARED"));
    let first = records.next().ok_or("Prepared OS builder did not confirm sealing (no marker).")?;
    if records.next().is_some() {
        return Err("Prepared OS builder returned multiple seal markers.".into());
    }
    if first.strip_suffix('\n').map(|s| s.trim_end_matches('\r')) != Some(expected.as_str()) {
        return Err("Prepared OS builder returned an incomplete or mismatched seal marker.".into());
    }
    Ok(())
}

fn build(
    stage: &Path,
    image: &Path,
    image_sha: &str,
    recipe: &str,
    policy: &WorkspacePolicy,
) -> Result<(), String> {
    private_dir(stage)?;
    template_disk::create_pinned(
        image,
        &vms_root().join(".cache/template-disks-v1"),
        &stage.join("disk"),
        DISK_BYTES,
        image_sha,
    )?;
    boot_and_seal(stage, recipe, policy, |mac, nonce| {
        builder_seed(stage, mac, recipe, nonce, policy.browser)
    })
}

fn boot_and_seal(
    stage: &Path,
    recipe: &str,
    policy: &WorkspacePolicy,
    seed: impl FnOnce(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    create_platform_identity(stage)?;
    let mac = random_mac();
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let nonce = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
    seed(&mac, &nonce)?;
    // The sealed base never sees project data or the separately verified browser pack.
    let mut builder = policy.clone();
    builder.browser = false;
    let (config, peer) = configuration(stage, &mac, &builder)?;
    unsafe {
        let serial = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        let attachment = VZFileSerialPortAttachment::initWithURL_append_error(
            VZFileSerialPortAttachment::alloc(),
            &file_url(&stage.join("seal.log")),
            false,
        )
        .map_err(|e| e.localizedDescription().to_string())?;
        serial.setAttachment(Some(&attachment));
        config.setSerialPorts(&NSArray::from_slice(&[
            &*serial as &VZSerialPortConfiguration
        ]));
        config
            .validateWithError()
            .map_err(|e| e.localizedDescription().to_string())?;
    }
    let machine = Machine::start((config, peer))?;
    let outcome: Result<(), String> = (|| {
        let until = Instant::now() + Duration::from_secs(90);
        while unsafe { machine.vm.state() } != VZVirtualMachineState::Stopped {
            if unsafe { machine.vm.state() } == VZVirtualMachineState::Error {
                return Err("Prepared OS builder failed.".into());
            }
            pump(until)?;
        }
        if INTERRUPTED.load(Ordering::Acquire) {
            return Err("Prepared OS builder was canceled.".into());
        }
        Ok(())
    })();
    if outcome.is_err() && unsafe { machine.vm.state() } != VZVirtualMachineState::Stopped {
        // A forced stop never turns this attempt into a successful build.
        let _ = machine.stop();
    }
    // Release all writable attachments before inspecting or publishing the disk.
    drop(machine);
    outcome?;
    // Inspect the serial file only after releasing the VM and its writable
    // attachments. Cancellation and forced stops never reach publication.
    let mut receipt = String::new();
    open_regular(&stage.join("seal.log"), 16384)?
        .read_to_string(&mut receipt)
        .map_err(|e| e.to_string())?;
    if let Some(phase) = receipt.lines().find_map(|s|s.strip_prefix("DESKVM-BUILD-FAILED "))
        .filter(|s| matches!(*s, "media"|"install"|"clean")) {
        return Err(format!("Offline app preparation failed during {phase}. No disk was published."));
    }
    confirm_seal(&receipt, recipe, &nonce)?;
    publish_receipt(stage, recipe)
}

fn publish_receipt(stage: &Path, recipe: &str) -> Result<(), String> {
    fs::set_permissions(stage.join("disk"), fs::Permissions::from_mode(0o400))
        .map_err(|e| e.to_string())?;
    let mut disk = open_regular(&stage.join("disk"), DISK_BYTES)?;
    let id = identity(&disk)?;
    if id.size != DISK_BYTES {
        return Err("Unexpected prepared disk size.".into());
    }
    let sha256 = template_disk::sha256(&mut disk)?;
    if identity(&disk)? != id {
        return Err("Prepared disk changed while sealing.".into());
    }
    if INTERRUPTED.load(Ordering::Acquire) {
        return Err("Prepared OS sealing canceled.".into());
    }
    disk.sync_all().map_err(|e| e.to_string())?;
    for entry in fs::read_dir(stage).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name() == "disk" {
            continue;
        }
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?;
        } else {
            fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        }
    }
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(stage.join("receipt.json"))
        .map_err(|e| e.to_string())?;
    serde_json::to_writer(
        &mut output,
        &Receipt {
            format: FORMAT,
            recipe: recipe.into(),
            sha256,
            identity: id,
        },
    )
    .map_err(|e| e.to_string())?;
    output.sync_all().map_err(|e| e.to_string())?;
    sync_dir(stage)
}

pub(super) fn create(
    image: &Path,
    image_sha: &str,
    destination: &Path,
    policy: &WorkspacePolicy,
) -> Result<String, String> {
    let cache = vms_root().join(if policy.browser {
        ".cache/prepared-browser-v1"
    } else {
        ".cache/prepared-command-v1"
    });
    let recipe = recipe(image_sha, policy.browser);
    with_cache(&cache, &recipe, |stage| build(stage, image, image_sha, &recipe, policy),
        |current| clone_verified(current, &recipe, destination))?;
    Ok(recipe)
}

// Called by short-lived workers. The lock spans construction, publication
// and (for agent workers) cloning. A failed VZ transition keeps the lock
// until the worker exits.
fn with_cache(
    cache: &Path,
    recipe: &str,
    build_once: impl FnOnce(&Path) -> Result<(), String>,
    consume: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    private_dir(cache)?;
    sync_dir(cache.parent().ok_or("Missing cache parent")?)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(cache.join("lock"))
        .map_err(|e| e.to_string())?;
    if !lock.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Invalid prepared OS exclusion.".into());
    }
    let until = Instant::now() + Duration::from_secs(100);
    loop {
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::WouldBlock {
            return Err(io::Error::last_os_error().to_string());
        }
        pump(until)?;
    }
    // Any failure retains the cache exclusion until this CLI/worker exits. A
    // surviving VZ transition must not race a replacement builder's cleanup.
    let lock = std::mem::ManuallyDrop::new(lock);
    let current = cache.join(recipe);
    if !current.exists() {
        // No cache artifact is a live VM disk: all workspaces own independent clones.
        // The stable lock excludes both builders and cloning from old recipes.
        for entry in fs::read_dir(&cache).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let known = (name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()))
                    || name.strip_prefix("build-").is_some_and(|id| {
                        id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
                    });
                if !known {
                    return Err(
                        "Unexpected prepared OS cache directory; preserved for inspection.".into(),
                    );
                }
                fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?;
            }
        }
        sync_dir(&cache)?;
        let path = CString::new(cache.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let info = unsafe { info.assume_init() };
        let available = (info.f_bavail as u64).saturating_mul(info.f_frsize as u64);
        if available < DISK_BYTES + HEADROOM {
            return Err("Prepared OS build needs 10 GiB of free disk headroom.".into());
        }
        let stage = cache.join(format!(
            "build-{:016x}",
            getrandom::u64().map_err(|e| e.to_string())?
        ));
        build_once(&stage)?;
        if INTERRUPTED.load(Ordering::Acquire) {
            return Err("Prepared OS publication canceled.".into());
        }
        let from = CString::new(stage.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let to = CString::new(current.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        sync_dir(&cache)?;
    }
    if INTERRUPTED.load(Ordering::Acquire) {
        return Err("Prepared OS launch canceled.".into());
    }
    consume(&current)?;
    drop(std::mem::ManuallyDrop::into_inner(lock));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_requires_one_complete_framed_receipt() {
        let ok = |text: &str| confirm_seal(text, "recipe", "nonce").is_ok();
        let line = "DESKVM-PREPARED recipe nonce\r\n";
        assert!(ok(line));
        assert!(ok(&format!("\x1b[6n\r\n{line}\x1b[!p")));
        for value in [
            String::new(),
            format!("\x1b[6n{line}"),
            line.trim_end().to_string(),
            format!("{line}{line}"),
            line.replace("nonce", "previous"),
            line.replace("recipe", "other"),
            format!("DESKVM-PREPARED partial\n{line}"),
        ] {
            assert!(!ok(&value));
        }
    }

    #[test]
    fn browser_and_command_recipes_cannot_alias() {
        assert_ne!(recipe("image", false), recipe("image", true));
        assert_ne!(recipe("other", true), recipe("image", true));
        let mut policy = WorkspacePolicy { browser: true, ..Default::default() };
        assert!(!enabled(&policy, false));
        policy.lightweight = true;
        assert!(enabled(&policy, false));
        assert!(!enabled(&policy, true));
    }
}
