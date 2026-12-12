//! One installed, offline capability guide for the Library, CLI and agents.
use super::*;
const GUIDE: &str = include_str!("../../../../integrations/capabilities.json");

pub(crate) fn routes() -> Vec<Value> {
    serde_json::from_str(GUIDE).expect("checked DeskVM feature catalog")
}
fn host_path(host: &str) -> Option<PathBuf> {
    if !matches!(host, "codex" | "claude") {
        return None;
    }
    use std::os::unix::fs::PermissionsExt;
    let mut dirs = vec![
        crate::home().join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ];
    if host == "codex" {
        dirs.push("/Applications/Codex.app/Contents/Resources".into())
    }
    dirs.into_iter().map(|p| p.join(host)).find(|p| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}
pub(crate) fn detected() -> Vec<&'static str> {
    ["codex", "claude"]
        .into_iter()
        .filter(|h| host_path(h).is_some())
        .collect()
}
pub(crate) fn describe(feature: Option<&str>) -> Result<Value> {
    let entries = routes();
    if let Some(id) = feature {
        return entries
            .into_iter()
            .find(|r| r["id"] == id)
            .ok_or("Unknown feature. Run deskvm capabilities.".into());
    }
    let tools = schema::tools()
        .iter()
        .map(|t| &t["name"])
        .collect::<Vec<_>>();
    Ok(
        json!({"schema":1,"features":entries,"tools":tools,"hosts_detected":detected(),
        "firefox_runtime":if browser_installed(){"installed"}else if crate::cli::resource("workspace-browser-v2.tar").is_some(){"bundled"}else{"missing"},
        "policy":"Only tools listed under tools can be called here. Personal and owner actions require the Mac owner. Paired actions require a reviewed connection."}),
    )
}
// CLI installs can target a user Applications folder or a development copy.
// Pin the plugin command to this executable, never to a PATH lookup or another build.
fn marketplace(binary: &Path) -> Result<PathBuf> {
    let bundled = crate::cli::resource("agent-plugins")
        .ok_or("Use the DeskVM app containing the harness plugins.")?;
    if binary == Path::new("/Applications/deskvm.app/Contents/MacOS/deskvm") {
        return Ok(bundled);
    }
    if binary.starts_with("/Volumes")
        || binary
            .components()
            .any(|p| p.as_os_str() == "AppTranslocation")
    {
        return Err("Move DeskVM to Applications and reopen it first.".into());
    }
    let base = crate::vms_root().join(".agent-plugins");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&base)
        .map_err(|e| e.to_string())?;
    let version = fs::read(bundled.join("plugins/deskvm/.codex-plugin/plugin.json"))
        .map_err(|e| e.to_string())?;
    let dest = base.join(digest(
        &[binary.as_os_str().as_encoded_bytes(), &version].concat(),
    ));
    let config =
        serde_json::to_vec(&json!({"mcpServers":{"deskvm":{"command":binary,"args":["mcp"]}}}))
            .unwrap();
    let path = "plugins/deskvm/.mcp.json";
    if !dest.exists() {
        let stage = base.join(unique()?);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&stage)
            .map_err(|e| e.to_string())?;
        let status = Command::new("/usr/bin/ditto")
            .arg(&bundled)
            .arg(&stage)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Could not stage DeskVM plugins.".into());
        }
        fs::write(stage.join(path), &config).map_err(|e| e.to_string())?;
        fs::rename(stage, &dest).map_err(|e| e.to_string())?;
    }
    if fs::read(dest.join(path)).map_err(|e| e.to_string())? != config {
        return Err("The staged plugin belongs to another DeskVM app.".into());
    }
    Ok(dest)
}

pub(crate) fn install(host: &str) -> Result<Value> {
    let exe = host_path(host).ok_or("Install the Codex or Claude Code CLI first.")?;
    let binary = crate::cli::executable().map_err(|e| e.to_string())?;
    // Codex resolves aliases such as /var -> /private/var. Claude can
    // retain the original spelling of a previously registered directory.
    let market = marketplace(&binary)?
        .canonicalize()
        .map_err(|e| format!("Could not resolve the DeskVM marketplace. {e}"))?;
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        let output = Command::new(&exe)
            .args(args)
            .current_dir(&market)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "{host} plugin setup failed. {}",
                String::from_utf8_lossy(&output.stderr)
                    .chars()
                    .take(480)
                    .collect::<String>()
            ));
        }
        Ok(output.stdout)
    };
    let inspect = |args: &[&str]| -> Result<Value> {
        serde_json::from_slice(&run(args)?)
            .map_err(|_| format!("Could not verify {host} plugin settings."))
    };
    let source = market.to_str().ok_or("Unsupported app path.")?;
    let current = inspect(&["plugin", "marketplace", "list", "--json"])?;
    let entries = current
        .get("marketplaces")
        .unwrap_or(&current)
        .as_array()
        .ok_or("Invalid marketplace response.")?;
    if let Some(prior) = entries.iter().find(|item| item["name"] == "deskvm-tools") {
        let location = if host == "codex" { "root" } else { "path" };
        let registered = prior[location]
            .as_str()
            .map(Path::new)
            .filter(|p| p.is_absolute())
            .and_then(|p| p.canonicalize().ok());
        if registered.as_ref() != Some(&market) {
            return Err("Another deskvm-tools marketplace is already registered. Review its location in the host before switching.".into());
        }
    } else {
        run(&["plugin", "marketplace", "add", source])?;
    }
    run(&[
        "plugin",
        if host == "codex" { "add" } else { "install" },
        "deskvm@deskvm-tools",
    ])?;
    let entries = if host == "codex" {
        inspect(&["mcp", "list", "--json"])?
    } else {
        inspect(&["plugin", "list", "--json"])?
    };
    let active = entries.as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            if r["enabled"] != true {
                return false;
            }
            let server = if host == "codex" && r["name"] == "deskvm" {
                &r["transport"]
            } else if host == "claude" && r["id"] == "deskvm@deskvm-tools" {
                &r["mcpServers"]["deskvm"]
            } else {
                return false;
            };
            server["command"] == json!(binary) && server["args"] == json!(["mcp"])
        })
    });
    if !active {
        return Err(format!(
            "The {host} plugin command completed, but its active MCP configuration does not point to this DeskVM app. Review existing connections."
        ));
    }
    Ok(
        json!({"host":host,"installed":"deskvm@deskvm-tools","next":"Start a new chat. Ask for the DeskVM handoff demo. Review optional hook trust in your host."}),
    )
}
