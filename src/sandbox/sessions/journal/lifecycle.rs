//! Durable transitions are committed before dispatch; a consumed generation is never replayable.
use super::*;
use crate::sandbox::checkpoint::Binding;

const HEADROOM: u64 = 1 << 30;

fn unsigned(row: &rusqlite::Row, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Park,
    Resume,
    CancelResume,
}
impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Park => "park",
            Self::Resume => "resume",
            Self::CancelResume => "cancel_resume",
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::sandbox::sessions) struct Runtime {
    pub generation: String,
    pub epoch: i64,
    pub binding: Binding,
    pub manifest: Option<String>,
    pub consumed: bool,
    pub attempt: Option<String>,
    pub request: String,
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS workspace_queue(seq INTEGER PRIMARY KEY AUTOINCREMENT,session TEXT NOT NULL UNIQUE REFERENCES sessions(id));
        INSERT OR IGNORE INTO workspace_queue(session) SELECT id FROM sessions WHERE phase IN ('queued','resume_queued') ORDER BY rowid;
        CREATE TABLE IF NOT EXISTS workspace_capabilities(session TEXT PRIMARY KEY REFERENCES sessions(id),park_error TEXT);
        CREATE TABLE IF NOT EXISTS workspace_runtime(session TEXT PRIMARY KEY REFERENCES sessions(id),generation TEXT NOT NULL,epoch INTEGER NOT NULL,binding TEXT NOT NULL,manifest TEXT,consumed INTEGER NOT NULL DEFAULT 0,attempt TEXT,request TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS workspace_transitions(session TEXT NOT NULL REFERENCES sessions(id),id TEXT NOT NULL,action TEXT NOT NULL,hash TEXT NOT NULL,status TEXT NOT NULL,PRIMARY KEY(session,id));
        CREATE TABLE IF NOT EXISTS workspace_storage(session TEXT NOT NULL REFERENCES sessions(id),kind TEXT NOT NULL,key TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes>=0),PRIMARY KEY(session,kind,key));
        CREATE TABLE IF NOT EXISTS workspace_storage_limit(singleton INTEGER PRIMARY KEY CHECK(singleton=1),bytes INTEGER NOT NULL CHECK(bytes>0));
        INSERT OR IGNORE INTO workspace_storage_limit VALUES(1,137438953472);
        COMMIT;").msg()
}

pub(super) fn enqueue(tx: &Connection, id: &str) -> Result<()> {
    tx.execute("INSERT INTO workspace_queue(session) VALUES(?)", [id])
        .msg()?;
    Ok(())
}

pub(super) fn ended(tx: &Connection, id: &str) -> Result<()> {
    tx.execute("DELETE FROM workspace_queue WHERE session=?", [id])
        .msg()?;
    tx.execute(
        "UPDATE workspace_runtime SET consumed=1 WHERE session=?",
        [id],
    )
    .msg()?;
    tx.execute(
        "UPDATE workspace_transitions SET status='ended' WHERE session=? AND status='pending'",
        [id],
    )
    .msg()?;
    Ok(())
}

pub(super) fn restart(tx: &Connection) -> Result<()> {
    tx.execute("UPDATE workspace_transitions SET status='failed' WHERE status='pending' AND action='resume' AND session IN (SELECT id FROM sessions WHERE phase='restoring')", []).msg()?;
    tx.execute("UPDATE sessions SET phase='recovery_pending',version=version+1,detail='Library restarted. Waiting for worker retirement before checking the saved generation.' WHERE phase IN ('parking','restoring','recovery_pending')", []).msg()?;
    Ok(())
}

pub(super) fn reserve(tx: &Connection, id: &str, items: &[(&str, &str, u64)], free: u64) -> Result<()> {
    for (kind, key, bytes) in items {
        if *bytes > i64::MAX as u64 {
            return Err("Storage reservation is too large.".into());
        }
        tx.execute(
            "INSERT OR IGNORE INTO workspace_storage VALUES(?,?,?,?)",
            params![id, kind, key, *bytes as i64],
        )
        .msg()?;
    }
    let (used, limit): (u64,u64) = tx.query_row("SELECT (SELECT COALESCE(sum(bytes),0) FROM workspace_storage),bytes FROM workspace_storage_limit WHERE singleton=1",[],|r|Ok((unsigned(r,0)?,unsigned(r,1)?))).msg()?;
    if used > limit {
        return Err(
            "Saved-workspace storage budget is full. End retained work or increase the budget."
                .into(),
        );
    }
    // Conservative: existing charges are not subtracted from the filesystem's
    // used bytes. Retained copies and future CoW writes stay covered after restart.
    if used
        .checked_add(HEADROOM)
        .is_none_or(|required| required > free)
    {
        return Err("Insufficient free space for saved workspaces, restore attempts and copy-on-write growth.".into());
    }
    Ok(())
}

fn fingerprint(action: Action, actor: &str, version: i64) -> Result<String> {
    Ok(digest(
        &serde_json::to_vec(&(action, actor, version)).map_err(|e| e.to_string())?,
    ))
}

fn current(tx: &Connection, s: &Session, actor: &str, version: i64) -> Result<()> {
    if s.version != version
        || s.expires <= now()
        || s.owner == "taking"
        || (actor != "owner" && (s.owner != "agent" || s.deadlines.closed()))
    {
        return Err(
            "Control changed or the workspace expired; reconnect before changing its lifecycle."
                .into(),
        );
    }
    let permitted: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client WHERE s.id=? AND s.version=? AND s.phase=? AND s.owner=? AND s.expires>unixepoch() AND c.key_digest!=('revoked-'||c.id))",params![s.session,version,s.phase,s.owner],|r|r.get(0)).msg()?;
    if !permitted {
        return Err("Workspace access ended.".into());
    }
    Ok(())
}

fn begin(
    tx: &Connection,
    s: &Session,
    id: &str,
    action: Action,
    actor: &str,
    version: i64,
) -> Result<()> {
    name(id)?;
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM workspace_transitions WHERE session=?",
            [&s.session],
            |r| r.get(0),
        )
        .msg()?;
    // One automatic cancellation can be needed even after the caller has
    // exhausted its request quota. It must never block expiry of other VMs.
    let cutoff = matches!(action, Action::CancelResume) && actor == "owner" && s.deadlines.closed();
    if count >= 512 && !cutoff {
        return Err("This workspace has reached its lifecycle request limit.".into());
    }
    tx.execute(
        "INSERT INTO workspace_transitions VALUES(?,?,?,?,'pending')",
        params![
            s.session,
            id,
            action.name(),
            fingerprint(action, actor, version)?
        ],
    )
    .msg()?;
    event(
        tx,
        &s.session,
        action.name(),
        &json!({"request":id,"version":version+1}),
    )
}

impl Journal {
    pub(in crate::sandbox::sessions) fn capabilities(
        &self,
        id: &str,
        error: Option<&str>,
    ) -> Result<()> {
        self.0.execute("INSERT INTO workspace_capabilities VALUES(?,?) ON CONFLICT(session) DO UPDATE SET park_error=excluded.park_error",params![id,error]).msg()?;
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn storage(&self, gib: Option<u64>) -> Result<Value> {
        let tx = self.0.unchecked_transaction().msg()?;
        let used: u64 = tx
            .query_row(
                "SELECT COALESCE(sum(bytes),0) FROM workspace_storage",
                [],
                |r| unsigned(r, 0),
            )
            .msg()?;
        if let Some(gib) = gib {
            if !(1..=1024).contains(&gib) || gib << 30 < used {
                return Err(
                    "Choose 1–1024 GiB, at least the existing storage reservations.".into(),
                );
            }
            tx.execute(
                "UPDATE workspace_storage_limit SET bytes=? WHERE singleton=1",
                [(gib << 30) as i64],
            )
            .msg()?;
        }
        let limit: u64 = tx
            .query_row(
                "SELECT bytes FROM workspace_storage_limit WHERE singleton=1",
                [],
                |r| unsigned(r, 0),
            )
            .msg()?;
        tx.commit().msg()?;
        Ok(
            json!({"reserved_bytes":used,"limit_bytes":limit,"scope":"saved workspaces in this library","accounting":"conservative logical bytes, including CoW growth"}),
        )
    }

    pub(in crate::sandbox::sessions) fn runtime(&self, id: &str) -> Result<Option<Runtime>> {
        let row=self.0.query_row("SELECT generation,epoch,binding,manifest,consumed,attempt,request FROM workspace_runtime WHERE session=?",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,bool>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,String>(6)?))).optional().msg()?;
        row.map(
            |(generation, epoch, binding, manifest, consumed, attempt, request)| {
                Ok(Runtime {
                    generation,
                    epoch,
                    binding: serde_json::from_str(&binding).map_err(|e| e.to_string())?,
                    manifest,
                    consumed,
                    attempt,
                    request,
                })
            },
        )
        .transpose()
    }

    pub(in crate::sandbox::sessions) fn transition_reply(
        &self,
        session: &str,
        id: &str,
    ) -> Result<Value> {
        let (action, status): (String, String) = self
            .0
            .query_row(
                "SELECT action,status FROM workspace_transitions WHERE session=? AND id=?",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .msg()?;
        Ok(
            json!({"workspace":self.get(session)?,"transition":{"request":id,"action":action,"status":status}}),
        )
    }

    pub(in crate::sandbox::sessions) fn transition_replay(
        &self,
        session: &str,
        id: &str,
        action: Action,
        actor: &str,
        version: i64,
    ) -> Result<Option<Value>> {
        name(id)?;
        let saved: Option<String> = self
            .0
            .query_row(
                "SELECT hash FROM workspace_transitions WHERE session=? AND id=?",
                params![session, id],
                |r| r.get(0),
            )
            .optional()
            .msg()?;
        let Some(saved) = saved else {
            return Ok(None);
        };
        if saved != fingerprint(action, actor, version)? {
            return Err(
                "Lifecycle request identifier already used with different parameters.".into(),
            );
        }
        self.transition_reply(session, id).map(Some)
    }

    pub(in crate::sandbox::sessions) fn begin_park(
        &mut self,
        id: &str,
        request: &str,
        actor: &str,
        version: i64,
        generation: &str,
        source_bytes: u64,
        checkpoint_bytes: u64,
        free: u64,
    ) -> Result<Session> {
        let s = self.get(id)?;
        let tx = self.0.transaction().msg()?;
        current(&tx, &s, actor, version)?;
        if s.phase != "ready" || s.active.is_some() || s.profile != "offline" || !s.park_supported {
            return Err("Parking requires an idle, supported offline workspace.".into());
        }
        let in_use:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM grants WHERE session=? AND state IN ('in_use','revoking'))",[id],|r|r.get(0)).msg()?;
        if in_use {
            return Err("Finish the network operation before parking.".into());
        }
        let mut items = vec![("checkpoint", generation, checkpoint_bytes)];
        if source_bytes > 0 {
            items.push(("source", "live", source_bytes));
        }
        reserve(&tx, id, &items, free)?;
        begin(&tx, &s, request, Action::Park, actor, version)?;
        let binding = Binding {
            session: s.session.clone(),
            run: s.run.clone(),
            expires: s.expires,
            owner: s.owner.clone(),
            pending: s.pending.clone(),
            question_digest: s.question.as_ref().map(|q| digest(q.as_bytes())),
        };
        tx.execute("INSERT INTO workspace_runtime(session,generation,epoch,binding,request) VALUES(?,?,?,?,?) ON CONFLICT(session) DO UPDATE SET generation=excluded.generation,epoch=excluded.epoch,binding=excluded.binding,request=excluded.request,manifest=NULL,consumed=0",params![id,generation,version+1,serde_json::to_string(&binding).map_err(|e|e.to_string())?,request]).msg()?;
        if tx.execute("UPDATE sessions SET phase='parking',version=version+1,detail='Saving workspace; capacity is still reserved.' WHERE id=? AND phase='ready' AND version=? AND active IS NULL AND expires>unixepoch()",params![id,version]).msg()?!=1 {return Err("Workspace changed before parking.".into());}
        tx.execute("UPDATE grants SET state='revoked' WHERE session=? AND state IN ('requested','approved')",[id]).msg()?;
        tx.execute("UPDATE adoption_offers SET state='canceled' WHERE session=? AND state IN ('offered','adopting')",[id]).msg()?;
        tx.execute("DELETE FROM captured_reviews WHERE session=?", [id])
            .msg()?;
        tx.commit().msg()?;
        self.get(id)
    }

    pub(in crate::sandbox::sessions) fn checkpoint_published(
        &self,
        id: &str,
        generation: &str,
        manifest: &str,
        bytes: u64,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction().msg()?;
        let changed=tx.execute("UPDATE workspace_runtime SET manifest=? WHERE session=? AND generation=? AND consumed=0 AND (manifest IS NULL OR manifest=?) AND session IN (SELECT id FROM sessions WHERE phase IN ('parking','recovery_pending') AND expires>unixepoch())",params![manifest,id,generation,manifest]).msg()?;
        if changed != 1 {
            return Err("Saved generation is no longer eligible for publication.".into());
        }
        if tx.execute("UPDATE workspace_storage SET bytes=? WHERE session=? AND kind='checkpoint' AND key=? AND bytes>=?",params![i64::try_from(bytes).map_err(|_|"Checkpoint size overflow.")?,id,generation,i64::try_from(bytes).map_err(|_|"Checkpoint size overflow.")?]).msg()?!=1 {return Err("Checkpoint exceeds its reserved storage.".into());}
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn begin_resume(
        &mut self,
        id: &str,
        request: &str,
        actor: &str,
        version: i64,
    ) -> Result<Session> {
        let s = self.get(id)?;
        let runtime = self.runtime(id)?.ok_or("Workspace has no saved runtime.")?;
        let tx = self.0.transaction().msg()?;
        current(&tx, &s, actor, version)?;
        if s.phase != "parked" || runtime.consumed || runtime.manifest.is_none() {
            return Err("Workspace is not parked with a recoverable generation.".into());
        }
        begin(&tx, &s, request, Action::Resume, actor, version)?;
        tx.execute(
            "UPDATE workspace_runtime SET request=? WHERE session=?",
            params![request, id],
        )
        .msg()?;
        if tx.execute("UPDATE sessions SET phase='resume_queued',version=version+1,detail='Waiting for agent VM capacity to resume.' WHERE id=? AND phase='parked' AND version=? AND expires>unixepoch()",params![id,version]).msg()?!=1 {return Err("Workspace changed before resume.".into());}
        enqueue(&tx, id)?;
        tx.commit().msg()?;
        self.get(id)
    }

    pub(in crate::sandbox::sessions) fn start_restore(
        &mut self,
        id: &str,
        attempt: &str,
        free: u64,
    ) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        let bytes:u64=tx.query_row("SELECT s.bytes FROM workspace_storage s JOIN workspace_runtime r ON r.session=s.session AND r.generation=s.key WHERE s.session=? AND s.kind='checkpoint' AND r.consumed=0 AND r.manifest IS NOT NULL",[id],|r|unsigned(r,0)).msg()?;
        reserve(&tx, id, &[("attempt", attempt, bytes)], free)?;
        if tx.execute("UPDATE sessions SET phase='restoring',detail='Restoring a private attempt; control is not available yet.' WHERE id=? AND phase='resume_queued' AND expires>unixepoch() AND client IN (SELECT id FROM clients WHERE key_digest!=('revoked-'||id))",[id]).msg()?!=1 {return Err("Queued resume is no longer available.".into());}
        tx.execute(
            "UPDATE workspace_runtime SET attempt=? WHERE session=? AND consumed=0",
            params![attempt, id],
        )
        .msg()?;
        tx.execute("DELETE FROM workspace_queue WHERE session=?", [id])
            .msg()?;
        event(&tx, id, "restoring", &Value::Null)?;
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn restored_ready(
        &mut self,
        id: &str,
        generation: &str,
        attempt: &str,
        version: i64,
    ) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        // This is the sole consumption point. It commits with admission opening,
        // before any tool can observe the new usable lease.
        if tx.execute("UPDATE workspace_runtime SET consumed=1 WHERE session=? AND generation=? AND attempt=? AND consumed=0 AND manifest IS NOT NULL",params![id,generation,attempt]).msg()?!=1 {return Err("Saved generation was changed or already consumed.".into());}
        if tx.execute("UPDATE sessions SET phase='ready',detail=NULL WHERE id=? AND phase='restoring' AND version=? AND expires>unixepoch() AND client IN (SELECT id FROM clients WHERE key_digest!=('revoked-'||id))",params![id,version]).msg()?!=1 {return Err("Workspace ended before restore readiness.".into());}
        tx.execute("UPDATE workspace_transitions SET status='succeeded' WHERE session=? AND id=(SELECT request FROM workspace_runtime WHERE session=?) AND status='pending'",params![id,id]).msg()?;
        super::recovery::record_ready(&tx, id, "attempt", attempt, generation)?;
        event(&tx, id, "resumed", &json!({"version":version}))?;
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn cancel_resume(
        &mut self,
        id: &str,
        request: &str,
        actor: &str,
        version: i64,
    ) -> Result<bool> {
        let s = self.get(id)?;
        let tx = self.0.transaction().msg()?;
        current(&tx, &s, actor, version)?;
        if !matches!(s.phase.as_str(), "resume_queued" | "restoring") {
            return Err("No queued or active restore to cancel.".into());
        }
        begin(&tx, &s, request, Action::CancelResume, actor, version)?;
        tx.execute("UPDATE workspace_transitions SET status='canceled' WHERE session=? AND id=(SELECT request FROM workspace_runtime WHERE session=?) AND status='pending'",params![id,id]).msg()?;
        tx.execute(
            "UPDATE workspace_runtime SET request=? WHERE session=?",
            params![request, id],
        )
        .msg()?;
        let queued = s.phase == "resume_queued";
        tx.execute(
            "UPDATE sessions SET phase=?,version=version+1,detail=? WHERE id=?",
            params![
                if queued { "parked" } else { "recovery_pending" },
                if queued {
                    "Resume canceled; saved workspace retained."
                } else {
                    "Canceling restore; waiting for attempt retirement."
                },
                id
            ],
        )
        .msg()?;
        tx.execute("DELETE FROM workspace_queue WHERE session=?", [id])
            .msg()?;
        if queued {
            tx.execute(
                "UPDATE workspace_transitions SET status='succeeded' WHERE session=? AND id=?",
                params![id, request],
            )
            .msg()?;
        }
        tx.commit().msg()?;
        Ok(!queued)
    }

    pub(in crate::sandbox::sessions) fn lifecycle_failed(
        &mut self,
        id: &str,
        generation: &str,
        attempt: Option<&str>,
        version: i64,
        reason: &str,
    ) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        let changed=tx.execute("UPDATE sessions SET phase='recovery_pending',version=version+1,detail=? WHERE id=? AND version=? AND phase IN ('parking','restoring','recovery_pending') AND EXISTS(SELECT 1 FROM workspace_runtime r WHERE r.session=? AND r.generation=? AND r.attempt IS ? AND r.consumed=0)",params![reason,id,version,id,generation,attempt]).msg()?;
        if changed == 1 {
            tx.execute("UPDATE workspace_transitions SET status='failed' WHERE session=? AND id=(SELECT request FROM workspace_runtime WHERE session=?) AND status='pending'",params![id,id]).msg()?;
            event(&tx, id, "recovery_pending", &json!({"reason":reason}))?;
        }
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn recovery_candidates(&self) -> Result<Vec<Session>> {
        let mut query=self.0.prepare(&format!("{SELECT} WHERE s.phase IN ('parking','recovery_pending') AND s.expires>unixepoch() AND c.key_digest!=('revoked-'||c.id) LIMIT 32")).msg()?;
        query
            .query_map([], row)
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }

    pub(in crate::sandbox::sessions) fn storage_items(
        &self,
        id: &str,
    ) -> Result<Vec<(String, String, u64)>> {
        let mut query = self
            .0
            .prepare("SELECT kind,key,bytes FROM workspace_storage WHERE session=?")
            .msg()?;
        query
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, unsigned(r, 2)?)))
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }

    pub(in crate::sandbox::sessions) fn storage_cleaned(
        &self,
        id: &str,
        kind: &str,
        key: &str,
    ) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM workspace_storage WHERE session=? AND kind=? AND key=?",
                params![id, kind, key],
            )
            .msg()?;
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn retired_parked(
        &mut self,
        id: &str,
        generation: &str,
        version: i64,
    ) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        if tx.execute("UPDATE sessions SET phase='parked',detail='Saved workspace; no VM capacity reserved.' WHERE id=? AND version=? AND phase IN ('parking','recovery_pending') AND expires>unixepoch() AND client IN (SELECT id FROM clients WHERE key_digest!=('revoked-'||id)) AND EXISTS(SELECT 1 FROM workspace_runtime WHERE session=? AND generation=? AND consumed=0 AND manifest IS NOT NULL)",params![id,version,id,generation]).msg()?!=1 {return Err("Workspace changed during retirement.".into());}
        tx.execute(
            "UPDATE workspace_runtime SET attempt=NULL WHERE session=?",
            [id],
        )
        .msg()?;
        tx.execute("UPDATE workspace_transitions SET status=CASE WHEN action='resume' THEN 'failed' ELSE 'succeeded' END WHERE session=? AND id=(SELECT request FROM workspace_runtime WHERE session=?) AND status='pending'",params![id,id]).msg()?;
        event(&tx, id, "parked", &json!({"version":version}))?;
        tx.commit().msg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture {
        path: PathBuf,
        db: Journal,
    }
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("deskvm-lifecycle-{}", unique().unwrap()));
            fs::create_dir(&path).unwrap();
            let db = Journal::open(&path).unwrap();
            db.pair(
                "c",
                "Harness",
                "project",
                &"a".repeat(64),
                None,
                &Default::default(),
            )
            .unwrap();
            Self { path, db }
        }
        fn acquire(&mut self, request: &str) -> Session {
            self.db
                .acquire("c", request, "chat", "project", 600, None, "offline", None)
                .unwrap()
                .0
        }
        fn ready(&mut self, request: &str) -> Session {
            let s = self.acquire(request);
            self.db.starting(&s.session).unwrap();
            self.db.capabilities(&s.session, None).unwrap();
            self.db.ready(&s.session).unwrap();
            self.db.get(&s.session).unwrap()
        }
        fn parked(&mut self, s: &Session, request: &str, actor: &str) -> Session {
            let generation = unique().unwrap();
            let s = self
                .db
                .begin_park(
                    &s.session,
                    request,
                    actor,
                    s.version,
                    &generation,
                    1024,
                    8192,
                    u64::MAX,
                )
                .unwrap();
            self.db
                .checkpoint_published(&s.session, &generation, &"d".repeat(64), 4096)
                .unwrap();
            self.db
                .storage_cleaned(&s.session, "source", "live")
                .unwrap();
            self.db
                .retired_parked(&s.session, &generation, s.version)
                .unwrap();
            self.db.get(&s.session).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn resume_has_new_fifo_position_preserves_question_and_consumes_only_at_ready() {
        let mut f = Fixture::new();
        let s = f.ready("first");
        f.db.0.execute("UPDATE sessions SET owner='human',pending='decision',question='Which layout?',version=7 WHERE id=?",[&s.session]).unwrap();
        let original = f.db.get(&s.session).unwrap();
        let later = f.acquire("later");
        let parked = f.parked(&original, "save", "owner");
        assert_eq!(parked.owner, "human");
        assert_eq!(parked.pending.as_deref(), Some("decision"));
        assert_eq!(parked.question, original.question);
        assert_eq!(parked.expires, original.expires);
        assert!(parked.admit("human", parked.version).is_err());
        let saved = f.db.runtime(&s.session).unwrap().unwrap();
        assert_eq!(saved.binding.owner, "human");
        assert_eq!(
            saved.binding.question_digest,
            Some(digest(b"Which layout?"))
        );
        let replay =
            f.db.transition_replay(&s.session, "save", Action::Park, "owner", 7)
                .unwrap()
                .unwrap();
        assert_eq!(replay["transition"]["status"], "succeeded");
        assert!(
            f.db.transition_replay(&s.session, "save", Action::Park, "owner", 8)
                .is_err()
        );
        assert!(
            f.db.begin_resume(&s.session, "wrong", "agent", parked.version)
                .is_err()
        );
        let queued =
            f.db.begin_resume(&s.session, "restore", "owner", parked.version)
                .unwrap();
        assert_eq!(queued.expires, original.expires);
        assert_eq!(
            f.db.queued()
                .unwrap()
                .iter()
                .map(|s| s.session.as_str())
                .collect::<Vec<_>>(),
            vec![later.session.as_str(), s.session.as_str()]
        );
        assert_eq!(queued.queue_position, Some(2));
        let attempt = unique().unwrap();
        f.db.start_restore(&s.session, &attempt, u64::MAX).unwrap();
        assert!(
            f.db.restored_ready(&s.session, &saved.generation, &attempt, queued.version + 1)
                .is_err()
        );
        assert!(!f.db.runtime(&s.session).unwrap().unwrap().consumed);
        f.db.restored_ready(&s.session, &saved.generation, &attempt, queued.version)
            .unwrap();
        let ready = f.db.get(&s.session).unwrap();
        assert_eq!(ready.phase, "ready");
        assert_eq!(ready.owner, "human");
        assert_eq!(ready.pending, original.pending);
        assert_eq!(ready.expires, original.expires);
        assert!(f.db.runtime(&s.session).unwrap().unwrap().consumed);
        assert_eq!(ready.lifecycle.unwrap()["checkpoint_available"], false);
        assert!(
            f.db.restored_ready(&s.session, &saved.generation, &attempt, queued.version)
                .is_err()
        );
        f.db.begin(&s.session, "after-restore", "hash").unwrap();
        f.db.finish(
            &s.session,
            "after-restore",
            json!({"stdout":"acknowledged later work"}),
            true,
        )
        .unwrap();
        f.db.reconcile().unwrap();
        let lost = f.db.get(&s.session).unwrap();
        assert_eq!(lost.phase, "lost");
        assert!(
            f.db.begin_resume(&s.session, "rollback", "owner", lost.version)
                .is_err()
        );
        assert!(f.db.runtime(&s.session).unwrap().unwrap().consumed);
        assert!(f.db.recovery_candidates().unwrap().is_empty());
        assert_eq!(
            f.db.transition_replay(
                &s.session,
                "restore",
                Action::Resume,
                "owner",
                parked.version
            )
            .unwrap()
            .unwrap()["workspace"]["phase"],
            "lost"
        );
    }

    #[test]
    fn crash_before_ready_keeps_generation_and_failed_request_requires_explicit_new_resume() {
        let mut f = Fixture::new();
        let s = f.ready("first");
        let parked = f.parked(&s, "save", "agent");
        let queued =
            f.db.begin_resume(&s.session, "restore", "agent", parked.version)
                .unwrap();
        let attempt = unique().unwrap();
        f.db.start_restore(&s.session, &attempt, u64::MAX).unwrap();
        let saved = f.db.runtime(&s.session).unwrap().unwrap();
        f.db.reconcile().unwrap();
        let interrupted = f.db.get(&s.session).unwrap();
        assert_eq!(interrupted.phase, "recovery_pending");
        assert_eq!(interrupted.version, queued.version + 1);
        assert!(!f.db.runtime(&s.session).unwrap().unwrap().consumed);
        assert!(
            f.db.restored_ready(&s.session, &saved.generation, &attempt, queued.version)
                .is_err()
        );
        assert_eq!(f.db.storage_items(&s.session).unwrap().len(), 2);
        // Only the retirement owner can acknowledge removal of the failed attempt.
        f.db.storage_cleaned(&s.session, "attempt", &attempt)
            .unwrap();
        f.db.retired_parked(&s.session, &saved.generation, interrupted.version)
            .unwrap();
        let replay =
            f.db.transition_replay(
                &s.session,
                "restore",
                Action::Resume,
                "agent",
                parked.version,
            )
            .unwrap()
            .unwrap();
        assert_eq!(replay["transition"]["status"], "failed");
        assert_eq!(replay["workspace"]["phase"], "parked");
        assert!(f.db.queued().unwrap().is_empty());
        let current = f.db.get(&s.session).unwrap();
        let next =
            f.db.begin_resume(&s.session, "explicit-retry", "agent", current.version)
                .unwrap();
        assert_eq!(next.phase, "resume_queued");
        assert_eq!(next.expires, s.expires);
    }

    #[test]
    fn queued_and_active_cancel_keep_checkpoint_and_late_ready_cannot_reopen_access() {
        let mut f = Fixture::new();
        let s = f.ready("first");
        let parked = f.parked(&s, "save", "agent");
        let queued =
            f.db.begin_resume(&s.session, "restore", "agent", parked.version)
                .unwrap();
        assert!(
            !f.db
                .cancel_resume(&s.session, "cancel", "agent", queued.version)
                .unwrap()
        );
        let canceled = f.db.get(&s.session).unwrap();
        assert_eq!(canceled.phase, "parked");
        assert!(f.db.queued().unwrap().is_empty());
        assert_eq!(
            f.db.transition_reply(&s.session, "restore").unwrap()["transition"]["status"],
            "canceled"
        );
        assert_eq!(
            f.db.transition_replay(
                &s.session,
                "cancel",
                Action::CancelResume,
                "agent",
                queued.version
            )
            .unwrap()
            .unwrap()["transition"]["status"],
            "succeeded"
        );
        let second =
            f.db.begin_resume(&s.session, "restore-two", "agent", canceled.version)
                .unwrap();
        let attempt = unique().unwrap();
        f.db.start_restore(&s.session, &attempt, u64::MAX).unwrap();
        let generation = f.db.runtime(&s.session).unwrap().unwrap().generation;
        assert!(
            f.db.cancel_resume(&s.session, "cancel-two", "agent", second.version)
                .unwrap()
        );
        assert!(
            f.db.restored_ready(&s.session, &generation, &attempt, second.version)
                .is_err()
        );
        assert!(!f.db.runtime(&s.session).unwrap().unwrap().consumed);
        assert_eq!(f.db.get(&s.session).unwrap().phase, "recovery_pending");
        assert_eq!(f.db.storage_items(&s.session).unwrap().len(), 2);
        f.db.storage_cleaned(&s.session, "attempt", &attempt)
            .unwrap();
        f.db.retired_parked(&s.session, &generation, second.version + 1)
            .unwrap();
        assert_eq!(
            f.db.transition_reply(&s.session, "cancel-two").unwrap()["transition"]["status"],
            "succeeded"
        );
        assert_eq!(
            f.db.transition_reply(&s.session, "restore-two").unwrap()["transition"]["status"],
            "canceled"
        );
    }

    #[test]
    fn stale_failure_cannot_fail_a_new_restore_and_invalid_recovery_settles_requests() {
        let mut f = Fixture::new();
        let s = f.ready("first");
        let parked = f.parked(&s, "save", "agent");
        let a =
            f.db.begin_resume(&s.session, "a", "agent", parked.version)
                .unwrap();
        let attempt_a = unique().unwrap();
        f.db.start_restore(&s.session, &attempt_a, u64::MAX)
            .unwrap();
        let runtime = f.db.runtime(&s.session).unwrap().unwrap();
        f.db.lifecycle_failed(
            &s.session,
            &runtime.generation,
            Some(&attempt_a),
            a.version,
            "first failed",
        )
        .unwrap();
        let pending = f.db.get(&s.session).unwrap();
        f.db.retired_parked(&s.session, &runtime.generation, pending.version)
            .unwrap();
        let b =
            f.db.begin_resume(&s.session, "b", "agent", pending.version)
                .unwrap();
        let attempt_b = unique().unwrap();
        f.db.start_restore(&s.session, &attempt_b, u64::MAX)
            .unwrap();
        f.db.lifecycle_failed(
            &s.session,
            &runtime.generation,
            Some(&attempt_a),
            a.version,
            "late failure",
        )
        .unwrap();
        f.db.lifecycle_failed(
            &s.session,
            &runtime.generation,
            Some(&attempt_a),
            b.version,
            "wrong attempt",
        )
        .unwrap();
        assert_eq!(f.db.get(&s.session).unwrap().phase, "restoring");
        assert_eq!(
            f.db.transition_reply(&s.session, "b").unwrap()["transition"]["status"],
            "pending"
        );
        f.db.restored_ready(&s.session, &runtime.generation, &attempt_b, b.version)
            .unwrap();

        let other = f.ready("invalid-save");
        f.db.begin_park(
            &other.session,
            "save",
            "agent",
            other.version,
            &unique().unwrap(),
            1024,
            8192,
            u64::MAX,
        )
        .unwrap();
        f.db.reconcile().unwrap();
        assert_eq!(f.db.get(&other.session).unwrap().phase, "recovery_pending");
        f.db.lost(&other.session, "Invalid saved generation; files retained")
            .unwrap();
        assert!(f.db.runtime(&other.session).unwrap().unwrap().consumed);
        assert_eq!(
            f.db.transition_reply(&other.session, "save").unwrap()["transition"]["status"],
            "failed"
        );
        assert_eq!(f.db.storage_items(&other.session).unwrap().len(), 2);
        assert!(
            !f.db
                .recovery_candidates()
                .unwrap()
                .iter()
                .any(|s| s.session == other.session)
        );
    }

    #[test]
    fn storage_failure_rolls_back_transition_and_expiry_or_revocation_wins_ready() {
        let mut f = Fixture::new();
        let s = f.ready("first");
        f.db.storage(Some(1)).unwrap();
        assert!(
            f.db.begin_park(
                &s.session,
                "too-big",
                "agent",
                s.version,
                &unique().unwrap(),
                1,
                2 << 30,
                u64::MAX
            )
            .is_err()
        );
        assert_eq!(f.db.get(&s.session).unwrap().phase, "ready");
        assert!(f.db.runtime(&s.session).unwrap().is_none());
        assert!(f.db.storage_items(&s.session).unwrap().is_empty());
        let parked = f.parked(&s, "save", "agent");
        let queued =
            f.db.begin_resume(&s.session, "restore", "agent", parked.version)
                .unwrap();
        assert!(
            f.db.start_restore(&s.session, &unique().unwrap(), HEADROOM)
                .is_err()
        );
        assert_eq!(f.db.get(&s.session).unwrap().phase, "resume_queued");
        assert_eq!(f.db.storage_items(&s.session).unwrap().len(), 1);
        let attempt = unique().unwrap();
        f.db.start_restore(&s.session, &attempt, u64::MAX).unwrap();
        let generation = f.db.runtime(&s.session).unwrap().unwrap().generation;
        f.db.0
            .execute(
                "UPDATE sessions SET expires=unixepoch()-1 WHERE id=?",
                [&s.session],
            )
            .unwrap();
        assert!(
            f.db.restored_ready(&s.session, &generation, &attempt, queued.version)
                .is_err()
        );
        assert!(!f.db.runtime(&s.session).unwrap().unwrap().consumed);
        f.db.end(&s.session, "expired").unwrap();
        assert!(f.db.runtime(&s.session).unwrap().unwrap().consumed);
        assert_eq!(f.db.storage_items(&s.session).unwrap().len(), 2);
        f.db.cleaned(&s.session).unwrap();
        assert!(f.db.storage_items(&s.session).unwrap().is_empty());

        let other = f.ready("revocation");
        let parked = f.parked(&other, "save", "agent");
        let queued =
            f.db.begin_resume(&other.session, "restore", "agent", parked.version)
                .unwrap();
        let attempt = unique().unwrap();
        f.db.start_restore(&other.session, &attempt, u64::MAX)
            .unwrap();
        let generation = f.db.runtime(&other.session).unwrap().unwrap().generation;
        f.db.0
            .execute(
                "UPDATE clients SET key_digest='revoked-'||id WHERE id='c'",
                [],
            )
            .unwrap();
        assert!(
            f.db.restored_ready(&other.session, &generation, &attempt, queued.version)
                .is_err()
        );
        assert!(!f.db.runtime(&other.session).unwrap().unwrap().consumed);
        assert!(f.db.recovery_candidates().unwrap().is_empty());
    }
}
