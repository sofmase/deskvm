//! Owner-confirmed use of a paired definition from the stock chat plugin.
//! Store opaque run references only. Re-read the existing revocable client
//! locally on every call. Never accept a path, token, command rule or approval.
use super::*;

const UNAVAILABLE: &str =
    "This workspace is unavailable. Ask the owner to choose Use in chat in Workspaces.";

struct Connection {
    project: String,
    label: String,
    baseline: String,
    policy: WorkspacePolicy,
    token: String,
}

fn connection(pin: &str) -> Result<Connection> {
    connection_in(&root(), pin)
}

fn connection_in(dir: &Path, pin: &str) -> Result<Connection> {
    if !projects::valid_id(pin) {
        return Err(UNAVAILABLE.into());
    }
    let db = Journal::read_clients(dir).map_err(|_| UNAVAILABLE)?;
    for row in db.clients().map_err(|_| UNAVAILABLE)? {
        let id = field(&row, "client")?;
        let project = field(&row, "project")?;
        if row["revoked"] != false
            || id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || workspace_id(id, project, None) != pin
        {
            continue;
        }
        let token = private_token(&dir.join("clients").join(format!("{id}.key")))
            .map_err(|_| UNAVAILABLE)?;
        if db.authenticate(&token).as_deref() != Ok(id) {
            return Err(UNAVAILABLE.into());
        }
        let policy = db.client_policy(id)?;
        policy.validate()?;
        return Ok(Connection {
            project: project.into(),
            label: field(&row, "label")?.into(),
            baseline: field(&row, "baseline")?.into(),
            policy,
            token,
        });
    }
    Err(UNAVAILABLE.into())
}

fn review(c: &Connection, chat: &str, profile: &str, ttl: u64) -> Result<()> {
    use crate::ns;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
    let mtm = MainThreadMarker::new().ok_or("Approval requires the Mac UI.")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let dialog = NSAlert::new(mtm);
    let files = if c.policy.read_only {
        "Read-only files"
    } else {
        "Writable copy"
    };
    let network = if profile == "approved_https" {
        let Some(out) = &c.policy.outbound else {
            return Err(UNAVAILABLE.into());
        };
        let mut summary = String::from("Approved HTTPS");
        if out.local_vault {
            summary.push_str(" · connect the vault separately");
        }
        if out
            .tools
            .iter()
            .any(|t| t.approval == crate::sandbox::tool::Approval::Automatic)
        {
            summary.push_str("\nSome tool access is automatic.");
        }
        if out.tools.iter().any(|t| !t.direct.is_empty()) {
            summary.push_str(" Direct rules give commands real values.");
        }
        let destinations = out
            .hosts
            .iter()
            .map(|h| h.split('/').next().unwrap_or(""))
            .collect::<std::collections::BTreeSet<_>>();
        summary.push_str(&format!(
            "\n{}",
            destinations.into_iter().collect::<Vec<_>>().join(", ")
        ));
        summary
    } else {
        "Offline".into()
    };
    dialog.setMessageText(&ns("Start one instance for this chat?"));
    dialog.setInformativeText(&ns(&format!(
        "Workspace   {:?}\nConnection   {:?}\nChat   {chat:?}\nReviewed files   {}\n\n{files} · up to {ttl} seconds\n{network}\n\nThe agent can run commands. Files and results may reach its model provider. Only continue for a request you recognize.",
        c.project,c.label,c.baseline.get(..12).unwrap_or(""))));
    dialog.addButtonWithTitle(&ns("Cancel"));
    dialog.addButtonWithTitle(&ns("Start instance"));
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if dialog.runModal() != 1001 {
        return Err("Workspace request declined. Stop this task.".into());
    }
    Ok(())
}

fn run_ref(chat: &str, ids: &Value) -> Result<PathBuf> {
    Ok(binding(
        chat,
        "paired-run",
        &[field(ids, "session")?, field(ids, "run")?],
    ))
}
pub(super) fn lookup(chat: &str, ids: &Value) -> Result<Option<String>> {
    let file = run_ref(chat, ids)?;
    if !file.try_exists().map_err(|_| UNAVAILABLE)? {
        return Ok(None);
    }
    Ok(Some(connection(&private_token(&file)?)?.token))
}

fn remember(file: &Path, pin: &str) -> Result<()> {
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(file)
    {
        Ok(mut f) => writeln!(f, "{pin}")
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && private_token(file)? == pin => Ok(()),
        _ => Err("Use a fresh request ID.".into()),
    }
}
pub(super) fn acquire(chat: &str, input: &Value, request: &str) -> Result<Value> {
    acquire_with(chat, input, request, review)
}

fn acquire_with(
    chat: &str,
    input: &Value,
    request: &str,
    confirm: impl FnOnce(&Connection, &str, &str, u64) -> Result<()>,
) -> Result<Value> {
    if input.get("setup").is_some() || input.get("reuse").is_some() {
        return Err("Use a workspace ID on its own. Saved settings are fixed.".into());
    }
    let pin = field(input, "workspace_id")?;
    let original = connection(pin)?;
    let profile = input["profile"].as_str().unwrap_or("offline");
    let max = u64::from(original.policy.max_ttl_seconds).min(3600);
    let ttl = input["ttl_seconds"].as_u64().unwrap_or(max);
    let run = input["run_seconds"].as_u64().unwrap_or(ttl - ttl / 4);
    if !(10..=max).contains(&ttl)
        || run == 0
        || run > ttl
        || !(profile == "offline"
            || profile == "approved_https" && original.policy.outbound.is_some())
    {
        return Err("Requested access or lifetime exceeds this workspace's policy.".into());
    }
    let receipt = binding(chat, "paired-request", &[request]);
    let intent = digest(json!([pin, profile, ttl, run]).to_string().as_bytes());
    let nonce = digest(json!(["paired", chat, request]).to_string().as_bytes());
    if receipt.try_exists().map_err(|_| UNAVAILABLE)? {
        if private_token(&receipt)? != intent {
            return Err("Retry the exact request or use a new ID.".into());
        }
    } else {
        let current=||crate::sandbox::templates::definitions::approval_current(pin);
        if !current()?{return Err("Workspace changed. Ask the owner to review a new connection.".into());}
        confirm(&original, chat, profile, ttl)?;
        if !current()?{return Err("Workspace changed during approval. Review it again.".into());}
    }
    let current = connection(pin)?;
    if original.token != current.token
        || original.baseline != current.baseline
        || serde_json::to_value(&original.policy).ok() != serde_json::to_value(&current.policy).ok()
    {
        return Err(UNAVAILABLE.into());
    }
    library()?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root().join("agent"))
        .map_err(|e| e.to_string())?;
    let instance = rpc(
        &current.token,
        json!({"action":"acquire","project":current.project,
        "conversation":chat,"request_id":nonce,"profile":profile,"ttl_seconds":ttl,"run_seconds":run}),
    )?;
    remember(&run_ref(chat, &instance)?, pin)?;
    remember(&receipt, &intent)?;
    Ok(instance)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_workspace_requires_live_pair_in_its_own_directory() {
        let dir = std::env::temp_dir().join(format!("dvm-chat-pair-{}", unique().unwrap()));
        let clients = dir.join("clients");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&clients)
            .unwrap();
        let id = unique().unwrap();
        let pin = workspace_id(&id, "Example", None);
        let token = unique().unwrap() + &unique().unwrap();
        let path = clients.join(format!("{id}.key"));
        let db = Journal::open(&dir).unwrap();
        db.pair(
            &id,
            "Owner",
            "Example",
            &token,
            Some(&"a".repeat(64)),
            &WorkspacePolicy::default(),
        )
        .unwrap();
        assert!(connection_in(&dir, &pin).is_err());
        remember(&path, &token).unwrap();
        assert!(connection_in(&dir, &pin).is_ok());
        assert!(connection_in(&dir, &workspace_id(&id, "Other", None)).is_err());
        assert!(connection_in(&dir, &workspace_id(&id, "Example", Some("kept"))).is_err());
        fs::write(&path, format!("{}\n", "0".repeat(64))).unwrap();
        assert!(connection_in(&dir, &pin).is_err());
        drop(db);
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn references_are_bound_to_the_chat_and_require_exact_ids() {
        let ids = json!({"session":"s","run":"r"});
        assert_ne!(run_ref("one", &ids).unwrap(), run_ref("two", &ids).unwrap());
        for bogus in ["Work", "../clients/key", "invalid"] {
            assert!(connection(bogus).is_err());
        }
        assert!(acquire_with("one", &json!({"setup":{}}), "r", |_, _, _, _| panic!()).is_err());
    }
}
