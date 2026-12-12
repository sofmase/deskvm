//! Share reviewed setup only. The recipient supplies a new baseline and a new grant.
use super::*;

pub(super) fn draft(name: &str, purpose: &str, use_when: &str, stop_when: &str) -> Result<Value> {
    label(name)?;
    let policy = WorkspacePolicy {
        guidance: Some(Guidance::new(purpose, use_when, stop_when)?),
        ..WorkspacePolicy::default()
    };
    let spec = native_spec(name, &policy);
    resolve(&spec, &[])?;
    Ok(json!(spec))
}

fn portable(spec: &Spec) -> Result<()> {
    if let Some(route) = &spec.ceiling.outbound
        && (!route.local_vault || route.proxy.is_some() || !route.trusted_ca.is_empty())
    {
        return Err("This setup needs a local network override or gateway. Share an offline or built-in local vault setup instead. No transport settings were removed.".into());
    }
    Ok(())
}

pub(crate) fn export(id: &str) -> Result<Value> {
    let version = cached(id)?;
    portable(&version.spec)?;
    Ok(json!(version.spec))
}

pub(crate) fn load(path: &Path) -> Result<Vec<(String, WorkspacePolicy)>> {
    let spec: Spec = serde_json::from_slice(&read(path)?)
        .map_err(|_| "Choose a DeskVM project setup JSON file.")?;
    portable(&spec)?;
    if !spec.dependencies.is_empty() {
        return Err("Use workspace template preview with your saved baseline for setups with explicit dependency declarations.".into());
    }
    resolve(&spec, &[])?;
    spec.profiles
        .iter()
        .map(|p| Ok((p.name.clone(), p.restrict(&spec.ceiling)?)))
        .collect()
}

pub(crate) fn compare(previous: &str, next: &str) -> Result<Value> {
    // Cached identities remain comparable even after a guest image update.
    let describe = |id: &str| -> Result<Value> {
        let v = cached(id)?;
        let mut value = json!(v);
        if let Some(route) = v.spec.ceiling.outbound {
            value["spec"]["ceiling"]["outbound"]["trusted_ca"] =
                json!(if route.trusted_ca.is_empty() {
                    None
                } else {
                    Some(sessions::digest(route.trusted_ca.as_bytes()))
                });
        }
        Ok(value)
    };
    let mut changes = Vec::new();
    diff("", &describe(previous)?, &describe(next)?, &mut changes);
    Ok(json!({"previous":previous,"next":next,"changes":changes,"connections_changed":false}))
}

fn diff(at: &str, a: &Value, b: &Value, out: &mut Vec<Value>) {
    if a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for key in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                diff(
                    &format!("{at}/{}", key.replace('~', "~0").replace('/', "~1")),
                    &a[key],
                    &b[key],
                    out,
                );
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for i in 0..x.len().max(y.len()) {
                diff(&format!("{at}/{i}"), &a[i], &b[i], out);
            }
        }
        _ => out.push(json!({"field":at,"before":a,"after":b})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_offline_draft_has_no_rights_or_files() {
        let d = draft("Dev", "Test changes", "Feature request", "Need credentials").unwrap();
        assert!(d["ceiling"]["outbound"].is_null());
        assert_eq!(d["profiles"][1]["guidance"]["purpose"], "Test changes");
        assert!(d.get("baseline").is_none());
        assert!(draft("Dev", " ", "a", "b").is_err());
        let mut other = d.clone();
        other["profiles"][1]["read_only"] = json!(true);
        let mut edits = vec![];
        diff("", &d, &other, &mut edits);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0]["field"], "/profiles/1/read_only");
        let mut s: Spec = serde_json::from_value(d).unwrap();
        s.ceiling
            .development_resources("gw.example.org", "packages", "19210")
            .unwrap();
        assert!(portable(&s).is_err());
    }
}
