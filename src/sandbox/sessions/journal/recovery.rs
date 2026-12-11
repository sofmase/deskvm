//! File recovery never reopens a lease or resolves an unknown command outcome.
use super::*;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS workspace_ready_disk(session TEXT PRIMARY KEY REFERENCES sessions(id),run TEXT NOT NULL,kind TEXT NOT NULL,key TEXT NOT NULL,generation TEXT NOT NULL,version INTEGER NOT NULL);").msg()
}

pub(super) fn record_ready(
    tx: &Connection,
    id: &str,
    kind: &str,
    key: &str,
    generation: &str,
) -> Result<()> {
    tx.execute("INSERT OR REPLACE INTO workspace_ready_disk SELECT id,run,?,?,?,version FROM sessions WHERE id=? AND phase='ready'",params![kind,key,generation,id]).msg()?;
    Ok(())
}

impl Journal {
    pub(in crate::sandbox::sessions) fn recovery_session(
        &self,
        id: &str,
        version: i64,
    ) -> Result<Session> {
        let s = self.get(id)?;
        let allowed: bool = self.0.query_row("SELECT EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client WHERE s.id=? AND s.version=? AND s.phase='lost' AND s.expires>unixepoch() AND c.key_digest!=('revoked-'||c.id))",params![id,version],|r|r.get(0)).msg()?;
        if !allowed {
            return Err("File recovery requires the current, unexpired interrupted workspace. Access may have ended.".into());
        }
        Ok(s)
    }

    pub(in crate::sandbox::sessions) fn recovery_source(
        &self,
        id: &str,
        version: i64,
    ) -> Result<(PathBuf, Value)> {
        let s = self.recovery_session(id, version)?;
        let receipt: Option<(String, String, String, String, i64)> = self
            .0
            .query_row(
                "SELECT run,kind,key,generation,version FROM workspace_ready_disk WHERE session=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .msg()?;
        let (kind, key, generation, ready_version, legacy) = if let Some((
            run,
            kind,
            key,
            generation,
            ready_version,
        )) = receipt
        {
            if run != s.run || ready_version >= version {
                return Err("Invalid recovery disk receipt.".into());
            }
            (kind, key, generation, Some(ready_version), false)
        } else {
            // Older builds had no disk receipt. Consult the complete event
            // history, never the bounded public event page or `consumed` flag.
            let latest: Option<String> = self.0.query_row("SELECT kind FROM events WHERE session=? AND kind IN ('ready','restoring','resumed') ORDER BY seq DESC LIMIT 1",[id],|r|r.get(0)).optional().msg()?;
            let runtime = self.runtime(id)?;
            match (latest.as_deref(), runtime.as_ref().and_then(|r|r.attempt.as_ref())) {
                (Some("ready"),None) => ("live".into(),String::new(),String::new(),None,true),
                (Some("resumed"),Some(attempt)) => ("attempt".into(),attempt.clone(),String::new(),None,true),
                _ => return Err("No unambiguous disk that reached Ready is available. Recovery will not substitute an older checkpoint.".into()),
            }
        };
        let path = match kind.as_str() {
            "live" if key.is_empty() => root().join(id),
            "attempt" if key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()) => {
                root().join("runtime").join(id).join("attempts").join(&key)
            }
            _ => return Err("Invalid recovery disk reference.".into()),
        };
        Ok((
            path.join("disk"),
            json!({"kind":kind,"key":key,"generation":generation,"ready_version":ready_version,"legacy_event_evidence":legacy}),
        ))
    }

    pub(in crate::sandbox::sessions) fn reserve_recovery(
        &self,
        id: &str,
        version: i64,
        key: &str,
        bytes: u64,
        free: u64,
    ) -> Result<()> {
        self.recovery_session(id, version)?;
        let tx = self.0.unchecked_transaction().msg()?;
        super::lifecycle::reserve(&tx, id, &[("file_recovery", key, bytes)], free)?;
        tx.commit().msg()
    }

    pub(in crate::sandbox::sessions) fn recovery_scratch(&self) -> Result<Vec<(String, String)>> {
        let mut query = self
            .0
            .prepare("SELECT session,key FROM workspace_storage WHERE kind='file_recovery'")
            .msg()?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        path: PathBuf,
        db: Journal,
        session: String,
    }
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("deskvm-file-recovery-{}", unique().unwrap()));
            fs::create_dir(&path).unwrap();
            let mut db = Journal::open(&path).unwrap();
            db.pair(
                "client",
                "Harness",
                "project",
                &"a".repeat(64),
                Some(&"b".repeat(64)),
                &Default::default(),
            )
            .unwrap();
            let (s, _) = db
                .acquire(
                    "client", "request", "chat", "project", 600, None, "offline", None,
                )
                .unwrap();
            db.starting(&s.session).unwrap();
            db.ready(&s.session).unwrap();
            Self {
                path,
                db,
                session: s.session,
            }
        }
        fn lost(&mut self) -> Session {
            self.db.lost(&self.session, "fixture interruption").unwrap();
            self.db.get(&self.session).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn recovered_capture_has_separate_access_and_cannot_finalize_or_reopen_tools() {
        let mut f = Fixture::new();
        let original = f.db.get(&f.session).unwrap();
        assert!(f.db.recovery_session(&f.session, original.version).is_err());
        let s = f.lost();
        assert!(s.admit("human", s.version).is_err());
        assert!(s.admit("agent", s.version).is_err());
        let side = json!({"workspace":s,"review":{"recovered":true,"capture":"capture","review":"digest","patch":"saved files"}});
        f.db.save_capture(&f.session, &side).unwrap();
        assert!(f.db.capture(&f.session, s.version, "digest").is_ok());
        assert!(
            f.db.capture(&f.session, original.version, "digest")
                .is_err()
        );
        assert!(f.db.capture(&f.session, s.version, "other").is_err());
        assert!(
            f.db.finalize(&f.session, s.version, "capture", "digest", 3600)
                .unwrap_err()
                .contains("cannot finalize")
        );
        assert!(f.db.saved_results().unwrap().is_empty());
        let mut ordinary = side.clone();
        ordinary["review"]["recovered"] = json!(false);
        f.db.save_capture(&f.session, &ordinary).unwrap();
        assert!(f.db.capture(&f.session, s.version, "digest").is_err());
        f.db.save_capture(&f.session, &side).unwrap();
        f.db.0
            .execute(
                "UPDATE clients SET key_digest='revoked-'||id WHERE id='client'",
                [],
            )
            .unwrap();
        assert!(f.db.capture(&f.session, s.version, "digest").is_err());
        f.db.0
            .execute(
                "UPDATE clients SET key_digest='active' WHERE id='client'",
                [],
            )
            .unwrap();
        f.db.0
            .execute(
                "UPDATE sessions SET expires=unixepoch()-1 WHERE id=?",
                [&f.session],
            )
            .unwrap();
        assert!(f.db.capture(&f.session, s.version, "digest").is_err());
    }

    #[test]
    fn ready_disk_receipt_does_not_follow_incomplete_restore_or_new_park_intent() {
        let mut f = Fixture::new();
        let attempt = "a".repeat(32);
        let generation = "b".repeat(32);
        let s = f.db.get(&f.session).unwrap();
        // Receipt advances in the same transaction as Ready, never by reading
        // the mutable runtime attempt or consumed fields.
        record_ready(&f.db.0, &f.session, "attempt", &attempt, &generation).unwrap();
        let lost = f.lost();
        let (path, source) = f.db.recovery_source(&f.session, lost.version).unwrap();
        assert_eq!(source["key"], attempt);
        assert_eq!(source["generation"], generation);
        assert_eq!(source["ready_version"], s.version);
        assert!(path.ends_with(format!("attempts/{attempt}/disk")));
        f.db.0
            .execute(
                "UPDATE workspace_ready_disk SET run='different' WHERE session=?",
                [&f.session],
            )
            .unwrap();
        assert!(f.db.recovery_source(&f.session, lost.version).is_err());
    }

    #[test]
    fn legacy_source_rejects_unconfirmed_restore_and_storage_admission_is_atomic() {
        let mut f = Fixture::new();
        f.db.0
            .execute(
                "DELETE FROM workspace_ready_disk WHERE session=?",
                [&f.session],
            )
            .unwrap();
        let s = f.lost();
        assert_eq!(
            f.db.recovery_source(&f.session, s.version).unwrap().1["kind"],
            "live"
        );
        event(&f.db.0, &f.session, "restoring", &Value::Null).unwrap();
        assert!(f.db.recovery_source(&f.session, s.version).is_err());
        let key = unique().unwrap();
        assert!(
            f.db.reserve_recovery(&f.session, s.version, &key, 10 << 30, 1 << 30)
                .is_err()
        );
        assert!(f.db.recovery_scratch().unwrap().is_empty());
        f.db.reserve_recovery(&f.session, s.version, &key, 10 << 30, u64::MAX)
            .unwrap();
        assert_eq!(
            f.db.recovery_scratch().unwrap(),
            vec![(f.session.clone(), key.clone())]
        );
        f.db.end(&f.session, "ended").unwrap();
        assert!(
            f.db.reserve_recovery(&f.session, s.version, &unique().unwrap(), 1, u64::MAX)
                .is_err()
        );
        f.db.storage_cleaned(&f.session, "file_recovery", &key)
            .unwrap();
        assert!(f.db.recovery_scratch().unwrap().is_empty());
    }

    #[test]
    fn orphan_reservation_can_be_retired_when_scratch_parents_are_missing() {
        let mut f = Fixture::new();
        let s = f.lost();
        let key = unique().unwrap();
        f.db.reserve_recovery(&f.session, s.version, &key, 10 << 30, u64::MAX)
            .unwrap();
        let path = f.path.join("missing/session/file-recovery").join(&key);
        assert!(!path.parent().unwrap().exists());
        crate::sandbox::sessions::recovery::remove_scratch(&path).unwrap();
        f.db.storage_cleaned(&f.session, "file_recovery", &key)
            .unwrap();
        assert!(f.db.recovery_scratch().unwrap().is_empty());
    }

    #[test]
    fn access_ending_after_export_staging_cannot_publish_a_recovered_patch() {
        for action in ["end", "revoke", "expiry"] {
            let mut f = Fixture::new();
            let s = f.lost();
            let side = json!({"workspace":s,"review":{"recovered":true,"capture":"capture","review":"digest","patch":"saved files"}});
            f.db.save_capture(&f.session, &side).unwrap();
            assert!(f.db.capture(&f.session, s.version, "digest").is_ok());
            let output = f.path.join("recovered.patch");
            let staged = crate::sandbox::projects::review::stage(&output, b"saved files").unwrap();
            match action {
                "end" => f.db.end(&f.session, "ended").unwrap(),
                "revoke" => {
                    f.db.0
                        .execute(
                            "UPDATE clients SET key_digest='revoked-'||id WHERE id='client'",
                            [],
                        )
                        .unwrap();
                }
                _ => {
                    f.db.0
                        .execute(
                            "UPDATE sessions SET expires=unixepoch()-1 WHERE id=?",
                            [&f.session],
                        )
                        .unwrap();
                }
            }
            assert!(
                f.db.commit_capture_export(&f.session, s.version, "digest", &staged, &output)
                    .is_err()
            );
            assert!(!output.exists());
            drop(staged);
            assert!(!fs::read_dir(&f.path).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".deskvm-export-")
            }));
        }
    }
}
