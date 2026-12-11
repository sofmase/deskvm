//! Admission shared by retained workers and disposable commands in one library.
use super::*;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    pub max_vms: u8,
    pub memory_gib: u64,
}
fn physical_gib() -> u64 {
    (objc2_foundation::NSProcessInfo::processInfo().physicalMemory() / (1 << 30)).max(4)
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_vms: 2,
            memory_gib: (physical_gib() / 2).clamp(2, 8),
        }
    }
}
impl Limits {
    fn validate(&self) -> Result<(), String> {
        if !(1..=2).contains(&self.max_vms) || !(2..=Self::maximum()).contains(&self.memory_gib) {
            return Err(format!(
                "Choose 1–2 agent VMs and 2–{} GiB of guest RAM for this library.",
                Self::maximum()
            ));
        }
        Ok(())
    }
    fn maximum() -> u64 {
        physical_gib().saturating_sub(2).clamp(2, 8)
    }
    pub(super) fn read(root: &Path) -> Result<Self, String> {
        let result = match fs::read(root.join("limits.json")) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|e| format!("Invalid agent capacity settings: {e}"))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.to_string()),
        };
        result.validate()?;
        Ok(result)
    }
}

fn prepare_root(root: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)
        .map_err(|e| e.to_string())
}
fn atomic_json(root: &Path, name: &str, data: &impl Serialize) -> Result<(), String> {
    let tmp = root.join(format!(
        "capacity-{:016x}.tmp",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut f, data).map_err(|e| e.to_string())?;
        f.sync_all()
            .and_then(|_| fs::rename(&tmp, root.join(name)))
            .map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn queue(root: &Path) -> Result<(u64, u64), String> {
    let db = root
        .parent()
        .ok_or("Invalid library capacity directory.")?
        .join(".workspaces/workspaces.sqlite");
    if !db.exists() {
        return Ok((0, 0));
    }
    let connection =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    connection.query_row("SELECT count(*),COALESCE(max(COALESCE(json_extract(p.config,'$.memory_gib'),2)),0) FROM sessions s JOIN clients c ON c.id=s.client LEFT JOIN policies p ON p.client=s.client WHERE phase IN ('queued','resume_queued') AND expires>unixepoch() AND c.key_digest!=('revoked-'||c.id)", [], |r|Ok((r.get::<_,i64>(0)? as u64,r.get::<_,i64>(1)? as u64))).map_err(|e|e.to_string())
}
fn owner_running(root: &Path) -> Result<bool, String> {
    let path = root
        .parent()
        .ok_or("Invalid library capacity directory.")?
        .join(".workspaces/owner.lock");
    if !path.exists() {
        return Ok(false);
    }
    Ok(Slot::try_lock(&path, false)?.is_none())
}
struct Occupancy {
    count: u8,
    memory: u64,
    free: Vec<(u8, File)>,
}
fn occupancy(root: &Path) -> Result<Occupancy, String> {
    let mut result = Occupancy {
        count: 0,
        memory: 0,
        free: Vec::new(),
    };
    for index in 0..2 {
        if let Some(file) = Slot::try_lock(&root.join(format!("slot-{index}.lock")), true)? {
            result.free.push((index, file));
        } else {
            // Legacy/unknown locked reservations may use the full per-VM ceiling.
            let memory = fs::read(root.join(format!("slot-{index}.json")))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|v| v["memory_gib"].as_u64())
                .filter(|v| (2..=4).contains(v))
                .unwrap_or(4);
            result.count += 1;
            result.memory += memory;
        }
    }
    Ok(result)
}
pub(super) fn configure(
    root: &Path,
    settings: Option<Limits>,
) -> Result<serde_json::Value, String> {
    prepare_root(root)?;
    let _guard = Slot::try_lock(&root.join("admission.lock"), true)?
        .ok_or("Agent capacity is being updated. Retry.")?;
    let used = occupancy(root)?;
    let (queued, max_queued) = queue(root)?;
    let limits = if let Some(settings) = settings {
        settings.validate()?;
        if used.count > settings.max_vms
            || used.memory > settings.memory_gib
            || max_queued > settings.memory_gib
        {
            return Err(
                "End or cancel work that exceeds the new budget before reducing capacity.".into(),
            );
        }
        atomic_json(root, "limits.json", &settings)?;
        settings
    } else {
        Limits::read(root)?
    };
    Ok(
        serde_json::json!({"limits":limits,"used_vms":used.count,"used_memory_gib":used.memory,
        "queued":queued,"max_memory_gib":Limits::maximum(),"scope":"agent VMs in this library"}),
    )
}

// Legacy workers have no per-workspace exclusion. Hold the admission lock and
// every slot until their disks are removed; checking occupancy alone races a
// new VM. Nonblocking acquisition leaves cleanup pending while any VM survives.
pub(super) fn idle_guard(root: &Path) -> Result<Option<Vec<File>>, String> {
    prepare_root(root)?;
    let mut locks = Vec::new();
    for name in ["admission.lock", "slot-0.lock", "slot-1.lock"] {
        let Some(lock) = Slot::try_lock(&root.join(name), true)? else {
            return Ok(None);
        };
        locks.push(lock);
    }
    Ok(Some(locks))
}

pub(super) struct Slot {
    pub(super) index: u8,
    pub(super) dir: PathBuf,
    lock: File,
}
impl Slot {
    pub(super) fn try_lock(path: &Path, create: bool) -> Result<Option<File>, String> {
        let file = OpenOptions::new()
            .write(true)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(file));
        }
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(e.to_string())
        }
    }
    pub(super) fn acquire(root: &Path, memory: u64) -> Result<Self, String> {
        Self::reserve(root, memory, false)?.ok_or(
            "Agent VM capacity is busy or reserved for queued work. Retry after a run finishes."
                .into(),
        )
    }
    pub(super) fn reserve(
        root: &Path,
        memory: u64,
        retained: bool,
    ) -> Result<Option<Self>, String> {
        prepare_root(root)?;
        let Some(_guard) = Self::try_lock(&root.join("admission.lock"), true)? else {
            return Ok(None);
        };
        let limits = Limits::read(root)?;
        if !(2..=4).contains(&memory) || memory > limits.memory_gib {
            return Err(format!(
                "This VM requires {memory} GiB; the library's agent RAM budget is {} GiB.",
                limits.memory_gib
            ));
        }
        if !retained && owner_running(root)? && queue(root)?.0 > 0 {
            return Ok(None);
        }
        let mut used = occupancy(root)?;
        if used.count >= limits.max_vms || used.memory + memory > limits.memory_gib {
            return Ok(None);
        }
        let Some((index, lock)) = used.free.drain(..).next() else {
            return Ok(None);
        };
        let dir = root.join(format!("run-{index}"));
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| e.to_string())?;
        atomic_json(
            root,
            &format!("slot-{index}.json"),
            &serde_json::json!({"memory_gib":memory}),
        )?;
        Ok(Some(Self { index, dir, lock }))
    }
    pub(super) fn attach(&self, command: &mut Command) {
        let fd = self.lock.as_raw_fd();
        command
            .env("DESKVM_WORKSPACE_SLOT_FD", fd.to_string())
            .env("DESKVM_WORKSPACE_SLOT_INDEX", self.index.to_string());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    pub(super) fn inherited(root: &Path) -> Result<File, String> {
        let fd = std::env::var("DESKVM_WORKSPACE_SLOT_FD")
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|n| *n >= 3)
            .ok_or("Missing reserved VM capacity.")?;
        let index = std::env::var("DESKVM_WORKSPACE_SLOT_INDEX")
            .ok()
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|n| *n < 2)
            .ok_or("Invalid capacity slot.")?;
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error().to_string());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let actual = file.metadata().map_err(|e| e.to_string())?;
        let expected =
            fs::metadata(root.join(format!("slot-{index}.lock"))).map_err(|e| e.to_string())?;
        if actual.dev() != expected.dev() || actual.ino() != expected.ino() {
            return Err("Capacity reservation changed.".into());
        }
        Ok(file)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        // Closing releases our reference. LOCK_UN would also unlock the inherited
        // worker reference and allow overlapping VMs after a broker teardown.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reservation_survives_a_duplicate_and_unknown_ram_is_conservative() {
        let root = std::env::temp_dir()
            .join(format!(
                "deskvm-capacity-{:016x}",
                getrandom::u64().unwrap()
            ))
            .join(".sandboxes");
        configure(
            &root,
            Some(Limits {
                max_vms: 2,
                memory_gib: 4,
            }),
        )
        .unwrap();
        let acquire = |memory| {
            // Other parallel tests spawn subprocesses. A fork can briefly
            // inherit close-on-exec descriptors until its exec completes.
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(slot) = Slot::reserve(&root, memory, true).unwrap() {
                    break slot;
                }
                assert!(
                    Instant::now() < deadline,
                    "released reservation stayed occupied"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let first = acquire(2);
        let inherited = first.lock.try_clone().unwrap();
        assert!(idle_guard(&root).unwrap().is_none());
        fs::write(root.join(format!("slot-{}.json", first.index)), b"broken").unwrap();
        assert!(Slot::reserve(&root, 2, true).unwrap().is_none());
        drop(first);
        assert!(idle_guard(&root).unwrap().is_none());
        assert!(Slot::reserve(&root, 2, true).unwrap().is_none());
        drop(inherited);
        let replacement = acquire(4);
        let deadline = Instant::now() + Duration::from_secs(2);
        let error = loop {
            let error = configure(
                &root,
                Some(Limits {
                    max_vms: 1,
                    memory_gib: 2,
                }),
            )
            .unwrap_err();
            if !error.contains("being updated") {
                break error;
            }
            assert!(Instant::now() < deadline, "admission lock stayed occupied");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(error.contains("reducing capacity"), "{error}");
        drop(replacement);
        let deadline = Instant::now() + Duration::from_secs(2);
        let guard = loop {
            if let Some(guard) = idle_guard(&root).unwrap() { break guard; }
            assert!(Instant::now() < deadline, "idle pool stayed occupied");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(Slot::reserve(&root, 2, true).unwrap().is_none());
        // Legacy cleanup holds both slots, even if configured capacity is one.
        for index in 0..2 {
            assert!(Slot::try_lock(&root.join(format!("slot-{index}.lock")), false).unwrap().is_none());
        }
        drop(guard);
        drop(acquire(2));
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }
}
