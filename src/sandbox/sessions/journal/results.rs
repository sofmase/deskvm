//! Owner-retained project captures have a lifetime independent of the VM.
use super::*;

const MAX_RESULTS: i64 = 32;
const MAX_BYTES: i64 = 64 * 1024 * 1024;

impl Journal {
    pub(in crate::sandbox::sessions) fn save_capture(
        &self,
        session: &str,
        side: &Value,
    ) -> Result<()> {
        let body = side.to_string();
        let tx = self.0.unchecked_transaction().msg()?;
        let bytes: i64 = tx.query_row("SELECT COALESCE(sum(length(CAST(body AS BLOB))),0) FROM captured_reviews WHERE session!=?", [session], |r| r.get(0)).msg()?;
        if bytes + body.len() as i64 > MAX_BYTES {
            return Err(
                "Temporary review storage is full. End an unused workspace before reviewing again."
                    .into(),
            );
        }
        tx.execute(
            "INSERT OR REPLACE INTO captured_reviews VALUES(?,?)",
            params![session, body],
        )
        .msg()?;
        tx.commit().msg()?;
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn capture(
        &self,
        session: &str,
        version: i64,
        review: &str,
    ) -> Result<Value> {
        let body: String = self
            .0
            .query_row(
                "SELECT r.body FROM captured_reviews r JOIN sessions s ON s.id=r.session
                 JOIN clients c ON c.id=s.client WHERE r.session=? AND s.expires>unixepoch()
                 AND c.key_digest!=('revoked-'||c.id)",
                [session],
                |r| r.get(0),
            )
            .optional()
            .msg()?
            .ok_or("Review this workspace first.")?;
        let side: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        if side["review"]["recovered"] == true {
            self.recovery_session(session, version)?;
        } else {
            self.get(session)?.admit("human", version)?;
        }
        if side["workspace"]["version"] != version || side["review"]["review"] != review {
            return Err("This patch differs from the selected review.".into());
        }
        Ok(side)
    }

    pub(in crate::sandbox::sessions) fn expire_results(&self) -> Result<()> {
        self.0.execute("UPDATE saved_reviews SET state='expired',body=NULL,summary=NULL WHERE state='available' AND expires<=?", [now()]).msg()?;
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn commit_capture_export(
        &self, session: &str, version: i64, review: &str,
        staged: &crate::sandbox::projects::review::StagedPatch, path: &Path,
    ) -> Result<()> {
        self.capture(session,version,review)?;
        staged.commit(path)
    }

    pub(in crate::sandbox::sessions) fn saved_result(&self, id: &str) -> Result<Value> {
        // Read-time checks also apply while the sweeper is delayed or the app was closed.
        self.expire_results()?;
        let body: String = self
            .0
            .query_row(
                "SELECT body FROM saved_reviews WHERE id=? AND state='available' AND expires>?",
                params![id, now()],
                |r| r.get(0),
            )
            .optional()
            .msg()?
            .ok_or("Saved result was deleted or has expired.")?;
        serde_json::from_str(&body).map_err(|e| e.to_string())
    }

    pub(in crate::sandbox::sessions) fn saved_results(&self) -> Result<Vec<Value>> {
        self.expire_results()?;
        let mut q = self.0.prepare("SELECT summary FROM saved_reviews WHERE state='available' AND expires>? ORDER BY rowid DESC").msg()?;
        let bodies = q
            .query_map([now()], |r| r.get::<_, String>(0))
            .msg()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .msg()?;
        bodies
            .into_iter()
            .map(|body| {
                let mut side: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
                side["review"]
                    .as_object_mut()
                    .ok_or("Invalid stored review.")?
                    .remove("patch");
                Ok(side)
            })
            .collect()
    }

    pub(in crate::sandbox::sessions) fn delete_result(&self, id: &str) -> Result<Value> {
        self.0
            .execute(
                "UPDATE saved_reviews SET state='deleted',body=NULL,summary=NULL WHERE id=?",
                [id],
            )
            .msg()?;
        // Keep only the request fingerprint and outcome. A delayed retry must not resurrect data.
        Ok(json!({"result":id,"state":"deleted"}))
    }

    pub(in crate::sandbox::sessions) fn commit_result_export(
        &self,
        id: &str,
        review: &str,
        staged: &crate::sandbox::projects::review::StagedPatch,
        path: &Path,
    ) -> Result<()> {
        let side = self.saved_result(id)?;
        if side["review"]["review"] != review {
            return Err("This patch differs from the selected review.".into());
        }
        staged.commit(path)
    }

    pub(in crate::sandbox::sessions) fn finalize(
        &mut self,
        session: &str,
        version: i64,
        capture: &str,
        review: &str,
        seconds: u32,
    ) -> Result<Value> {
        if !(3600..=30 * 86400).contains(&seconds) {
            return Err("Keep a result for between one hour and 30 days.".into());
        }
        let fingerprint =
            digest(&serde_json::to_vec(&(session, version, capture, review, seconds)).unwrap());
        self.expire_results()?;
        let previous: Option<(String, String, String, i64)> = self
            .0
            .query_row(
                "SELECT id,fingerprint,state,expires FROM saved_reviews WHERE session=?",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .msg()?;
        if let Some((id, old, state, expires)) = previous {
            if old != fingerprint {
                return Err("Finalization already recorded with different parameters.".into());
            }
            return Ok(json!({"result":id,"state":state,"expires":expires}));
        }
        let mut side = self.capture(session, version, review)?;
        if side["review"]["recovered"] == true {
            return Err("Export this recovered patch explicitly. Recovery cannot finalize or resume the interrupted workspace.".into());
        }
        if side["review"]["capture"] != capture {
            return Err("This capture differs from the displayed review. Review again.".into());
        }
        if side["workspace"]["baseline"].as_str().is_none() {
            return Err("Keeping a result requires an approved project baseline.".into());
        }
        let id = unique()?;
        let expires = now() + i64::from(seconds);
        side["saved_result"] = json!(id);
        side["saved_at"] = json!(now());
        side["retained_until"] = json!(expires);
        side["review"]["saved_result"] = json!(id);
        let body = side.to_string();
        side["review"].as_object_mut().unwrap().remove("patch");
        let summary = side.to_string();
        let tx = self.0.transaction().msg()?;
        let (count, bytes): (i64, i64) = tx.query_row("SELECT count(*),COALESCE(sum(length(CAST(body AS BLOB))+COALESCE(length(CAST(summary AS BLOB)),0)),0) FROM saved_reviews WHERE state='available'", [], |r| Ok((r.get(0)?,r.get(1)?))).msg()?;
        if count >= MAX_RESULTS || bytes + (body.len() + summary.len()) as i64 > MAX_BYTES {
            return Err("Saved results are full (32 results or 64 MiB). Export or delete an old result first. This VM is still running.".into());
        }
        tx.execute(
            "INSERT INTO saved_reviews VALUES(?,?,?,?,?,'available',?,?)",
            params![id, session, fingerprint, now(), expires, body, summary],
        )
        .msg()?;
        let still_owned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND phase='ready' AND owner='human' AND version=? AND active IS NULL AND expires>?)",params![session,version,now()],|r|r.get(0)).msg()?;
        if !still_owned {
            return Err("Workspace access changed or expired before finalization.".into());
        }
        end_session(&tx, session, "finalized")?;
        tx.commit().msg()?;
        Ok(json!({"result":id,"state":"available","expires":expires}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalization_is_atomic_and_retained_results_do_not_resurrect() {
        let path = std::env::temp_dir().join(unique().unwrap());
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
        let s = db.get(&s.session).unwrap();
        db.transfer(&s, "human", s.version, "").unwrap();
        let s = db.get(&s.session).unwrap();
        let side = json!({"workspace":s,"capture_started":now(),"capture_finished":now(),"last_harness_result":{"operation":"tested","outcome":"exited","exit_code":7},"review":{"capture":"first","review":"digest","patch":"private capture","files":["a"]}});
        db.save_capture(&s.session, &side).unwrap();
        // Identical bytes are not an identical capture: provenance must stay bound.
        assert!(
            db.finalize(&s.session, s.version, "other", "digest", 3600)
                .is_err()
        );
        assert!(
            db.finalize(&s.session, s.version, "first", "wrong", 3600)
                .is_err()
        );
        // Fail after insertion while trying to end the VM: the entire transaction rolls back.
        db.0.execute_batch("CREATE TRIGGER fail_finalize BEFORE UPDATE OF phase ON sessions WHEN new.phase='finalized' BEGIN SELECT RAISE(ABORT,'injected storage failure'); END;").unwrap();
        assert!(
            db.finalize(&s.session, s.version, "first", "digest", 3600)
                .is_err()
        );
        assert_eq!(db.get(&s.session).unwrap().phase, "ready");
        assert!(db.saved_results().unwrap().is_empty());
        assert!(db.capture(&s.session, s.version, "digest").is_ok());
        db.0.execute_batch("DROP TRIGGER fail_finalize;").unwrap();
        // Expiry after insertion but before session retirement aborts the entire commit.
        db.0.execute_batch("CREATE TRIGGER expire_during_finalize AFTER INSERT ON saved_reviews BEGIN UPDATE sessions SET expires=unixepoch()-1 WHERE id=new.session; END;").unwrap();
        assert!(
            db.finalize(&s.session, s.version, "first", "digest", 3600)
                .unwrap_err()
                .contains("expired")
        );
        assert!(
            db.get(&s.session)
                .unwrap()
                .admit("human", s.version)
                .is_ok()
        );
        assert!(db.saved_results().unwrap().is_empty());
        db.0.execute_batch("DROP TRIGGER expire_during_finalize;")
            .unwrap();
        // Quota failure also preserves both capture and live lease.
        db.0.execute(
            "INSERT INTO saved_reviews VALUES('full',?,'f',0,?,'available',?,NULL)",
            params![s.session, now() + 9999, "x".repeat(MAX_BYTES as usize)],
        )
        .unwrap();
        // A different session owns the quota filler, so no replay can hide quota validation.
        let (other, _) = db
            .acquire(
                "client", "other", "chat", "project", 600, None, "offline", None,
            )
            .unwrap();
        db.0.execute(
            "UPDATE saved_reviews SET session=? WHERE id='full'",
            [&other.session],
        )
        .unwrap();
        assert!(
            db.finalize(&s.session, s.version, "first", "digest", 3600)
                .unwrap_err()
                .contains("full")
        );
        assert!(
            db.get(&s.session)
                .unwrap()
                .admit("human", s.version)
                .is_ok()
        );
        db.delete_result("full").unwrap();
        // A lost VM cannot strand an inaccessible temporary capture in the quota.
        db.save_capture(&other.session, &side).unwrap();
        db.lost(&other.session, "worker exited").unwrap();
        assert_eq!(
            db.0.query_row(
                "SELECT count(*) FROM captured_reviews WHERE session=?",
                [&other.session],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let kept = db
            .finalize(&s.session, s.version, "first", "digest", 3600)
            .unwrap();
        assert_eq!(db.get(&s.session).unwrap().phase, "finalized");
        assert!(db.cleanup_pending().unwrap().contains(&s.session));
        assert!(db.capture(&s.session, s.version, "digest").is_err());
        assert_eq!(
            kept,
            db.finalize(&s.session, s.version, "first", "digest", 3600)
                .unwrap()
        );
        assert!(
            db.finalize(&s.session, s.version, "first", "digest", 7200)
                .is_err()
        );
        let id = kept["result"].as_str().unwrap();
        assert_eq!(
            db.saved_result(id).unwrap()["last_harness_result"]["exit_code"],
            7
        );
        db.revoke("client").unwrap();
        db.reconcile().unwrap();
        assert_eq!(db.get(&s.session).unwrap().phase, "finalized");
        assert!(db.saved_result(id).is_ok());
        drop(db);
        let mut db = Journal::open(&path).unwrap();
        assert_eq!(
            db.saved_result(id).unwrap()["review"]["patch"],
            "private capture"
        );
        let export = path.join("expired.patch");
        let staged = crate::sandbox::projects::review::stage(&export, b"private capture").unwrap();
        db.0.execute(
            "UPDATE saved_reviews SET expires=unixepoch()-1 WHERE id=?",
            [id],
        )
        .unwrap();
        assert!(
            db.commit_result_export(id, "digest", &staged, &export)
                .is_err()
        );
        assert!(!export.exists());
        drop(staged);
        assert!(db.saved_result(id).is_err());
        let retry = db
            .finalize(&s.session, s.version, "first", "digest", 3600)
            .unwrap();
        assert_eq!(retry["state"], "expired");
        assert!(db.saved_results().unwrap().is_empty());
        db.delete_result(id).unwrap();
        assert_eq!(
            db.finalize(&s.session, s.version, "first", "digest", 3600)
                .unwrap()["state"],
            "deleted"
        );
        let retained_body: Option<String> =
            db.0.query_row("SELECT body FROM saved_reviews WHERE id=?", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(retained_body.is_none());
        fs::remove_dir_all(path).unwrap();
    }
}
