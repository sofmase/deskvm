use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Grant {
    pub request: String,
    pub operation: String,
    pub host: String,
    pub version: i64,
    pub expires: i64,
    pub state: String,
}
impl Journal {
    /// Owner-only. Keep bounded delivery metadata when the ordinary event journal is cleared.
    pub(crate) fn access_history(&self, session: &str) -> Result<Value> {
        self.get(session)?;
        let mut q=self.0.prepare("SELECT seq,at,actor,mode,resource,service,decision,state FROM tool_access
            WHERE session=? ORDER BY seq DESC LIMIT 256").msg()?;
        let rows=q.query_map([session], |r|Ok(json!({
            "sequence":r.get::<_,i64>(0)?, "at":r.get::<_,i64>(1)?,
            "actor":r.get::<_,String>(2)?, "mode":r.get::<_,String>(3)?,
            "resource":r.get::<_,String>(4)?, "service":r.get::<_,Option<String>>(5)?,
            "decision":r.get::<_,String>(6)?, "state":r.get::<_,String>(7)?
        }))).msg()?.collect::<rusqlite::Result<Vec<_>>>().msg()?;
        Ok(json!({"session":session,"entries":rows}))
    }

    pub(in super::super) fn reconcile_network(&mut self) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        let changed = {
            let mut q=tx.prepare("SELECT g.session,g.id,CASE WHEN g.expires<=? THEN 'expired' ELSE 'revoked' END FROM grants g JOIN sessions s ON s.id=g.session WHERE g.state IN ('requested','approved') AND (g.expires<=? OR s.version!=g.version OR s.phase!='ready' OR (s.owner!='agent' AND NOT (s.owner='human' AND g.id GLOB 'owner-tool-*' AND s.active IS g.operation)))").msg()?;
            q.query_map(params![now(), now()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .msg()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .msg()?
        };
        for (session, id, state) in changed {
            tx.execute(
                "UPDATE grants SET state=? WHERE session=? AND id=?",
                params![state, session, id],
            )
            .msg()?;
            event(
                &tx,
                &session,
                "network_closed",
                &json!({"request":id,"state":state}),
            )?;
        }
        tx.commit().msg()
    }
    pub(crate) fn request_network(
        &mut self,
        s: &Session,
        version: i64,
        id: &str,
        op: &str,
        host: &str,
        seconds: u32,
    ) -> Result<Value> {
        if s.policy.outbound.as_ref().is_some_and(|r| r.local_vault) {
            return Err("Local vault resources are available only through reviewed Direct commands or Brokered reads.".into());
        }
        if id.starts_with("owner-tool-") || id.starts_with("direct-") || id.starts_with("broker-") {
            return Err("Reserved tool request identifier.".into());
        }
        if s.profile != "approved_https"
            || !s
                .policy
                .outbound
                .as_ref()
                .is_some_and(|c| c.hosts.iter().any(|h| h == host))
        {
            return Err("This destination is outside the workspace network policy.".into());
        }
        if !(1..=300).contains(&seconds) {
            return Err("A grant may last 1–300 seconds.".into());
        }
        s.admit("agent", version)?;
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        let existing: Option<(String, String, i64, u32, String, i64)> = tx
            .query_row(
                "SELECT host,operation,version,seconds,CASE WHEN state IN ('requested','approved') AND expires<=? THEN 'expired' ELSE state END,expires FROM grants WHERE session=? AND id=?",
                params![now(), s.session, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()
            .msg()?;
        if let Some((h, o, v, t, state, expires)) = existing {
            if h != host || o != op || v != version || t != seconds {
                return Err("Network request ID already used with other parameters.".into());
            }
            return Ok(json!({"request":id,"state":state,"expires":expires}));
        }
        let busy:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM grants WHERE session=? AND version=? AND expires>? AND state IN ('requested','approved','in_use','revoking'))",params![s.session,version,now()],|r|r.get(0)).msg()?;
        if busy {
            return Err("Resolve the current network request first.".into());
        }
        let count: i64 = tx
            .query_row(
                "SELECT count(*) FROM grants WHERE session=?",
                [&s.session],
                |r| r.get(0),
            )
            .msg()?;
        if count >= 256 {
            return Err("Network request history limit reached.".into());
        }
        let expires = (now() + i64::from(seconds))
            .min(s.expires)
            .min(s.deadlines.cutoff());
        tx.execute(
            "INSERT INTO grants VALUES(?,?,?,?,?,?,?,'requested')",
            params![s.session, id, host, op, version, expires, seconds],
        )
        .msg()?;
        event(
            &tx,
            &s.session,
            "network_requested",
            &json!({"request":id,"operation":op,"host":host,"method":"GET","port":443,"expires":expires}),
        )?;
        tx.commit().msg()?;
        Ok(json!({"request":id,"state":"requested","expires":expires}))
    }

    pub(crate) fn decide_network(
        &mut self,
        s: &Session,
        version: i64,
        id: &str,
        decision: &str,
    ) -> Result<Value> {
        if s.deadlines.closed()
            || s.version != version
            || !(s.owner == "agent"
                || (s.owner == "human"
                    && id.starts_with("owner-tool-")
                    && s.network.as_ref().is_some_and(|g| {
                        g.request == id && s.active.as_ref() == Some(&g.operation)
                    })))
            || s.phase != "ready"
            || s.expires <= now()
        {
            return Err("Network request expired or control changed.".into());
        }
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        let state: String = tx
            .query_row(
                "SELECT state FROM grants WHERE session=? AND id=? AND version=? AND expires>?",
                params![s.session, id, version, now()],
                |r| r.get(0),
            )
            .optional()
            .msg()?
            .ok_or("No matching live network request.")?;
        let next = match (decision, state.as_str()) {
            ("allow", "requested") => "approved",
            ("deny", "requested") => "denied",
            ("revoke", "approved") => "revoked",
            ("revoke", "in_use") => "revoking",
            ("revoke", "revoking" | "revoked") => return Ok(json!({"state":state})),
            _ => return Err("Network request already resolved or unavailable.".into()),
        };
        tx.execute(
            "UPDATE grants SET state=? WHERE session=? AND id=?",
            params![next, s.session, id],
        )
        .msg()?;
        event(
            &tx,
            &s.session,
            "network_decision",
            &json!({"request":id,"state":next}),
        )?;
        tx.commit().msg()?;
        Ok(json!({"request":id,"state":next}))
    }

    pub(crate) fn authorized_network(&self, s: &Session, id: &str, op: &str) -> Result<Grant> {
        let grant = s.network.as_ref().ok_or("No network grant.")?;
        if s.profile != "approved_https"
            || s.phase != "ready"
            || s.owner != "agent"
            || s.version != grant.version
            || grant.operation != op
            || grant.request != id
            || grant.state != "approved"
            || grant.expires <= now()
            || s.expires <= now()
        {
            return Err("Network grant unavailable for this operation.".into());
        }
        Ok(grant.clone())
    }

    /// Only a VM worker with the currently executing command can reach this path.
    /// Automatic decisions come exclusively from the owner's pinned tool policy.
    pub(crate) fn tool_grant(
        &mut self,
        session: &str,
        op: &str,
        host: &str,
        automatic: bool,
        direct: bool,
        tool_index: usize,
    ) -> Result<Grant> {
        let s = self.get(session)?;
        if s.policy.outbound.as_ref().is_some_and(|r| r.local_vault)
            && (!direct || !crate::personal::vault::local::connected(&s)) {
            return Err("Ask the owner to connect the local vault in Run details.".into());
        }
        if s.profile != "approved_https"
            || !matches!(s.owner.as_str(), "agent" | "human")
            || s.active.as_deref() != Some(op)
            || s.phase != "ready"
            || s.deadlines.closed()
            || self.canceled(session, op, s.version)?
        {
            return Err("Tool operation is no longer active.".into());
        }
        let mut request = super::super::unique()?;
        // Only a worker-created Direct request can have this reserved prefix.
        // Index the immutable reviewed rule so the owner can identify the
        // exact command even when several rules use one alias.
        let mut broker=None;
        if direct {
            let r=s.policy.outbound.as_ref().ok_or("Missing policy.")?;
            let t=r.tools.get(tool_index).ok_or("Missing reviewed tool.")?;
            if !t.deliveries().iter().any(|d| r.resolve_resource(&d.resource).ok()==Some(host))
                || automatic != (t.approval==crate::sandbox::tool::Approval::Automatic) {
                return Err("Direct rule changed.".into());
            }
            if let Some(b)=&t.brokered {
                broker=Some((&t.connect[0],&b.auth));
                request=format!("broker-{tool_index}-{request}");
            } else {request = format!("direct-{tool_index}-{request}");}
        }
        // Owner-originated reads stay bound to the active owner operation and its control version.
        if s.owner == "human" {
            request = format!("owner-tool-{request}");
        }
        let state = if automatic { "approved" } else { "requested" };
        let expires = (now() + 90).min(s.expires).min(s.deadlines.cutoff());
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        let n = tx.execute(
            "INSERT INTO grants SELECT ?,?,?,?,?,?,90,? WHERE ? > ?
             AND EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client WHERE s.id=? AND s.version=? AND s.active=? AND s.phase='ready' AND s.owner=? AND c.key_digest NOT LIKE 'revoked-%')
             AND NOT EXISTS(SELECT 1 FROM grants WHERE session=? AND state IN ('requested','approved','in_use','revoking') AND expires>?)
             AND (SELECT count(*) FROM grants WHERE session=?) < 256",
            params![session,request,host,op,s.version,expires,state,expires,now(),session,s.version,op,s.owner,session,now(),session]).msg()?;
        if n != 1 {
            return Err("No available tool read for this run.".into());
        }
        let local=s.policy.outbound.as_ref().is_some_and(|r|r.local_vault);
        let mut event_data=json!({"request":request,"operation":op,"host":host,
            "method":if local {"LOCAL"} else {"GET"}, "expires":expires,
            "via":if direct {"direct"}else{"tool"},"automatic":automatic});
        if let Some((service,auth))=broker {
            event_data["method"]=json!("GET");
            event_data["service"]=json!(service);
            event_data["auth"]=json!(auth);
            event_data["via"]=json!("brokered");
        }
        if !local {event_data["port"]=json!(443);}
        let alias=s.policy.outbound.as_ref().and_then(|r|r.binding_name(host)).ok_or("No reviewed alias.")?;
        let mode=if broker.is_some() {"brokered"} else if direct {"direct"} else {"mediated"};
        tx.execute("INSERT INTO tool_access(session,request,at,actor,mode,resource,service,decision,state)
            VALUES(?,?,unixepoch(),?,?,?,?,?,?)", params![session,request,s.owner,mode,alias,
                broker.map(|b| b.0),if automatic {"automatic"} else {"pending"},state]).msg()?;
        tx.execute("DELETE FROM tool_access WHERE seq <= (SELECT max(seq) FROM tool_access)-512",[]).msg()?;
        event(&tx,session,"network_requested",&event_data)?;
        if automatic {
            event(
                &tx,
                session,
                "network_decision",
                &json!({"request":request,"state":"approved","via":"tool_policy"}),
            )?;
        }
        tx.commit().msg()?;
        Ok(Grant {
            request,
            operation: op.into(),
            host: host.into(),
            version: s.version,
            expires,
            state: state.into(),
        })
    }

    pub(crate) fn await_tool(
        &self,
        session: &str,
        g: &Grant,
        open: &std::sync::atomic::AtomicBool,
        activation: Option<&str>,
    ) -> Result<()> {
        while open.load(std::sync::atomic::Ordering::Acquire) && g.expires > now() {
            let s = self.get(session)?;
            if activation.is_some() && crate::personal::vault::local::activation(&s).as_deref()!=activation {
                return Err("The local vault connection changed.".into());
            }
            if s.active.as_ref() != Some(&g.operation)
                || s.version != g.version
                || s.owner
                    != if g.request.starts_with("owner-tool-") {
                        "human"
                    } else {
                        "agent"
                    }
                || s.deadlines.closed()
                || self.canceled(session, &g.operation, g.version)?
            {
                break;
            }
            let Some(current) = s.network.filter(|n| n.request == g.request) else {
                break;
            };
            match current.state.as_str() {
                "approved" => return Ok(()),
                "requested" => std::thread::sleep(std::time::Duration::from_millis(90)),
                _ => break,
            }
        }
        Err("Tool access was declined, canceled or expired.".into())
    }

    pub(crate) fn close_tool(&mut self, session: &str, g: &Grant) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        if tx.execute("UPDATE grants SET state='revoked' WHERE session=? AND id=? AND state IN ('requested','approved')",params![session,g.request]).msg()?==1 {
            event(&tx,session,"network_closed",&json!({"request":g.request,"state":"revoked"}))?;
        }
        tx.commit().msg()
    }

    pub(crate) fn consume_network(&mut self, session: &str, g: &Grant) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        let changed=tx.execute("UPDATE grants SET state='in_use' WHERE session=? AND id=? AND version=? AND host=? AND operation=? AND state='approved' AND expires>? AND EXISTS(SELECT 1 FROM sessions s JOIN clients c ON c.id=s.client WHERE s.id=grants.session AND s.version=grants.version AND s.active=grants.operation AND s.owner=CASE WHEN grants.id GLOB 'owner-tool-*' THEN 'human' ELSE 'agent' END AND s.phase='ready' AND s.expires>? AND c.key_digest NOT LIKE 'revoked-%')",params![session,g.request,g.version,g.host,g.operation,now(),now()]).msg()?;
        if changed != 1 {
            return Err("Destination grant expired, revoked or already consumed.".into());
        }
        event(
            &tx,
            session,
            "network_started",
            &json!({"request":g.request,"operation":g.operation,"host":g.host}),
        )?;
        tx.commit().msg()
    }
    pub(crate) fn network_live(&self, session: &str, g: &Grant) -> Result<bool> {
        self.0.query_row("SELECT EXISTS(SELECT 1 FROM grants g JOIN sessions s ON s.id=g.session JOIN clients c ON c.id=s.client WHERE g.session=? AND g.id=? AND g.state='in_use' AND g.expires>? AND s.expires>? AND s.version=g.version AND s.active=g.operation AND s.phase='ready' AND s.owner=CASE WHEN g.id GLOB 'owner-tool-*' THEN 'human' ELSE 'agent' END AND c.key_digest NOT LIKE 'revoked-%')",params![session,g.request,now(),now()],|r|r.get(0)).msg()
    }
    pub(crate) fn direct_live(&self, session: &str, g: &Grant) -> Result<bool> {
        self.0.query_row("SELECT EXISTS(SELECT 1 FROM grants g JOIN sessions s ON s.id=g.session JOIN clients c ON c.id=s.client WHERE g.session=? AND g.id=? AND g.state='completed' AND g.expires>? AND s.expires>? AND s.version=g.version AND s.active=g.operation AND s.phase='ready' AND s.owner=CASE WHEN g.id GLOB 'owner-tool-*' THEN 'human' ELSE 'agent' END AND c.key_digest NOT LIKE 'revoked-%')",params![session,g.request,now(),now()],|r|r.get(0)).msg()
    }
    pub(crate) fn finish_network(
        &mut self,
        session: &str,
        g: &Grant,
        succeeded: bool,
    ) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .msg()?;
        if tx.execute("UPDATE grants SET state=CASE WHEN state='revoking' THEN 'revoked' WHEN expires<=? THEN 'expired' ELSE ? END WHERE session=? AND id=? AND state IN ('in_use','revoking')",params![now(),if succeeded{"completed"}else{"interrupted"},session,g.request]).msg()?==1{
            event(&tx,session,"network_finished",&json!({"request":g.request,"result":if succeeded{"received"}else{"interrupted; remote effects uncertain"}}))?;
        }
        tx.commit().msg()
    }
}
