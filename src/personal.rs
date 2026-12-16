//! Portable descriptions of personal Linux apps. A template never contains VM state.
use crate::{Config, apps, create_with_template, debian, valid_name};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(crate) mod profiles;
pub(crate) mod vault;

const LIMIT: u64 = 8192;
const USAGE: &str = "deskvm personal template browser LABEL [HOST] | template terminal LABEL
       deskvm personal template check LABEL SSH_ALIAS SHARE
       deskvm personal access NAME request | status ID | use ID | history [OFFSET]
       deskvm personal vaults [--example] [NAME] | vaults --run SESSION VERSION
       deskvm personal manage | list | revise NAME | compare NAME FILE
       deskvm personal review FILE
       deskvm personal create NAME FILE REVIEWED_SHA256
       deskvm personal browser NAME LABEL [HOST]
       deskvm personal export NAME | open NAME | shortcut NAME | status NAME";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum App {
    Browser,
    Terminal,
    Vault,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    alias: String,
    share: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Template {
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<Binding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) guidance: Option<profiles::Guidance>,
    schema: u32,
    revision: u32,
    pub(crate) label: String,
    app: App,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    image_sha256: String,
    cpus: usize,
    memory_gib: u64,
    disk_gib: u64,
    /// What the app may share with the Mac (docs/INTEGRATION-POLICY.md). Absent: the
    /// personal defaults, clipboard and files off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integrations: Option<crate::integrations::Spec>,
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}
fn valid_host(host: &str) -> bool {
    let part = |s: &str| {
        (1..=63).contains(&s.len())
            && !s.starts_with('-')
            && !s.ends_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(part)
        && host
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_alphabetic()))
}

impl Template {
    pub(crate) fn browser(label: &str, host: Option<&str>) -> Self {
        let (cpus, memory_gib, disk_gib) = debian::QUICK_RESOURCES;
        Self {
            check: None,
            guidance: None,
            schema: 1,
            revision: 1,
            label: label.into(),
            app: App::Browser,
            host: host.map(str::to_ascii_lowercase),
            image_sha256: debian::desktop_image_sha256().into(),
            cpus,
            memory_gib,
            disk_gib,
            integrations: None,
        }
    }
    /// The app's settings: the personal defaults with the manifest's `integrations` on top.
    /// Accounts are the exception: a manifest lists them (`listed_oauth`) and each becomes a
    /// request the owner answers, because whoever writes a manifest can pin it.
    pub(crate) fn integrations(&self) -> Result<crate::integrations::Integrations, String> {
        let base = crate::integrations::Integrations::defaults(true);
        let mut s = match &self.integrations {
            Some(spec) => spec.apply(base.clone())?,
            None => base.clone(),
        };
        // A manifest only narrows the personal defaults: whoever writes one can pin it, so
        // turning clipboard or file drag on stays the owner's call (a request, or the Library).
        // Egress limited with an allow list is narrower than open, the default.
        for key in ["clipboard", "file_drag", "keyboard_language", "ssh", "egress_ask"] {
            if base.widens(key, &s.get(key))? {
                s.set(key, &base.get(key))?;
            }
        }
        s.oauth.clear();
        Ok(s)
    }
    /// The accounts the manifest asks for.
    pub(crate) fn listed_oauth(&self) -> Vec<String> {
        self.integrations.as_ref().map(|s| s.oauth.clone()).unwrap_or_default()
    }
    pub(crate) fn terminal(label: &str, binding: Option<(&str, &str)>) -> Self {
        Template {
            app: App::Terminal,
            check: binding.map(|(alias, share)| Binding {
                alias: alias.into(),
                share: share.into(),
            }),
            ..Self::browser(label, None)
        }
    }
    pub(crate) fn is_browser(&self) -> bool { matches!(self.app, App::Browser) }
    pub(crate) fn is_vault(&self) -> bool {
        self.app == App::Vault
    }
    pub(crate) fn set_binding(&mut self, alias: &str, share: &str) {
        self.check = Some(Binding {
            alias: alias.into(),
            share: share.into(),
        });
    }
    pub(crate) fn binding(&self) -> Option<(&str, &str)> {
        self.check
            .as_ref()
            .map(|b| (b.alias.as_str(), b.share.as_str()))
    }
    pub(crate) fn kind(&self) -> &'static str {
        match (&self.app, &self.check) {
            (App::Browser, _) => "Browser",
            (App::Vault, _) => "Vault",
            (App::Terminal, None) => "Terminal",
            (App::Terminal, Some(_)) => "Service check",
        }
    }
    pub(crate) fn site(&self) -> &str {
        self.host.as_deref().unwrap_or("")
    }
    pub(crate) fn revision(&self) -> u32 {
        self.revision
    }
    pub(crate) fn current_image(&self) -> bool {
        self.check_image().is_ok()
    }
    pub(crate) fn next_revision(&self) -> Result<Self, String> {
        let mut next = self.clone();
        next.revision = self
            .revision
            .checked_add(1)
            .ok_or("Revision limit reached.")?;
        next.image_sha256 = debian::desktop_image_sha256().into();
        Ok(next)
    }
    pub(crate) fn edit(
        &mut self,
        label: &str,
        site: &str,
        resources: [&str; 3],
    ) -> Result<(), String> {
        self.label = label.to_owned();
        self.host = (!site.is_empty()).then(|| site.to_ascii_lowercase());
        self.cpus = resources[0]
            .parse()
            .map_err(|_| "Enter a whole number of CPUs.")?;
        self.memory_gib = resources[1]
            .parse()
            .map_err(|_| "Enter memory in whole GiB.")?;
        self.disk_gib = resources[2]
            .parse()
            .map_err(|_| "Enter disk size in whole GiB.")?;
        self.validate()
    }
    pub(crate) fn sizes(&self) -> [String; 3] {
        [
            self.cpus.to_string(),
            self.memory_gib.to_string(),
            self.disk_gib.to_string(),
        ]
    }
    pub(crate) fn changes(&self, next: &Self) -> Result<String, String> {
        next.validate()?;
        next.check_image()?;
        if next.app != self.app || next.check != self.check {
            return Err(
                "This changes the app or service binding. Review it as a separate workspace."
                    .into(),
            );
        }
        if next.revision <= self.revision {
            return Err("An update must increase the template revision.".into());
        }
        let old = serde_json::to_value(self).unwrap();
        let new = serde_json::to_value(next).unwrap();
        let mut lines = Vec::new();
        for k in [
            "revision",
            "label",
            "host",
            "cpus",
            "memory_gib",
            "disk_gib",
            "image_sha256",
            "guidance",
            "integrations",
        ] {
            if old[k] != new[k] {
                lines.push(format!("{k}   {} → {}", old[k], new[k]));
            }
        }
        if next.binding().is_some() {
            lines.push("This check needs a new policy digest and separate key enrollment.".into())
        }
        Ok(lines.join("\n"))
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(spec) = &self.integrations {
            spec.validate()?;
            let s = self.integrations()?;
            if self.is_vault() && (s.clipboard != crate::integrations::Flow::Off || s.file_drag != crate::integrations::Flow::Off || !spec.oauth.is_empty()) {
                return Err("The private vault keeps its clipboard, files and accounts to itself.".into());
            }
        }
        if let Some(g) = &self.guidance {
            if self.is_vault() {
                return Err("The private vault is not a shareable profile.".into());
            }
            g.validate()?;
        }
        if let Some(binding) = &self.check {
            if self.app != App::Terminal
                || !crate::personal_access::name(&binding.alias)
                || !crate::personal_access::name(&binding.share)
            {
                return Err(
                    "A health check needs a guest terminal and simple SSH alias and share names."
                        .into(),
                );
            }
        }
        if self.schema != 1
            || self.revision == 0
            || self.image_sha256.len() != 64
            || !self.image_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Expected schema 1, a positive revision and a SHA-256 image pin.".into());
        }
        if self.label.trim() != self.label
            || self.label.is_empty()
            || self.label.chars().count() > 50
            || self.label.starts_with('.')
            || self.label.ends_with('.')
            || !self
                .label
                .chars()
                .all(|c| c.is_alphanumeric() || " -_().".contains(c))
        {
            return Err("Use 1–50 letters, numbers, spaces, dots, parentheses, dashes or underscores for the label.".into());
        }
        if let Some(host) = &self.host {
            if self.app != App::Browser || !valid_host(host) {
                return Err("Enter a hostname without a scheme, path, port or login.".into());
            }
        }
        if !(1..=16).contains(&self.cpus)
            || !(2..=32).contains(&self.memory_gib)
            || !(12..=256).contains(&self.disk_gib)
        {
            return Err("Choose 1–16 CPUs, 2–32 GiB memory and 12–256 GiB disk.".into());
        }
        Ok(())
    }
    fn check_image(&self) -> Result<(), String> {
        if self.image_sha256 != debian::desktop_image_sha256() {
            return Err("The pinned Debian image differs from this build. Review a new template before creating another VM.".into());
        }
        Ok(())
    }
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        if s.len() > LIMIT as usize {
            return Err("Personal template exceeds 8 KiB.".into());
        }
        let t: Self = serde_json::from_str(s).map_err(|e| {
            format!(
                "Invalid personal template at line {}, column {}.",
                e.line(),
                e.column()
            )
        })?;
        t.validate()?;
        Ok(t)
    }
    pub(crate) fn json(&self) -> String {
        serde_json::to_string(self).expect("serializable template")
    }
    pub(crate) fn digest(&self) -> String {
        hex(&Sha256::digest(self.json().as_bytes()))
    }
    pub(crate) fn id(&self) -> &'static str {
        match self.app {
            App::Browser => "firefox",
            App::Terminal | App::Vault => "foot",
        }
    }
    pub(crate) fn command(&self) -> String {
        match self.app {
            App::Browser => format!(
                "firefox-esr --new-window {}",
                self.host
                    .as_ref()
                    .map(|s| format!("https://{s}/"))
                    .unwrap_or_else(|| "about:blank".into())
            ),
            App::Terminal => "foot".into(),
            App::Vault => vault::CONSOLE.into(),
        }
    }
    fn reviewed(&self, pin: &str) -> Result<(), String> {
        self.validate()?;
        if pin != self.digest() {
            return Err("Template changed. Review it again before creating a workspace.".into());
        }
        self.check_image()
    }
    pub(crate) fn verify_image(&self, path: &Path) -> Result<(), String> {
        let mut img = fs::File::open(path).map_err(err)?;
        let mut hash = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = img.read(&mut buf).map_err(err)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n])
        }
        if hex(&hash.finalize()) != self.image_sha256 {
            return Err("The cached Debian image failed its SHA-256 check. No personal workspace was created.".into());
        }
        Ok(())
    }
    pub(crate) fn summary(&self) -> String {
        format!(
            "{} · {} · revision {}\n{} CPUs · {} GiB RAM · {} GiB disk\nStart at {}{}{}\n\nClipboard sync, file drag, Mac folders, automatic port forwarding and agent pairing are off. Network and host administration remain available. The VM retains sign-ins and files.{}",
            self.label,
            self.id(),
            self.revision,
            self.cpus,
            self.memory_gib,
            self.disk_gib,
            self.host.as_deref().unwrap_or(if self.app != App::Browser {
                "guest terminal"
            } else {
                "blank page"
            }),
            self.check
                .as_ref()
                .map(|b| format!(
                    "\nHealth check · {} via guest SSH alias {}",
                    b.share, b.alias
                ))
                .unwrap_or_default(),
            self.guidance
                .as_ref()
                .map(profiles::Guidance::summary)
                .unwrap_or_default(),
            self.integrations_summary()
        )
    }
    /// What the manifest's `integrations` change, for the owner's review.
    fn integrations_summary(&self) -> String {
        let Ok(s) = self.integrations() else { return String::new() };
        let mut lines = Vec::new();
        if !s.keyboard_language {
            lines.push("Keyboard language does not follow the Mac.".to_string());
        }
        if !s.ssh {
            lines.push("SSH access is off.".to_string());
        }
        if s.egress_limited {
            let allow = s.get("egress_allow");
            lines.push(if allow.is_empty() { "Network: limited, nothing allowed.".to_string() } else { format!("Network: limited to {allow}.") });
        }
        let oauth = self.listed_oauth();
        if !oauth.is_empty() {
            lines.push(format!("Asks for accounts: {} (each one is a request you answer).", oauth.join(", ")));
        }
        if lines.is_empty() { String::new() } else { format!("\n{}", lines.join("\n")) }
    }
}

fn err(e: std::io::Error) -> String {
    e.to_string()
}
pub(crate) fn read(path: &Path) -> Result<Template, String> {
    let file = fs::File::open(path).map_err(err)?;
    if !file.metadata().map_err(err)?.is_file() {
        return Err("Choose a JSON file.".into());
    }
    let mut buf = String::new();
    file.take(LIMIT + 1).read_to_string(&mut buf).map_err(err)?;
    Template::parse(&buf)
}

fn validate_name(name: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(
            "Use a new VM name with up to 40 letters, digits, hyphens or underscores.".into(),
        );
    }
    Ok(())
}

pub(crate) fn provision(name: &str, t: &Template) -> Result<PathBuf, String> {
    if t.is_vault() {
        return Err("Use Vaults to create the private vault VM.".into());
    }
    use crate::sandbox::templates::manifest::Manifest;
    let mut m=Manifest::app(t.clone());
    m.values.name=name.into();
    deploy(name,&m,&m.identity()?)
}

pub(crate) fn deploy(name:&str,m:&crate::sandbox::templates::manifest::Manifest,id:&str)->Result<PathBuf,String>{
    let t=m.app_target()?;
    validate_name(name)?;
    let pin=crate::sandbox::templates::definitions::pin(id,m)?;
    create_from_source(name,&t,Some(pin))
}

pub(crate) fn binding(name:&str)->Result<Option<crate::sandbox::templates::definitions::Pin>,String>{
    let marker=crate::vm_path(name).join(".personal-v1");
    if !marker.try_exists().map_err(err)? {return Ok(None)}
    let bytes=fs::read(marker).map_err(err)?;
    if bytes==b"1\n"{return Ok(None);}
    serde_json::from_slice(&bytes).map(Some).map_err(|_|"Missing workspace revision.".into())
}

fn create_app(name: &str, t: &Template) -> Result<PathBuf, String> {
    if !t.is_vault(){return provision(name,t);}
    create_from_source(name,t,None)
}
fn create_from_source(name:&str,t:&Template,pin:Option<crate::sandbox::templates::definitions::Pin>)->Result<PathBuf,String>{
    validate_name(name)?;
    t.validate()?;
    t.check_image()?;
    crate::check_limits(t.cpus, t.memory_gib, t.disk_gib)?;
    create_with_template(
        name,
        t.cpus,
        t.memory_gib,
        t.disk_gib,
        "kde",
        "debian",
        Some(t),
        None,
        pin.as_ref(),
    )?;
    shortcut(name, t)
}

fn shortcut(name: &str, t: &Template) -> Result<PathBuf, String> {
    apps::mac_apps::save_personal(name, t)
        .map_err(|e| format!("The VM is ready. Retry with deskvm personal shortcut {name}. {e}"))
}
pub(crate) fn get(name: &str) -> Result<Template, String> {
    validate_name(name)?;
    Config::load(name)?
        .personal
        .ok_or("This VM has no personal app template.".into())
}

pub(crate) fn instance(vm: &str) -> Result<String, String> {
    let t = get(vm)?;
    let raw = fs::read(crate::vm_path(vm).join("machine-id")).map_err(err)?;
    if raw.is_empty() {
        return Err("Missing machine identity.".into());
    }
    Ok(format!("{}:{}", hex(&Sha256::digest(&raw)), t.digest()))
}

pub(crate) fn title(vm: &str, title: &str) -> String {
    match Config::load(vm).ok().and_then(|c| c.personal) {
        Some(t) => format!("{}  ·  {}", apps::mac_apps::personal_label(vm, &t), title),
        None => title.into(),
    }
}
pub(crate) fn clipboard_allowed(vm: &str) -> bool {
    Config::load(vm).is_ok_and(|cfg| cfg.personal.is_none())
}
pub(crate) fn launch_command(vm: &str, id: &str, original: &str) -> String {
    Config::load(vm)
        .ok()
        .and_then(|c| c.personal)
        .filter(|t| t.id() == id)
        .map_or_else(|| original.into(), |t| t.command())
}
pub(crate) fn cli(args: &[String]) -> Result<String, String> {
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    let pretty = |t: &Template| serde_json::to_string_pretty(t).expect("serializable template");
    let path = |p: PathBuf| p.display().to_string();
    match a.as_slice() {
        ["vaults","--run",id,version] => {
            if id.len()!=32 || !id.bytes().all(|b|b.is_ascii_hexdigit()) {
                return Err(USAGE.into());
            }
            let version=version.parse::<i64>().map_err(|_|USAGE)?;
            match crate::send(&format!("vault-for-run {id} {version}")).as_deref().map(str::trim) {
                Some("ok")=>Ok("Continue in the DeskVM owner window.".into()),
                _=>Err("Open a ready local vault workspace and check the current lease.".into())
            }
        }
        ["vaults", tail @ ..] => {
            let (op, vm) = match tail {
                ["--example", rest @ ..] => ("personal-vault-example", rest),
                rest => ("personal-vaults", rest),
            };
            let req = match vm {
                [vm] => format!("{op} {vm} {}", vault::Target::load(vm)?.identity),
                [] => op.to_string(),
                _ => return Err(USAGE.into()),
            };
            match crate::send(&req).as_deref().map(str::trim) {
                Some("ok")=>Ok("Continue in DeskVM Vault.".into()),
                Some("busy")=>Err("Finish the current vault request first.".into()),
                _=>Err("Open DeskVM and choose a dedicated browser with a start site or a dedicated terminal.".into())
            }
        }
        ["manage"] => crate::send("personal-hub")
            .map(|s| s.trim().to_owned())
            .ok_or("Start DeskVM before opening Workspaces.".into()),
        ["list"] => {
            let rows:Vec<_> = crate::list_vms().into_iter().filter_map(|vm| {
                let t=get(&vm).ok()?;
                Some(serde_json::json!({"name":vm,"label":apps::mac_apps::personal_label(&vm,&t),
                    "kind":t.kind(),"revision":t.revision(),"current_image":t.current_image(),"template_sha256":t.digest()}))
            }).collect();
            Ok(serde_json::to_string_pretty(&rows).unwrap())
        }
        ["revise", name] => Ok(pretty(&get(name)?.next_revision()?)),
        ["compare", name, file] => {
            let next = read(Path::new(file))?;
            Ok(format!(
                "{}\n{}\nReviewed SHA-256  {}",
                get(name)?.changes(&next)?,
                next.summary(),
                next.digest()
            ))
        }
        ["template" | "profile", "browser", label, host @ ..] if host.len() <= 1 => {
            let t = Template::browser(label, host.first().copied());
            t.validate()?;
            Ok(pretty(&t))
        }
        ["template" | "profile", "terminal", label] => {
            let t = Template::terminal(label, None);
            t.validate()?;
            Ok(pretty(&t))
        }
        ["template" | "profile", "check", label, alias, share] => {
            let t = Template::terminal(label, Some((alias, share)));
            t.validate()?;
            Ok(pretty(&t))
        }
        ["access", name, args @ ..] => {
            validate_name(name)?;
            let cfg = Config::load(name)?;
            let t = cfg
                .personal
                .as_ref()
                .ok_or("Select a dedicated check workspace.")?;
            let binding = t
                .check
                .as_ref()
                .ok_or("This template has no health check binding.")?;
            if crate::send(&format!("status {name}"))
                .is_none_or(|s| s.split_whitespace().next() != Some("running"))
            {
                return Err("Open the named check workspace first.".into());
            }
            if let ["history", tail @ ..] = args {
                let offset = match tail {
                    [] => 0,
                    [n] => n.parse::<u32>().map_err(|_| "Expected a history offset.")?,
                    _ => return Err(USAGE.into()),
                };
                return crate::personal_access::console::mine(&cfg, t, offset);
            }
            crate::personal_access::run(&cfg, &binding.alias, &binding.share, &t.digest(), args)
        }
        ["review", file] => {
            let t = read(Path::new(file))?;
            t.check_image()?;
            Ok(format!(
                "{}\n\n{}\nReviewed SHA-256  {}",
                pretty(&t),
                t.summary(),
                t.digest()
            ))
        }
        ["create", name, file, pin] => {
            let t = read(Path::new(file))?;
            t.reviewed(pin)?;
            provision(name, &t).map(path)
        }
        ["browser", name, label, host @ ..] if host.len() <= 1 => {
            provision(name, &Template::browser(label, host.first().copied())).map(path)
        }
        ["export", name] => Ok(pretty(&get(name)?)),
        ["shortcut", name] => shortcut(name, &get(name)?).map(path),
        ["open", name] => {
            let t = get(name)?;
            apps::mac_apps::open_personal(name, t.id())?;
            Ok(format!("Opening {}", t.label))
        }
        ["status", name] => {
            let t = get(name)?;
            Ok(format!("{}\nTemplate SHA-256  {}", t.summary(), t.digest()))
        }
        [] | ["help"] | ["--help"] => Ok(USAGE.into()),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_setup_only_narrows_the_personal_defaults() {
        let mut t = Template::browser("Admin", None);
        let wide: crate::integrations::Spec = serde_json::from_str(r#"{"clipboard":"both","file_drag":"both","egress":"limited","egress_allow":["api.example.com"],"ssh":false}"#).unwrap();
        t.integrations = Some(wide);
        let s = t.integrations().unwrap();
        let base = crate::integrations::Integrations::defaults(true);
        assert_eq!((s.get("clipboard"), s.get("file_drag")), (base.get("clipboard"), base.get("file_drag")));
        assert!(s.egress_limited && !s.ssh && s.egress_allow.contains("api.example.com"));
        let summary = t.summary();
        assert!(summary.contains("SSH access is off.") && summary.contains("limited to api.example.com"), "{summary}");
    }
    #[test]
    fn revision_does_not_import_state_or_silently_rebind() {
        let original = Template::browser("Admin", Some("old.example.org"));
        let mut next = original.next_revision().unwrap();
        next.edit("Revised", "new.example.org", ["2", "4", "24"])
            .unwrap();
        assert!(original.changes(&next).unwrap().contains("old.example.org"));
        assert!(next.changes(&original).is_err());
        assert_ne!(original.digest(), next.digest());
        let a = Template::terminal("Staging", Some(("monitor", "test")));
        let b = Template::terminal("Staging", Some(("monitor", "other")))
            .next_revision()
            .unwrap();
        assert!(a.changes(&b).is_err());
        assert!(
            a.changes(&a.next_revision().unwrap())
                .unwrap()
                .contains("enrollment")
        );
        assert!(original.changes(&b).is_err())
    }
    #[test]
    fn checked_origin_only() {
        for s in [
            "a.com/path",
            "user@e.com",
            "a.com:443",
            "a.com\n",
            "bad host",
            "a.com?token=a",
            "bad.com;id",
            "-name.net",
            "127.0.0.1",
            "a..net",
            "bad.net#x",
            "a.$HOME",
        ] {
            assert!(
                Template::browser("Owner", Some(s)).validate().is_err(),
                "{s:?}"
            )
        }
        let t = Template::browser("Browser", Some("Portal.Example.org"));
        assert_eq!(
            t.command(),
            "firefox-esr --new-window https://portal.example.org/"
        );
        assert_eq!(Template::parse(&t.json()).unwrap(), t);
    }
    #[test]
    fn reject_state_and_config_injection() {
        let t = Template::browser("Admin", None);
        for v in [
            "shares",
            "password",
            "cookie",
            "token",
            "command",
            "ssh_key",
            "clipboard",
            "agent",
            "session",
        ] {
            let mut value = serde_json::to_value(&t).unwrap();
            value[v] = true.into();
            assert!(Template::parse(&value.to_string()).is_err());
        }
        for l in ["", "bad\nshares=x", "../foo", "a:b", "\u{202e}Owner"] {
            assert!(Template::browser(l, None).validate().is_err())
        }
    }
    #[test]
    fn changes_require_review() {
        let mut t = Template::browser("Admin", None);
        let pin = t.digest();
        assert!(t.reviewed(&pin).is_ok());
        t.revision += 1;
        assert!(t.reviewed(&pin).is_err());
        t.image_sha256 = "0".repeat(64);
        assert!(t.reviewed(&t.digest()).is_err());
        assert!(
            Template::parse(&t.json()).is_ok(),
            "already-created VMs must remain readable after a pin change"
        );
    }
}
