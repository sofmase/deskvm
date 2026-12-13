//! Private, host-observed history. Guest arguments, output and pairing secrets never enter a row.
use super::*;
use crate::sandbox::{GuestResult, INTERRUPTED, Slot, WorkspacePolicy};
use rusqlite::TransactionBehavior;
use std::sync::atomic::Ordering;

#[derive(Debug, Serialize)]
pub(crate) struct Call {
    pub invocation_id: String,
    pub client: Option<String>,
    pub label: Option<String>,
    pub conversation: Option<String>,
    pub call_id: Option<String>,
    pub started: i64,
    pub finished: Option<i64>,
    pub state: String,
    pub exit_code: Option<i32>,
    pub stop_requested: bool,
}

#[derive(Default)]
pub(in crate::sandbox) struct Context<'a> {
    pub key_file: Option<&'a str>,
    pub conversation: Option<&'a str>,
    pub light: bool,
    pub call_id: Option<&'a str>,
}

pub(in crate::sandbox) struct Recording<'a> {
    db: Journal,
    id: &'a str,
    pub policy: WorkspacePolicy,
    pub timeout: Duration,
}

impl<'a> Recording<'a> {
    pub(in crate::sandbox) fn begin(
        id: &'a str,
        context: Context<'_>,
        timeout: Option<Duration>,
    ) -> Result<(Slot, Self)> {
        for value in [context.conversation, context.call_id]
            .into_iter()
            .flatten()
        {
            name(value)?;
            if context.key_file.is_none() {
                return Err(
                    "Conversation and tool-call attribution require a paired client key.".into(),
                );
            }
        }
        let key_digest = context
            .key_file
            .map(|path| {
                fs::read_to_string(path)
                    .map(|token| digest(token.trim().as_bytes()))
                    .map_err(|_| "Could not read the paired client key.")
            })
            .transpose()?;
        let dir = root();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| e.to_string())?;
        let mut db = Journal::open(&dir)?;
        let tx =
            db.0.transaction_with_behavior(TransactionBehavior::Immediate)
                .msg()?;
        let mut policy = WorkspacePolicy::default();
        let client: Option<String> = if let Some(key_digest) = key_digest {
            let (id, config): (String, Option<String>) = tx.query_row(
                "SELECT c.id,p.config FROM clients c LEFT JOIN policies p ON p.client=c.id WHERE c.key_digest=?",
                [key_digest], |r| Ok((r.get(0)?,r.get(1)?))
            ).optional().msg()?.ok_or("Unpaired client.")?;
            if let Some(config) = config {
                policy = serde_json::from_str(&config).map_err(|e| e.to_string())?;
            }
            policy.validate()?;
            if timeout.is_some_and(|t| t.as_secs() > u64::from(policy.max_command_seconds)) {
                return Err("Command timeout exceeds this client's grant.".into());
            }
            // A disposable command always starts empty and offline. Keep resource, time and write limits.
            policy.browser = false;
            policy.outbound = None;
            policy.vault_provider = None;
            policy.template = None;
            Some(id)
        } else {
            None
        };
        if context.light {
            policy.cpus = 1;
            policy.memory_gib = 1;
            policy.lightweight = true;
        }
        policy.validate()?;
        let slot = Slot::acquire(&vms_root().join(".sandboxes"), policy.memory_gib)?;
        tx.execute("UPDATE disposable_calls SET state='interrupted',finished=? WHERE slot=? AND finished IS NULL",
            params![now(), slot.index]).msg()?;
        fs::write(slot.dir.join("invocation"), id).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO disposable_calls(id,slot,client,conversation,call_id,started,state) VALUES(?,?,?,?,?,?,'starting')",
            params![id, slot.index, client, context.conversation, context.call_id, now()],
        ).msg()?;
        tx.commit().msg()?;
        let timeout = timeout.unwrap_or_else(|| {
            Duration::from_secs(u64::from(
                60.min(policy.max_command_seconds)
                    .min(policy.max_ttl_seconds),
            ))
        });
        Ok((
            slot,
            Self {
                db,
                id,
                policy,
                timeout,
            },
        ))
    }

    pub(in crate::sandbox) fn running(&self) -> Result<()> {
        let updated = self.db.0.execute(
            "UPDATE disposable_calls SET state='running' WHERE id=? AND stop_requested=0 AND finished IS NULL",
            [self.id],
        ).msg()?;
        if updated == 1 {
            Ok(())
        } else {
            Err("canceled".into())
        }
    }

    pub(in crate::sandbox) fn watch(&self) -> Result<std::sync::mpsc::Sender<()>> {
        let db = Connection::open_with_flags(
            root().join("workspaces.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .msg()?;
        db.busy_timeout(Duration::from_secs(1)).msg()?;
        let deadline = Instant::now() + Duration::from_secs(u64::from(self.policy.max_ttl_seconds));
        let id = self.id.to_owned();
        let (stop, done) = std::sync::mpsc::channel();
        thread::spawn(move || {
            while matches!(
                done.recv_timeout(Duration::from_millis(180)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let canceled = db.query_row(
                    "SELECT stop_requested FROM disposable_calls WHERE id=?",
                    [&id],
                    |r| r.get::<_, bool>(0),
                );
                if Instant::now() >= deadline || !matches!(canceled, Ok(false)) {
                    INTERRUPTED.store(true, Ordering::Release);
                    break;
                }
            }
        });
        Ok(stop)
    }

    pub(in crate::sandbox) fn finish(&self, result: &Result<GuestResult>) -> Result<()> {
        let (state, code) = match result {
            Ok(g) => ("exited", Some(g.code)),
            Err(e) if e == "deadline exceeded" => ("timed_out", None),
            Err(e) if e == "canceled" => ("canceled", None),
            Err(_) => ("runtime_error", None),
        };
        self.db.0.execute("UPDATE disposable_calls SET state=?,exit_code=?,finished=? WHERE id=? AND finished IS NULL",
            params![state, code, now(), self.id]).msg()?;
        self.db.prune_calls()
    }
}

impl Journal {
    fn prune_calls(&self) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM disposable_calls WHERE rowid IN (SELECT rowid FROM disposable_calls
            WHERE finished IS NOT NULL ORDER BY finished DESC,rowid DESC LIMIT -1 OFFSET 100)",
                [],
            )
            .msg()?;
        Ok(())
    }
    pub(in crate::sandbox::sessions) fn stop_call(&self, id: &str) -> Result<()> {
        let n = self
            .0
            .execute(
                "UPDATE disposable_calls SET stop_requested=1 WHERE id=? AND finished IS NULL",
                [id],
            )
            .msg()?;
        if n == 1 {
            Ok(())
        } else {
            Err("This disposable call is no longer running.".into())
        }
    }

    pub(in crate::sandbox::sessions) fn calls(&self) -> Result<Vec<Call>> {
        let base = vms_root().join(".sandboxes");
        let active = self
            .0
            .prepare("SELECT id,slot FROM disposable_calls WHERE finished IS NULL")
            .msg()?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u8>(1)?)))
            .msg()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .msg()?;
        let mut recovered = false;
        for (id, slot) in active {
            // The kernel releases this lock on process death. A new holder always replaces run-N.
            // Check the invocation marker as well, since retained VMs share these two slots.
            let path = base.join(format!("slot-{slot}.lock"));
            let exists = path.try_exists().map_err(|e| e.to_string())?;
            let lock = if exists {
                Slot::try_lock(&path, false)?
            } else {
                None
            };
            let dir = base.join(format!("run-{slot}"));
            let same = match fs::read_to_string(dir.join("invocation")) {
                Ok(marker) => marker == id,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.to_string()),
            };
            if exists && lock.is_none() && same {
                continue;
            }
            if lock.is_some() && same {
                fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
            }
            self.0.execute("UPDATE disposable_calls SET state='interrupted',finished=? WHERE id=? AND finished IS NULL",
                params![now(), id]).msg()?;
            recovered = true;
        }
        if recovered {
            self.prune_calls()?;
        }
        let mut q = self.0.prepare("SELECT d.id,d.client,c.label,d.conversation,d.call_id,d.started,d.finished,d.state,d.exit_code,d.stop_requested
             FROM disposable_calls d LEFT JOIN clients c ON c.id=d.client ORDER BY d.finished IS NULL DESC,d.rowid DESC LIMIT 102").msg()?;
        q.query_map([], |r| {
            Ok(Call {
                invocation_id: r.get(0)?,
                client: r.get(1)?,
                label: r.get(2)?,
                conversation: r.get(3)?,
                call_id: r.get(4)?,
                started: r.get(5)?,
                finished: r.get(6)?,
                state: r.get(7)?,
                exit_code: r.get(8)?,
                stop_requested: r.get(9)?,
            })
        })
        .msg()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .msg()
    }
}
