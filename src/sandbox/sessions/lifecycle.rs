//! Worker orchestration for durable same-workspace parking and restoration.
use super::*;
use crate::sandbox::checkpoint;
use std::os::unix::ffi::OsStrExt;

fn identifier(id: &str) -> Result<()> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid saved-runtime reference.".into());
    }
    Ok(())
}

pub(super) fn private_dir(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.to_string()),
    }
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Saved-runtime directory must not be a link.".into());
    }
    // A published checkpoint is only durable if its entire newly-created
    // ancestor chain is durable before the working source may be removed.
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())?;
    File::open(path.parent().ok_or("Missing runtime directory parent.")?)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn directory(id: &str) -> Result<PathBuf> {
    identifier(id)?;
    let base = root().join("runtime");
    private_dir(&base)?;
    Ok(base.join(id))
}

fn prepare(id: &str) -> Result<PathBuf> {
    let dir = directory(id)?;
    private_dir(&dir)?;
    for child in ["checkpoints", "attempts"] {
        private_dir(&dir.join(child))?;
    }
    Ok(dir)
}

pub(super) fn checkpoint_path(id: &str, generation: &str) -> Result<PathBuf> {
    identifier(generation)?;
    Ok(directory(id)?
        .join("checkpoints")
        .join(generation)
        .join("checkpoint"))
}

pub(super) fn attempt_path(id: &str, attempt: &str) -> Result<PathBuf> {
    identifier(attempt)?;
    Ok(directory(id)?.join("attempts").join(attempt))
}

fn item_path(id: &str, kind: &str, key: &str) -> Result<PathBuf> {
    match (kind, key) {
        ("source", "live") => Ok(root().join(id)),
        ("checkpoint", _) => Ok(checkpoint_path(id, key)?.parent().unwrap().to_path_buf()),
        ("attempt", _) => attempt_path(id, key),
        _ => Err("Unknown saved-runtime storage entry.".into()),
    }
}

pub(super) fn live_path(id: &str, runtime: Option<&journal::Runtime>) -> Result<PathBuf> {
    match runtime.and_then(|r| r.attempt.as_deref()) {
        Some(attempt) => attempt_path(id, attempt),
        None => Ok(root().join(id)),
    }
}

pub(super) fn free_space() -> Result<u64> {
    let path = std::ffi::CString::new(root().as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let stat = unsafe { stat.assume_init() };
    (stat.f_bavail as u64)
        .checked_mul(stat.f_frsize as u64)
        .ok_or("Free-space size overflow.".into())
}

fn logical_bytes(path: &Path) -> Result<u64> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        return Err("Unexpected workspace storage component.".into());
    }
    let mut bytes = 0u64;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        bytes = bytes
            .checked_add(logical_bytes(&entry.map_err(|e| e.to_string())?.path())?)
            .ok_or("Workspace size overflow.")?;
    }
    Ok(bytes)
}

pub(super) fn matches(
    s: &Session,
    r: &journal::Runtime,
    manifest: &checkpoint::Manifest,
    digest: &str,
) -> Result<()> {
    if r.consumed
        || manifest.generation != r.generation
        || manifest.epoch != r.epoch
        || manifest.binding.as_ref() != Some(&r.binding)
        || manifest.baseline != s.baseline
        || json!(manifest.policy) != json!(s.policy)
        || r.manifest
            .as_deref()
            .is_some_and(|expected| expected != digest)
        || r.binding.session != s.session
        || r.binding.run != s.run
        || r.binding.expires != s.expires
        || r.binding.owner != s.owner
        || r.binding.pending != s.pending
        || r.binding.question_digest != s.question.as_ref().map(|q| super::digest(q.as_bytes()))
        || s.profile != "offline"
    {
        return Err(
            "Saved generation does not match this workspace, policy, owner or deadline.".into(),
        );
    }
    Ok(())
}

pub(super) fn request(
    shared: &Shared,
    mut b: std::sync::MutexGuard<'_, Broker>,
    s: Session,
    action: journal::LifecycleAction,
    request: &str,
    version: i64,
    actor: &str,
) -> Result<Value> {
    if let Some(reply) =
        b.db.transition_replay(&s.session, request, action, actor, version)?
    {
        return Ok(reply);
    }
    match action {
        journal::LifecycleAction::Park => {
            let worker = b
                .workers
                .get(&s.session)
                .ok_or("Workspace VM unavailable.")?
                .clone();
            if worker.window.as_ref().is_some_and(|link| link.is_starting()) {
                return Err("Wait for Firefox to finish opening before parking.".into());
            }
            let runtime = b.db.runtime(&s.session)?;
            let live = live_path(&s.session, runtime.as_ref())?;
            let source = if runtime.as_ref().and_then(|r| r.attempt.as_ref()).is_some() {
                0
            } else {
                logical_bytes(&live)?
            };
            let bytes = checkpoint::estimate(&live, s.policy.browser)?;
            let generation = unique()?;
            let s = b.db.begin_park(
                &s.session,
                request,
                actor,
                version,
                &generation,
                source,
                bytes,
                free_space()?,
            )?;
            let reply = b.db.transition_reply(&s.session, request)?;
            let runtime =
                b.db.runtime(&s.session)?
                    .ok_or("Missing saved-runtime intent.")?;
            let shared = shared.clone();
            thread::spawn(move || {
                let result = (|| {
                    if let Some(link) = &worker.window {
                        link.fence(s.version, "nobody")?;
                    }
                    worker.issue(&WorkerRequest::Park {
                        generation: runtime.generation.clone(),
                        version: s.version,
                    })?;
                    let reply = worker.receive()?;
                    if reply["saved"] != true {
                        return Err(reply["parking_error"]
                            .as_str()
                            .unwrap_or("Checkpoint save was not confirmed.")
                            .to_owned());
                    }
                    let (manifest, digest) =
                        checkpoint::record(&checkpoint_path(&s.session, &runtime.generation)?)?;
                    matches(&s, &runtime, &manifest, &digest)?;
                    Ok((digest, manifest.bytes()))
                })();
                let mut b = shared.lock().unwrap();
                if !b
                    .workers
                    .get(&s.session)
                    .is_some_and(|w| Arc::ptr_eq(w, &worker))
                {
                    return;
                }
                match result {
                    Ok((digest, bytes)) => {
                        if b.db
                            .checkpoint_published(&s.session, &runtime.generation, &digest, bytes)
                            .is_ok()
                        {
                            b.workers.remove(&s.session);
                            worker.kill();
                        }
                    }
                    Err(error) => {
                        // A save error may follow successful publication. Retire
                        // this exact fenced worker so recovery can validate the
                        // preserved generation; do not End or consume it here.
                        let _ = b.db.lifecycle_failed(
                            &s.session,
                            &runtime.generation,
                            runtime.attempt.as_deref(),
                            s.version,
                            &error,
                        );
                        b.workers.remove(&s.session);
                        worker.kill();
                    }
                }
            });
            Ok(reply)
        }
        journal::LifecycleAction::Resume => {
            b.db.begin_resume(&s.session, request, actor, version)?;
            // The accepted request is durable even if admission needs another sweep.
            if let Err(error) = scheduler::admit(shared, &mut b) {
                eprintln!("Resume admission: {error}");
            }
            b.db.transition_reply(&s.session, request)
        }
        journal::LifecycleAction::CancelResume => {
            if b.db.cancel_resume(&s.session, request, actor, version)? {
                if let Some(worker) = b.workers.remove(&s.session) {
                    worker.kill();
                }
            }
            b.db.transition_reply(&s.session, request)
        }
    }
}

pub(super) fn save(
    machine: &Machine,
    live: &Path,
    mac: &str,
    id: &str,
    generation: &str,
    version: i64,
) -> Result<()> {
    let db = Journal::open(&root())?;
    let s = db.get(id)?;
    let runtime = db.runtime(id)?.ok_or("Missing checkpoint intent.")?;
    if s.phase != "parking"
        || s.version != version
        || s.expires <= now()
        || runtime.generation != generation
        || runtime.consumed
    {
        return Err("Workspace changed before checkpoint capture.".into());
    }
    if let Some(error) = &machine.park_error {
        return Err(error.clone());
    }
    let directory = prepare(id)?.join("checkpoints").join(generation);
    private_dir(&directory)?;
    checkpoint::capture_bound(
        machine,
        live,
        &directory.join("checkpoint"),
        mac,
        &s.policy,
        &s.profile,
        s.baseline.as_deref(),
        version,
        generation,
        Some(runtime.binding),
    )
}

pub(super) fn restore(s: &Session) -> Result<(Machine, PathBuf, String)> {
    let db = Journal::open(&root())?;
    let runtime = db.runtime(&s.session)?.ok_or("Missing restore intent.")?;
    if s.phase != "restoring" || s.expires <= now() {
        return Err("Restore request is no longer available.".into());
    }
    prepare(&s.session)?;
    let original = checkpoint_path(&s.session, &runtime.generation)?;
    let (record, digest) = checkpoint::record(&original)?;
    matches(s, &runtime, &record, &digest)?;
    let attempt = attempt_path(
        &s.session,
        runtime
            .attempt
            .as_deref()
            .ok_or("Missing restore attempt.")?,
    )?;
    let manifest = checkpoint::attempt(&original, &attempt)?;
    if json!(manifest) != json!(record) {
        return Err("Checkpoint manifest changed while creating the attempt.".into());
    }
    // Never call prepare() for a restored VM: it would replace its matched disks,
    // machine identity, seed or MAC. The attempt was validated before VZ opens it.
    let machine = Machine::restore_paused(&attempt, &manifest)?;
    Ok((machine, attempt, manifest.mac))
}

pub(super) fn remove(path: &Path) -> Result<()> {
    remove_with(path, |parent| File::open(parent).and_then(|file|file.sync_all()).map_err(|e|e.to_string()))
}

fn remove_with(path: &Path, sync_parent: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    // The ledger may forget these bytes only after the directory entry's
    // deletion is durable, including a retry after deletion but before sync.
    sync_parent(path.parent().ok_or("Missing storage parent.")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletion_requires_parent_sync_even_when_a_retry_finds_no_entry() {
        let dir=std::env::temp_dir().join(format!("deskvm-runtime-delete-{}",unique().unwrap()));
        fs::create_dir(&dir).unwrap();
        let path=dir.join("attempt");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("retained"),b"saved").unwrap();
        assert!(remove_with(&path, |_|Err("simulated parent sync failure".into())).is_err());
        assert!(!path.exists());
        assert!(remove_with(&path, |_|Err("still cannot sync".into())).is_err());
        remove(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}

pub(super) fn sweep(shared: &Shared, b: &mut Broker) -> Result<()> {
    for s in b.db.recovery_candidates()? {
        if b.recovering.contains(&s.session) {
            continue;
        }
        if b.recovery_retry
            .get(&s.session)
            .is_some_and(|next| *next > Instant::now())
        {
            continue;
        }
        let Some(guard) = worker_lock::Guard::acquire(&root(), &s.session)? else {
            continue;
        };
        let Some(runtime) = b.db.runtime(&s.session)? else {
            continue;
        };
        if runtime.consumed {
            continue;
        }
        if let Some(worker) = b.workers.remove(&s.session) {
            worker.kill();
        }
        let items = b.db.storage_items(&s.session)?;
        b.recovering.insert(s.session.clone());
        let shared = shared.clone();
        thread::spawn(move || {
            let _guard = guard;
            let mut removed = Vec::new();
            let mut validated = false;
            let result: Result<(String, u64)> = (|| {
                let path = checkpoint_path(&s.session, &runtime.generation)?;
                let manifest = checkpoint::validate(&path)?;
                let (record, digest) = checkpoint::record(&path)?;
                if json!(record) != json!(manifest) {
                    return Err("Checkpoint changed while verifying retirement.".into());
                }
                matches(&s, &runtime, &manifest, &digest)?;
                prepare(&s.session)?;
                private_dir(path.parent().ok_or("Missing generation directory.")?)?;
                private_dir(&path)?;
                validated = true;
                for (kind, key, _) in &items {
                    if kind == "checkpoint" && key == &runtime.generation {
                        continue;
                    }
                    remove(&item_path(&s.session, kind, key)?)?;
                    removed.push((kind.clone(), key.clone()));
                }
                Ok((digest, manifest.bytes()))
            })();
            let mut b = shared.lock().unwrap();
            b.recovering.remove(&s.session);
            for (kind, key) in removed {
                let _ = b.db.storage_cleaned(&s.session, &kind, &key);
            }
            let current = b.db.get(&s.session);
            if !current.is_ok_and(|v| {
                v.version == s.version
                    && matches!(v.phase.as_str(), "parking" | "recovery_pending")
                    && v.expires > now()
            }) {
                return;
            }
            match result {
                Ok((digest, bytes)) => {
                    b.recovery_retry.remove(&s.session);
                    let result =
                        b.db.checkpoint_published(&s.session, &runtime.generation, &digest, bytes)
                            .and_then(|_| {
                                b.db.retired_parked(&s.session, &runtime.generation, s.version)
                            });
                    if let Err(error) = result {
                        eprintln!("Checkpoint retirement: {error}");
                    }
                }
                Err(error) => {
                    if !validated {
                        // Do not silently retry or restore an invalid generation.
                        // Retain every remaining file and its storage charge.
                        let _ = b.db.lost(
                            &s.session,
                            &format!(
                                "Saved workspace could not be validated. Files retained: {error}"
                            ),
                        );
                    } else {
                        b.recovery_retry
                            .insert(s.session.clone(), Instant::now() + Duration::from_secs(30));
                        let _ = b.db.lifecycle_failed(
                            &s.session,
                            &runtime.generation,
                            runtime.attempt.as_deref(),
                            s.version,
                            &error,
                        );
                    }
                }
            }
        });
    }
    Ok(())
}
