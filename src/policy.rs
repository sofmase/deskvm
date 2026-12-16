//! Asking the owner for more (docs/INTEGRATION-POLICY.md). A request names one VM, one
//! setting, one value and the requester's reason. The GUI keeps the requests, shows each as a
//! Mac notification and in the status menu, and only the owner answers: from the
//! notification or inside DeskVM. An allowed request becomes a grant on top of the VM's
//! baseline. No CLI, API or MCP route answers a request.
//!
//! A destination that limited egress refused is a request too, made by the VM: the GUI
//! follows each running VM's refusals (deskvm-net `GET /egress.txt`).
use crate::integrations::{self, Grant, Integrations, KEYS};
use crate::Config;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// An unanswered request expires after this long.
const EXPIRY_SECS: u64 = 3600;
/// The longest reason shown to the owner.
pub(crate) const MAX_REASON: usize = 500;
/// Requests kept in memory, answered ones included.
const KEEP: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    pub(crate) id: String,
    pub(crate) vm: String,
    pub(crate) key: String,
    pub(crate) value: String,
    pub(crate) reason: String,
    /// agent, cli or vm (a refused destination).
    pub(crate) requester: String,
    pub(crate) created: u64,
    /// pending, allowed, denied or expired.
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) decided: u64,
}

static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
/// Refused destinations per VM, newest last, as deskvm-net reported them.
static REFUSED: Mutex<BTreeMap<String, Vec<Refusal>>> = Mutex::new(BTreeMap::new());
/// VMs whose refusals are being followed.
static WATCHING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) kind: String,
    pub(crate) target: String,
    pub(crate) port: u16,
    pub(crate) proto: String,
    pub(crate) name: String,
    pub(crate) count: u64,
    pub(crate) last: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_id() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One printable line, at most MAX_REASON characters.
pub(crate) fn clean_reason(reason: &str) -> Result<String, String> {
    let text: String = reason.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err("A request needs a reason: say what you are doing and why it needs this.".into());
    }
    if text.chars().count() > MAX_REASON {
        return Err(format!("The reason is longer than {MAX_REASON} characters."));
    }
    Ok(text)
}

/// The settings with this request applied: list keys add one entry, others replace.
fn requested(current: &Integrations, key: &str, value: &str) -> Result<Integrations, String> {
    let mut next = current.clone();
    match key {
        "egress_allow" | "oauth" => {
            if value.contains(',') {
                return Err("Ask for one entry at a time.".into());
            }
            next.add(key, value)?
        }
        _ => next.set(key, value)?,
    }
    Ok(next)
}

fn log_path(cfg: &Config) -> std::path::PathBuf {
    cfg.dir.join("policy-requests.log")
}

fn log(cfg: &Config, r: &Request) {
    use std::io::Write;
    if let Ok(line) = serde_json::to_string(r)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path(cfg))
    {
        let _ = writeln!(f, "{line}");
    }
}

/// The value as the owner reads it.
fn describe(key: &str, value: &str) -> String {
    match key {
        "egress_allow" => format!("reach {value}"),
        "oauth" => format!("use the {value} account"),
        "clipboard" => format!("clipboard: {}", integrations::Flow::parse(value).map(|f| f.title()).unwrap_or(value)),
        "file_drag" => format!("file drag: {}", integrations::Flow::parse(value).map(|f| f.title()).unwrap_or(value)),
        "keyboard_language" => format!("keyboard language sync {value}"),
        "ssh" => format!("SSH access {value}"),
        "egress" => format!("network: {value}"),
        "egress_ask" => format!("ask about refused destinations: {value}"),
        _ => format!("{key} = {value}"),
    }
}

/// "debian wants to reach api.github.com"
pub(crate) fn headline(r: &Request) -> String {
    format!("{} wants to {}", r.vm, describe(&r.key, &r.value))
}

/// The reason with who gave it. A VM's own refusal note is DeskVM's text, not the guest's.
pub(crate) fn reason_line(r: &Request) -> String {
    match r.requester.as_str() {
        "vm" => r.reason.clone(),
        "agent" => format!("An agent says: “{}”", r.reason),
        _ => format!("A program says: “{}”", r.reason),
    }
}

fn announce(r: &Request) {
    crate::notify::post(&r.id, &headline(r), "Allow it for this VM?", &reason_line(r), &r.vm);
    crate::request_panel::refresh_soon();
}

/// Ask for one change. Returns the request (pending, or already allowed when the VM has it).
pub(crate) fn request(vm: &str, key: &str, value: &str, requester: &str, reason: &str) -> Result<Request, String> {
    if !KEYS.contains(&key) {
        return Err(format!("No setting named {key:?}. The settings are {}.", KEYS.join(", ")));
    }
    if !matches!(requester, "agent" | "cli" | "vm") {
        return Err("The requester is agent, cli or vm.".into());
    }
    let reason = clean_reason(reason)?;
    let cfg = Config::load(vm)?;
    let current = integrations::effective(&cfg);
    let next = requested(&current, key, value)?;
    let value = match key {
        "egress_allow" | "oauth" => value.trim().trim_end_matches('.').to_ascii_lowercase(),
        _ => value.to_string(),
    };
    if key == "oauth" && crate::oauth::provider(&value).is_none() {
        return Err(format!("No OAuth account named {value}. The `account` lines of `deskvm policy {vm}` list them."));
    }
    let t = now();
    if next.within(&current) && !(key == "egress_ask" && next.egress_ask != current.egress_ask) {
        // Nothing to ask: the VM has it already, or this takes something away, which needs no
        // approval and applies now.
        if next.conf() != current.conf() {
            narrow(vm, key, &value)?;
        }
        return Ok(Request { id: String::new(), vm: vm.into(), key: key.into(), value, reason, requester: requester.into(), created: t, state: "allowed".into(), decided: t });
    }
    let mut all = REQUESTS.lock().unwrap();
    expire_locked(&mut all, t);
    if let Some(r) = all.iter_mut().find(|r| r.state == "pending" && r.vm == vm && r.key == key && r.value == value) {
        // One request per change. An agent's reason replaces the VM's own refusal note.
        if r.requester == "vm" && requester != "vm" {
            r.requester = requester.into();
            r.reason = reason;
            let r = r.clone();
            drop(all);
            log(&cfg, &r);
            announce(&r);
            return Ok(r);
        }
        return Ok(r.clone());
    }
    let r = Request { id: new_id(), vm: vm.into(), key: key.into(), value, reason, requester: requester.into(), created: t, state: "pending".into(), decided: 0 };
    all.push(r.clone());
    if all.len() > KEEP {
        let drop_n = all.len() - KEEP;
        all.drain(..drop_n);
    }
    drop(all);
    log(&cfg, &r);
    announce(&r);
    Ok(r)
}

fn expire_locked(all: &mut [Request], t: u64) {
    for r in all.iter_mut().filter(|r| r.state == "pending" && t.saturating_sub(r.created) > EXPIRY_SECS) {
        r.state = "expired".into();
        r.decided = t;
        crate::notify::remove(&r.id);
    }
}

pub(crate) fn status(id: &str) -> Option<Request> {
    let mut all = REQUESTS.lock().unwrap();
    expire_locked(&mut all, now());
    all.iter().find(|r| r.id == id).cloned()
}

/// Pending requests, oldest first.
pub(crate) fn pending() -> Vec<Request> {
    let mut all = REQUESTS.lock().unwrap();
    expire_locked(&mut all, now());
    all.iter().filter(|r| r.state == "pending").cloned().collect()
}

/// Recent requests for one VM (or all), newest first.
pub(crate) fn recent(vm: Option<&str>) -> Vec<Request> {
    let mut all = REQUESTS.lock().unwrap();
    expire_locked(&mut all, now());
    all.iter().rev().filter(|r| vm.is_none_or(|v| r.vm == v)).cloned().collect()
}

/// The owner's answer. Only the GUI calls this: from a notification button or a DeskVM
/// control the owner used.
pub(crate) fn decide(id: &str, allow: bool) -> Result<Request, String> {
    let mut all = REQUESTS.lock().unwrap();
    let t = now();
    expire_locked(&mut all, t);
    let r = all.iter_mut().find(|r| r.id == id).ok_or("No such request.")?;
    if r.state != "pending" {
        return Err(format!("The request is already {}.", r.state));
    }
    let cfg = Config::load(&r.vm)?;
    if allow {
        let mut grants = integrations::load_grants(&cfg.dir);
        // A later grant for the same single-valued setting replaces the earlier one.
        if !matches!(r.key.as_str(), "egress_allow" | "oauth") {
            grants.retain(|g| g.key != r.key);
        }
        grants.push(Grant { key: r.key.clone(), value: r.value.clone(), when: t, request: r.id.clone() });
        integrations::save_grants(&cfg.dir, &grants)?;
        if r.key.starts_with("egress") {
            integrations::apply_egress(&cfg)?;
        }
        if r.key == "oauth" {
            crate::oauth::changed_vm(&r.vm);
        }
    }
    r.state = if allow { "allowed" } else { "denied" }.into();
    r.decided = t;
    let r = r.clone();
    drop(all);
    log(&cfg, &r);
    crate::notify::remove(&r.id);
    crate::request_panel::refresh_soon();
    if allow && r.key == "egress_allow" {
        REFUSED.lock().unwrap().entry(r.vm.clone()).or_default().retain(|f| f.target != r.value);
    }
    Ok(r)
}

/// Remove an owner-approved grant (the Library's Revoke).
pub(crate) fn revoke(vm: &str, key: &str, value: &str) -> Result<(), String> {
    let cfg = Config::load(vm)?;
    let mut grants = integrations::load_grants(&cfg.dir);
    let before = grants.len();
    grants.retain(|g| !(g.key == key && g.value == value));
    if grants.len() == before {
        return Err("No such grant.".into());
    }
    integrations::save_grants(&cfg.dir, &grants)?;
    if key.starts_with("egress") {
        integrations::apply_egress(&cfg)?;
    }
    if key == "oauth" {
        crate::oauth::changed_vm(vm);
    }
    Ok(())
}

/// A narrowing change the CLI may make directly. Widening needs a request.
pub(crate) fn narrow(vm: &str, key: &str, value: &str) -> Result<(), String> {
    let mut cfg = Config::load(vm)?;
    if cfg.personal.is_some() {
        return Err("A personal app takes its settings from its workspace setup. Edit the setup to change them.".into());
    }
    let current = integrations::effective(&cfg);
    if current.widens(key, value)? {
        return Err(format!("That gives {vm} more than it has. Ask the owner: deskvm policy {vm} request {key} {value} --reason \"…\""));
    }
    cfg.integrations.set(key, value)?;
    // Grants for this setting would undo the narrowing; they go too.
    let grants: Vec<Grant> = integrations::load_grants(&cfg.dir).into_iter().filter(|g| g.key != key).collect();
    integrations::save_grants(&cfg.dir, &grants)?;
    cfg.save().map_err(|e| e.to_string())?;
    if key.starts_with("egress") {
        integrations::apply_egress(&cfg)?;
    }
    if key == "oauth" {
        crate::oauth::changed_vm(vm);
    }
    Ok(())
}

/// The owner's direct change from the Library: any value.
pub(crate) fn owner_set(vm: &str, key: &str, value: &str) -> Result<(), String> {
    let mut cfg = Config::load(vm)?;
    if cfg.personal.is_some() {
        return Err("A personal app takes its settings from its workspace setup. Edit the setup to change them.".into());
    }
    if key == "egress" && value == "limited" && cfg.network != "user" {
        return Err("Limited egress needs the VM's network in user mode.".into());
    }
    cfg.integrations.set(key, value)?;
    cfg.save().map_err(|e| e.to_string())?;
    if key.starts_with("egress") {
        integrations::apply_egress(&cfg)?;
    }
    if key == "oauth" {
        crate::oauth::changed_vm(vm);
    }
    Ok(())
}

pub(crate) fn refused(vm: &str) -> Vec<Refusal> {
    REFUSED.lock().unwrap().get(vm).cloned().unwrap_or_default()
}

fn parse_refusals(text: &str) -> (u64, Vec<Refusal>) {
    let mut seq = 0;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(s) = line.strip_prefix("seq=") {
            seq = s.trim().parse().unwrap_or(0);
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() == 10 && f[0] == "block" {
            out.push(Refusal {
                kind: f[2].into(),
                target: f[3].into(),
                port: f[4].parse().unwrap_or(0),
                proto: f[5].into(),
                name: f[6].into(),
                count: f[7].parse().unwrap_or(1),
                last: f[9].parse().unwrap_or(0),
            });
        }
    }
    (seq, out)
}

/// Follow a running VM's refused destinations until its network helper goes away.
pub(crate) fn watch_refusals(vm: &str) {
    if !WATCHING.lock().unwrap().insert(vm.to_string()) {
        return;
    }
    let vm = vm.to_string();
    std::thread::spawn(move || {
        let mut seq = 0u64;
        let mut failures = 0;
        while failures < 5 {
            let Ok(cfg) = Config::load(&vm) else { break };
            match crate::ops::net_call(&cfg, &format!("/egress.txt?after={seq}&wait=25"), None, 35) {
                Ok(text) if text.starts_with("mode=") => {
                    failures = 0;
                    let (latest, blocks) = parse_refusals(&text);
                    seq = latest.max(seq);
                    if blocks.is_empty() {
                        continue;
                    }
                    let ask = integrations::effective(&cfg).egress_ask;
                    for b in blocks {
                        let target = b.target.clone();
                        let reason = match (b.kind.as_str(), b.name.is_empty()) {
                            ("address", false) => format!("{vm} tried to connect to {} ({}, {} port {}); the policy no longer allows that name.", b.target, b.name, b.proto, b.port),
                            ("address", true) => format!("{vm} tried to connect to the address {} ({} port {}).", b.target, b.proto, b.port),
                            _ if b.proto == "dns" => format!("{vm} looked up {} and the policy refused it.", b.target),
                            _ => format!("{vm} tried to reach {} ({} port {}).", b.target, b.proto, b.port),
                        };
                        {
                            let mut map = REFUSED.lock().unwrap();
                            let list = map.entry(vm.clone()).or_default();
                            list.retain(|f| f.target != b.target);
                            list.push(b);
                            if list.len() > 256 {
                                list.remove(0);
                            }
                        }
                        if ask {
                            let _ = request(&vm, "egress_allow", &target, "vm", &reason);
                        }
                    }
                }
                _ => {
                    failures += 1;
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
            }
        }
        WATCHING.lock().unwrap().remove(&vm);
    });
}

/// The settings as text, for `deskvm policy NAME` and agents.
pub(crate) fn describe_vm(vm: &str) -> Result<String, String> {
    let cfg = Config::load(vm)?;
    let base = &cfg.integrations;
    let eff = integrations::effective(&cfg);
    let mut out = String::new();
    for k in KEYS {
        let (b, e) = (base.get(k), eff.get(k));
        if b == e {
            out.push_str(&format!("{k}={e}\n"));
        } else {
            out.push_str(&format!("{k}={e}  (setup: {b}; the rest allowed on request)\n"));
        }
    }
    for g in integrations::load_grants(&cfg.dir) {
        out.push_str(&format!("grant\t{}\t{}\t{}\t{}\n", g.key, g.value, g.when, g.request));
    }
    for r in recent(Some(vm)).into_iter().take(20) {
        out.push_str(&format!("request\t{}\t{}\t{}\t{}\t{}\t{}\n", r.id, r.state, r.key, r.value, r.requester, r.reason));
    }
    for f in refused(vm) {
        out.push_str(&format!("refused\t{}\t{}\t{}\t{}\t{}\n", f.target, f.proto, f.port, f.count, f.name));
    }
    out.push_str(&crate::oauth::account_lines());
    Ok(out)
}

/// The status menu's line for a pending request.
pub(crate) fn menu_label(r: &Request) -> String {
    format!("{} wants to {}…", r.vm, describe(&r.key, &r.value))
}

static ANNOUNCED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Pending requests, and whether any is new since the last call (for the status menu's pulse).
pub(crate) fn poll() -> (usize, bool) {
    let pending = pending();
    let mut seen = ANNOUNCED.lock().unwrap();
    let fresh = pending.iter().any(|r| !seen.contains(&r.id));
    let now: BTreeSet<String> = pending.iter().map(|r| r.id.clone()).collect();
    if now != *seen {
        // Decided elsewhere or expired: the panel moves on.
        crate::request_panel::refresh_soon();
    }
    *seen = now;
    (pending.len(), fresh)
}

/// Ask the owner in DeskVM itself (from the status menu, or a click on the notification).
pub(crate) fn ask_owner(id: &str, mtm: objc2::MainThreadMarker) {
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication};
    let Some(r) = status(id) else { return };
    if r.state != "pending" {
        return;
    }
    NSApplication::sharedApplication(mtm).activate();
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&objc2_foundation::NSString::from_str(&format!("{} wants to {}", r.vm, describe(&r.key, &r.value))));
    let who = match r.requester.as_str() {
        "vm" => "Reported by the VM's network:".to_string(),
        "agent" => "The agent's reason, in its own words:".to_string(),
        _ => "The requester's reason, in its own words:".to_string(),
    };
    alert.setInformativeText(&objc2_foundation::NSString::from_str(&format!("{who}\n\n{}\n\nAllow adds this to the VM's settings until you revoke it in the Library.", r.reason)));
    alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Allow"));
    alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Deny"));
    alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Later"));
    let answer = match alert.runModal() {
        1000 => Some(true),
        1001 => Some(false),
        _ => None,
    };
    if let Some(allow) = answer
        && let Err(e) = decide(id, allow)
    {
        let a = NSAlert::new(mtm);
        a.setMessageText(&objc2_foundation::NSString::from_str("The request was not changed"));
        a.setInformativeText(&objc2_foundation::NSString::from_str(&e));
        a.runModal();
    }
}

/// A notification button or click (main thread).
pub(crate) fn on_notification(id: &str, answer: crate::notify::Answer) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    match answer {
        crate::notify::Answer::Allow => {
            let _ = decide(id, true);
        }
        crate::notify::Answer::Deny => {
            let _ = decide(id, false);
        }
        crate::notify::Answer::Open => ask_owner(id, mtm),
    }
}

/// Control-socket commands (the GUI side of `deskvm policy`). No command answers a request.
pub(crate) fn command(cmd: &str, rest: &str) -> String {
    let mut p = rest.splitn(5, ' ');
    let mut next = || p.next().unwrap_or("").to_string();
    let ok_or = |r: Result<String, String>| r.unwrap_or_else(|e| format!("error: {e}\n"));
    match cmd {
        "policy" => {
            let vm = next();
            ok_or(describe_vm(&vm))
        }
        "policy-set" => {
            let (vm, key, value) = (next(), next(), next());
            ok_or(narrow(&vm, &key, &value).map(|()| "ok\n".into()))
        }
        "policy-request" => {
            let (vm, key, value, requester) = (next(), next(), next(), next());
            let reason = next();
            // "vm" requests come only from DeskVM's own refusal watcher, in process: a caller
            // on the socket cannot present its words as DeskVM's.
            if !matches!(requester.as_str(), "agent" | "cli") {
                return "error: the requester is agent or cli\n".into();
            }
            ok_or(request(&vm, &key, &value, &requester, &reason).map(|r| format!("{}\t{}\n", if r.id.is_empty() { "-" } else { &r.id }, r.state)))
        }
        "policy-status" => {
            let id = next();
            match status(&id) {
                Some(r) => format!("{}\t{}\t{}\t{}\t{}\n", r.id, r.state, r.vm, r.key, r.value),
                None => "error: no such request\n".into(),
            }
        }
        _ => "error: unknown policy command\n".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_requests_cannot_claim_to_be_the_vm() {
        assert!(command("policy-request", "debian egress_allow example.com vm The VM needs it").starts_with("error: the requester"));
    }

    #[test]
    fn reasons_are_required_and_one_line() {
        assert!(clean_reason("  \n ").is_err());
        assert_eq!(clean_reason("needs\nthe\tregistry").unwrap(), "needs the registry");
        assert!(clean_reason(&"x".repeat(MAX_REASON + 1)).is_err());
    }

    #[test]
    fn requests_add_one_entry() {
        let mut s = Integrations::defaults(false);
        s.set("egress", "limited").unwrap();
        let next = requested(&s, "egress_allow", "Api.Example.com.").unwrap();
        assert!(next.egress_allow.contains("api.example.com"));
        assert!(requested(&s, "egress_allow", "a.com,b.com").is_err());
        assert!(requested(&s, "clipboard", "sometimes").is_err());
    }

    #[test]
    fn refusal_lines_parse() {
        let (seq, b) = parse_refusals("mode=limited\nseq=7\nblock\t6\tname\tapi.example.com\t0\tdns\t\t3\t100\t200\nblock\t7\taddress\t1.2.3.4\t443\ttcp\tgithub.com\t1\t300\t300\n");
        assert_eq!(seq, 7);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].target.as_str(), b[0].count, b[0].last), ("api.example.com", 3, 200));
        assert_eq!((b[1].port, b[1].name.as_str()), (443, "github.com"));
    }
}
