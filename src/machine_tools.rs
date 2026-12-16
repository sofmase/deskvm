//! Local owner controls. No host settings, logs or secrets cross the agent MCP transport.
use super::*;
use serde_json::{Value, json};

pub(crate) fn save_hardware(
    cfg: &mut Config,
    cpus: usize,
    ram: u64,
    scale: u8,
) -> Result<(), String> {
    if cfg.personal.is_some() && personal::binding(&cfg.name)?.is_some()
        && (cfg.cpus!=cpus || cfg.memory_gib!=ram) {
        return Err("Edit the workspace limits in Setup and start a new instance.".into())
    }
    check_limits(cpus, ram, cfg.disk_gib.max(10))?;
    cfg.cpus = cpus;
    cfg.memory_gib = ram;
    if scale != cfg.display_scale {
        // Preserve the window's size in points when changing resolution.
        cfg.width = cfg.width * scale as isize / cfg.display_scale as isize;
        cfg.height = cfg.height * scale as isize / cfg.display_scale as isize;
        cfg.display_scale = scale;
    }
    cfg.save().map_err(|e| e.to_string())
}

pub(crate) fn save_ports(cfg: &mut Config, on: bool) -> Result<(), String> {
    if on && (cfg.personal.is_some() || cfg.name == personal::vault::NAME) {
        return Err("Automatic port forwarding is off for this workspace.".into());
    }
    if on && cfg.network != "user" {
        return Err("Port forwarding requires user-mode networking.".into());
    }
    cfg.autoforward = on;
    cfg.save().map_err(|e| e.to_string())
}

pub(crate) fn settings(cfg: &mut Config, args: &[&str]) -> Result<Value, String> {
    match args {
        ["hardware"] => (),
        ["hardware", cpus, ram] => {
            let cpus = cpus.parse::<usize>().map_err(|_| "Invalid CPU count.")?;
            let ram = ram.parse::<u64>().map_err(|_| "Invalid memory size.")?;
            save_hardware(cfg, cpus, ram, cfg.display_scale)?;
        }
        ["ports"] => (),
        ["ports", mode @ ("on" | "off")] => {
            save_ports(cfg, *mode == "on")?;
        }
        _ => return Err("Use hardware NAME [CPUS MEMORY_GIB] or ports NAME [on|off].".into()),
    }
    if args[0] == "ports" {
        let mut ports = json!({});
        for (port, state) in ops::forwards(&cfg.name) {
            ports[port.to_string()] = match state {
                ops::Forward::Active => json!("active"),
                ops::Forward::HostBusy => json!("busy"),
                ops::Forward::Failed(_) => json!("failed"),
            };
        }
        return Ok(json!({"name":cfg.name,"autoforward":cfg.autoforward,"forwarded":ports}));
    }
    Ok(
        json!({"name":cfg.name,"cpus":cfg.cpus,"memory_gib":cfg.memory_gib,"disk_gib":cfg.disk_gib,
        "display_scale":cfg.display_scale,"mac_audio":cfg.mac_audio,"applies":"next_start"}),
    )
}

/// Limit disk reads even when a serial console is producing a large log.
pub(crate) fn logs(cfg: &Config) -> String {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    let tail = |file: &str, n: usize| -> String {
        let mut buf = Vec::new();
        let Ok(mut f) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(cfg.dir.join(file))
        else {
            return String::new();
        };
        let Ok(m) = f.metadata() else {
            return String::new();
        };
        if !m.is_file()
            || f.seek(SeekFrom::Start(m.len().saturating_sub(262144)))
                .is_err()
            || f.take(262144).read_to_end(&mut buf).is_err()
        {
            return String::new();
        }
        let clean = library::strip_ansi(&String::from_utf8_lossy(&buf));
        let lines = clean
            .lines()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        lines[lines.len().saturating_sub(n)..].join("\n")
    };
    format!(
        "── deskvm ({}) ──\n{}\n\n── VM console ──\n{}\n",
        cfg.dir.join("deskvm.log").display(),
        tail("deskvm.log", 60),
        tail("console.log", 400)
    )
}

pub(crate) fn library_request(line: &str) -> Result<Value, String> {
    let words: Vec<_> = line.split_whitespace().collect();
    let [command, vm, arguments @ ..] = words.as_slice() else {
        return Err("Choose a VM.".into());
    };
    if !valid_name(vm) || *vm == personal::vault::NAME || !list_vms().iter().any(|n| n == vm) {
        return Err("Choose an existing general-purpose VM.".into());
    }
    let mut cfg = Config::load(vm)?;
    if cfg.personal.is_some() {
        return Err("Use the dedicated personal workspace controls.".into());
    }
    if *command == "logs" && arguments.is_empty() {
        return Ok(json!({"name":vm,"logs":logs(&cfg)}));
    }
    let mut args = vec![*command];
    args.extend_from_slice(arguments);
    settings(&mut cfg, &args)
}

// A process-level JSON interface for trusted local automation. Route only
// documented commands. The child executes exactly the same checks as the CLI.
// Output records the CLI exit code, never an inferred completion of an async job.
pub(crate) fn api(args: &[String]) -> Result<Value, String> {
    let cmd = args.first().ok_or("Use deskvm api COMMAND [ARG ...].")?;
    if !valid_api(args) {
        return Err("This route is unavailable. See deskvm capabilities. Use workspace owner directly for owner decisions.".into());
    }
    if cmd == "share" {
        check_share(args)?;
    }
    let output = Command::new(cli::executable().map_err(|e| e.to_string())?)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let data: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| json!(String::from_utf8_lossy(&output.stdout).trim_end()));
    Ok(
        json!({"command":cmd,"exit_code":output.status.code(),"output":data,"diagnostics":String::from_utf8_lossy(&output.stderr).trim_end()}),
    )
}
/// A VM never gets DeskVM's own folder through an agent: in it are every VM's settings, grants
/// and keys, and the owner's provider settings.
fn check_share(args: &[String]) -> Result<(), String> {
    for a in args.iter().skip(2).filter(|a| *a != "--ro") {
        outside_deskvm(std::path::Path::new(a))?;
    }
    Ok(())
}

/// A folder shared with a VM must not hold DeskVM's own folder or sit inside it, from any
/// entry point (the API, the CLI, the Library).
pub(crate) fn outside_deskvm(folder: &std::path::Path) -> Result<(), String> {
    outside(&vms_root(), folder)
}

fn outside(root: &std::path::Path, folder: &std::path::Path) -> Result<(), String> {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path = std::fs::canonicalize(folder).map_err(|_| format!("{} is not a folder", folder.display()))?;
    // vm.conf keeps shares as `name|rw|path;…`, one setting per line.
    for p in [folder, path.as_path()] {
        if p.to_string_lossy().contains([';', '|', '\n', '\r']) {
            return Err(format!("{} has a character DeskVM cannot store in a share (; | or a line break); rename it first.", p.display()));
        }
    }
    if path.starts_with(&root) || root.starts_with(&path) {
        return Err(format!("{} holds DeskVM's own files ({}); share a folder outside it.", path.display(), root.display()));
    }
    Ok(())
}

fn valid_api(args: &[String]) -> bool {
    if args.iter().any(|s| s.chars().any(char::is_control)) {
        return false;
    }
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["policy", _] | ["policy", "status", _] | ["policy", _, "set", _, _] => true,
        // OAuth accounts: status only. Connecting, secrets and removal stay with the owner.
        ["oauth"] | ["oauth", "list"] | ["oauth", "show", _] => true,
        ["policy", _, "request", _, _, rest @ ..] => rest.len() <= 6,
        ["capabilities", ..]
        | ["agent", "tools"]
        | ["skill", "show"]
        | ["agent", "install", "codex" | "claude"]
        | ["skill", "install", "--dir", _] => true,
        ["workspaces","manifest","init",_,_] | ["workspaces","manifest","show"|"read"|"preview",_]
        | ["workspaces","manifest","save",_,_,_] | ["workspaces","manifest","start",_,_]
        | ["workspaces","manifest","render",_] | ["workspaces","manifest","render",_,_]
        | ["workspaces","manifest","apply",_,_] | ["workspaces","manifest","apply",_,_,_] => true,
        ["workspaces","storage"] | ["workspaces","storage",_] | ["workspaces","warm",_] | ["workspaces","list"] | ["workspaces","show",_] | ["workspaces","new",_,_] => true,
        ["profile", "list" | "help"]
        | ["profile", "browser", _] | ["profile", "browser", _, _]
        | ["profile", "terminal" | "review" | "show" | "export" | "remove", _]
        | ["profile", "check", _, _, _] | ["profile", "describe", _, _, _, _]
        | ["profile", "add" | "create", _, _] => true,
        [
            "personal",
            "list" | "status" | "review" | "compare" | "revise" | "export" | "template" | "manage"
            | "open" | "vaults" | "browser" | "create" | "shortcut" | "access",
            ..,
        ] => true,
        ["debian-image", "list"] | ["debian-image", "import", _] => true,
        ["workspace", "template", "import-tool", _, _]
        | ["workspace", "install-browser-runtime", _]
        | ["workspace", "template", "list" | "show" | "preview" | "draft" | "compare" | "export", ..]
        | ["project", "preview" | "bundle-preview" | "bundle-save", ..] => true,
        ["quick-app", _] => UnixStream::connect(socket_path()).is_ok(),
        ["ssh", _, _, ..] => true,
        [
            "list" | "status" | "ip" | "create" | "install-plasma" | "start" | "stop" | "kill"
            | "suspend" | "snapshot" | "snapshots" | "clone" | "restore" | "apps" | "app" | "mode"
            | "display" | "audio" | "gpu" | "hardware" | "ports" | "logs" | "network" | "grow" | "share"
            | "unshare" | "mac-apps" | "mac-options" | "mac-save" | "mac-idle" | "login"
            | "autostart" | "certs" | "cert" | "export" | "import",
            ..,
        ] => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn deskvm_folder_and_its_parents_are_never_shared() {
        let base = std::env::temp_dir().join(format!("deskvm-share-{}", std::process::id()));
        let root = base.join("home/vms");
        let other = base.join("work");
        std::fs::create_dir_all(root.join("debian")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        assert!(super::outside(&root, &root).is_err());
        assert!(super::outside(&root, &root.join("debian")).is_err());
        assert!(super::outside(&root, &base.join("home")).is_err());
        assert!(super::outside(&root, &other).is_ok());
        assert!(super::outside(&root, &base.join("missing")).is_err());
        let odd = base.join("a;x|rw|vms");
        std::fs::create_dir_all(&odd).unwrap();
        assert!(super::outside(&root, &odd).is_err(), "a path that vm.conf would split");
        let _ = std::fs::remove_dir_all(&base);
    }

    use super::*;
    #[test]
    fn published_api_examples_are_routable() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../integrations/capabilities.json")).unwrap();
        for r in rows {
            for example in r["api"].as_array().unwrap() {
                if let Some(cmd) = example.as_str().unwrap().strip_prefix("api ") {
                    // Quick launch also requires an active Library socket.
                    if cmd.starts_with("quick-app ") {
                        continue;
                    }
                    assert!(
                        valid_api(
                            &cmd.split_whitespace()
                                .map(str::to_owned)
                                .collect::<Vec<_>>()
                        ),
                        "{cmd}"
                    );
                }
            }
        }
    }

    #[test]
    fn excludes_private_and_recursive_commands() {
        for cmd in [
            "owner",
            "workspace owner",
            "api api",
            "workspace-ui",
            "mcp",
            "personal root",
            "agent call",
            "snap",
            "quit",
        ] {
            assert!(!valid_api(
                &cmd.split(' ').map(str::to_owned).collect::<Vec<_>>()
            ));
        }
        assert!(!valid_api(&["list\nquit".into()]));
        let root = std::fs::canonicalize(vms_root()).unwrap_or_else(|_| vms_root());
        for p in [root.clone(), root.join(".oauth")] {
            if p.is_dir() {
                assert!(check_share(&["share".into(), "x".into(), p.display().to_string()]).is_err());
            }
        }
        if let Some(parent) = root.parent() {
            assert!(check_share(&["share".into(), "x".into(), "--ro".into(), parent.display().to_string()]).is_err());
        }
        assert!(check_share(&["share".into(), "x".into(), std::env::temp_dir().display().to_string()]).is_ok());
        assert!(valid_api(&["hardware".into(), "work".into()]));
    }
}
