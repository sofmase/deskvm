use super::*;
mod adoption;
mod deadlines;
pub(crate) use deadlines::Deadlines;
mod task;
pub(crate) use task::{AttentionItem, AttentionKind, TaskReport, TaskState};
mod results;
mod recovery;
mod lifecycle;
pub(crate) use lifecycle::Action as LifecycleAction;
pub(super) use lifecycle::Runtime;

pub(super) struct Journal(Connection);
trait Db<T> {
    fn msg(self) -> Result<T>;
}
impl<T> Db<T> for rusqlite::Result<T> {
    fn msg(self) -> Result<T> {
        self.map_err(|e| e.to_string())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct HumanOrigin {
    pub label: String,
    pub adopted: bool,
    pub offer: Option<Value>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Session {
    pub session: String,
    pub run: String,
    pub conversation: String,
    pub project: String,
    pub client: String,
    pub label: String,
    pub phase: String,
    pub owner: String,
    pub version: i64,
    pub expires: i64,
    #[serde(flatten)]
    pub deadlines: Deadlines,
    pub pending: Option<String>,
    pub question: Option<String>,
    pub active: Option<String>,
    pub detail: Option<String>,
    pub baseline: Option<String>,
    pub parent: Option<String>,
    #[serde(serialize_with = "public_policy")]
    pub policy: super::super::WorkspacePolicy,
    pub profile: String,
    pub network: Option<Grant>,
    pub queue_position: Option<i64>,
    pub origin: Option<HumanOrigin>,
    pub cleanup_pending: bool,
    pub lifecycle: Option<Value>,
    pub park_supported: bool,
    pub park_unavailable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_command: Option<task::ObservedCommand>,
}
fn public_policy<S: serde::Serializer>(
    p: &super::super::WorkspacePolicy,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut policy = visible_limits(p);
    if let Some(template) = &p.template {
        policy["template"] = json!(template);
    }
    policy.serialize(serializer)
}

// Keep the limits identical on discovery and on a live run. Never serialize
// the stored policy here: it includes the owner's proxy and trust material.
fn visible_limits(p: &super::super::WorkspacePolicy) -> Value {
    let mut policy = json!({"cpus":p.cpus,"memory_gib":p.memory_gib,"max_command_seconds":p.max_command_seconds,"max_ttl_seconds":p.max_ttl_seconds,"read_only":p.read_only,"browser":p.browser,"https_destinations":p.outbound.as_ref().map(|r|&r.hosts)});
    if let Some(route) = &p.outbound
        && !route.bindings.is_empty()
    {
        if route.local_vault { policy["local_vault"] = json!(true); }
        policy["resources"] = json!(route.bindings);
        if !route.tools.is_empty() {
            policy["tools"] = Value::Array(route.tools.iter().map(|t|
                {
                    let mut info=json!({"argv":t.argv,"approval":t.approval});
                    if let Some(b)=&t.brokered {
                        info["mode"]=json!("brokered");info["method"]=json!("GET");
                        info["service"]=json!(t.connect[0]);info["auth"]=json!(b.auth);
                    }
                    if !t.direct.is_empty() {info["mode"]=json!("direct"); info["connect"]=json!(t.connect);}
                    info
                }).collect());
        }
    }
    if p.lightweight { policy["lightweight"] = json!(true); }
    if let Some(guidance) = &p.guidance {
        policy["guidance"] = json!(guidance);
    }
    policy
}
const SELECT: &str = "SELECT s.id,s.run,s.conversation,s.project,s.client,c.label,s.phase,s.owner,s.version,s.expires,s.pending,s.question,s.active,s.detail,cb.baseline,f.parent,pc.config,COALESCE(np.profile,'offline'),(SELECT json_object('request',g.id,'host',g.host,'operation',g.operation,'state',g.state,'version',g.version,'expires',g.expires) FROM grants g WHERE g.session=s.id ORDER BY g.rowid DESC LIMIT 1),CASE WHEN s.phase IN ('queued','resume_queued') AND s.expires>unixepoch() THEN (SELECT count(*) FROM workspace_queue aq JOIN sessions q ON q.id=aq.session JOIN clients qc ON qc.id=q.client WHERE q.phase IN ('queued','resume_queued') AND q.expires>unixepoch() AND qc.key_digest!=('revoked-'||qc.id) AND aq.seq<=(SELECT seq FROM workspace_queue WHERE session=s.id)) END,(SELECT json_object('label',h.label,'adopted',json(CASE WHEN h.adopted=1 THEN 'true' ELSE 'false' END),'offer',(SELECT json_object('id',o.id,'conversation',o.conversation,'state',o.state,'expires',o.expires,'version',o.version) FROM adoption_offers o WHERE o.session=s.id ORDER BY o.rowid DESC LIMIT 1)) FROM human_origins h WHERE h.session=s.id),EXISTS(SELECT 1 FROM cleanup d WHERE d.session=s.id),(SELECT json_object('checkpoint_available',json(CASE WHEN r.manifest IS NOT NULL AND r.consumed=0 THEN 'true' ELSE 'false' END),'request',r.request,'action',t.action,'status',t.status) FROM workspace_runtime r JOIN workspace_transitions t ON t.session=r.session AND t.id=r.request WHERE r.session=s.id),EXISTS(SELECT 1 FROM workspace_capabilities c WHERE c.session=s.id AND c.park_error IS NULL),(SELECT park_error FROM workspace_capabilities c WHERE c.session=s.id),
    (SELECT json_object('revision',tr.revision,'state',tr.state,'summary',tr.summary,'reported_at',tr.reported_at,
        'review_revision',tr.last_review_ref,'pending_review',json(CASE WHEN tr.review_ack=0 AND tr.review_revision IS NOT NULL THEN json_object('revision',tr.review_revision,'summary',tr.review_summary) END))
     FROM task_reports tr WHERE tr.session=s.id),
    (SELECT json_object('operation',last.operation,'outcome',last.outcome,'exit_code',last.exit_code)
     FROM last_workspace_command last WHERE last.session=s.id),
    min(s.expires,coalesce(d.run_until,s.expires)), d.help_until, coalesce(d.ceiling,s.expires),
    coalesce(d.run_ceiling,s.expires), d.reason, d.request
    FROM sessions s LEFT JOIN workspace_deadlines d ON d.session=s.id JOIN clients c ON s.client=c.id LEFT JOIN client_baselines cb ON cb.client=c.id LEFT JOIN forks f ON f.child=s.id LEFT JOIN policies pc ON pc.client=c.id LEFT JOIN network_profiles np ON np.session=s.id";
fn row(r: &rusqlite::Row) -> rusqlite::Result<Session> {
    let mut task: Option<TaskReport> = r.get::<_, Option<String>>(25)?
        .map(|v| serde_json::from_str(&v)).transpose()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(25, rusqlite::types::Type::Text, Box::new(e)))?;
    if let Some(report) = &mut task {
        report.fresh = matches!(r.get::<_,String>(6)?.as_str(),"queued"|"preparing"|"ready"|"parking"|"parked"|"resume_queued"|"restoring"|"recovery_pending")
            && r.get::<_,i64>(9)? > now() && (0..task::FRESH_SECONDS).contains(&now().saturating_sub(report.reported_at));
    }
    let deadlines = Deadlines {
        run_expires: r.get(27)?,
        help_expires: r.get(28)?,
        extend_until: r.get(29)?,
        run_ceiling: r.get(30)?,
        run_stopped: r.get(31)?,
        stopped_request: r.get(32)?,
    };
    if let Some(t) = task.as_mut()
        && deadlines.closed()
    {
        t.fresh = false;
    }
    Ok(Session {
        deadlines,
        task,
        last_command: r.get::<_,Option<String>>(26)?.map(|v| serde_json::from_str(&v)).transpose()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(26,rusqlite::types::Type::Text,Box::new(e)))?,
        session: r.get(0)?,
        run: r.get(1)?,
        conversation: r.get(2)?,
        project: r.get(3)?,
        client: r.get(4)?,
        label: r.get(5)?,
        phase: r.get(6)?,
        owner: r.get(7)?,
        version: r.get(8)?,
        expires: r.get(9)?,
        pending: r.get(10)?,
        question: r.get(11)?,
        active: r.get(12)?,
        detail: r.get(13)?,
        baseline: r.get(14)?,
        parent: r.get(15)?,
        profile: r.get(17)?,
        network: r
            .get::<_, Option<String>>(18)?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    18,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
        queue_position: r.get(19)?,
        cleanup_pending: r.get(21)?,
        lifecycle: r.get::<_, Option<String>>(22)?.map(|s| serde_json::from_str(&s)).transpose()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(22, rusqlite::types::Type::Text, Box::new(e)))?,
        park_supported: r.get(23)?,
        park_unavailable: r.get(24)?,
        origin: r
            .get::<_, Option<String>>(20)?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    20,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
        policy: match r.get::<_, Option<String>>(16)? {
            Some(config) => serde_json::from_str(&config).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    16,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            None => Default::default(),
        },
    })
}
impl Session {
    // A retained patch keeps its established provenance. Workspace status prose and
    // the attention inbox belong to the live run, with their own deletion boundary.
    pub(super) fn review_provenance(&self) -> Self {
        Self { task: None, last_command: None, ..self.clone() }
    }
    pub(crate) fn comparable_to(&self, other: &Self) -> bool {
        self.session != other.session
            && self.client == other.client
            && self.project == other.project
            && self.baseline.is_some()
            && self.baseline == other.baseline
    }
    pub(super) fn admit(&self, actor: &str, version: i64) -> Result<()> {
        if self.phase != "ready" || now() >= self.expires {
            return Err("Workspace is not ready or has expired.".into());
        }
        if actor == "agent" && self.deadlines.closed() {
            return Err("The agent run has stopped.".into());
        }
        if self.owner != actor || self.version != version {
            return Err("Control changed; reconnect to the workspace.".into());
        }
        if self.active.is_some() {
            return Err("Another workspace operation is in progress.".into());
        }
        Ok(())
    }
}
fn event(tx: &Connection, id: &str, kind: &str, payload: &Value) -> Result<()> {
    tx.execute(
        "INSERT INTO events(session,kind,payload) VALUES(?,?,?)",
        params![id, kind, payload.to_string()],
    )
    .msg()?;
    Ok(())
}

fn end_session(tx: &Connection, id: &str, phase: &str) -> Result<()> {
    lifecycle::ended(tx, id)?;
    task::ended(tx, id)?;
    tx.execute("INSERT OR IGNORE INTO cleanup VALUES(?)", [id])
        .msg()?;
    tx.execute("UPDATE adoption_offers SET state='canceled' WHERE session=? AND state IN ('offered','adopting')",[id]).msg()?;
    tx.execute("DELETE FROM workspace_deadlines WHERE session=?", [id])
        .msg()?;
    tx.execute("DELETE FROM grants WHERE session=?", [id])
        .msg()?;
    tx.execute("DELETE FROM ops WHERE session=?", [id]).msg()?;
    tx.execute("DELETE FROM events WHERE session=?", [id])
        .msg()?;
    tx.execute("UPDATE sessions SET phase=?,version=version+1,active=NULL,pending=NULL,question=NULL,detail=NULL WHERE id=?",params![phase,id]).msg()?;
    event(tx, id, phase, &Value::Null)?;
    tx.execute("DELETE FROM captured_reviews WHERE session=?", [id]).msg()?;
    Ok(())
}

impl Journal {
    pub(super) fn read_clients(dir:&Path)->Result<Self>{
        let db=Connection::open_with_flags(dir.join("workspaces.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).msg()?;
        db.busy_timeout(Duration::from_secs(3)).msg()?;
        Ok(Self(db))
    }
    pub(super) fn open(dir: &Path) -> Result<Self> {
        let db = Connection::open(dir.join("workspaces.sqlite")).msg()?;
        db.busy_timeout(Duration::from_secs(5)).msg()?;
        // Two first-time connections can both hold a read lock during the WAL upgrade.
        // SQLite may return BUSY immediately in that case, even with busy_timeout set.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)) {
                Ok(mode) if mode == "wal" => break,
                Ok(mode) => return Err(format!("Workspace journal requires WAL, got {mode}.")),
                Err(error)
                    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(15))
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS clients(id TEXT PRIMARY KEY,label TEXT NOT NULL,project TEXT NOT NULL,key_digest TEXT UNIQUE NOT NULL);
        CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY,run TEXT UNIQUE NOT NULL,client TEXT NOT NULL REFERENCES clients(id),
           request_id TEXT NOT NULL,conversation TEXT NOT NULL,project TEXT NOT NULL,ttl INTEGER NOT NULL,expires INTEGER NOT NULL,
           owner TEXT NOT NULL DEFAULT 'agent',phase TEXT NOT NULL DEFAULT 'preparing',version INTEGER NOT NULL DEFAULT 1,
           active TEXT,pending TEXT,question TEXT,detail TEXT,UNIQUE(client,request_id));
        CREATE TABLE IF NOT EXISTS native_creations(key TEXT PRIMARY KEY,hash TEXT NOT NULL,ids TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS human_origins(session TEXT PRIMARY KEY REFERENCES sessions(id),label TEXT NOT NULL,adopted INTEGER NOT NULL DEFAULT 0,creation TEXT NOT NULL REFERENCES native_creations(key));
        CREATE TABLE IF NOT EXISTS adoption_offers(id TEXT PRIMARY KEY,session TEXT NOT NULL REFERENCES sessions(id),client TEXT NOT NULL,project TEXT NOT NULL,conversation TEXT NOT NULL,version INTEGER NOT NULL,expires INTEGER NOT NULL,state TEXT NOT NULL,accepted_version INTEGER);
        CREATE TABLE IF NOT EXISTS acquisitions(client TEXT NOT NULL,key TEXT NOT NULL,hash TEXT NOT NULL,PRIMARY KEY(client,key));
        CREATE TABLE IF NOT EXISTS ops(session TEXT NOT NULL REFERENCES sessions(id),id TEXT NOT NULL,hash TEXT NOT NULL,
            status TEXT NOT NULL,reply TEXT,PRIMARY KEY(session,id));
        CREATE TABLE IF NOT EXISTS cancellations(session TEXT NOT NULL REFERENCES sessions(id),id TEXT NOT NULL,version INTEGER NOT NULL,PRIMARY KEY(session,id));
        CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY,session TEXT NOT NULL REFERENCES sessions(id),kind TEXT NOT NULL,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS client_baselines(client TEXT PRIMARY KEY REFERENCES clients(id),baseline TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS forks(child TEXT PRIMARY KEY REFERENCES sessions(id), parent TEXT NOT NULL REFERENCES sessions(id));
        CREATE TABLE IF NOT EXISTS policies(client TEXT PRIMARY KEY REFERENCES clients(id),config TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS network_profiles(session TEXT PRIMARY KEY REFERENCES sessions(id),profile TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS grants(session TEXT NOT NULL REFERENCES sessions(id),id TEXT NOT NULL,host TEXT NOT NULL,operation TEXT NOT NULL,version INTEGER NOT NULL,expires INTEGER NOT NULL,seconds INTEGER NOT NULL,state TEXT NOT NULL,PRIMARY KEY(session,id));
        CREATE TABLE IF NOT EXISTS tool_access(
            seq INTEGER PRIMARY KEY,session TEXT NOT NULL,request TEXT NOT NULL,at INTEGER NOT NULL,
            actor TEXT NOT NULL,mode TEXT NOT NULL,resource TEXT NOT NULL,service TEXT,
            decision TEXT NOT NULL,state TEXT NOT NULL,UNIQUE(session,request));
        CREATE TRIGGER IF NOT EXISTS tool_access_change AFTER UPDATE OF state ON grants
        BEGIN
            UPDATE tool_access SET state=NEW.state, decision=CASE
              WHEN NEW.state='approved' AND decision='pending' THEN 'allowed'
              WHEN NEW.state='denied' THEN 'denied' ELSE decision END
            WHERE session=NEW.session AND request=NEW.id;
        END;
        CREATE TRIGGER IF NOT EXISTS tool_access_end AFTER DELETE ON grants
        BEGIN
            UPDATE tool_access SET state='interrupted'
            WHERE session=OLD.session AND request=OLD.id AND state IN ('requested','approved','in_use','revoking');
        END;
        CREATE TABLE IF NOT EXISTS disposable_calls(
            id TEXT PRIMARY KEY, slot INTEGER NOT NULL CHECK(slot IN (0,1)), client TEXT REFERENCES clients(id),
            conversation TEXT, call_id TEXT, started INTEGER NOT NULL, finished INTEGER,
            state TEXT NOT NULL, stop_requested INTEGER NOT NULL DEFAULT 0, exit_code INTEGER);
        CREATE INDEX IF NOT EXISTS disposable_live ON disposable_calls(finished,started);
        CREATE TABLE IF NOT EXISTS cleanup(session TEXT PRIMARY KEY REFERENCES sessions(id));
        CREATE TABLE IF NOT EXISTS captured_reviews(session TEXT PRIMARY KEY REFERENCES sessions(id),body TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS saved_reviews(id TEXT PRIMARY KEY,session TEXT NOT NULL UNIQUE REFERENCES sessions(id),fingerprint TEXT NOT NULL,created INTEGER NOT NULL,expires INTEGER NOT NULL,state TEXT NOT NULL,body TEXT,summary TEXT);
        CREATE INDEX IF NOT EXISTS by_session ON events(session,seq);
        CREATE INDEX IF NOT EXISTS terminal_events ON events(seq DESC) WHERE kind IN ('ended','expired','finalized');
        COMMIT;").msg()?;
        deadlines::schema(&db)?;
        lifecycle::schema(&db)?;
        recovery::schema(&db)?;
        task::schema(&db)?;
        Ok(Self(db))
    }
    pub(super) fn pair(
        &self,
        id: &str,
        label: &str,
        project: &str,
        token: &str,
        baseline: Option<&str>,
        policy: &super::super::WorkspacePolicy,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction().msg()?;
        tx.execute(
            "INSERT INTO clients VALUES(?,?,?,?)",
            params![id, label, project, digest(token.as_bytes())],
        )
        .msg()?;
        tx.execute(
            "INSERT INTO policies VALUES(?,?)",
            params![
                id,
                serde_json::to_string(policy).map_err(|e| e.to_string())?
            ],
        )
        .msg()?;
        if let Some(id_baseline) = baseline {
            tx.execute(
                "INSERT INTO client_baselines VALUES(?,?)",
                params![id, id_baseline],
            )
            .msg()?;
        }
        tx.commit().msg()
    }
    pub(super) fn authenticate(&self, token: &str) -> Result<String> {
        if token.len() != 64 {
            return Err("Unpaired client.".into());
        }
        self.0
            .query_row(
                "SELECT id FROM clients WHERE key_digest=?",
                [digest(token.as_bytes())],
                |r| r.get(0),
            )
            .optional()
            .msg()?
            .ok_or_else(|| "Unpaired client.".into())
    }
    pub(super) fn clients(&self) -> Result<Vec<Value>> {
        let mut query = self.0.prepare("SELECT c.id,c.label,c.project,c.key_digest LIKE 'revoked-%',b.baseline,p.config FROM clients c LEFT JOIN client_baselines b ON b.client=c.id LEFT JOIN policies p ON p.client=c.id ORDER BY c.label,c.id").msg()?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .msg()?;
        rows.map(|r| {
            let (id,label,project,revoked,baseline,config) = r.msg()?;
            let policy = config.map(|s| serde_json::from_str::<super::super::WorkspacePolicy>(&s))
                .transpose().map_err(|e| e.to_string())?.unwrap_or_default();
            Ok(json!({"client":id,"label":label,"project":project,"revoked":revoked,"baseline":baseline,"policy":policy}))
        }).collect()
    }
    pub(super) fn workspace_profile(&self, client: &str, project: &str) -> Result<Value> {
        let granted: bool = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM clients WHERE id=? AND project=? AND key_digest!=('revoked-'||id))",
            params![client, project],
            |r| r.get(0),
        ).msg()?;
        if !granted {
            return Err("Project outside this client's grant.".into());
        }
        let p = self.client_policy(client)?;
        let mut policy = visible_limits(&p);
        // Read only the grant snapshot, even if the template was retired.
        // No catalog enumeration, file names, dependency list, or run data.
        if let Some(t) = &p.template {
            policy["template"] = json!({"name":t.name, "version":t.version, "profile":t.profile});
        }
        Ok(json!({"project":project, "policy":policy}))
    }

    pub(super) fn client_policy(&self, client: &str) -> Result<super::super::WorkspacePolicy> {
        let config: Option<String> = self
            .0
            .query_row(
                "SELECT p.config FROM clients c LEFT JOIN policies p ON p.client=c.id WHERE c.id=?",
                [client],
                |r| r.get(0),
            )
            .msg()?;
        let policy: super::super::WorkspacePolicy = config
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        policy.validate()?;
        Ok(policy)
    }
    pub(super) fn revoke(&mut self, client: &str) -> Result<Vec<String>> {
        let tx = self.0.transaction().msg()?;
        let found = tx
            .execute(
                "UPDATE clients SET key_digest='revoked-'||id WHERE id=?",
                [client],
            )
            .msg()?;
        if found == 0 {
            return Err("Unknown client.".into());
        }
        tx.execute(
            "UPDATE disposable_calls SET stop_requested=1 WHERE client=? AND finished IS NULL",
            [client],
        )
        .msg()?;
        let ids = {
            let mut q = tx
                .prepare(
                    "SELECT id FROM sessions WHERE client=? AND phase NOT IN ('expired','ended','finalized')",
                )
                .msg()?;
            q.query_map([client], |r| r.get(0))
                .msg()?
                .collect::<rusqlite::Result<Vec<String>>>()
                .msg()?
        };
        tx.commit().msg()?;
        Ok(ids)
    }
    #[cfg(test)]
    pub(super) fn acquire(
        &mut self,
        client: &str,
        key: &str,
        conversation: &str,
        project: &str,
        ttl: u32,
        parent: Option<&Session>,
        profile: &str,
        fingerprint: Option<&str>,
    ) -> Result<(Session, bool)> {
        self.acquire_timed(
            client,
            key,
            conversation,
            project,
            ttl,
            parent,
            profile,
            fingerprint,
            None,
        )
    }
    pub(super) fn acquire_timed(
        &mut self,
        client: &str,
        key: &str,
        conversation: &str,
        project: &str,
        ttl: u32,
        parent: Option<&Session>,
        profile: &str,
        fingerprint: Option<&str>,
        run_seconds: Option<u32>,
    ) -> Result<(Session, bool)> {
        let tx = self.0.transaction().msg()?;
        let permitted: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM clients c LEFT JOIN policies pc ON pc.client=c.id WHERE c.id=? AND project=? AND c.key_digest!=('revoked-'||c.id) AND ? <= COALESCE(json_extract(pc.config,'$.max_ttl_seconds'),86400))",
                params![client, project,ttl],
                |r| r.get(0),
            )
            .msg()?;
        if !permitted {
            return Err("Project or lifetime outside this client's grant.".into());
        }
        if profile == "approved_https" {
            let enabled:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM policies WHERE client=? AND json_type(config,'$.outbound')='object')",[client],|r|r.get(0)).msg()?;
            if !enabled || parent.is_some_and(|p| p.profile != "approved_https") {
                return Err("Outbound profile outside this grant.".into());
            }
        } else if profile != "offline" {
            return Err("Unknown workspace network profile.".into());
        }
        let previous: Option<(String, String, String, u32)> = tx
            .query_row(
                "SELECT id,conversation,project,ttl FROM sessions WHERE client=? AND request_id=?",
                params![client, key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .msg()?;
        if let Some((id, c, p, t)) = previous {
            if c != conversation || p != project || t != ttl {
                return Err("Acquisition key already used with different parameters.".into());
            }
            drop(tx);
            let existing = self.get(&id)?;
            if existing.origin.is_some() {
                return Err(
                    "Use the explicit adoption contract for a human-created workspace.".into(),
                );
            }
            if existing.profile != profile
                || existing.parent.as_deref() != parent.map(|p| p.session.as_str())
            {
                return Err("Acquisition key already used with a different source.".into());
            }
            return Ok((existing, false));
        }
        let count: i64 = tx
            .query_row(
                "SELECT count(*) FROM sessions s JOIN clients c ON c.id=s.client WHERE phase NOT IN ('ended','expired','finalized') AND expires>unixepoch() AND c.key_digest!=('revoked-'||c.id)",
                [],
                |r| r.get(0),
            )
            .msg()?;
        if count >= 32 {
            return Err("32 workspaces are already queued or active.".into());
        }
        let id = unique()?;
        let run = unique()?;
        let started = now();
        let deadline = started + i64::from(ttl);
        let expires = parent.map_or(deadline, |p| deadline.min(p.expires));
        tx.execute("INSERT INTO sessions (id,run,client,request_id,conversation,project,ttl,expires,phase,detail) VALUES(?,?,?,?,?,?,?,?,'queued','Waiting for agent VM capacity.')",
            params![id,run,client,key,conversation,project,ttl,expires]).msg()?;
        let maximum:u32=tx.query_row("SELECT coalesce((SELECT json_extract(config,'$.max_ttl_seconds') FROM policies WHERE client=?),86400)",[client],|r|r.get(0)).msg()?;
        deadlines::create(&tx, &id, started, expires, maximum, run_seconds, parent)?;
        if let Some(p) = parent {
            tx.execute("INSERT INTO forks VALUES(?,?)", params![id, p.session])
                .msg()?;
        }
        tx.execute(
            "INSERT INTO network_profiles VALUES(?,?)",
            params![id, profile],
        )
        .msg()?;
        if let Some(hash) = fingerprint {
            tx.execute(
                "INSERT INTO acquisitions VALUES(?,?,?)",
                params![client, key, hash],
            )
            .msg()?;
        }
        lifecycle::enqueue(&tx, &id)?;
        event(&tx, &id, "acquired", &json!({"profile":profile}))?;
        tx.commit().msg()?;
        Ok((self.get(&id)?, true))
    }
    pub(super) fn acquisition(
        &self,
        client: &str,
        key: &str,
        hash: &str,
    ) -> Result<Option<Session>> {
        let saved: Option<(String,String)> = self.0.query_row(
            "SELECT s.id,a.hash FROM sessions s JOIN acquisitions a ON a.client=s.client AND a.key=s.request_id WHERE s.client=? AND s.request_id=?",
            params![client,key], |r|Ok((r.get(0)?,r.get(1)?)),
        ).optional().msg()?;
        let Some((id, original)) = saved else {
            return Ok(None);
        };
        if original != hash {
            return Err("Acquisition key already used with different parameters.".into());
        }
        Ok(Some(self.get(&id)?))
    }
    pub(super) fn get(&self, id: &str) -> Result<Session> {
        self.0
            .query_row(&format!("{SELECT} WHERE s.id=?"), [id], row)
            .optional()
            .msg()?
            .ok_or_else(|| "Unknown workspace.".into())
    }
    pub(super) fn authorized(&self, client: &str, id: &str, run: &str) -> Result<Session> {
        let s = self.bound(client, id, run)?;
        if s.deadlines.closed() && !matches!(s.phase.as_str(), "ended" | "expired" | "finalized") {
            return Err("The run has stopped. Reconnect for the outcome. The workspace is private to its owner.".into());
        }
        Ok(s)
    }
    pub(super) fn bound(&self, client: &str, id: &str, run: &str) -> Result<Session> {
        self.0
            .query_row(
                &format!("{SELECT} WHERE s.id=? AND s.run=? AND s.client=? AND NOT EXISTS(SELECT 1 FROM human_origins h WHERE h.session=s.id AND h.adopted=0)"),
                params![id, run, client],
                row,
            )
            .optional()
            .msg()?
            .ok_or_else(|| "Unknown workspace or run.".into())
    }
    pub(super) fn resolve_link(&self, url: &str) -> Result<Session> {
        let (session, run) = links::parse(url)?;
        let result = self.0.query_row(
            &format!("{SELECT} WHERE s.id=? AND s.run=? AND s.expires>? AND s.phase IN ('queued','preparing','ready','parking','parked','resume_queued','restoring','recovery_pending') AND c.key_digest!=('revoked-'||c.id)"),
            params![session, run, now()], row,
        ).optional().msg()?;
        result
            .filter(|s| !s.deadlines.closed())
            .ok_or_else(|| links::UNAVAILABLE.into())
    }
    pub(super) fn queued(&self) -> Result<Vec<Session>> {
        let mut query = self.0.prepare(&format!("{SELECT} WHERE s.phase IN ('queued','resume_queued') AND s.expires>unixepoch() AND c.key_digest!=('revoked-'||c.id) ORDER BY (SELECT seq FROM workspace_queue WHERE session=s.id) LIMIT 32")).msg()?;
        query
            .query_map([], row)
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
    pub(super) fn queue_detail(&self, id: &str, reason: &str) -> Result<()> {
        self.0.execute("UPDATE sessions SET detail=? WHERE id=? AND phase IN ('queued','resume_queued') AND COALESCE(detail,'')!=?",params![reason,id,reason]).msg()?;
        Ok(())
    }
    pub(super) fn starting(&mut self, id: &str) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        if tx.execute("UPDATE sessions SET phase='preparing',detail=NULL WHERE id=? AND phase='queued' AND expires>unixepoch()",[id]).msg()? != 1 {
            return Err("Queued workspace is no longer available.".into());
        }
        tx.execute("DELETE FROM workspace_queue WHERE session=?", [id]).msg()?;
        event(&tx, id, "starting", &Value::Null)?;
        tx.commit().msg()
    }
    pub(super) fn ready(&mut self, id: &str) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        let changed = tx.execute(
            "UPDATE sessions SET phase='ready' WHERE id=? AND phase='preparing' AND expires>unixepoch()",
            [id],
        )
        .msg()?;
        if changed != 1 {
            return Err("Workspace ended before readiness was confirmed.".into());
        }
        recovery::record_ready(&tx, id, "live", "", "")?;
        event(&tx, id, "ready", &Value::Null)?;
        tx.commit().msg()
    }
    pub(super) fn events(&self, id: &str, after: i64) -> Result<Vec<Value>> {
        let mut q=self.0.prepare("SELECT seq,kind,payload FROM events WHERE session=? AND seq>? ORDER BY seq LIMIT 100").msg()?;
        let rows=q.query_map(params![id,after],|r|{
            let payload:String=r.get(2)?;
            Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"data":serde_json::from_str::<Value>(&payload).unwrap_or(Value::Null)}))
        }).msg()?;
        rows.collect::<rusqlite::Result<_>>().msg()
    }
    pub(super) fn latest_harness_result(&self, session: &str) -> Result<Option<Value>> {
        // Human commands and review captures have no stored public reply. Read
        // the last actual harness result, not a review helper's completion event.
        self.0.query_row(
            "SELECT id,json_extract(reply,'$.outcome'),json_extract(reply,'$.exit_code') FROM ops WHERE session=? AND status='completed' AND json_type(reply,'$.outcome') IS NOT NULL ORDER BY rowid DESC LIMIT 1",
            [session], |r| Ok(json!({"operation":r.get::<_,String>(0)?,"outcome":r.get::<_,String>(1)?,"exit_code":r.get::<_,Option<i64>>(2)?})),
        ).optional().msg()
    }
    pub(super) fn replay(&self, s: &Session, id: &str, hash: &str) -> Result<Option<Value>> {
        if s.expires <= now() || matches!(s.phase.as_str(), "ended" | "expired" | "finalized") {
            return Err("Workspace access ended.".into());
        }
        let op: Option<(String, String, Option<String>)> = self
            .0
            .query_row(
                "SELECT hash,status,reply FROM ops WHERE session=? AND id=?",
                params![s.session, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .msg()?;
        let Some((saved, status, reply)) = op else {
            return Ok(None);
        };
        if hash != saved {
            return Err("Operation ID already used with different parameters.".into());
        }
        Ok(Some(match reply {
            Some(r) => serde_json::from_str(&r).map_err(|e| e.to_string())?,
            None => json!({"outcome":status,"operation":id}),
        }))
    }
    fn check_quota(tx: &Connection, id: &str) -> Result<()> {
        let (count,bytes):(i64,i64)=tx.query_row("SELECT count(*),COALESCE(sum(length(CAST(reply AS BLOB))),0) FROM ops WHERE session=?",[id],|r|Ok((r.get(0)?,r.get(1)?))).msg()?;
        if count >= 1024 || bytes >= 32 * 1024 * 1024 {
            return Err("Workspace operation journal limit reached.".into());
        }
        Ok(())
    }
    pub(super) fn canceled(&self, session: &str, operation: &str, version: i64) -> Result<bool> {
        let saved: Option<i64> = self
            .0
            .query_row(
                "SELECT version FROM cancellations WHERE session=? AND id=?",
                params![session, operation],
                |row| row.get(0),
            )
            .optional()
            .msg()?;
        if saved.is_some_and(|saved| saved != version) {
            return Err("Operation ID was canceled under an earlier control version.".into());
        }
        Ok(saved.is_some())
    }
    pub(super) fn cancel(
        &mut self,
        s: &Session,
        operation: &str,
        version: i64,
    ) -> Result<&'static str> {
        let status: Option<String> = self
            .0
            .query_row(
                "SELECT status FROM ops WHERE session=? AND id=?",
                params![s.session, operation],
                |row| row.get(0),
            )
            .optional()
            .msg()?;
        if status.as_deref().is_some_and(|status| status != "pending") {
            return Ok("finished");
        }
        if !self.canceled(&s.session, operation, version)? {
            let tx = self.0.transaction().msg()?;
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM cancellations WHERE session=?",
                    [&s.session],
                    |row| row.get(0),
                )
                .msg()?;
            if count >= 1024 {
                return Err("Workspace cancellation journal limit reached.".into());
            }
            tx.execute(
                "INSERT INTO cancellations VALUES(?,?,?)",
                params![s.session, operation, version],
            )
            .msg()?;
            event(
                &tx,
                &s.session,
                "cancellation_requested",
                &json!({"operation":operation,"version":version}),
            )?;
            tx.commit().msg()?;
        }
        Ok(if s.active.as_deref() == Some(operation) {
            "cancel_requested"
        } else {
            "canceled_before_start"
        })
    }
    pub(super) fn begin(&mut self, id: &str, op: &str, hash: &str) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        Self::check_quota(&tx, id)?;
        tx.execute(
            "INSERT INTO ops(session,id,hash,status) VALUES(?,?,?,'pending')",
            params![id, op, hash],
        )
        .msg()?;
        tx.execute("UPDATE sessions SET active=? WHERE id=?", params![op, id])
            .msg()?;
        event(&tx, id, "operation_started", &json!({"operation":op}))?;
        tx.commit().msg()
    }
    pub(super) fn finish(
        &mut self,
        id: &str,
        op: &str,
        mut reply: Value,
        private: bool,
    ) -> Result<Value> {
        reply["operation"] = json!(op);
        let tx = self.0.transaction().msg()?;
        if !private { task::finished_command(&tx,id,op,&reply)?; }
        tx.execute(
            "UPDATE ops SET status='completed',reply=? WHERE session=? AND id=?",
            params![
                if private {
                    None
                } else {
                    Some(reply.to_string())
                },
                id,
                op
            ],
        )
        .msg()?;
        tx.execute(
            "UPDATE sessions SET active=NULL WHERE id=? AND active=?",
            params![id, op],
        )
        .msg()?;
        event(
            &tx,
            id,
            "operation_finished",
            &json!({"operation":op,"exit_code":reply["exit_code"]}),
        )?;
        if tx
            .execute(
                "UPDATE sessions SET owner='human' WHERE id=? AND owner='taking'",
                [id],
            )
            .msg()?
            == 1
        {
            event(&tx, id, "human_control", &Value::Null)?;
        }
        tx.commit().msg()?;
        Ok(reply)
    }
    pub(super) fn ask(
        &mut self,
        s: &Session,
        version: i64,
        op: &str,
        question: &str,
        help_seconds: Option<u32>,
    ) -> Result<Value> {
        let hash = if let Some(limit) = help_seconds {
            if !(1..=86400).contains(&limit) {
                return Err("Choose 1–86400 seconds for human help.".into());
            }
            digest(&serde_json::to_vec(&("ask", version, question, limit)).unwrap())
        } else {
            digest(&serde_json::to_vec(&("ask", version, question)).unwrap())
        };
        if let Some(reply) = self.replay(s, op, &hash)? {
            return Ok(reply);
        }
        s.admit("agent", version)?;
        let tx = self.0.transaction().msg()?;
        Self::check_quota(&tx, &s.session)?;
        let until = deadlines::ask(&tx, s, help_seconds)?;
        let reply =
            json!({"request":op,"owner":"waiting","version":version+1,"help_expires":until});
        tx.execute(
            "INSERT INTO ops VALUES(?,?,?,'completed',?)",
            params![s.session, op, hash, reply.to_string()],
        )
        .msg()?;
        tx.execute(
            "UPDATE sessions SET owner='waiting',version=version+1,pending=?,question=? WHERE id=?",
            params![op, question, s.session],
        )
        .msg()?;
        event(&tx, &s.session, "human_requested", &json!({"request":op}))?;
        tx.commit().msg()?;
        Ok(reply)
    }
    pub(super) fn start_take(&mut self, s: &Session, version: i64) -> Result<()> {
        if s.phase != "ready" || s.owner != "agent" || s.version != version || s.expires <= now() {
            return Err("Control has changed or the workspace expired.".into());
        }
        let tx = self.0.transaction().msg()?;
        tx.execute(
            "UPDATE sessions SET owner='taking',version=version+1 WHERE id=?",
            [&s.session],
        )
        .msg()?;
        event(&tx, &s.session, "taking_control", &Value::Null)?;
        tx.commit().msg()
    }
    pub(super) fn transfer(
        &mut self,
        s: &Session,
        target: &str,
        version: i64,
        note: &str,
    ) -> Result<Value> {
        if s.version != version || s.phase != "ready" || s.expires <= now() || s.active.is_some() {
            return Err("Workspace is busy, expired, or control has changed.".into());
        }
        if s.deadlines.closed() {
            return Err(
                "The run ended. This workspace can no longer be returned to the harness.".into(),
            );
        }
        if target == "agent" && s.origin.as_ref().is_some_and(|h| !h.adopted) {
            return Err(
                "This human-created copy requires an explicit offer and harness acceptance.".into(),
            );
        }
        if note.len() > 2048 {
            return Err("Keep the decision under 2048 bytes.".into());
        }
        let tx = self.0.transaction().msg()?;
        deadlines::require_live(&tx, s)?;
        match (s.owner.as_str(), target) {
            ("agent" | "waiting", "human") => {
                tx.execute(
                    "UPDATE sessions SET owner='human',version=version+1 WHERE id=?",
                    [&s.session],
                )
                .msg()?;
                event(
                    &tx,
                    &s.session,
                    "human_control",
                    &json!({"request":s.pending}),
                )?;
            }
            ("human", "agent") | ("waiting", "decline") => {
                tx.execute(
                    "UPDATE workspace_deadlines SET help_until=NULL WHERE session=?",
                    [&s.session],
                )
                .msg()?;
                tx.execute("UPDATE sessions SET owner='agent',version=version+1,pending=NULL,question=NULL WHERE id=?",[&s.session]).msg()?;
                event(
                    &tx,
                    &s.session,
                    if target == "decline" {
                        "declined"
                    } else {
                        "returned"
                    },
                    &json!({"request":s.pending,"note":note,"version":version+1}),
                )?;
            }
            _ => return Err("This transfer is unavailable in the current state.".into()),
        }
        tx.commit().msg()?;
        Ok(json!(self.get(&s.session)?))
    }
    pub(super) fn lost(&mut self, id: &str, reason: &str) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        tx.execute("UPDATE workspace_runtime SET consumed=1 WHERE session=?", [id]).msg()?;
        tx.execute("UPDATE workspace_transitions SET status='failed' WHERE session=? AND status='pending'", [id]).msg()?;
        tx.execute("DELETE FROM workspace_queue WHERE session=?", [id]).msg()?;
        tx.execute(
            "UPDATE ops SET status='unknown' WHERE session=? AND status='pending'",
            [id],
        )
        .msg()?;
        tx.execute(
            "UPDATE sessions SET phase='lost',active=NULL,version=version+1,detail=? WHERE id=?",
            params![reason, id],
        )
        .msg()?;
        tx.execute("DELETE FROM captured_reviews WHERE session=?", [id]).msg()?;
        event(&tx, id, "lost", &json!({"reason":reason}))?;
        tx.commit().msg()
    }
    pub(super) fn end(&mut self, id: &str, phase: &str) -> Result<()> {
        if self.get(id)?.phase == "finalized" { return Ok(()); }
        let tx = self.0.transaction().msg()?;
        end_session(&tx, id, phase)?;
        tx.commit().msg()
    }
    pub(super) fn queue_cleanup(&self, id: &str) -> Result<()> {
        self.0
            .execute("INSERT OR IGNORE INTO cleanup VALUES(?)", [id])
            .msg()?;
        Ok(())
    }
    pub(super) fn cleanup_pending(&self) -> Result<Vec<String>> {
        let mut q = self
            .0
            .prepare("SELECT session FROM cleanup LIMIT 100")
            .msg()?;
        q.query_map([], |r| r.get(0))
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
    pub(super) fn cleaned(&self, id: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction().msg()?;
        tx.execute("DELETE FROM workspace_storage WHERE session=?", [id]).msg()?;
        tx.execute("DELETE FROM cleanup WHERE session=?", [id]).msg()?;
        tx.commit().msg()
    }
    pub(super) fn expired(&self, when: i64) -> Result<Vec<String>> {
        let mut q = self
            .0
            .prepare(
                "SELECT id FROM sessions WHERE expires<=? AND phase NOT IN ('ended','expired','finalized')",
            )
            .msg()?;
        q.query_map([when], |r| r.get(0))
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
    pub(super) fn revoked_sessions(&self) -> Result<Vec<String>> {
        let mut query = self.0.prepare("SELECT s.id FROM sessions s JOIN clients c ON c.id=s.client WHERE c.key_digest=('revoked-'||c.id) AND s.phase NOT IN ('ended','expired','finalized')").msg()?;
        query
            .query_map([], |r| r.get(0))
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
    pub(super) fn reconcile(&self) -> Result<()> {
        self.expire_results()?;
        let tx = self.0.unchecked_transaction().msg()?;
        tx.execute("UPDATE grants SET state=CASE WHEN state IN ('in_use','revoking') THEN 'interrupted' ELSE 'revoked' END WHERE state IN ('requested','approved','in_use','revoking')",[]).msg()?;
        tx.execute(
            "UPDATE adoption_offers SET state='interrupted' WHERE state IN ('offered','adopting')",
            [],
        )
        .msg()?;
        tx.execute("DELETE FROM captured_reviews", []).msg()?;
        lifecycle::restart(&tx)?;
        tx.execute("UPDATE ops SET status='unknown' WHERE status='pending'", [])
            .msg()?;
        tx.execute("INSERT INTO events(session,kind,payload) SELECT id,'lost','{}' FROM sessions WHERE phase IN ('preparing','ready')",[]).msg()?;
        tx.execute("UPDATE sessions SET phase='lost',active=NULL,version=version+1,detail='Library restarted. Guest termination is unconfirmed; unfinished operations have unknown outcomes.' WHERE phase IN ('preparing','ready')",[]).msg()?;
        tx.commit().msg()
    }
    pub(super) fn workspace_shortcuts(&self) -> Result<Vec<WorkspaceShortcut>> {
        // Keep the switcher in a stable order while commands and control change.
        // The menu needs identity only, even for a busy library with queued VMs.
        let mut query = self.0.prepare_cached(
            "SELECT s.id, s.run, coalesce(CASE WHEN h.adopted=0 THEN h.label END, nullif(s.conversation,''), s.project) AS title,
                CASE WHEN h.adopted=0 THEN 'Your copy' ELSE c.label END AS origin
             FROM sessions s JOIN clients c ON c.id=s.client LEFT JOIN human_origins h ON h.session=s.id
             WHERE s.phase NOT IN ('ended','expired','finalized') AND s.expires>unixepoch()
               AND c.key_digest!=('revoked-'||c.id)
             ORDER BY title COLLATE NOCASE, origin COLLATE NOCASE, s.id"
        ).msg()?;
        query.query_map([], |row| Ok(WorkspaceShortcut {
            session: row.get(0)?, run: row.get(1)?, title: row.get(2)?, origin: row.get(3)?,
        })).msg()?.collect::<rusqlite::Result<_>>().msg()
    }

    // Keep every open workspace reachable, even when many recent runs have ended.
    // History is intentionally limited; it must not crowd out interrupted disks.
    pub(super) fn library_activity(&self, history: bool) -> Result<Vec<Session>> {
        // Ending a session clears its old events and writes one terminal event.
        // Live refreshes do not materialize history. The terminal index supplies
        // the most recent 100 workspace IDs before we join their full records.
        let sql = if history {
            format!("WITH recent AS (
                SELECT session AS id,seq FROM events WHERE kind IN ('ended','expired','finalized')
                ORDER BY seq DESC LIMIT 100)
                {SELECT} JOIN recent h ON h.id=s.id ORDER BY h.seq DESC")
        } else {
            format!("{SELECT} WHERE s.phase NOT IN ('ended','expired','finalized') ORDER BY s.rowid DESC")
        };
        let mut query = self.0.prepare(&sql).msg()?;
        query.query_map([],row).msg()?.collect::<rusqlite::Result<_>>().msg()
    }

    pub(super) fn activity(&self) -> Result<Vec<Session>> {
        let mut q = self
            .0
            .prepare(&format!(
                "{SELECT} ORDER BY s.phase IN ('ready','preparing','queued','parking','parked','resume_queued','restoring','recovery_pending') DESC, s.rowid DESC LIMIT 100"
            ))
            .msg()?;
        q.query_map([], row)
            .msg()?
            .collect::<rusqlite::Result<_>>()
            .msg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_identity_survives_restart_and_late_readiness_cannot_revive_work() {
        let path = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&path).unwrap();
        let mut db = Journal::open(&path).unwrap();
        db.pair(
            "c",
            "Client",
            "repo",
            &"a".repeat(64),
            None,
            &Default::default(),
        )
        .unwrap();
        let (queued, _) = db
            .acquire(
                "c",
                "first",
                "chat",
                "repo",
                600,
                None,
                "offline",
                Some("original"),
            )
            .unwrap();
        db.reconcile().unwrap();
        let restored = db.acquisition("c", "first", "original").unwrap().unwrap();
        assert_eq!(restored.phase, "queued");
        assert_eq!(restored.expires, queued.expires);
        assert!(db.acquisition("c", "first", "changed").is_err());
        db.end(&queued.session, "ended").unwrap();
        assert!(db.starting(&queued.session).is_err());
        assert!(db.ready(&queued.session).is_err());
        assert_eq!(
            db.acquisition("c", "first", "original")
                .unwrap()
                .unwrap()
                .phase,
            "ended"
        );
        let (expiring, _) = db
            .acquire(
                "c",
                "second",
                "chat",
                "repo",
                600,
                None,
                "offline",
                Some("second"),
            )
            .unwrap();
        db.starting(&expiring.session).unwrap();
        db.0.execute(
            "UPDATE sessions SET expires=unixepoch()-1 WHERE id=?",
            [&expiring.session],
        )
        .unwrap();
        assert!(db.ready(&expiring.session).is_err());
        assert_ne!(db.get(&expiring.session).unwrap().phase, "ready");
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn concurrent_first_open_creates_one_usable_journal() {
        for _ in 0..8 {
            let path = std::env::temp_dir().join(unique().unwrap());
            fs::create_dir(&path).unwrap();
            let barrier = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        barrier.wait();
                        let db = Journal::open(&path).unwrap();
                        assert!(db.activity().unwrap().is_empty());
                    });
                }
            });
            fs::remove_dir_all(path).unwrap();
        }
    }

    #[test]
    fn library_keeps_older_interrupted_workspaces_outside_the_history_limit() {
        let path = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&path).unwrap();
        let mut db = Journal::open(&path).unwrap();
        db.pair("c", "Client", "repo", &"a".repeat(64), None, &Default::default()).unwrap();
        let (lost, _) = db.acquire("c", "first", "lost chat", "repo", 600, None, "offline", None).unwrap();
        db.0.execute("UPDATE sessions SET phase='lost' WHERE id=?", [&lost.session]).unwrap();
        let (old, _) = db.acquire("c", "old", "ended last", "repo", 400, None, "offline", None).unwrap();
        for i in 0..102 {
            let (ended, _) = db.acquire("c", &format!("later-{i}"), "chat", "repo", 600, None, "offline", None).unwrap();
            db.end(&ended.session, "ended").unwrap();
        }
        db.end(&old.session, "ended").unwrap();
        let history=db.library_activity(true).unwrap();
        assert_eq!(history.len(), 100);
        assert_eq!(history[0].session, old.session);
        let open=db.library_activity(false).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].session, lost.session);
        assert_eq!(db.attention_items().unwrap().len(), 1);
        db.0.execute("UPDATE sessions SET expires=0 WHERE id=?", [&lost.session]).unwrap();
        assert_eq!(db.attention_items().unwrap().len(), 0);
        drop(db);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn cancellation_survives_reopen_and_preserves_other_operations() {
        let path = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&path).unwrap();
        let mut db = Journal::open(&path).unwrap();
        db.pair(
            "c",
            "Client",
            "repo",
            &"a".repeat(64),
            None,
            &Default::default(),
        )
        .unwrap();
        let (workspace, _) = db
            .acquire("c", "request", "chat", "repo", 600, None, "offline", None)
            .unwrap();
        db.starting(&workspace.session).unwrap();
        db.ready(&workspace.session).unwrap();
        // Exercise migration from an existing library without the new table.
        db.0.execute("DROP TABLE cancellations", []).unwrap();
        drop(db);
        let mut db = Journal::open(&path).unwrap();
        let s = db.get(&workspace.session).unwrap();
        assert_eq!(
            db.cancel(&s, "future", s.version).unwrap(),
            "canceled_before_start"
        );
        db.begin(&s.session, "active", "hash").unwrap();
        let active = db.get(&s.session).unwrap();
        assert_eq!(
            db.cancel(&active, "future", s.version).unwrap(),
            "canceled_before_start"
        );
        assert_eq!(
            db.get(&s.session).unwrap().active.as_deref(),
            Some("active")
        );
        assert_eq!(
            db.cancel(&active, "active", s.version).unwrap(),
            "cancel_requested"
        );
        db.finish(&s.session, "active", json!({"outcome":"canceled"}), false)
            .unwrap();
        assert_eq!(
            db.cancel(&db.get(&s.session).unwrap(), "active", s.version)
                .unwrap(),
            "finished"
        );
        drop(db);
        let db = Journal::open(&path).unwrap();
        assert!(db.canceled(&s.session, "future", s.version).unwrap());
        assert!(db.canceled(&s.session, "future", s.version + 1).is_err());
        assert!(!db.canceled(&s.session, "different", s.version).unwrap());
        drop(db);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn restart_preserves_finished_results_and_marks_interrupted_operations_unknown() {
        let path = std::env::temp_dir().join(unique().unwrap());
        fs::create_dir(&path).unwrap();
        let mut db = Journal::open(&path).unwrap();
        db.pair(
            "c",
            "Client",
            "repo",
            &"a".repeat(64),
            None,
            &Default::default(),
        )
        .unwrap();
        let (workspace, _) = db
            .acquire("c", "acquire", "chat", "repo", 600, None, "offline", None)
            .unwrap();
        let id = &workspace.session;
        db.starting(id).unwrap();
        db.ready(id).unwrap();
        db.begin(id, "one", "first-hash").unwrap();
        db.finish(id, "one", json!({"stdout":"done"}), false)
            .unwrap();
        db.begin(id, "two", "second-hash").unwrap();
        drop(db);

        let mut db = Journal::open(&path).unwrap();
        db.reconcile().unwrap();
        let state = db.get(id).unwrap();
        assert_eq!(state.phase, "lost");
        assert!(!state.cleanup_pending);
        assert!(state.admit("agent", 1).is_err());
        assert_eq!(
            db.replay(&state, "one", "first-hash").unwrap().unwrap()["stdout"],
            "done"
        );
        assert_eq!(
            db.replay(&state, "two", "second-hash").unwrap().unwrap()["outcome"],
            "unknown"
        );
        assert!(db.replay(&state, "two", "another-hash").is_err());
        db.end(id, "expired").unwrap();
        assert_eq!(db.cleanup_pending().unwrap(), vec![id.clone()]);
        assert!(db.get(id).unwrap().cleanup_pending);
        assert!(
            db.replay(&db.get(id).unwrap(), "one", "first-hash")
                .is_err()
        );
        db.cleaned(id).unwrap();
        assert!(db.cleanup_pending().unwrap().is_empty());
        assert!(!db.get(id).unwrap().cleanup_pending);
        drop(db);
        fs::remove_dir_all(path).unwrap();
    }
}

pub(crate) mod disposable;
mod network;
pub(crate) use network::Grant;
