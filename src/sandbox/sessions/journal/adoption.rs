//! Owner-created copies stay private until a specific harness chat accepts.
use super::*;

impl Journal {
    pub(in crate::sandbox::sessions) fn complete_adoption(
        &mut self,
        s: &Session,
        id: &str,
        mut fence: impl FnMut(i64, &str) -> Result<()>,
    ) -> Result<()> {
        if s.policy.browser {
            fence(s.version, "nobody")?;
            fence(s.version + 1, "agent")?;
        }
        self.finish_adoption(s, id)
    }

    pub(in crate::sandbox::sessions) fn create_copies(
        &mut self,
        key: &str,
        client: &str,
        names: &[String],
        ttl: u32,
        source: Option<&ForkSource>,
    ) -> Result<Vec<Session>> {
        name(key)?;
        if !(1..=2).contains(&names.len()) || !(10..=86400).contains(&ttl) {
            return Err("Choose one or two copies and a lifetime of 10–86400 seconds.".into());
        }
        for label in names {
            name(label)?;
        }
        let hash =
            digest(&serde_json::to_vec(&(client, names, ttl, source)).map_err(|e| e.to_string())?);
        let previous: Option<(String, String)> = self
            .0
            .query_row(
                "SELECT hash,ids FROM native_creations WHERE key=?",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .msg()?;
        if let Some((saved, ids)) = previous {
            if saved != hash {
                return Err("Creation key already used with different parameters.".into());
            }
            let ids: Vec<String> = serde_json::from_str(&ids).map_err(|e| e.to_string())?;
            return ids.iter().map(|id| self.get(id)).collect();
        }
        let policy = self.client_policy(client)?;
        if ttl > policy.max_ttl_seconds {
            return Err("Lifetime exceeds the connection policy.".into());
        }
        let limits = super::super::super::capacity::Limits::read(&vms_root().join(".sandboxes"))?;
        if policy.memory_gib > limits.memory_gib {
            return Err("Increase the agent RAM budget before creating this copy.".into());
        }
        let (project,baseline):(String,String)=self.0.query_row("SELECT c.project,b.baseline FROM clients c JOIN client_baselines b ON b.client=c.id WHERE c.id=? AND c.key_digest!=('revoked-'||c.id)",[client],|r|Ok((r.get(0)?,r.get(1)?))).optional().msg()?.ok_or("Choose an active connection with reviewed project files.")?;
        super::super::super::projects::checked_path(&baseline)?;
        let parent = source
            .map(|source| -> Result<Session> {
                let s = self.get(&source.session)?;
                s.admit("human", source.version)?;
                if s.run != source.run
                    || s.client != client
                    || s.baseline.as_deref() != Some(&baseline)
                {
                    return Err("The source copy or connection changed.".into());
                }
                Ok(s)
            })
            .transpose()?;
        let started = now();
        let expires = parent.as_ref().map_or(started + i64::from(ttl), |p| {
            (started + i64::from(ttl)).min(p.expires)
        });
        let profile = parent.as_ref().map_or("offline", |p| p.profile.as_str());
        let ids = names.iter().map(|_| unique()).collect::<Result<Vec<_>>>()?;
        let tx = self.0.transaction().msg()?;
        let count:i64=tx.query_row("SELECT count(*) FROM sessions s JOIN clients c ON c.id=s.client WHERE phase NOT IN ('ended','expired','finalized') AND expires>unixepoch() AND c.key_digest!=('revoked-'||c.id)",[],|r|r.get(0)).msg()?;
        if count + ids.len() as i64 > 32 {
            return Err("The library already has too many active or queued workspaces.".into());
        }
        tx.execute(
            "INSERT INTO native_creations VALUES(?,?,?)",
            params![key, hash, serde_json::to_string(&ids).unwrap()],
        )
        .msg()?;
        for (id, label) in ids.iter().zip(names) {
            tx.execute("INSERT INTO sessions(id,run,client,request_id,conversation,project,ttl,expires,owner,phase,detail) VALUES(?,?,?,?, '',?,?,?,'human','queued','Waiting for agent VM capacity.')",
                params![id,unique()?,client,format!("native-{id}"),project,ttl,expires]).msg()?;
            deadlines::create(
                &tx,
                id,
                started,
                expires,
                policy.max_ttl_seconds,
                None,
                parent.as_ref(),
            )?;
            tx.execute(
                "INSERT INTO human_origins(session,label,creation) VALUES(?,?,?)",
                params![id, label, key],
            )
            .msg()?;
            tx.execute(
                "INSERT INTO network_profiles VALUES(?,?)",
                params![id, profile],
            )
            .msg()?;
            if let Some(p) = &parent {
                tx.execute("INSERT INTO forks VALUES(?,?)", params![id, p.session])
                    .msg()?;
            }
            lifecycle::enqueue(&tx, id)?;
            event(&tx, id, "human_created", &json!({"label":label}))?;
        }
        tx.commit().msg()?;
        ids.iter().map(|id| self.get(id)).collect()
    }

    pub(in crate::sandbox::sessions) fn invalidate_offer(&self, session: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE adoption_offers SET state='canceled' WHERE session=? AND state='offered'",
                [session],
            )
            .msg()?;
        Ok(())
    }

    pub(in crate::sandbox::sessions) fn offer(
        &mut self,
        s: &Session,
        version: i64,
        chat: &str,
        seconds: u32,
    ) -> Result<Value> {
        s.admit("human", version)?;
        if s.deadlines.closed() {
            return Err("A retained workspace cannot be offered.".into());
        }
        name(chat)?;
        if s.origin.as_ref().is_none_or(|h| h.adopted) {
            return Err("Only an unadopted human copy can be offered.".into());
        }
        if !(10..=600).contains(&seconds) {
            return Err("Offer lifetime must be 10–600 seconds.".into());
        }
        let active: bool = self
            .0
            .query_row(
                "SELECT key_digest!=('revoked-'||id) FROM clients WHERE id=?",
                [&s.client],
                |r| r.get(0),
            )
            .msg()?;
        if !active {
            return Err("The selected harness connection was revoked.".into());
        }
        let id = unique()?;
        let expires = (now() + i64::from(seconds))
            .min(s.expires)
            .min(s.deadlines.run_expires);
        let tx = self.0.transaction().msg()?;
        tx.execute(
            "UPDATE adoption_offers SET state='replaced' WHERE session=? AND state='offered'",
            [&s.session],
        )
        .msg()?;
        tx.execute("INSERT INTO adoption_offers(id,session,client,project,conversation,version,expires,state) VALUES(?,?,?,?,?,?,?,'offered')",params![id,s.session,s.client,s.project,chat,version,expires]).msg()?;
        event(
            &tx,
            &s.session,
            "offered",
            &json!({"offer":id,"conversation":chat,"expires":expires}),
        )?;
        tx.commit().msg()?;
        Ok(
            json!({"offer":id,"conversation":chat,"expires":expires,"workspace":self.get(&s.session)?}),
        )
    }

    pub(in crate::sandbox::sessions) fn offers(
        &self,
        client: &str,
        project: &str,
        chat: &str,
    ) -> Result<Value> {
        let mut query=self.0.prepare("SELECT o.id,h.label,o.expires FROM adoption_offers o JOIN sessions s ON s.id=o.session JOIN human_origins h ON h.session=s.id WHERE o.client=? AND o.project=? AND o.conversation=? AND o.state='offered' AND o.expires>unixepoch() AND h.adopted=0 AND s.phase='ready' AND s.owner='human' AND s.active IS NULL AND s.version=o.version AND s.expires>unixepoch() ORDER BY o.rowid LIMIT 32").msg()?;
        let rows=query.query_map(params![client,project,chat],|r|Ok(json!({"offer":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"expires":r.get::<_,i64>(2)?}))).msg()?.collect::<rusqlite::Result<Vec<_>>>().msg()?;
        Ok(json!({"offers":rows}))
    }

    pub(in crate::sandbox::sessions) fn accepted_offer(
        &self,
        client: &str,
        id: &str,
        project: &str,
        chat: &str,
    ) -> Result<Option<Value>> {
        let saved:Option<(String,Option<i64>,String)>=self.0.query_row("SELECT session,accepted_version,state FROM adoption_offers WHERE id=? AND client=? AND project=? AND conversation=?",params![id,client,project,chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().msg()?;
        let Some((session, accepted, state)) = saved else {
            return Err("Offer unavailable for this harness chat.".into());
        };
        if state != "accepted" {
            return Ok(None);
        }
        let s = self.get(&session)?;
        if s.deadlines.closed() {
            return Err("This run has stopped. Reconnect for the outcome.".into());
        }
        let ready = accepted == Some(s.version)
            && s.phase == "ready"
            && s.owner == "agent"
            && s.expires > now();
        Ok(Some(
            json!({"outcome":if ready{"ready"}else{"superseded"},"accepted_version":accepted,"workspace":s}),
        ))
    }

    pub(in crate::sandbox::sessions) fn begin_adoption(
        &mut self,
        client: &str,
        id: &str,
        project: &str,
        chat: &str,
    ) -> Result<Session> {
        let saved:Option<(String,i64)>=self.0.query_row("SELECT session,version FROM adoption_offers WHERE id=? AND client=? AND project=? AND conversation=? AND state='offered' AND expires>unixepoch()",params![id,client,project,chat],|r|Ok((r.get(0)?,r.get(1)?))).optional().msg()?;
        let (session, version) = saved.ok_or("Offer expired, canceled or unavailable.")?;
        let s = self.get(&session)?;
        s.admit("human", version)?;
        if s.deadlines.closed() {
            return Err("The agent run has stopped.".into());
        }
        if s.origin.as_ref().is_none_or(|h| h.adopted) {
            return Err("Copy already adopted.".into());
        }
        let tx = self.0.transaction().msg()?;
        tx.execute(
            "UPDATE sessions SET owner='adopting',version=version+1 WHERE id=?",
            [&session],
        )
        .msg()?;
        tx.execute(
            "UPDATE adoption_offers SET state='adopting' WHERE id=?",
            [id],
        )
        .msg()?;
        event(&tx, &session, "adopting", &json!({"offer":id}))?;
        tx.commit().msg()?;
        self.get(&session)
    }

    pub(in crate::sandbox::sessions) fn finish_adoption(
        &mut self,
        s: &Session,
        id: &str,
    ) -> Result<()> {
        let tx = self.0.transaction().msg()?;
        // Deadlines may pass while waiting for the final input acknowledgment.
        let chat:Option<String>=tx.query_row("SELECT conversation FROM adoption_offers WHERE id=? AND session=? AND state='adopting' AND expires>unixepoch()",params![id,s.session],|r|r.get(0)).optional().msg()?;
        let chat = chat.ok_or("Offer expired during control transfer.")?;
        if tx.execute("UPDATE sessions SET conversation=?,owner='agent',version=version+1 WHERE id=? AND owner='adopting' AND version=? AND phase='ready' AND expires>unixepoch()",params![chat,s.session,s.version]).msg()?!=1 { return Err("Workspace changed during adoption.".into()); }
        tx.execute(
            "UPDATE human_origins SET adopted=1 WHERE session=?",
            [&s.session],
        )
        .msg()?;
        tx.execute(
            "UPDATE adoption_offers SET state='accepted',accepted_version=? WHERE id=?",
            params![s.version + 1, id],
        )
        .msg()?;
        event(
            &tx,
            &s.session,
            "adopted",
            &json!({"offer":id,"conversation":chat,"version":s.version+1}),
        )?;
        tx.commit().msg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_or_expired_adoption_never_exposes_a_private_copy() {
        for failure in ["first", "second", "expired", "crash", "success"] {
            let path = std::env::temp_dir().join(unique().unwrap());
            fs::create_dir(&path).unwrap();
            let mut db = Journal::open(&path).unwrap();
            let policy = crate::sandbox::WorkspacePolicy {
                browser: true,
                ..Default::default()
            };
            db.pair("c", "Client", "project", &"a".repeat(64), None, &policy)
                .unwrap();
            let (s, _) = db
                .acquire("c", "one", "", "project", 600, None, "offline", None)
                .unwrap();
            db.0.execute(
                "INSERT INTO native_creations VALUES('creation','hash','[]')",
                [],
            )
            .unwrap();
            db.0.execute(
                "INSERT INTO human_origins(session,label,creation) VALUES(?,'Private','creation')",
                [&s.session],
            )
            .unwrap();
            db.0.execute("UPDATE sessions SET owner='human' WHERE id=?", [&s.session])
                .unwrap();
            db.starting(&s.session).unwrap();
            db.ready(&s.session).unwrap();
            let s = db.get(&s.session).unwrap();
            assert!(db.authorized("c", &s.session, &s.run).is_err());
            assert!(db.transfer(&s, "agent", s.version, "").is_err());
            let offer = db.offer(&s, s.version, "chat", 300).unwrap()["offer"]
                .as_str()
                .unwrap()
                .to_owned();
            assert!(
                db.begin_adoption("c", &offer, "project", "other-chat")
                    .is_err()
            );
            let adopting = db.begin_adoption("c", &offer, "project", "chat").unwrap();
            assert_eq!(adopting.owner, "adopting");
            assert!(db.authorized("c", &s.session, &s.run).is_err());
            let mut calls = Vec::new();
            let outcome = db.complete_adoption(&adopting, &offer, |epoch, owner| {
                calls.push((epoch, owner.to_owned()));
                if (failure == "first" && calls.len() == 1)
                    || (failure == "second" && calls.len() == 2)
                {
                    return Err("Missing fence acknowledgment".into());
                }
                if failure == "expired" && calls.len() == 2 {
                    Connection::open(path.join("workspaces.sqlite"))
                        .unwrap()
                        .execute("UPDATE adoption_offers SET expires=unixepoch()-1", [])
                        .unwrap();
                }
                if failure == "crash" && calls.len() == 2 {
                    return Err("Lost owner before durable grant".into());
                }
                Ok(())
            });
            assert_eq!(calls[0], (s.version + 1, "nobody".into()));
            if calls.len() == 2 {
                assert_eq!(calls[1], (s.version + 2, "agent".into()));
            }
            if failure == "success" {
                outcome.unwrap();
                let accepted = db.authorized("c", &s.session, &s.run).unwrap();
                assert_eq!(accepted.conversation, "chat");
                assert_eq!(
                    db.accepted_offer("c", &offer, "project", "chat")
                        .unwrap()
                        .unwrap()["outcome"],
                    "ready"
                );
                db.transfer(&accepted, "human", accepted.version, "")
                    .unwrap();
                assert_eq!(
                    db.accepted_offer("c", &offer, "project", "chat")
                        .unwrap()
                        .unwrap()["outcome"],
                    "superseded"
                );
            } else {
                assert!(outcome.is_err());
                assert!(db.authorized("c", &s.session, &s.run).is_err());
            }
            db.reconcile().unwrap();
            assert_eq!(db.get(&s.session).unwrap().phase, "lost");
            assert!(
                db.offers("c", "project", "chat").unwrap()["offers"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            if failure != "success" {
                assert!(db.authorized("c", &s.session, &s.run).is_err());
            }
            fs::remove_dir_all(path).unwrap();
        }
    }
}
