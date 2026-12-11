//! One bounded task report and one outstanding review notice per retained run.
//! Reports describe harness work. They never acquire guest control or extend a lease.
use super::*;

pub(crate) const FRESH_SECONDS: i64 = 120;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskState {
    Working,
    ReadyForReview,
    Completed,
    Failed,
    Disconnected,
}

impl TaskState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::ReadyForReview => "Ready for review",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Disconnected => "Connection lost",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct TaskReport {
    pub revision: i64,
    pub state: TaskState,
    pub summary: String,
    pub reported_at: i64,
    #[serde(default)]
    pub fresh: bool,
    pub review_revision: Option<i64>,
    pub pending_review: Option<ReviewNotice>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ReviewNotice {
    pub revision: i64,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AttentionItem {
    pub session: String,
    pub run: String,
    pub kind: AttentionKind,
    // The ticket is intentionally opaque to the native menu.
    pub ticket: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttentionKind {
    Help,
    Network,
    Review,
    Interrupted,
    RunDeadline,
    Deletion,
}

impl AttentionItem {
    pub(crate) fn label(&self) -> String {
        let reason = match self.kind {
            AttentionKind::Help => "Help requested",
            AttentionKind::Network => "Network approval",
            AttentionKind::Review => "Result ready for review",
            AttentionKind::Interrupted => "Workspace interrupted",
            AttentionKind::RunDeadline => "Agent access ends within a minute",
            AttentionKind::Deletion => "Workspace deletes within a minute",
        };
        format!(
            "{reason} · VM {}",
            self.session.chars().take(8).collect::<String>()
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ObservedCommand {
    pub operation: String,
    pub outcome: String,
    pub exit_code: Option<i64>,
}

pub(super) fn finished_command(
    tx: &Connection,
    session: &str,
    operation: &str,
    reply: &Value,
) -> Result<()> {
    let Some(outcome @ ("exited" | "canceled")) = reply["outcome"].as_str() else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO last_workspace_command VALUES(?,?,?,?) ON CONFLICT(session) DO UPDATE SET
        operation=excluded.operation,outcome=excluded.outcome,exit_code=excluded.exit_code",
        params![session, operation, outcome, reply["exit_code"].as_i64()],
    )
    .msg()?;
    Ok(())
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS task_reports(
        session TEXT PRIMARY KEY REFERENCES sessions(id),revision INTEGER NOT NULL,state TEXT NOT NULL,
        summary TEXT NOT NULL,reported_at INTEGER NOT NULL,last_review_ref INTEGER,
        review_revision INTEGER,review_summary TEXT,review_ack INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS last_workspace_command(
        session TEXT PRIMARY KEY REFERENCES sessions(id),operation TEXT NOT NULL,outcome TEXT NOT NULL,exit_code INTEGER);
        CREATE TABLE IF NOT EXISTS notified_workspace_requests(
        session TEXT NOT NULL REFERENCES sessions(id),kind TEXT NOT NULL,ticket TEXT NOT NULL,
        PRIMARY KEY(session,kind));").msg()
}

pub(super) fn ended(tx: &Connection, session: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM last_workspace_command WHERE session=?",
        [session],
    )
    .msg()?;
    // End already erases command output and free-form questions. Keep only the
    // historical state and host timestamp, never the report's private prose.
    tx.execute(
        "UPDATE task_reports SET summary='',review_summary=NULL,review_revision=NULL,
                last_review_ref=NULL,review_ack=1 WHERE session=?",
        [session],
    )
    .msg()?;
    tx.execute(
        "DELETE FROM notified_workspace_requests WHERE session=?",
        [session],
    )
    .msg()?;
    Ok(())
}

impl Journal {
    pub(in crate::sandbox::sessions) fn report_task(
        &mut self,
        s: &Session,
        version: i64,
        revision: i64,
        state: TaskState,
        summary: &str,
        review: Option<i64>,
    ) -> Result<TaskReport> {
        if s.expires <= now()
            || s.deadlines.closed()
            || !matches!(
                s.phase.as_str(),
                "queued" | "preparing" | "ready" | "parked"
            )
            || s.owner != "agent"
            || s.version != version
        {
            return Err("Task report requires current agent control of a live workspace.".into());
        }
        if summary.len() > 240
            || summary.chars().any(|c| {
                c.is_control()
                    || matches!(c,
             '\u{2028}'|'\u{2029}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(
                "Use a single line of up to 240 printable bytes for the task summary.".into(),
            );
        }
        if revision < 1 || (state == TaskState::ReadyForReview) != review.is_some() {
            return Err("Use a positive report revision and supply a review revision only for ready_for_review.".into());
        }
        let prev = s.task.as_ref();
        if let Some(old) = prev
            && old.revision == revision
            && old.state == state
            && old.summary == summary
            && old.review_revision == review
        {
            return Ok(old.clone());
        }
        let expected = prev.map_or(Some(1), |r| r.revision.checked_add(1));
        if expected != Some(revision) {
            return Err("Task report revision changed. Reconnect for the latest revision.".into());
        }
        let serialized = serde_json::to_value(state).map_err(|e| e.to_string())?;
        let tx = self.0.transaction().msg()?;
        if prev.is_none() {
            // An upgraded library can have a journaled command before its first task report.
            tx.execute("INSERT OR IGNORE INTO last_workspace_command
                SELECT session,id,json_extract(reply,'$.outcome'),json_extract(reply,'$.exit_code')
                FROM ops WHERE session=? AND status='completed' AND json_extract(reply,'$.outcome') IN ('exited','canceled')
                ORDER BY rowid DESC LIMIT 1", [&s.session]).msg()?;
        }
        let prior_review: Option<i64> = tx
            .query_row(
                "SELECT review_revision FROM task_reports WHERE session=?",
                [&s.session],
                |row| row.get(0),
            )
            .optional()
            .msg()?
            .flatten();
        if let Some(r) = review
            && (r < 1 || (Some(r) != prior_review && r != revision))
        {
            return Err(
                "Reference the existing review revision or this new report revision.".into(),
            );
        }
        tx.execute("INSERT INTO task_reports(session,revision,state,summary,reported_at,last_review_ref)
            VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(session) DO UPDATE SET revision=excluded.revision,
            state=excluded.state,summary=excluded.summary,reported_at=excluded.reported_at,last_review_ref=excluded.last_review_ref",
            params![s.session,revision,serialized.as_str(),summary,now(),review]).msg()?;
        if review.is_some() && review != prior_review {
            tx.execute("UPDATE task_reports SET review_revision=?,review_summary=?,review_ack=0 WHERE session=?",
                params![review,summary,s.session]).msg()?;
        }
        tx.commit().msg()?;
        self.get(&s.session)?
            .task
            .ok_or_else(|| "Task report unavailable.".into())
    }

    pub(in crate::sandbox::sessions) fn acknowledge_review(
        &self,
        session: &str,
        run: &str,
        revision: i64,
    ) -> Result<()> {
        let changed = self.0.execute("UPDATE task_reports SET review_ack=1 WHERE session=?1 AND review_revision=?3
            AND EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client WHERE s.id=?1 AND s.run=?2
            AND s.expires>unixepoch() AND s.phase NOT IN ('ended','expired','finalized') AND c.key_digest!=('revoked-'||c.id))",
            params![session,run,revision]).msg()?;
        if changed == 0 {
            return Err("This review notice is no longer current.".into());
        }
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn attention_items(&self) -> Result<Vec<AttentionItem>> {
        let mut q=self.0.prepare("WITH live AS (
            SELECT s.id,s.run,s.phase,s.owner,s.pending,s.version,s.expires,d.reason,
                   coalesce(d.help_until,d.run_until,s.expires) AS cutoff
            FROM sessions s JOIN clients c ON c.id=s.client LEFT JOIN workspace_deadlines d ON d.session=s.id
            WHERE s.expires>unixepoch() AND s.phase NOT IN ('ended','expired','finalized') AND c.key_digest!=('revoked-'||c.id))
            SELECT id,run,0,pending FROM live WHERE owner='waiting' AND pending IS NOT NULL AND phase!='lost' AND reason IS NULL AND cutoff>unixepoch()
            UNION ALL SELECT s.id,s.run,1,g.id FROM live s JOIN grants g ON g.session=s.id
            WHERE s.phase='ready' AND g.version=s.version AND g.state='requested' AND g.expires>unixepoch()
            UNION ALL SELECT s.id,s.run,2,CAST(t.review_revision AS TEXT) FROM live s JOIN task_reports t ON t.session=s.id
            WHERE t.review_revision IS NOT NULL AND t.review_ack=0 AND s.phase!='lost'
            UNION ALL SELECT id,run,3,CAST(version AS TEXT) FROM live WHERE phase='lost'
            UNION ALL SELECT id,run,4,CAST(cutoff AS TEXT) FROM live WHERE reason IS NULL AND phase!='lost'
              AND cutoff<expires AND cutoff>unixepoch() AND cutoff<=unixepoch()+60 AND expires>unixepoch()+60
            UNION ALL SELECT id,run,5,CAST(expires AS TEXT) FROM live WHERE expires<=unixepoch()+60
            ORDER BY 3,1").msg()?;
        q.query_map([], |r| {
            Ok(AttentionItem {
                session: r.get(0)?,
                run: r.get(1)?,
                kind: match r.get::<_, u8>(2)? {
                    0 => AttentionKind::Help,
                    1 => AttentionKind::Network,
                    2 => AttentionKind::Review,
                    3 => AttentionKind::Interrupted,
                    4 => AttentionKind::RunDeadline,
                    _ => AttentionKind::Deletion,
                },
                ticket: r.get(3)?,
            })
        })
        .msg()?
        .collect::<rusqlite::Result<_>>()
        .msg()
    }

    pub(in crate::sandbox::sessions) fn claim_notifications(
        &mut self,
        items: &[AttentionItem],
    ) -> Result<bool> {
        let tx = self.0.transaction().msg()?;
        let mut new = false;
        for item in items {
            let kind = match item.kind {
                AttentionKind::Help => "help",
                AttentionKind::Review => "review",
                AttentionKind::RunDeadline => "run_deadline",
                AttentionKind::Deletion => "deletion",
                _ => continue,
            };
            new |= tx.execute("INSERT INTO notified_workspace_requests VALUES(?,?,?)
                ON CONFLICT(session,kind) DO UPDATE SET ticket=excluded.ticket WHERE ticket!=excluded.ticket",
                params![item.session,kind,item.ticket]).msg()? != 0;
        }
        tx.commit().msg()?;
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopen_preserves_acknowledgment_notification_and_report_order() {
        let path = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&path).unwrap();
        let mut db = Journal::open(&path).unwrap();
        db.pair(
            "client",
            "Harness",
            "repo",
            &"a".repeat(64),
            None,
            &Default::default(),
        )
        .unwrap();
        let (first, _) = db
            .acquire(
                "client", "request", "chat", "repo", 600, None, "offline", None,
            )
            .unwrap();
        db.starting(&first.session).unwrap();
        db.ready(&first.session).unwrap();
        // Simulate a library from the previous release with its existing run.
        db.0.execute_batch("DROP TABLE task_reports; DROP TABLE notified_workspace_requests;")
            .unwrap();
        drop(db);
        let mut db = Journal::open(&path).unwrap();
        let current = db.get(&first.session).unwrap();
        assert!(current.task.is_none());
        let initial = db
            .report_task(
                &current,
                current.version,
                1,
                TaskState::ReadyForReview,
                "First result",
                Some(1),
            )
            .unwrap();
        let entries = db.attention_items().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(db.claim_notifications(&entries).unwrap());
        assert!(!db.claim_notifications(&entries).unwrap());
        db.acknowledge_review(&current.session, &current.run, 1)
            .unwrap();
        drop(db);
        let mut db = Journal::open(&path).unwrap();
        let s = db.get(&first.session).unwrap();
        let replay = db
            .report_task(
                &s,
                s.version,
                1,
                TaskState::ReadyForReview,
                "First result",
                Some(1),
            )
            .unwrap();
        assert_eq!(replay.reported_at, initial.reported_at);
        assert!(replay.pending_review.is_none());
        assert!(db.attention_items().unwrap().is_empty());
        assert!(
            db.report_task(&s, s.version, 1, TaskState::Failed, "Different", None)
                .is_err()
        );
        db.report_task(
            &s,
            s.version,
            2,
            TaskState::ReadyForReview,
            "Second result",
            Some(2),
        )
        .unwrap();
        assert!(db.acknowledge_review(&s.session, &s.run, 1).is_err());
        let entries = db.attention_items().unwrap();
        assert_eq!(entries[0].ticket, "2");
        assert!(db.claim_notifications(&entries).unwrap());
        drop(db);
        let mut db = Journal::open(&path).unwrap();
        let entries = db.attention_items().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!db.claim_notifications(&entries).unwrap());
        let s = db.get(&first.session).unwrap();
        assert!(
            db.report_task(&s, s.version, 3, TaskState::Working, "Bad\nlabel", None)
                .is_err()
        );
        assert!(
            db.report_task(&s, s.version, 3, TaskState::Working, &"a".repeat(241), None)
                .is_err()
        );
        db.end(&s.session, "ended").unwrap();
        assert!(db.attention_items().unwrap().is_empty());
        let last = db.get(&s.session).unwrap().task.unwrap();
        assert!(!last.fresh && last.summary.is_empty() && last.pending_review.is_none());
        drop(db);
        fs::remove_dir_all(path).unwrap();
    }
}
