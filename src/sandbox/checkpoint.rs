//! Matched, immutable VM state. Never restore into the checkpoint's writable disks.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

const COMPATIBILITY: &str = "deskvm-offline-efi-vsock-browser-v1";
const STATE: &str = "memory.vzvmsave";
const MAX_COMPONENT: u64 = 16 << 30;
const MAX_MANIFEST: u64 = 65536;
const FILES: &[&str] = &[
    "disk",
    "efi-vars",
    "machine-id",
    "seed.iso",
    "browser-runtime.iso",
    STATE,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub session: String,
    pub run: String,
    pub expires: i64,
    pub owner: String,
    pub pending: Option<String>,
    pub question_digest: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    compatibility: String,
    // Outbound endpoint recovery needs a separate contract before another profile
    // can use this format. A policy's eligible hosts do not enable its network.
    profile: String,
    pub generation: String,
    pub mac: String,
    pub policy: WorkspacePolicy,
    pub baseline: Option<String>,
    pub epoch: i64,
    #[serde(default)]
    pub binding: Option<Binding>,
    parts: BTreeMap<String, Part>,
}

fn regular(path: &Path, limit: u64) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return Err("Checkpoint contains an invalid component.".into());
    }
    Ok(file)
}

fn inspect(path: &Path) -> Result<Part, String> {
    let mut file = regular(path, MAX_COMPONENT)?;
    Ok(Part {
        bytes: file.metadata().map_err(|e| e.to_string())?.len(),
        sha256: template_disk::sha256(&mut file)?,
    })
}

fn path_string(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())
}

fn clone_part(source: &Path, destination: &Path) -> Result<(), String> {
    let mut source = regular(source, MAX_COMPONENT)?;
    let path = path_string(destination)?;
    // Clone the opened regular file. The destination must not already exist.
    if unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, path.as_ptr(), 0) } != 0 {
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EXDEV)) {
            return Err(error.to_string());
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(destination)
            .map_err(|e| e.to_string())?;
        io::copy(&mut source, &mut output).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), String> {
    File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}

impl Manifest {
    fn header(&self) -> Result<(), String> {
        let hex =
            |value: &str, len| value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit());
        let mac = self.mac.split(':').collect::<Vec<_>>();
        if self.compatibility != COMPATIBILITY
            || self.profile != "offline"
            || self.epoch < 1
            || self.epoch == i64::MAX
            || !hex(&self.generation, 32)
            || self.baseline.as_deref().is_some_and(|b| !hex(b, 64))
            || mac.len() != 6
            || mac.iter().any(|p| !hex(p, 2))
            || u8::from_str_radix(mac[0], 16).is_ok_and(|b| b & 1 != 0)
            || self.binding.as_ref().is_some_and(|b| {
                !hex(&b.session, 32)
                    || !hex(&b.run, 32)
                    || b.expires <= 0
                    || !matches!(b.owner.as_str(), "agent" | "human" | "waiting")
                    || b.pending.as_deref().is_some_and(|p| {
                        p.is_empty() || p.len() > 128 || p.chars().any(char::is_control)
                    })
                    || b.question_digest.as_deref().is_some_and(|q| !hex(q, 64))
            })
        {
            return Err(
                "This checkpoint is not compatible with the current workspace runtime.".into(),
            );
        }
        self.policy.validate()
    }
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    record(dir).map(|(manifest, _)| manifest)
}

pub(super) fn record(dir: &Path) -> Result<(Manifest, String), String> {
    if !fs::symlink_metadata(dir)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Checkpoint directory must not be a link.".into());
    }
    let file = regular(&dir.join("manifest.json"), MAX_MANIFEST)?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err("Checkpoint manifest is too large.".into());
    }
    // Parse and bind the very same opened bytes, never a second path lookup.
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    manifest.header()?;
    let required = FILES
        .iter()
        .filter(|name| **name != "browser-runtime.iso" || manifest.policy.browser)
        .copied()
        .collect::<Vec<_>>();
    if manifest.parts.len() != required.len()
        || required
            .iter()
            .any(|name| !manifest.parts.contains_key(*name))
    {
        return Err("Checkpoint components do not match its device configuration.".into());
    }
    if manifest.parts.values().any(|part| {
        part.bytes == 0
            || part.bytes > MAX_COMPONENT
            || part.sha256.len() != 64
            || !part.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    }) {
        return Err("Checkpoint contains an invalid component record.".into());
    }
    Ok((manifest, sessions::digest(&bytes)))
}

fn verify(dir: &Path, manifest: &Manifest) -> Result<(), String> {
    for (name, expected) in &manifest.parts {
        if inspect(&dir.join(name))? != *expected {
            return Err(format!(
                "Checkpoint component {name} changed; the saved set has been preserved."
            ));
        }
    }
    Ok(())
}

pub(super) fn validate(dir: &Path) -> Result<Manifest, String> {
    let manifest = read_manifest(dir)?;
    verify(dir, &manifest)?;
    Ok(manifest)
}

fn publish(stage: &Path, destination: &Path) -> Result<(), String> {
    publish_with(stage, destination, sync_dir)
}

fn publish_with(
    stage: &Path,
    destination: &Path,
    sync_parent: impl Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let from = path_string(stage)?;
    let to = path_string(destination)?;
    sync_dir(stage)?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    // An error here is not proof that no checkpoint was published. Preserve the
    // complete destination for explicit recovery after a failed directory sync.
    sync_parent(
        destination
            .parent()
            .ok_or("Missing checkpoint directory.")?,
    )
}

// Caller must stop new work and fence input first. A failed/timeout transition
// may leave the VM paused or transitioning. Do not grant control or recover it
// until the lifecycle owner establishes its state or retires that worker.
pub(super) fn capture(
    machine: &Machine,
    live: &Path,
    destination: &Path,
    mac: &str,
    policy: &WorkspacePolicy,
    profile: &str,
    baseline: Option<&str>,
    epoch: i64,
    generation: &str,
) -> Result<(), String> {
    capture_bound(
        machine,
        live,
        destination,
        mac,
        policy,
        profile,
        baseline,
        epoch,
        generation,
        None,
    )
}

pub(super) fn capture_bound(
    machine: &Machine,
    live: &Path,
    destination: &Path,
    mac: &str,
    policy: &WorkspacePolicy,
    profile: &str,
    baseline: Option<&str>,
    epoch: i64,
    generation: &str,
    binding: Option<Binding>,
) -> Result<(), String> {
    let mut manifest = Manifest {
        compatibility: COMPATIBILITY.into(),
        profile: profile.into(),
        generation: generation.into(),
        mac: mac.into(),
        policy: policy.clone(),
        baseline: baseline.map(str::to_owned),
        epoch,
        binding,
        parts: BTreeMap::new(),
    };
    manifest.header()?;
    match destination.symlink_metadata() {
        Ok(_) => return Err("Checkpoint already exists.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let stage = destination.with_extension(format!(
        "{}.staging",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        machine.pause()?;
        machine.save(&stage.join(STATE))?;
        for name in FILES
            .iter()
            .filter(|name| **name != "browser-runtime.iso" || policy.browser)
        {
            let output = stage.join(name);
            if *name != STATE {
                clone_part(&live.join(name), &output)?;
            }
            fs::set_permissions(&output, fs::Permissions::from_mode(0o400))
                .map_err(|e| e.to_string())?;
            regular(&output, MAX_COMPONENT)?
                .sync_all()
                .map_err(|e| e.to_string())?;
            manifest.parts.insert((*name).to_owned(), inspect(&output)?);
        }
        let mut record = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o400)
            .open(stage.join("manifest.json"))
            .map_err(|e| e.to_string())?;
        record
            .write_all(&serde_json::to_vec(&manifest).map_err(|e| e.to_string())?)
            .and_then(|_| record.sync_all())
            .map_err(|e| e.to_string())?;
        publish(&stage, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub(super) fn estimate(live: &Path, browser: bool) -> Result<u64, String> {
    let mut bytes = MAX_COMPONENT; // Full save-file ceiling, before compression.
    for name in FILES
        .iter()
        .filter(|name| **name != STATE && (**name != "browser-runtime.iso" || browser))
    {
        bytes = bytes
            .checked_add(
                regular(&live.join(name), MAX_COMPONENT)?
                    .metadata()
                    .map_err(|e| e.to_string())?
                    .len(),
            )
            .ok_or("Checkpoint reservation overflow.")?;
    }
    Ok(bytes)
}

impl Manifest {
    pub(super) fn bytes(&self) -> u64 {
        self.parts.values().map(|p| p.bytes).sum()
    }
}

pub(super) fn attempt(checkpoint: &Path, destination: &Path) -> Result<Manifest, String> {
    attempt_with(checkpoint, destination, clone_part)
}

fn attempt_with(
    checkpoint: &Path,
    destination: &Path,
    copy: impl Fn(&Path, &Path) -> Result<(), String>,
) -> Result<Manifest, String> {
    let manifest = read_manifest(checkpoint)?;
    let checkpoint_path = fs::canonicalize(checkpoint).map_err(|e| e.to_string())?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if fs::canonicalize(parent)
        .map_err(|e| e.to_string())?
        .starts_with(&checkpoint_path)
    {
        return Err("A restore attempt must be outside its immutable checkpoint.".into());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(destination)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        for name in manifest.parts.keys() {
            let path = destination.join(name);
            copy(&checkpoint.join(name), &path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        // Hash the exact copies VZ will open. A valid source followed by an
        // unchecked copy is insufficient. Attempts are disposable, not durable.
        verify(destination, &manifest)?;
        Ok(manifest)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(destination);
    }
    result
}

impl Machine {
    fn pause(&self) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |e: *mut NSError| {
            let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { self.vm.pauseWithCompletionHandler(&handler) };
        wait_for_vm_transition(&rx, Duration::from_secs(15), "pause")
    }
    fn save(&self, path: &Path) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |e: *mut NSError| {
            let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe {
            self.vm
                .saveMachineStateToURL_completionHandler(&file_url(path), &handler)
        };
        wait_for_vm_transition(&rx, Duration::from_secs(90), "save")
    }
    pub(super) fn restore_paused(dir: &Path, manifest: &Manifest) -> Result<Self, String> {
        let (configuration, peer) = configuration(dir, &manifest.mac, &manifest.policy)?;
        if let Some(error) = Self::save_support(&configuration) {
            return Err(error);
        }
        let vm = unsafe {
            VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &configuration)
        };
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |e: *mut NSError| {
            let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe {
            vm.restoreMachineStateFromURL_completionHandler(&file_url(&dir.join(STATE)), &handler)
        };
        wait_for_vm_transition(&rx, Duration::from_secs(90), "restore")?;
        let device = unsafe { vm.socketDevices() }
            .firstObject()
            .and_then(|d| d.downcast::<VZVirtioSocketDevice>().ok())
            .ok_or("Missing restored workspace vsock.")?;
        Ok(Self {
            vm,
            device,
            _isolated_peer: peer,
            park_error: None,
        })
    }
    pub(super) fn resume(&self) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |e: *mut NSError| {
            let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { self.vm.resumeWithCompletionHandler(&handler) };
        wait_for_vm_transition(&rx, Duration::from_secs(30), "resume")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "deskvm-checkpoint-{:016x}",
                getrandom::u64().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn checkpoint(&self, browser: bool) -> PathBuf {
            let dir = self.0.join("checkpoint");
            fs::create_dir(&dir).unwrap();
            let mut policy = WorkspacePolicy::default();
            policy.browser = browser;
            let mut manifest = Manifest {
                compatibility: COMPATIBILITY.into(),
                profile: "offline".into(),
                generation: "a".repeat(32),
                mac: "02:00:00:00:00:01".into(),
                policy,
                baseline: Some("b".repeat(64)),
                epoch: 2,
                binding: None,
                parts: BTreeMap::new(),
            };
            for name in FILES
                .iter()
                .filter(|n| **n != "browser-runtime.iso" || browser)
            {
                let path = dir.join(name);
                fs::write(&path, format!("fixture component {name}")).unwrap();
                manifest
                    .parts
                    .insert((*name).into(), inspect(&path).unwrap());
                fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
            }
            fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            dir
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn writable_attempt_preserves_original_and_never_replaces_existing_destination() {
        for browser in [false, true] {
            let fixture = Fixture::new();
            let checkpoint = fixture.checkpoint(browser);
            let destination = fixture.0.join("attempt");
            let original = validate(&checkpoint).unwrap();
            let copied = attempt(&checkpoint, &destination).unwrap();
            assert_eq!(copied.parts, original.parts);
            assert_eq!(copied.policy.browser, browser);
            assert_eq!(
                fs::metadata(destination.join("disk"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            fs::write(destination.join("disk"), b"restored VM write").unwrap();
            assert!(attempt(&checkpoint, &destination).is_err());
            assert_eq!(
                fs::read(destination.join("disk")).unwrap(),
                b"restored VM write"
            );
            assert_eq!(validate(&checkpoint).unwrap().parts, original.parts);
        }
    }

    #[test]
    fn failed_and_corrupted_copies_are_removed_before_vz_can_open_them() {
        let fixture = Fixture::new();
        let checkpoint = fixture.checkpoint(true);
        for corrupt in [false, true] {
            let destination = fixture.0.join("attempt");
            let calls = std::cell::Cell::new(0);
            let result = attempt_with(&checkpoint, &destination, |source, target| {
                clone_part(source, target)?;
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    if !corrupt {
                        return Err("injected partial copy failure".into());
                    }
                    fs::set_permissions(target, fs::Permissions::from_mode(0o600)).unwrap();
                    fs::write(target, b"copy was corrupted").unwrap();
                }
                Ok(())
            });
            assert!(result.is_err());
            assert!(!destination.exists());
            validate(&checkpoint).unwrap();
        }
    }

    #[test]
    fn invalid_manifests_are_rejected_before_creating_attempts() {
        let fixture = Fixture::new();
        let checkpoint = fixture.checkpoint(false);
        let record = checkpoint.join("manifest.json");
        let original: serde_json::Value =
            serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        for (field, value) in [
            ("compatibility", serde_json::json!("other-runtime")),
            ("profile", serde_json::json!("approved_https")),
            ("generation", serde_json::json!("../other")),
            ("epoch", serde_json::json!(i64::MAX)),
            ("epoch", serde_json::json!(0)),
            ("mac", serde_json::json!("invalid")),
            ("mac", serde_json::json!("ff:ff:ff:ff:ff:ff")),
            ("baseline", serde_json::json!("../other")),
            ("unknown", serde_json::json!(true)),
        ] {
            let mut changed = original.clone();
            changed[field] = value;
            fs::write(&record, changed.to_string()).unwrap();
            assert!(
                attempt(&checkpoint, &fixture.0.join("attempt")).is_err(),
                "{field}"
            );
            assert!(!fixture.0.join("attempt").exists());
        }
        for mutate in 0..4 {
            let mut changed = original.clone();
            match mutate {
                0 => {
                    changed["parts"].as_object_mut().unwrap().remove("seed.iso");
                }
                1 => {
                    changed["parts"]["../escape"] = original["parts"]["disk"].clone();
                }
                2 => {
                    changed["policy"]["browser"] = serde_json::json!(true);
                }
                _ => {
                    changed["parts"]["disk"]["bytes"] = serde_json::json!(MAX_COMPONENT + 1);
                }
            }
            fs::write(&record, changed.to_string()).unwrap();
            assert!(attempt(&checkpoint, &fixture.0.join("attempt")).is_err());
            assert!(!fixture.0.join("attempt").exists());
        }
        let mut oversized = original.to_string();
        oversized.push_str(&" ".repeat(MAX_MANIFEST as usize));
        fs::write(&record, oversized).unwrap();
        assert!(validate(&checkpoint).is_err());
    }

    #[test]
    fn links_missing_and_changed_components_never_become_restore_attempts() {
        let fixture = Fixture::new();
        let checkpoint = fixture.checkpoint(false);
        let alias = fixture.0.join("linked-checkpoint");
        symlink(&checkpoint, &alias).unwrap();
        assert!(validate(&alias).is_err());
        let record = checkpoint.join("manifest.json");
        let original_record = fixture.0.join("manifest-held");
        fs::rename(&record, &original_record).unwrap();
        symlink(&original_record, &record).unwrap();
        assert!(validate(&checkpoint).is_err());
        fs::remove_file(&record).unwrap();
        fs::rename(&original_record, &record).unwrap();

        let disk = checkpoint.join("disk");
        let held = fixture.0.join("disk-held");
        fs::rename(&disk, &held).unwrap();
        for replacement in 0..4 {
            match replacement {
                0 => {} // Missing.
                1 => symlink(&held, &disk).unwrap(),
                2 => fs::write(&disk, b"changed data").unwrap(),
                _ => {
                    let path = path_string(&disk).unwrap();
                    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                }
            }
            assert!(attempt(&checkpoint, &fixture.0.join("attempt")).is_err());
            assert!(!fixture.0.join("attempt").exists());
            if replacement != 0 {
                fs::remove_file(&disk).unwrap();
            }
        }
        fs::rename(&held, &disk).unwrap();
        validate(&checkpoint).unwrap();
    }

    #[test]
    fn publication_is_exclusive_even_for_an_empty_existing_directory() {
        let fixture = Fixture::new();
        let stage = fixture.checkpoint(false);
        let destination = fixture.0.join("published");
        fs::create_dir(&destination).unwrap();
        assert!(publish(&stage, &destination).is_err());
        assert!(stage.exists());
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
        fs::remove_dir(&destination).unwrap();
        publish(&stage, &destination).unwrap();
        assert!(!stage.exists());
        validate(&destination).unwrap();
    }

    #[test]
    fn failed_publication_sync_preserves_complete_checkpoint_and_nested_attempts_are_rejected() {
        let fixture = Fixture::new();
        let stage = fixture.checkpoint(false);
        let destination = fixture.0.join("published");
        assert!(
            publish_with(&stage, &destination, |_| Err(
                "injected parent sync failure".into()
            ))
            .is_err()
        );
        assert!(!stage.exists());
        validate(&destination).unwrap();
        assert!(attempt(&destination, &destination.join("attempt")).is_err());
        assert!(!destination.join("attempt").exists());
        let alias = fixture.0.join("alias");
        symlink(&destination, &alias).unwrap();
        assert!(attempt(&destination, &alias.join("attempt")).is_err());
        assert!(!destination.join("attempt").exists());
        validate(&destination).unwrap();
        attempt(&destination, &fixture.0.join("separate-attempt")).unwrap();
    }
}
