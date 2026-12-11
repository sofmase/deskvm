//! Install the bundled Agent Skill without coupling DeskVM to each harness's directory layout.
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SKILL: &str = include_str!("../skills/deskvm/SKILL.md");
const SKILLS_CLI: &str = "skills@1.10.1";
const HELP: &str = "deskvm skill show\ndeskvm skill install [--global] [--agent NAME]... [--yes]\ndeskvm skill install --dir SKILLS_DIRECTORY\n\nInstall in the current project by default. The installer uses Node.js 22.20+ and the Vercel skills CLI to select harnesses. Use --global for your account, or --dir for an offline copy into a specific harness's skills directory.";

fn copy_to(root: &Path) -> Result<String, String> {
    let dir = root.join("deskvm");
    fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) => {}
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    let dest = dir.join("SKILL.md");
    let nonce = getrandom::u64().map_err(|e| e.to_string())?;
    let temp = dir.join(format!(".deskvm-{nonce:016x}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    let publish = file
        .write_all(SKILL.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&temp, &dest));
    drop(file);
    let _ = fs::remove_file(temp);
    match publish {
        Ok(()) => Ok(format!("Installed {}", dest.display())),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&dest).is_ok_and(|m| m.is_file())
                && fs::read(&dest).is_ok_and(|bytes| bytes == SKILL.as_bytes()) =>
        {
            Ok(format!("Already installed at {}", dest.display()))
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!(
            "{} already exists with different content. Compare it with 'deskvm skill show' before replacing it.",
            dest.display()
        )),
        Err(e) => Err(format!("{}: {e}", dest.display())),
    }
}

fn bundled_source() -> Result<PathBuf, String> {
    let executable = crate::cli::executable().map_err(|e| e.to_string())?;
    let bin = executable
        .parent()
        .ok_or("Cannot locate the DeskVM executable.")?;
    let candidates = [
        bin.join("../Resources/skills/deskvm"),
        bin.join("deskvm.app/Contents/Resources/skills/deskvm"),
    ];
    candidates.into_iter().find(|dir| fs::read(dir.join("SKILL.md")).is_ok_and(|b| b == SKILL.as_bytes()))
        .and_then(|dir| dir.canonicalize().ok())
        .ok_or_else(|| "Open the matching DeskVM app bundle, or use 'deskvm skill install --dir PATH' for a self-contained copy.".to_owned())
}

pub(crate) fn install(args: &[String]) -> Result<String, String> {
    if let [flag, dir] = args
        && flag == "--dir"
        && !dir.is_empty()
        && !dir.starts_with('-')
    {
        return copy_to(Path::new(dir));
    }
    let mut global = false;
    let mut yes = false;
    let mut agents = Vec::new();
    let mut options = args.iter();
    while let Some(arg) = options.next() {
        match arg.as_str() {
            "--global" | "-g" => global = true,
            "--yes" | "-y" => yes = true,
            "--agent" | "-a" => {
                let name = options
                    .next()
                    .ok_or("--agent requires a harness ID, such as codex or claude-code.")?;
                if name.is_empty()
                    || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                {
                    return Err(format!("Invalid harness ID: {name}"));
                }
                if !agents.contains(&name) {
                    agents.push(name);
                }
            }
            _ => return Err(format!("Unknown skill install option: {arg}\n{HELP}")),
        }
    }
    if !yes && !io::stdin().is_terminal() {
        return Err("Run in a Terminal to choose harnesses, or specify --agent NAME --yes.".into());
    }
    if yes && agents.is_empty() {
        return Err(
            "For unattended installation, choose at least one harness with --agent NAME.".into(),
        );
    }
    let source = bundled_source()?;
    let command = || {
        let mut cmd = Command::new("npx");
        cmd.args(["--yes", SKILLS_CLI, "add"])
            .arg(&source)
            .args(["--skill", "deskvm", "--copy"]);
        if global {
            cmd.arg("--global");
        }
        cmd
    };
    eprintln!("Using {SKILLS_CLI} to install the bundled DeskVM skill.");
    if !yes {
        let mut cmd = command();
        if !agents.is_empty() {
            cmd.arg("--agent").args(agents);
        }
        let status = cmd.status().map_err(installer_error)?;
        return if status.success() {
            Ok(String::new())
        } else {
            Err(format!("Skill installer exited with {status}."))
        };
    }

    // Some installer results are partial. Request a receipt for each explicitly
    // selected harness, including harnesses that share the same skills directory.
    for agent in agents {
        let output = command()
            .args(["--agent", agent, "--yes", "--json"])
            .stderr(Stdio::inherit())
            .output()
            .map_err(installer_error)?;
        if !output.status.success() {
            return Err(format!(
                "Skill installation for {agent} did not finish successfully ({}). Check the destination before retrying.",
                output.status
            ));
        }
        let receipts: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)
            .map_err(|e| format!("Could not verify the installation receipt for {agent}: {e}"))?;
        let receipt = receipts
            .iter()
            .find(|v| {
                v["name"] == "deskvm"
                    && v["status"] == "installed"
                    && v["scope"] == if global { "global" } else { "project" }
                    && v["agents"].as_array().is_some_and(|a| !a.is_empty())
            })
            .ok_or_else(|| {
                format!("The installer did not confirm the DeskVM skill for {agent}.")
            })?;
        let dest = receipt["path"]
            .as_str()
            .ok_or("Installation receipt is missing its destination.")?;
        if !fs::read(Path::new(dest).join("SKILL.md")).is_ok_and(|b| b == SKILL.as_bytes()) {
            return Err(format!(
                "The installed skill for {agent} does not match this DeskVM build: {dest}"
            ));
        }
        println!("Installed for {agent} at {dest}");
    }
    Ok(String::new())
}

fn installer_error(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        "Node.js 22.20+ with npx is required for the harness installer. Use 'deskvm skill install --dir PATH' for an offline installation.".into()
    } else {
        format!("Could not run npx: {e}")
    }
}

pub(crate) fn run(args: &[String]) -> Result<String, String> {
    match args {
        [] => Ok(HELP.into()),
        [action] if action == "--help" || action == "help" => Ok(HELP.into()),
        [action] if action == "show" => Ok(SKILL.into()),
        [action, options @ ..] if action == "install" => install(options),
        _ => Err(HELP.into()),
    }
}
