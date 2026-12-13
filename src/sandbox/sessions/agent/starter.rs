//! Create a scoped client only on acquisition. Never select an existing connection
//! by name, read the owner key, or accept a client path from tool arguments.
mod saved;
use super::*;
use crate::sandbox::{WorkspacePolicy, browser, projects};
use std::os::unix::fs::MetadataExt;

fn binding(chat: &str, kind: &str, identity: &[&str]) -> PathBuf {
    let scope = json!(["deskvm-agent-v1", chat, kind, identity]);
    root()
        .join("agent")
        .join(digest(scope.to_string().as_bytes()))
}

fn private_token(file: &Path) -> Result<String> {
    use std::io::Read;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(|_| "No binding for this conversation. Reconnect the original chat.")?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file()
        || m.mode() & 0o077 != 0
        || m.uid() != unsafe { libc::geteuid() }
        || m.len() != 65
    {
        return Err("Invalid private DeskVM binding.".into());
    }
    let mut s = String::new();
    f.take(66)
        .read_to_string(&mut s)
        .map_err(|e| e.to_string())?;
    let key = s.trim();
    if !projects::valid_id(key) {
        return Err("Invalid DeskVM key.".into());
    }
    Ok(key.into())
}

pub(super) fn token(chat: &str, ids: &Value) -> Result<String> {
    if let Some(token)=saved::lookup(chat,ids)?{return Ok(token);}
    private_token(&binding(
        chat,
        "run",
        &[field(ids, "session")?, field(ids, "run")?],
    ))
}

fn library() -> Result<()> {
    let connected = || UnixStream::connect(root().join("broker.sock")).is_ok();
    if connected() {
        return Ok(());
    }
    // A second cold request can arrive while AppKit is still starting.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root())
        .map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root().join("startup.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    if connected() {
        return Ok(());
    }
    if UnixStream::connect(crate::socket_path()).is_err() {
        Command::new(crate::cli::executable().map_err(|e| e.to_string())?)
            .args(["gui", "--from-mac-app"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    for _ in 0..100 {
        thread::sleep(Duration::from_millis(100));
        if connected() {
            return Ok(());
        }
    }
    Err("DeskVM could not start its workspace library. Open the matching app and retry this request.".into())
}

// The current directory comes from the trusted process. No model-supplied path,
// revision, policy or approval flag is accepted.
fn review(chat: &str, firefox: bool, development: bool, setup: Option<&Setup>) -> Result<String> {
    use crate::ns;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAlert, NSApplication, NSApplicationActivationPolicy, NSFont, NSTextView,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let mtm = MainThreadMarker::new().ok_or("Project review requires the Mac UI.")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let (roots, preview, description) = if development {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        let roots = projects::bundle::choose(mtm)
            .map_err(|_| "Development selection canceled or invalid. Stop this request.")?;
        let preview = projects::bundle::prepare(&roots, None).map_err(
            |_| "Cannot review these Git roots. Check names, commits and combined size.",
        )?;
        let details = field(&preview, "repository")?.to_owned();
        (roots, preview, details)
    } else {
        let repo = std::env::current_dir()
            .and_then(|p| p.canonicalize())
            .map_err(|e| e.to_string())?;
        let preview = projects::prepare(&repo, "HEAD", None, &[]).map_err(|_| {
            "Cannot review the current Git commit. Open Settings → Agent connections to check the project."
        })?;
        if preview["repository"].as_str() != repo.to_str() {
            return Err(
                "Start the harness at the Git root. A subfolder cannot share its parent.".into(),
            );
        }
        let details = format!("Folder {repo:?}\nCommit {}", preview["commit"]);
        (vec![repo], preview, details)
    };
    let dialog = NSAlert::new(mtm);
    dialog.setMessageText(&ns(if development {
        "Share these development files with this chat?"
    } else {
        "Share this commit with the agent?"
    }));
    let access = if setup.is_some_and(|s| s.read_only) {
        "read-only"
    } else {
        "writable"
    };
    let reuse = if setup.is_some() {
        " This chat can start fresh instances of this exact copy until you revoke its connection."
    } else {
        ""
    };
    dialog.setInformativeText(&ns(&format!("This chat gets a {access} copy.{reuse} Files and output may reach the model provider. Your originals stay on the Mac. Revoke in Settings → Agent connections.")));
    let tools = if firefox {
        "Commands, files and Firefox on demand"
    } else {
        "Commands and files"
    };
    let mut list = format!(
        "Chat {chat:?}\n{description}\nLight · offline · 1 CPU · 1 GiB · up to 1 hour\n{tools} · 60 seconds per command\nNo shared folders or clipboard\n\nIncluded files ({} bytes)\n",
        preview["bytes"]
    );
    if let Some(setup) = setup {
        let guidance = setup
            .guidance
            .as_ref()
            .map(|g| g.summary())
            .unwrap_or_default();
        list.insert_str(
            0,
            &format!("Proposed by this chat · {}\n{guidance}\n\n", setup.name),
        );
    }
    for file in preview["files"].as_array().ok_or("Missing file list.")? {
        list.push_str(&format!("{}  ({} bytes)\n", file["path"], file["bytes"]));
    }
    list.push_str(&format!("\nSkipped paths: {}\n", preview["skipped"]));
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setFrame(NSRect::new(NSPoint::new(0., 0.), NSSize::new(580., 292.)));
    let view = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())
        .ok_or("Could not display the project review.")?;
    view.setEditable(false);
    view.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(11., 0.)));
    view.setString(&ns(&list));
    dialog.setAccessoryView(Some(&scroll));
    dialog.addButtonWithTitle(&ns("Cancel"));
    dialog.addButtonWithTitle(&ns(if development {
        "Share development copy"
    } else {
        "Share commit"
    }));
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if dialog.runModal() != 1001 {
        return Err("Project sharing declined. Stop this request.".into());
    }
    let id = field(&preview, "baseline")?;
    if development {
        projects::bundle::prepare(&roots, Some(id))
    } else {
        projects::prepare(&roots[0], "HEAD", Some(id), &[])
    }
    .map_err(|_| "Could not capture the reviewed commit. Review the project again.")?;
    Ok(id.into())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    name: String,
    #[serde(default)]
    read_only: bool,
    guidance: Option<crate::profile_guidance::Guidance>,
}

fn setup(input: &Value) -> Result<Option<Setup>> {
    let Some(value) = input.get("setup") else {
        if input.get("reuse").is_some() {
            return Err("Reuse requires the original setup and source.".into());
        }
        return Ok(None);
    };
    let s: Setup = serde_json::from_value(value.clone()).map_err(|_| "Invalid workspace setup.")?;
    name(&s.name)?;
    crate::profile_guidance::Guidance::new(&s.name, "Use", "Stop")?;
    if let Some(g) = &s.guidance {
        g.validate()?;
    }
    Ok(Some(s))
}

// No chat can select another chat's connections or look up an owner's key by name.
// Publish and retry only exact definitions. A changed proposal requires fresh review.
fn link_key(key: &Path, destination: &Path) -> Result<()> {
    match fs::hard_link(key, destination) {
        Ok(()) => Ok(()),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && private_token(key)? == private_token(destination)? =>
        {
            Ok(())
        }
        _ => Err("This request ID belongs to a different workspace. Choose a new ID.".into()),
    }
}

pub(super) fn acquire(chat: &str, input: &Value) -> Result<Value> {
    let request = field(input, "request_id")?;
    name(request)?;
    let source = input
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("empty");
    if source=="workspace" {return saved::acquire(chat,input,request);}
    if input.get("workspace_id").is_some(){return Err("A workspace ID needs source workspace.".into());}
    let (project, firefox) = match source {
        "empty" => ("Scratch", false),
        "preview" => ("Web preview", true),
        "demo" => ("Handoff demo", true),
        "project" => ("Reviewed commit", false),
        "development" => ("Development", false),
        "web_project" => ("Reviewed web commit", true),
        _ => {
            return Err("Choose empty, preview, demo, project, development, web_project or workspace.".into());
        }
    };
    let setup = setup(input)?;
    let project = setup.as_ref().map(|s| s.name.as_str()).unwrap_or(project);
    let pin =
        digest(&serde_json::to_vec(&(source, &setup)).map_err(|_| "Invalid workspace setup.")?);
    let recipe = |id: &str| binding(chat, "recipe", &[id, &pin]);
    let ttl = input
        .get("ttl_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    let run = input
        .get("run_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(ttl - ttl / 4);
    if !(10..=3600).contains(&ttl)
        || run == 0
        || run > ttl
        || input.get("profile").is_some_and(|p| p != "offline")
    {
        return Err("Use offline, 10–3600 seconds and a run within that lifetime.".into());
    }
    let key = binding(chat, "acquire", &[request]);
    let exists = key.try_exists().map_err(|e| e.to_string())?;
    if let Some(original) = input.get("reuse").and_then(Value::as_str) {
        name(original)?;
        if original == request {
            return Err("Choose a new request ID for another instance.".into());
        }
        let prior = recipe(original);
        let secret=private_token(&prior).map_err(|_|"No matching setup in this chat. Use the exact source, setup and original request ID.")?;
        library()?;
        rpc(
            &secret,
            json!({"action":"workspace_profile","project":project}),
        )?;
        link_key(&prior, &key)?;
        link_key(&key, &recipe(request))?;
    } else if !exists {
        if firefox && !browser::installed() {
            let file=crate::cli::resource("workspace-browser-v2.tar")
                .ok_or("Missing Firefox runtime. Choose Settings → Agent connections → Advanced… → Install runtime… to add the matching archive.")?;
            browser::install(&file)?;
        }
        library()?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(key.parent().unwrap())
            .map_err(|e| e.to_string())?;
        let policy = WorkspacePolicy {
            cpus: 1,
            memory_gib: 1,
            lightweight: true,
            browser: firefox,
            guidance: setup.as_ref().and_then(|s| s.guidance.clone()),
            read_only: setup.as_ref().is_some_and(|s| s.read_only),
            max_ttl_seconds: 3600,
            max_command_seconds: 60,
            ..Default::default()
        };
        let base = match source {
            "project" | "web_project" | "development" => {
                review(chat, firefox, source == "development", setup.as_ref())?
            }
            _ => projects::starter(source == "demo")?,
        };
        pair_client(
            None, &unique()?,
            if setup.is_some() {
                "Chat workspace"
            } else {
                "DeskVM agent"
            },
            project,
            &key,
            Some(&base),
            &policy,
        )?;
        link_key(&key, &recipe(request))?;
    } else if private_token(&recipe(request)).ok().as_ref() != Some(&private_token(&key)?) {
        return Err("Use the original setup and source when retrying a request.".into());
    }
    let secret = private_token(&key)?;
    let result = rpc(
        &secret,
        json!({"action":"acquire","project":project,"conversation":chat,
        "request_id":digest(request.as_bytes()),"profile":"offline","ttl_seconds":ttl,"run_seconds":run}),
    )?;
    let link = binding(
        chat,
        "run",
        &[field(&result, "session")?, field(&result, "run")?],
    );
    match fs::hard_link(&key, &link) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && private_token(&link)? == secret => (),
        Err(_) => {
            return Err(
                "Unable to retain the connection. Recover with the original acquisition ID.".into(),
            );
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings_separate_chats_and_actions() {
        let a = binding("one", "acquire", &["../../id"]);
        assert_eq!(a.parent().unwrap(), root().join("agent"));
        assert_ne!(a, binding("two", "acquire", &["../../id"]));
        assert_ne!(a, binding("one", "run", &["../../id"]));
    }
}
