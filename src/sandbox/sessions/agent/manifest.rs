//! One owner decision for one exact document. No path arguments, inventory,
//! connections, runtime actions or implicit approval of the next revision.
use super::*;
use crate::sandbox::templates::{definitions as store, manifest::Manifest};

pub(super) fn invoke(chat: &str, input: &Value) -> Result<Value> {
    request(chat, input, confirm)
}

fn request(
    chat: &str,
    input: &Value,
    confirm: impl FnOnce(&str, &str, &str, &str, &str, &str) -> Result<()>,
) -> Result<Value> {
    let key = field(input, "workspace_id")?;
    let proposed = input.get("manifest_json").and_then(Value::as_str);
    let expected = input.get("expected_revision").and_then(Value::as_str);
    let new = key == "new";
    if (!new && !crate::sandbox::projects::valid_id(key))
        || proposed.is_some() != expected.is_some()
        || (new && expected != Some("-"))
        || (!new && expected.is_some_and(|v| !crate::sandbox::projects::valid_id(v)))
    {
        return Err("Use one workspace ID to read. To propose a save also supply its revision and complete manifest JSON. For creation use new and -.".into());
    }
    let proposal = proposed
        .map(|body| Manifest::parse(body.as_bytes()))
        .transpose()?;
    let current = if new {
        None
    } else {
        Some(store::get(key)?.ok_or("Ask the owner to open this workspace in Setup first.")?)
    };
    match (proposal, expected) {
        (None, None) => {
            let (p, m) = current.ok_or("Choose an existing workspace.")?;
            confirm(
                chat,
                key,
                "Share this workspace setup with this chat?",
                "The full configuration below, including public settings, tool arguments and vault aliases, may reach the model provider. Check it for private information.",
                "Share once",
                &m.text(),
            )?;
            Ok(json!({"id":p.id,"revision":p.revision,"manifest":m.document()}))
        }
        (Some(m), Some(revision)) => {
            let (id, text) = if let Some((p, old)) = current {
                if revision != p.revision {
                    return Err("The workspace changed. Ask to read it again.".into());
                }
                (
                    p.id,
                    format!("Proposed\n{}\n\nCurrently saved\n{}", m.text(), old.text()),
                )
            } else {
                (store::fresh_id()?, m.text())
            };
            confirm(
                chat,
                key,
                "Save this proposed workspace setup?",
                "Review tool commands, network access, vault references and public values. This affects future use. Saving does not start an instance or change any grant.",
                "Save workspace",
                &text,
            )?;
            let pin = store::save(&id, &m, revision)?;
            Ok(json!({"id":pin.id,"revision":pin.revision,"saved":true,"granted":false}))
        }
        _ => Err("Missing the expected revision.".into()),
    }
}

fn confirm(
    chat: &str,
    key: &str,
    title: &str,
    warning: &str,
    action: &str,
    text: &str,
) -> Result<()> {
    use crate::ns;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy, NSTextView};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let mtm = MainThreadMarker::new().ok_or("Approval requires the Mac UI.")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let dialog = NSAlert::new(mtm);
    dialog.setMessageText(&ns(title));
    dialog.setInformativeText(&ns(&format!(
        "Chat   {chat:?}\nWorkspace   {}\n\n{warning}",
        key.get(..12).unwrap_or(key)
    )));
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setFrame(NSRect::new(NSPoint::new(0., 0.), NSSize::new(570., 330.)));
    let view = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())
        .ok_or("Review unavailable.")?;
    view.setEditable(false);
    view.setRichText(false);
    view.setString(&ns(text));
    dialog.setAccessoryView(Some(&scroll));
    dialog.addButtonWithTitle(&ns("Cancel"));
    dialog.addButtonWithTitle(&ns(action));
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if dialog.runModal() != 1001 {
        return Err("The owner declined. Stop here.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(_: &str, _: &str, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    fn deny(_: &str, _: &str, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
        Err("Declined".into())
    }

    #[test]
    fn review_manifest_revision() {
        // Set the root in a child, never change global environment in a parallel test.
        if std::env::var_os("DESKVM_MANIFEST_TEST_ROOT").is_none() {
            let root = std::env::temp_dir().join(format!("dvm-{}", store::fresh_id().unwrap()));
            std::fs::create_dir(&root).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("::review_manifest_revision")
                .env("DESKVM_ROOT", &root)
                .env("DESKVM_MANIFEST_TEST_ROOT", &root)
                .output()
                .unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{result:?}"
            );
            return;
        }
        assert_eq!(
            std::env::var_os("DESKVM_ROOT"),
            std::env::var_os("DESKVM_MANIFEST_TEST_ROOT")
        );
        let mut m = Manifest::init("agent", "Example").unwrap();
        let create = json!({"workspace_id":"new","expected_revision":"-","manifest_json":m.text()});
        assert!(request("chat", &create, deny).is_err());
        assert!(store::listed().unwrap().is_empty());
        let saved = request("chat", &create, allow).unwrap();
        assert_eq!(saved["granted"], false);
        let get = json!({"workspace_id":saved["id"]});
        assert!(request("chat", &get, deny).is_err());
        let shared = request("chat", &get, allow).unwrap();
        assert_eq!(shared["manifest"], m.document());
        let id = field(&saved, "id").unwrap();
        let alias = store::fresh_id().unwrap();
        let original = store::link(&alias, id, &m).unwrap();
        m.values.name = "next".into();
        let write = json!({"workspace_id":alias,"expected_revision":shared["revision"],"manifest_json":m.text()});
        assert!(request("chat", &write, deny).is_err());
        assert!(store::approval_current(&alias).unwrap());
        let updated = request("chat", &write, allow).unwrap();
        assert_eq!(updated["id"], id);
        assert_eq!(store::get(id).unwrap().unwrap().1.document(), m.document());
        assert_eq!(
            store::frozen(&original).unwrap().document(),
            shared["manifest"]
        );
        assert!(!store::approval_current(&alias).unwrap());
        assert!(request("chat", &write, allow).is_err());
        assert_eq!(store::listed().unwrap().len(), 1);
    }
}
