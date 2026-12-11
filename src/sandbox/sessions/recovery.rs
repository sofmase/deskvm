//! Explicit owner capture of files from a retired, interrupted workspace.
use super::*;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
mod vm;

const DEADLINE: Duration = Duration::from_secs(115);
const DISK_LIMIT: u64 = 16 << 30;

fn identifier(value: &str) -> Result<()> {
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid file-recovery reference.".into());
    }
    Ok(())
}

fn directory(session: &str, key: &str) -> Result<PathBuf> {
    identifier(key)?;
    Ok(lifecycle::directory(session)?
        .join("file-recovery")
        .join(key))
}

fn private_directory(path: &Path) -> Result<()> {
    // Persist each parent before its storage reservation can commit. Cleanup
    // can then fsync the parent even if the scratch child was never created.
    lifecycle::private_dir(path)
}

pub(super) fn remove_scratch(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    // Also settle reservations from an older/incomplete directory creation.
    // Sync the nearest surviving ancestor to make its missing child durable.
    for ancestor in path.ancestors().skip(1) {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() => {
                return File::open(ancestor)
                    .and_then(|f| f.sync_all())
                    .map_err(|e| e.to_string());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            _ => return Err("Recovery cleanup parent is unavailable or is a link.".into()),
        }
    }
    Err("Recovery cleanup has no surviving parent.".into())
}

// The VM child and its preparation helpers inherit source exclusion. A broker
// crash cannot authorize cleanup while they are using recovery files.
struct Attempt {
    shared: Shared,
    session: String,
    key: String,
    path: PathBuf,
    guard: Option<worker_lock::Guard>,
    child: Option<Child>,
    input: Option<ChildStdin>,
    slot: Option<Slot>,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.input.take();
        if let Some(mut child) = self.child.take() {
            // Signal only the group created for this exact, unreaped child.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let until = Instant::now() + Duration::from_secs(5);
            let retired = loop {
                match child.try_wait() {
                    Ok(Some(_)) => break true,
                    Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(20)),
                    _ => break false,
                }
            };
            if !retired {
                // Preserve files and reservations unless retirement is proven.
                if let Some(slot) = self.slot.take() {
                    std::mem::forget(slot);
                }
                if let Some(guard) = self.guard.take() {
                    std::mem::forget(guard);
                }
                return;
            }
        }
        self.slot.take();
        // Helpers inherit the same open-description lock during preparation.
        // Closing our reference and obtaining a new one proves they retired too.
        self.guard.take();
        let Ok(Some(_retired)) = worker_lock::Guard::acquire(&root(), &self.session) else {
            return;
        };
        if remove_scratch(&self.path).is_ok() {
            let _ = self.shared.lock().unwrap().db.storage_cleaned(
                &self.session,
                "file_recovery",
                &self.key,
            );
        }
    }
}

fn current(shared: &Shared, session: &str, version: i64, until: Instant) -> Result<()> {
    if Instant::now() >= until {
        return Err(
            "File recovery exceeded its time limit. The original disk is preserved.".into(),
        );
    }
    shared
        .lock()
        .unwrap()
        .db
        .recovery_session(session, version)?;
    Ok(())
}

pub(super) fn capture(shared: &Shared, session: &str, version: i64) -> Result<Value> {
    identifier(session)?;
    let until = Instant::now() + DEADLINE;
    let guard = worker_lock::Guard::acquire(&root(),session)?
        .ok_or("The workspace worker has not retired, or file recovery is already running. Retry after it stops." )?;
    let legacy = if guard.is_managed()? {
        None
    } else {
        Some(super::super::capacity::idle_guard(&vms_root().join(".sandboxes"))?
            .ok_or("Retirement of this older workspace cannot be confirmed while another agent VM is running." )?)
    };
    let (s, source, provenance, last_result) = {
        let b = shared.lock().unwrap();
        let s = b.db.recovery_session(session, version)?;
        let (source, provenance) = b.db.recovery_source(session, version)?;
        (s, source, provenance, b.db.latest_harness_result(session)?)
    };
    let metadata = fs::symlink_metadata(&source)
        .map_err(|_|"The disk that reached Ready is unavailable. Recovery will not substitute an older checkpoint.".to_owned())?;
    if !metadata.is_file() || !(1..=DISK_LIMIT).contains(&metadata.len()) {
        return Err("The recovery source is not a regular disk within the 16 GiB limit.".into());
    }
    let key = unique()?;
    let path = directory(session, &key)?;
    private_directory(path.parent().unwrap().parent().unwrap())?;
    private_directory(path.parent().unwrap())?;
    {
        let b = shared.lock().unwrap();
        b.db.reserve_recovery(
            session,
            version,
            &key,
            metadata.len() + (7 << 30),
            lifecycle::free_space()?,
        )?;
    }
    let mut attempt = Attempt {
        shared: shared.clone(),
        session: session.into(),
        key: key.clone(),
        path: path.clone(),
        guard: Some(guard),
        child: None,
        input: None,
        slot: None,
    };
    private_directory(&path)?;
    let source_c =
        std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let destination = path.join("source-disk");
    let destination_c =
        std::ffi::CString::new(destination.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // clonefile is strict CoW; `cp -c` can silently fall back to a full copy.
    // No helper outlives the legacy all-slots barrier held around this syscall.
    if unsafe {
        libc::clonefile(
            source_c.as_ptr(),
            destination_c.as_ptr(),
            1, /* CLONE_NOFOLLOW */
        )
    } != 0
    {
        return Err(format!(
            "Could not create a private copy-on-write recovery disk: {}. The original is preserved.",
            io::Error::last_os_error()
        ));
    }
    drop(legacy);
    current(shared, session, version, until)?;
    attempt.slot = Some(Slot::acquire(&vms_root().join(".sandboxes"), 2)?);
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .args([
            "workspace",
            "recover-worker",
            session,
            &version.to_string(),
            &key,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    attempt.guard.as_ref().unwrap().attach(&mut command);
    attempt.slot.as_ref().unwrap().attach(&mut command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    attempt.input = child.stdin.take();
    let stdout = child.stdout.take().unwrap();
    attempt.child = Some(child);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let reply = frame(&mut BufReader::new(stdout), 14 * 1024 * 1024)
            .and_then(|v| serde_json::from_slice::<Value>(&v).map_err(|e| e.to_string()));
        let _ = tx.send(reply);
    });
    let captured = loop {
        current(shared, session, version, until)?;
        match rx.try_recv() {
            Ok(reply) => break reply?,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err("Recovery worker exited without a capture.".into());
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => thread::sleep(Duration::from_millis(25)),
        }
    };
    // A reply alone is not proof of retirement. Reap before releasing capacity,
    // building a patch or offering anything to the owner.
    loop {
        current(shared, session, version, until)?;
        if let Some(status) = attempt
            .child
            .as_mut()
            .unwrap()
            .try_wait()
            .map_err(|e| e.to_string())?
        {
            attempt.child.take();
            attempt.input.take();
            attempt.slot.take();
            if !status.success() {
                return Err(captured["error"]
                    .as_str()
                    .unwrap_or("Recovery worker failed.")
                    .into());
            }
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    if let Some(error) = captured["error"].as_str() {
        return Err(error.into());
    }
    attempt.guard.take();
    attempt.guard = Some(worker_lock::Guard::acquire(&root(), session)?.ok_or(
        "Recovery helpers are still retiring. The source and private copy are preserved.",
    )?);
    let changes = super::super::projects::review::build(
        s.baseline.as_deref(),
        captured["archive"]
            .as_str()
            .ok_or("Recovery archive is missing.")?,
    )?;
    current(shared, session, version, until)?;
    let review = json!({"capture":unique()?,"review":digest(&changes.patch),"files":changes.paths,
        "patch":String::from_utf8_lossy(&changes.patch),"bytes":changes.patch.len(),"captured_at":now(),
        "last_harness_result":last_result,"recovered":true,"source":provenance,
        "recovery_scope":"Saved project files only. Memory, browser state and unflushed writes are absent. Interrupted operation outcomes remain unknown."});
    {
        let b = shared.lock().unwrap();
        b.db.recovery_session(session, version)?;
        b.db.save_capture(
            session,
            &json!({"workspace":s.review_provenance(),"capture_finished":now(),"review":review}),
        )?;
    }
    Ok(review)
}

pub(super) fn sweep(b: &Broker) -> Result<()> {
    for (session, key) in b.db.recovery_scratch()? {
        let Some(_guard) = worker_lock::Guard::acquire(&root(), &session)? else {
            continue;
        };
        let path = directory(&session, &key)?;
        remove_scratch(&path)?;
        b.db.storage_cleaned(&session, "file_recovery", &key)?;
    }
    Ok(())
}

pub(super) fn worker(session: &str, version: &str, key: &str) -> Result<()> {
    identifier(session)?;
    identifier(key)?;
    let version = version.parse::<i64>().map_err(|e| e.to_string())?;
    let guard =
        std::mem::ManuallyDrop::new(worker_lock::Guard::inherited_recovery(&root(), session)?);
    let slot = std::mem::ManuallyDrop::new(Slot::inherited(&vms_root().join(".sandboxes"))?);
    if unsafe { libc::getpgrp() != libc::getpid() } {
        return Err("Recovery needs its own process group.".into());
    }
    let db = Journal::open(&root())?;
    db.recovery_session(session, version)?;
    if !db
        .recovery_scratch()?
        .contains(&(session.into(), key.into()))
    {
        return Err("Missing recovery storage reservation.".into());
    }
    let (closed, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        use std::io::Read;
        let mut byte = [0];
        let _ = io::stdin().read(&mut byte);
        let _ = closed.send(());
    });
    thread::spawn(move || {
        let _ = rx.recv_timeout(DEADLINE);
        // This child owns its process group. The independent watchdog also
        // bounds synchronous cache locking, downloads and seed construction.
        unsafe {
            libc::kill(-libc::getpgrp(), libc::SIGKILL);
        }
    });
    guard.helper_inheritance(true)?;
    if unsafe { libc::fcntl(slot.as_raw_fd(), libc::F_SETFD, 0) } == -1 {
        return Err(io::Error::last_os_error().to_string());
    }
    let archive = vm::capture(&directory(session, key)?, || {
        guard.helper_inheritance(false)?;
        if unsafe { libc::fcntl(slot.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(())
    })?;
    db.recovery_session(session, version)?;
    send(&mut io::stdout().lock(), &json!({"archive":archive}))
}
