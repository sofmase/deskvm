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
    enforce_runs(b)?;
    for s in b.db.queued()? {
        if s.deadlines.closed() && !s.retained() {
            continue;
        }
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
        // Admission and attempt storage precede process creation. A restored
        // attempt remains private until readiness atomically consumes its save.
        let restoring = s.phase == "resume_queued";
        if restoring {
            let admission = lifecycle::free_space()
                .and_then(|free| b.db.start_restore(&s.session, &unique()?, free));
            if let Err(error) = admission {
                b.db.queue_detail(&s.session, &error)?;
                break;
            }
        } else if b.db.starting(&s.session).is_err() {
            continue;
        }
        let runtime = if restoring {
            b.db.runtime(&s.session)?
        } else {
            None
        };
        let launch = (|| {
            if !restoring {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(root().join(&s.session))
                    .map_err(|e| e.to_string())?;
            }
            Worker::spawn(&s.session, s.policy.browser, slot)
        })();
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
                    link.start(
                        s.version,
                        if matches!(s.owner.as_str(), "agent" | "human") {
                            &s.owner
                        } else {
                            "nobody"
                        },
                    )?;
                }
                Ok(reply)
            });
            let mut b = broker.lock().unwrap();
            if !b
                .workers
                .get(&s.session)
                .is_some_and(|w| Arc::ptr_eq(w, &worker))
            {
                return;
            }
            if b.db.get(&s.session).is_ok_and(|s| s.expires <= now()) {
                let _ = terminate(&mut b, &s.session, "expired");
                return;
            }
            let ready = match result {
                Ok(reply) if reply["ready"] == true => {
                    b.db.capabilities(&s.session, reply["park_error"].as_str())
                        .and_then(|_| {
                            if let Some(runtime) = runtime {
                                b.db.restored_ready(
                                    &s.session,
                                    &runtime.generation,
                                    runtime
                                        .attempt
                                        .as_deref()
                                        .ok_or("Missing restore attempt.")?,
                                    s.version,
                                )
                            } else {
                                b.db.ready(&s.session)
                            }
                        })
                }
                Ok(_) => Err("Guest readiness check failed.".into()),
                Err(error) => Err(error),
            };
            if let Err(error) = ready {
                let _ = lost(&mut b, &s.session, &error);
            } else if let Err(error) = enforce_runs(&mut b) {
                eprintln!("Run cutoff after readiness: {error}");
            }
        });
    }
    Ok(())
}
