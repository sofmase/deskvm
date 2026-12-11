//! FIFO retained admission using the same reservations as disposable commands.
use super::*;

pub(super) fn reap(b: &mut Broker) {
    let exited = b
        .workers
        .iter()
        .filter_map(|(id, w)| {
            let status = w.child.lock().unwrap().try_wait();
            match status {
                Ok(Some(status)) => Some((id.clone(), format!("VM worker exited: {status}"))),
                Err(error) => Some((id.clone(), format!("VM worker state unavailable: {error}"))),
                Ok(None) => None,
            }
        })
        .collect::<Vec<_>>();
    for (id, reason) in exited {
        if let Err(error) = lost(b, &id, &reason) {
            eprintln!("Workspace worker cleanup: {error}");
        }
    }
}

pub(super) fn admit(shared: &Shared, b: &mut Broker) -> Result<()> {
    for s in b.db.queued()? {
        let slot = match Slot::reserve(&vms_root().join(".sandboxes"), s.policy.memory_gib, true) {
            Ok(Some(slot)) => slot,
            Ok(None) => {
                b.db.queue_detail(
                    &s.session,
                    "Waiting for agent VM capacity. Earlier queued work has priority.",
                )?;
                break;
            }
            Err(error) => {
                b.db.queue_detail(&s.session, &error)?;
                break;
            }
        };
        // Durable admission precedes process creation. A restart can safely keep
        // queued jobs and mark this possibly-started job lost, never launch it twice.
        if b.db.starting(&s.session).is_err() {
            continue;
        }
        let launch = fs::DirBuilder::new()
            .mode(0o700)
            .create(root().join(&s.session))
            .map_err(|e| e.to_string())
            .and_then(|_| Worker::spawn(&s.session, s.policy.browser, slot));
        let worker = match launch {
            Ok(worker) => Arc::new(worker),
            Err(error) => {
                lost(b, &s.session, &error)?;
                continue;
            }
        };
        b.workers.insert(s.session.clone(), worker.clone());
        let broker = shared.clone();
        thread::spawn(move || {
            let result = worker.receive().and_then(|reply| {
                if reply["ready"] == true
                    && let Some(link) = &worker.window
                {
                    link.start(s.version, &s.owner)?;
                }
                Ok(reply)
            });
            let mut b = broker.lock().unwrap();
            if !b.workers.contains_key(&s.session) {
                return;
            }
            if b.db.get(&s.session).is_ok_and(|s| s.expires <= now()) {
                let _ = terminate(&mut b, &s.session, "expired");
                return;
            }
            let ready = match result {
                Ok(reply) if reply["ready"] == true => b.db.ready(&s.session),
                Ok(_) => Err("Guest readiness check failed.".into()),
                Err(error) => Err(error),
            };
            if let Err(error) = ready {
                let _ = lost(&mut b, &s.session, &error);
            }
        });
    }
    Ok(())
}
