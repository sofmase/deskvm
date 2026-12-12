use super::*;
use crate::personal_access::name;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn form(
    m: &Manager,
    title: &str,
    hint: &str,
    specs: &[(&str, &str)],
) -> Option<Vec<String>> {
    let mtm = m.mtm();
    let dialog = NSAlert::new(mtm);
    dialog.setMessageText(&ns(title));
    dialog.setInformativeText(&ns(hint));
    let height = 36. * specs.len() as f64;
    let body = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 474., height));
    let mut fields = vec![];
    for (i, (caption, value)) in specs.iter().enumerate() {
        let y = height - 32. - i as f64 * 36.;
        let text = label(caption, 13., false, false, mtm);
        text.setFrame(rect(0., y + 3., 164., 22.));
        let input = NSTextField::textFieldWithString(&ns(value), mtm);
        input.setFrame(rect(164., y, 309., 25.));
        body.addSubview(&text);
        body.addSubview(&input);
        fields.push(input);
    }
    dialog.setAccessoryView(Some(&body));
    dialog.window().setInitialFirstResponder(Some(&fields[0]));
    dialog.addButtonWithTitle(&ns("Review"));
    dialog.addButtonWithTitle(&ns("Cancel"));
    (dialog.runModal() == 1000).then(|| {
        fields
            .iter()
            .map(|f| f.stringValue().to_string().trim().to_owned())
            .collect()
    })
}

// Keep Return on Cancel. Never make a decision the default button.
pub(super) fn confirm(m: &Manager, title: &str, detail: &str, actions: &[&str]) -> Option<usize> {
    let mtm = m.mtm();
    let dialog = NSAlert::new(mtm);
    dialog.setMessageText(&ns(title));
    dialog.addButtonWithTitle(&ns("Cancel"));
    for action in actions {
        dialog.addButtonWithTitle(&ns(action));
    }
    let view = NSTextField::wrappingLabelWithString(&ns(detail), mtm);
    view.setFont(Some(&NSFont::systemFontOfSize(13.)));
    view.setSelectable(true);
    view.setFrame(rect(0., 0., 530., 20.));
    let height = view.sizeThatFits(NSSize::new(530., 3000.)).height.ceil() + 8.;
    view.setFrame(rect(0., 0., 530., height));
    let pane = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        rect(0., 0., 552., height.min(350.)),
    );
    pane.setHasVerticalScroller(true);
    pane.setAutohidesScrollers(true);
    pane.setDrawsBackground(false);
    pane.setDocumentView(Some(&view));
    dialog.setAccessoryView(Some(&pane));
    let index = dialog.runModal() - 1001;
    (index >= 0 && (index as usize) < actions.len()).then_some(index as usize)
}

pub(super) fn new_terminal(m: &Manager, check: bool) -> Result<(), String> {
    let t = if check {
        let Some(v) = form(
            m,
            "New service check",
            "Use the enrolled guest alias. Creation alone grants no access.",
            &[
                ("Workspace name", "Service Check"),
                ("Guest SSH alias", ""),
                ("Share name", ""),
            ],
        ) else {
            return Ok(());
        };
        Template::terminal(&v[0], Some((&v[1], &v[2])))
    } else {
        let dialog=NSAlert::new(m.mtm());
        dialog.setMessageText(&ns("Open a Linux terminal"));
        dialog.setInformativeText(&ns("Name the Mac shortcut. Files and tools stay in a separate VM. Shared folders and clipboard sync are off."));
        let name=NSTextField::textFieldWithString(&ns("Terminal"),m.mtm());
        name.setTag(2163);
        name.setFrame(rect(0.,0.,356.,25.));
        dialog.setAccessoryView(Some(&name));
        dialog.window().setInitialFirstResponder(Some(&name));
        dialog.addButtonWithTitle(&ns("Create & Open"));
        dialog.addButtonWithTitle(&ns("Cancel"));
        dialog.addButtonWithTitle(&ns("Export Profile…"));
        loop {
            let reply=dialog.runModal();
            if !matches!(reply,1000|1002) {return Ok(());}
            let terminal=Template::terminal(name.stringValue().to_string().trim(),None);
            if let Err(reason)=terminal.validate(){
                dialog.setInformativeText(&ns(&reason));
                continue;
            }
            if reply==1000 {mac_apps::start_personal(terminal,m.mtm())}
            else {mac_apps::save_definition("workspace",&terminal,m.mtm())}
            return Ok(());
        }
    };
    t.validate()?;
    let note = format!("{}\n\nProfile SHA-256\n{}", t.summary(), t.digest());
    match confirm(
        m,
        "Review workspace",
        &note,
        &["Create & Open", "Export Profile…"],
    ) {
        Some(0) => mac_apps::start_personal(t, m.mtm()),
        Some(1) => mac_apps::save_definition("workspace", &t, m.mtm()),
        _ => (),
    }
    Ok(())
}

pub(super) fn revise(m: &Manager, vm: &str, edit: bool) -> Result<(), String> {
    let old = personal::get(vm)?;
    let next = if edit {
        let mut t = old.next_revision()?;
        let sizes = t.sizes();
        let mut rows = vec![
            ("Workspace name", t.label.as_str()),
            ("CPU count", &sizes[0]),
            ("Memory (GiB)", &sizes[1]),
            ("Disk (GiB)", &sizes[2]),
        ];
        if t.id() == "firefox" {
            rows.push(("Start hostname", t.site()))
        }
        let Some(values) = form(
            m,
            "New profile revision",
            "The revision increases by one and uses the Debian image pinned by this build. A new disk keeps the original intact.",
            &rows,
        ) else {
            return Ok(());
        };
        t.edit(
            &values[0],
            values.get(4).map(String::as_str).unwrap_or(""),
            [&values[1], &values[2], &values[3]],
        )?;
        t
    } else {
        let Some(t) = mac_apps::choose_template(m.mtm()) else {
            return Ok(());
        };
        t
    };
    let note = format!(
        "{}\n\n{}\n\nNew profile SHA-256\n{}\n\nThe existing VM remains unchanged. End old sessions with their provider when ready.",
        old.changes(&next)?,
        next.summary(),
        next.digest()
    );
    match confirm(
        m,
        "Review changes",
        &note,
        &["Create Alongside", "Save Revision…"],
    ) {
        Some(0) => mac_apps::start_personal(next, m.mtm()),
        Some(1) => mac_apps::save_definition(&format!("{vm}-v{}", next.revision()), &next, m.mtm()),
        _ => (),
    }
    Ok(())
}

fn policy(t: &Template, values: &[String], now: u64) -> Result<Value, String> {
    let Some((_, share)) = t.binding() else {
        return Err("Choose a check workspace.".into());
    };
    let [
        provider,
        record,
        target,
        owner,
        person,
        agent,
        mode,
        version,
    ] = values
    else {
        return Err("Incomplete policy.".into());
    };
    let rev = version
        .parse::<i32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("Use a positive policy version.")?;
    if !name(owner)
        || !name(person)
        || owner == person
        || (!agent.is_empty() && (!name(agent) || agent == owner || agent == person))
    {
        return Err("Use separate names for the owner, person and optional agent.".into());
    }
    if !matches!(mode.as_str(), "approval" | "direct") {
        return Err("Use approval or direct for the person.".into());
    }
    if !matches!(provider.as_str(), "fixture" | "keeper" | "bitwarden")
        || !(name(record)
            || (provider == "keeper"
                && (1..=64).contains(&record.len())
                && record
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))))
    {
        return Err("Enter the provider and a record ID only. Never enter a secret.".into());
    }
    if provider == "fixture" {
        if target != "fixture://health" {
            return Err("Use fixture://health for the built-in demo.".into());
        }
    } else {
        let Some((host, path)) = target
            .strip_prefix("https://")
            .and_then(|v| v.split_once('/'))
        else {
            return Err("Enter a fixed HTTPS site and path.".into());
        };
        Template::browser("Health", Some(host)).validate()?;
        if path.len() > 240
            || path.starts_with('/')
            || path.contains("..")
            || path.split('/').any(|s| s == ".")
            || !path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        {
            return Err(
                "Enter a simple HTTPS path without login information, query or fragment.".into(),
            );
        }
    }
    let mut grants = json!({});
    grants[person.as_str()] = json!({"mode":mode});
    if !agent.is_empty() {
        grants[agent.as_str()] = json!({"mode":"approval","on_behalf_of":person});
    }
    Ok(
        json!({"name":share,"template_sha256":t.digest(),"owner":owner,"grants":grants,
        "provider":provider,"record":record,"target":target,"ttl_seconds":300,"expires_at":now+86400,"version":rev}),
    )
}

pub(super) fn draft(m: &Manager, vm: &str) -> Result<(), String> {
    let t = personal::get(vm)?;
    let Some(values) = form(
        m,
        "Draft a service policy",
        "Use fixture, keeper or bitwarden. Enter a record ID only. Policy versions start at 1 and increase independently of templates. The named agent needs approval. Give the operator this 24-hour draft.",
        &[
            ("Provider", "fixture"),
            ("Record ID", "monitor-v1"),
            ("Health endpoint", "fixture://health"),
            ("Owner", ""),
            ("Person", ""),
            ("Agent (optional)", ""),
            ("Person’s access", "approval"),
            ("Policy version", ""),
        ],
    ) else {
        return Ok(());
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Check the clock.")?
        .as_secs();
    let mut p = policy(&t, &values, now)?;
    if !values[5].is_empty() {
        match confirm(m, "Who approves the agent’s request?",
            "The record owner must always approve. You can also ask the person represented by this agent for separate consent first. The operator must enroll both reviewers.",
            &["Person and Owner", "Owner Only"]) {
            Some(0) => p["grants"][values[5].as_str()]["require_consent"] = Value::Bool(true),
            Some(1) => (),
            _ => return Ok(()),
        }
    }
    let detail = format!(
        "One fixed health check. Each request lasts up to five minutes.\n\n{}\n\nSend this file only to the trusted operator. Share the workspace profile separately.",
        serde_json::to_string_pretty(&p).unwrap()
    );
    if confirm(m, "Review policy draft", &detail, &["Save Policy…"]).is_some() {
        mac_apps::save_document(
            &format!("{vm}-policy.json"),
            &p,
            "Service operator only. Never send a policy in place of a workspace template.",
            m.mtm(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policy_draft_binds_exact_digest_and_limits_agent() {
        let t = Template::terminal("Check", Some(("service", "demo")));
        let mut data = [
            "fixture",
            "r",
            "fixture://health",
            "alex",
            "maya",
            "bot",
            "direct",
            "2",
        ]
        .map(str::to_string);
        let p = policy(&t, &data, 100).unwrap();
        assert_eq!(p["template_sha256"], t.digest());
        assert_eq!(p["grants"]["bot"]["mode"], "approval");
        assert_eq!(p["expires_at"], 86500);
        data[5] = "alex".into();
        assert!(policy(&t, &data, 100).is_err());
        data[5] = "bot".into();
        data[0] = "keeper".into();
        data[2] = "https://service.example/health?key=x".into();
        assert!(policy(&t, &data, 100).is_err());
    }
}
