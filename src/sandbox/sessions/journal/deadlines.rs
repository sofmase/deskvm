//! A tool lease may end before the owner must delete the VM. Older records have
//! no proven creation time, so they cannot be extended beyond their stored expiry.
use super::*;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Deadlines {
    pub run_expires: i64,
    pub help_expires: Option<i64>,
    pub extend_until: i64,
    pub run_ceiling: i64,
    pub run_stopped: Option<String>,
    pub stopped_request: Option<String>,
}

impl Deadlines {
    pub(crate) fn closed(&self) -> bool {
        self.run_stopped.is_some() || self.cutoff() <= now()
    }

    pub(crate) fn cutoff(&self) -> i64 {
        self.help_expires
            .map_or(self.run_expires, |h| h.min(self.run_expires))
    }
}

impl Session {
    pub(crate) fn retained(&self) -> bool {
        self.deadlines.run_stopped.is_some() && self.expires > now()
    }

    pub(crate) fn can_extend(&self) -> bool {
        self.expires > now()
            && self.phase == "ready"
            && self.owner == "human"
            && self.active.is_none()
            && (self.retained() && self.expires < self.deadlines.extend_until
                || !self.deadlines.closed() && self.deadlines.cutoff() < self.deadlines.run_ceiling)
    }

    pub(crate) fn can_keep(&self) -> bool {
        self.phase == "ready"
            && self.owner == "human"
            && self.active.is_none()
            && self.expires > now()
            && !self.deadlines.closed()
            && self.origin.as_ref().is_none_or(|o| o.adopted)
    }

    // No task, window, live owner operation, human activity, network grants or
    // fresh lease from the retained copy may leak via reconnect/acquire replay.
    pub(in crate::sandbox::sessions) fn agent_state(&self) -> Value {
        if !self.deadlines.closed()
            || matches!(self.phase.as_str(), "ended" | "expired" | "finalized")
        {
            let mut state = json!(self);
            if crate::personal::vault::local::eligible(self) {
                state["local_vault_connected"] = json!(crate::personal::vault::local::connected(self));
            }
            return state;
        }
        json!({"session":self.session,"run":self.run,"conversation":self.conversation,
            "project":self.project,"phase":"retained","owner":"none",
            "expires":self.expires,"run_expires":self.deadlines.run_expires,
            "help_expires":self.deadlines.help_expires,
            "run_stopped":self.deadlines.run_stopped.as_deref().unwrap_or("deadline"),
            "stopped_request":self.deadlines.stopped_request.as_ref().or(self.pending.as_ref()),
            "detail":"The run has stopped. The owner alone can use the remaining workspace."})
    }
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS workspace_deadlines(
        session TEXT PRIMARY KEY REFERENCES sessions(id),run_until INTEGER NOT NULL,help_until INTEGER,
        ceiling INTEGER NOT NULL,run_ceiling INTEGER NOT NULL,reason TEXT,request TEXT,
        CHECK(run_until<=run_ceiling AND run_ceiling<=ceiling),
        CHECK(help_until IS NULL OR help_until<=run_until));").msg()
}

pub(super) fn create(
    tx: &Connection,
    id: &str,
    started: i64,
    expires: i64,
    maximum: u32,
    run_seconds: Option<u32>,
    parent: Option<&Session>,
) -> Result<()> {
    let ceiling = (started + i64::from(maximum)).min(parent.map_or(i64::MAX, |p| p.expires));
    let run_ceiling = ceiling.min(parent.map_or(i64::MAX, |p| p.deadlines.run_expires));
    if parent.is_some_and(|p| p.deadlines.closed()) || expires <= started || run_ceiling <= started
    {
        return Err("The source run has stopped.".into());
    }
    let run = run_seconds
        .map_or(expires, |n| started + i64::from(n))
        .min(expires)
        .min(run_ceiling);
    tx.execute(
        "INSERT INTO workspace_deadlines(session,run_until,ceiling,run_ceiling) VALUES(?,?,?,?)",
        params![id, run, ceiling, run_ceiling],
    )
    .msg()?;
    Ok(())
}

// Revalidate inside the write transaction. In particular, a delayed Return
// must never erase an expired help deadline, including on a legacy workspace.
pub(super) fn require_live(tx: &Connection, s: &Session) -> Result<()> {
    let live: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client
        LEFT JOIN workspace_deadlines d ON d.session=s.id
        WHERE s.id=? AND s.version=? AND s.owner=? AND s.phase=? AND s.active IS NULL
        AND s.expires>unixepoch() AND c.key_digest!=('revoked-'||c.id)
        AND d.reason IS NULL AND coalesce(d.help_until,d.run_until,s.expires)>unixepoch())",
            params![s.session, s.version, s.owner, s.phase],
            |r| r.get(0),
        )
        .msg()?;
    if !live {
        return Err("Control changed or this run ended.".into());
    }
    Ok(())
}

pub(super) fn ask(tx: &Connection, s: &Session, seconds: Option<u32>) -> Result<i64> {
    require_live(tx, s)?;
    let deadline = seconds.map_or(s.deadlines.run_expires, |n| {
        (now() + i64::from(n)).min(s.deadlines.run_expires)
    });
    tx.execute(
        "INSERT OR IGNORE INTO workspace_deadlines(session,run_until,ceiling,run_ceiling)
        VALUES(?1,?2,?2,?2)",
        params![s.session, s.expires],
    )
    .msg()?;
    if tx.execute("UPDATE workspace_deadlines SET help_until=? WHERE session=? AND reason IS NULL AND run_until>unixepoch()",
        params![deadline,s.session]).msg()?!=1 {return Err("The run has stopped.".into());}
    Ok(deadline)
}

impl Journal {
    pub(in crate::sandbox::sessions) fn due_runs(&self) -> Result<Vec<String>> {
        // Checkpoints are bound to the precise controller and question. Leave
        // those fields intact until a private restore has consumed the binding.
        let mut q=self.0.prepare("SELECT s.id FROM workspace_deadlines d JOIN sessions s ON s.id=d.session
            WHERE s.expires>unixepoch() AND s.phase NOT IN ('ended','expired','finalized')
            AND ((d.reason IS NULL AND coalesce(d.help_until,d.run_until)<=unixepoch())
             OR (d.reason IS NOT NULL AND s.phase='ready' AND (s.owner IN ('agent','waiting') OR s.pending IS NOT NULL)))").msg()?;
        q.query_map([], |r| r.get(0))
            .msg()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .msg()
    }

    pub(in crate::sandbox::sessions) fn retain(&mut self, s: &Session, keep: bool) -> Result<()> {
        if s.expires <= now() || (keep && !s.can_keep()) || (!keep && !s.deadlines.closed()) {
            return Err("Control or deadline changed. Refresh the workspace.".into());
        }
        let tx = self.0.transaction().msg()?;
        if keep {
            require_live(&tx, s)?;
        }
        let reason = if keep {
            "kept"
        } else if s
            .deadlines
            .help_expires
            .is_some_and(|h| h < s.deadlines.run_expires)
        {
            "help_expired"
        } else {
            "run_expired"
        };
        if !s.retained() {
            // A legacy workspace can be made private, but must keep its expiry.
            tx.execute(
                "INSERT OR IGNORE INTO workspace_deadlines(session,run_until,ceiling,run_ceiling)
                VALUES(?1,?2,?2,?2)",
                params![s.session, s.expires],
            )
            .msg()?;
            if tx.execute("UPDATE workspace_deadlines SET reason=?,request=? WHERE session=? AND reason IS NULL",
                params![reason,s.pending,s.session]).msg()?!=1 { return Err("The run has already stopped.".into()); }
            tx.execute("UPDATE grants SET state=CASE WHEN state='in_use' THEN 'revoking' ELSE 'revoked' END
                WHERE session=? AND state IN ('requested','approved','in_use')",[&s.session]).msg()?;
            tx.execute("UPDATE adoption_offers SET state='canceled' WHERE session=? AND state IN ('offered','adopting')",[&s.session]).msg()?;
            event(
                &tx,
                &s.session,
                "run_stopped",
                &json!({"reason":reason,"request":s.pending}),
            )?;
        }
        if s.phase == "ready" {
            // Invalidate stale Return, Extend and export dialogs even when the
            // person already owns the guest. Their running command stays private.
            if tx.execute("UPDATE sessions SET version=version+1,owner=CASE WHEN owner IN ('agent','taking') AND active IS NOT NULL THEN 'taking' ELSE 'human' END,
                pending=NULL,question=NULL WHERE id=? AND version=? AND expires>unixepoch()",
                params![s.session,s.version]).msg()?!=1 {return Err("The workspace expired or changed.".into());}
        }
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn extend(&mut self, s: &Session, seconds: u32) -> Result<()> {
        if !s.can_extend() || !(1..=86400).contains(&seconds) {
            return Err("Cannot extend this workspace under its current grant.".into());
        }
        let d = &s.deadlines;
        let delta = i64::from(seconds);
        let (run, help, expires) = if s.retained() {
            (d.run_expires, d.help_expires, s.expires + delta)
        } else {
            let help = d.help_expires.map(|h| h + delta);
            let run = if let Some(until) = help {
                d.run_expires.max(until)
            } else {
                d.run_expires + delta
            };
            (run, help, s.expires.max(run))
        };
        if expires > d.extend_until || run > d.run_ceiling {
            return Err("Extension exceeds the original grant or parent deadline.".into());
        }
        let tx = self.0.transaction().msg()?;
        if tx
            .execute(
                "UPDATE workspace_deadlines SET run_until=?,help_until=? WHERE session=? AND
            reason IS ? AND (reason IS NOT NULL OR coalesce(help_until,run_until)>unixepoch())",
                params![run, help, s.session, d.run_stopped],
            )
            .msg()?
            != 1
        {
            return Err("The run deadline passed.".into());
        }
        if tx.execute("UPDATE sessions SET expires=?,version=version+1 WHERE id=? AND version=? AND phase='ready'
            AND active IS NULL AND owner='human' AND expires>unixepoch() AND client IN
            (SELECT id FROM clients WHERE key_digest!=('revoked-'||id))",
            params![expires,s.session,s.version]).msg()?!=1 {return Err("The workspace expired or changed.".into());}
        tx.execute(
            "UPDATE adoption_offers SET state='canceled' WHERE session=? AND state='offered'",
            [&s.session],
        )
        .msg()?;
        event(
            &tx,
            &s.session,
            "extended",
            &json!({"expires":expires,"run_expires":run,"help_expires":help}),
        )?;
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn stopped_events(
        &self,
        id: &str,
        after: i64,
    ) -> Result<Vec<Value>> {
        let saved:Option<(i64,String)>=self.0.query_row("SELECT seq,payload FROM events WHERE session=? AND kind='run_stopped' AND seq>? LIMIT 1",
            params![id,after],|r|Ok((r.get(0)?,r.get(1)?))).optional().msg()?;
        Ok(saved
            .into_iter()
            .map(|(seq, payload)| {
                json!({"seq":seq,"kind":"run_stopped",
            "data":serde_json::from_str::<Value>(&payload).unwrap_or_default()})
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{WorkspacePolicy, projects::review::stage};

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn setup() -> (Fixture, Journal, Session) {
        let root = Fixture(std::env::temp_dir().join(unique().unwrap()));
        fs::create_dir(&root.0).unwrap();
        let mut db = Journal::open(&root.0).unwrap();
        let policy = WorkspacePolicy {
            max_ttl_seconds: 900,
            outbound: Some(crate::sandbox::policy::Outbound {
                bindings: vec![], tools: vec![],
                hosts: vec!["fixture.invalid".into()],
                local_vault: false, proxy: Some("127.0.0.1:9000".parse().unwrap()),
                trusted_ca: String::new(),
            }),
            ..Default::default()
        };
        db.pair(
            "client",
            "Harness",
            "project",
            &"a".repeat(64),
            None,
            &policy,
        )
        .unwrap();
        let s = db
            .acquire_timed(
                "client",
                "first",
                "chat",
                "project",
                600,
                None,
                "approved_https",
                None,
                Some(180),
            )
            .unwrap()
            .0;
        let ready = ready(&mut db, &s);
        (root, db, ready)
    }
    fn ready(db: &mut Journal, s: &Session) -> Session {
        db.starting(&s.session).unwrap();
        db.ready(&s.session).unwrap();
        db.get(&s.session).unwrap()
    }
    fn take(db: &mut Journal, s: &Session) -> Session {
        db.transfer(s, "human", s.version, "").unwrap();
        db.get(&s.session).unwrap()
    }

    #[test]
    fn fork_and_extensions_respect_both_parent_limits() {
        let (_root, mut db, parent) = setup();
        let child = db
            .acquire_timed(
                "client",
                "fork",
                "chat",
                "project",
                900,
                Some(&parent),
                "offline",
                None,
                Some(120),
            )
            .unwrap()
            .0;
        assert_eq!(child.expires, parent.expires);
        assert_eq!(child.deadlines.extend_until, parent.expires);
        assert_eq!(child.deadlines.run_ceiling, parent.deadlines.run_expires);
        let child = ready(&mut db, &child);
        let child = take(&mut db, &child);
        let slack = (child.deadlines.run_ceiling - child.deadlines.run_expires) as u32;
        assert!(db.extend(&child, slack + 1).is_err());
        db.extend(&child, slack).unwrap();
        assert!(db.extend(&child, 1).is_err());
        let full = db.get(&child.session).unwrap();
        assert!(!full.can_extend());
        assert_eq!(full.deadlines.run_expires, parent.deadlines.run_expires);
        db.retain(&full, true).unwrap();
        assert!(!db.get(&full.session).unwrap().can_extend());
        assert!(
            db.get(&parent.session)
                .unwrap()
                .admit("agent", parent.version)
                .is_ok()
        );
        let parent = take(&mut db, &parent);
        db.retain(&parent, true).unwrap();
        let private = db.get(&parent.session).unwrap();
        assert!(
            db.acquire_timed(
                "client",
                "late",
                "chat",
                "project",
                600,
                Some(&private),
                "offline",
                None,
                None
            )
            .is_err()
        );
        db.extend(&private, 300).unwrap();
        let limit = db.get(&parent.session).unwrap();
        assert_eq!(limit.expires, parent.deadlines.extend_until);
        assert!(db.extend(&limit, 1).is_err());
        assert!(db.transfer(&limit, "agent", limit.version, "").is_err());
    }

    #[test]
    fn a_delayed_return_does_not_erase_the_cutoff_or_disclose_owner_work() {
        let (_root, mut db, s) = setup();
        let reply = db
            .ask(&s, s.version, "answer", "Which one?", Some(50))
            .unwrap();
        let waiting = db.get(&s.session).unwrap();
        assert_eq!(
            reply,
            db.ask(&waiting, s.version, "answer", "Which one?", Some(50))
                .unwrap()
        );
        let held = take(&mut db, &waiting);
        db.0.execute(
            "UPDATE workspace_deadlines SET help_until=unixepoch() WHERE session=?",
            [&s.session],
        )
        .unwrap();
        assert!(db.transfer(&held, "agent", held.version, "late").is_err());
        assert!(db.extend(&held, 1).is_err());
        assert!(db.retain(&held, true).is_err());
        let due = db.get(&s.session).unwrap();
        assert_eq!(db.due_runs().unwrap(), [s.session.clone()]);
        db.retain(&due, false).unwrap();
        assert!(db.due_runs().unwrap().is_empty());
        assert!(db.authorized("client", &s.session, &s.run).is_err());
        let private = db.get(&s.session).unwrap();
        let state = private.agent_state();
        assert_eq!(state["phase"], "retained");
        assert_eq!(state["run_stopped"], "help_expired");
        assert_eq!(state["stopped_request"], "answer");
        for field in [
            "version",
            "task",
            "active",
            "question",
            "grants",
            "last_command",
        ] {
            assert!(state.get(field).is_none());
        }
        assert_eq!(db.stopped_events(&s.session, 0).unwrap().len(), 1);
        private.admit("human", private.version).unwrap();
        db.extend(&private, 1).unwrap();
        assert!(db.get(&s.session).unwrap().deadlines.closed());
    }

    #[test]
    fn grants_are_bounded_and_end_even_if_sweeping_is_delayed() {
        let (_root, mut db, s) = setup();
        let grant = db
            .request_network(&s, s.version, "request", "download", "fixture.invalid", 300)
            .unwrap();
        assert_eq!(grant["expires"], s.deadlines.run_expires);
        db.decide_network(&s, s.version, "request", "allow")
            .unwrap();
        db.0.execute(
            "UPDATE workspace_deadlines SET run_until=unixepoch() WHERE session=?",
            [&s.session],
        )
        .unwrap();
        let due = db.get(&s.session).unwrap();
        assert!(due.admit("agent", due.version).is_err());
        assert!(db.authorized("client", &s.session, &s.run).is_err());
        db.retain(&due, false).unwrap();
        let state: String =
            db.0.query_row(
                "SELECT state FROM grants WHERE session=?",
                [&s.session],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "revoked");
    }

    #[test]
    fn legacy_sessions_gain_no_time_on_migration() {
        let (root, db, s) = setup();
        db.0.execute_batch("DROP TABLE workspace_deadlines")
            .unwrap();
        drop(db);
        let mut db = Journal::open(&root.0).unwrap();
        let s = db.get(&s.session).unwrap();
        assert_eq!(s.deadlines.run_expires, s.expires);
        assert_eq!(s.deadlines.extend_until, s.expires);
        db.ask(&s, s.version, "q", "Choose", Some(30)).unwrap();
        let waiting = db.get(&s.session).unwrap();
        let held = take(&mut db, &waiting);
        db.transfer(&held, "agent", held.version, "ok").unwrap();
        let returned = db.get(&s.session).unwrap();
        assert_eq!(returned.deadlines.help_expires, None);
        let held = take(&mut db, &returned);
        assert!(!held.can_extend());
        db.retain(&held, true).unwrap();
        assert!(!db.get(&s.session).unwrap().can_extend());
    }

    #[test]
    fn staged_export_cannot_commit_at_deletion_or_after_revocation() {
        for revoke in [false, true] {
            let (root, mut db, s) = setup();
            let held = take(&mut db, &s);
            let path = root.0.join("draft.patch");
            let review = digest(b"bytes");
            db.save_capture(&s.session,&json!({"workspace":held,"review":{"capture":"capture","review":review,"patch":"bytes"}})).unwrap();
            db.capture(&s.session, held.version, &review).unwrap();
            let staged = stage(&path, b"bytes").unwrap();
            if revoke {
                db.revoke("client").unwrap();
            } else {
                db.0.execute(
                    "UPDATE sessions SET expires=unixepoch() WHERE id=?",
                    [&s.session],
                )
                .unwrap();
            }
            assert!(
                db.commit_capture_export(&s.session, held.version, &review, &staged, &path)
                    .is_err()
            );
            drop(staged);
            assert!(!path.exists());
            assert!(!fs::read_dir(&root.0).unwrap().any(|f| {
                f.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".deskvm-export-")
            }));
        }
    }
}
