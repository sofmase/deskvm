//! Asking the owner for more (docs/INTEGRATION-POLICY.md). A request names one VM, one
//! setting, one value and the requester's reason. The GUI keeps the requests, shows each as a
//! Mac notification (or DeskVM's own panel when notifications are unavailable) and in the
//! status menu, and only the owner answers, inside DeskVM. An allowed request becomes a grant on top of the VM's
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
/// Pending requests a VM files on its own (refused destinations), and in all.
const MAX_VM_PENDING: usize = 5;
const MAX_PENDING: usize = 100;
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
static WATCHING: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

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
        // Say plainly when one Allow covers many destinations.
        "egress_allow" if value.starts_with("*.") => format!("reach every name under {}", &value[2..]),
        "egress_allow" if value.contains('/') => format!("reach every address in {value}"),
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
    vault_rule(&cfg, key, value)?;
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
    admit(&mut all, r.clone())?;
    drop(all);
    log(&cfg, &r);
    announce(&r);
    Ok(r)
}

/// Add a new pending request within the limits. A guest that keeps hitting new names must not
/// bury the owner: past a few of its own, refusals are only listed (Refused destinations).
/// Old answered requests make room; nothing pending is ever dropped.
fn admit(all: &mut Vec<Request>, r: Request) -> Result<(), String> {
    let pending = |vm_only: bool| all.iter().filter(|x| x.state == "pending" && (!vm_only || x.vm == r.vm && x.requester == "vm")).count();
    if r.requester == "vm" && pending(true) >= MAX_VM_PENDING {
        return Err(format!("{} already has {MAX_VM_PENDING} refused destinations waiting for the owner.", r.vm));
    }
    if pending(false) >= MAX_PENDING {
        return Err("Too many requests are waiting for the owner. Try again after they are answered.".into());
    }
    all.push(r);
    while all.len() > KEEP {
        let Some(i) = all.iter().position(|x| x.state != "pending") else { break };
        all.remove(i);
    }
    Ok(())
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
        // Still possible? (A list may have filled since the request was made.)
        requested(&integrations::effective(&cfg), &r.key, &r.value)?;
        vault_rule(&cfg, &r.key, &r.value)?;
        let mut grants = integrations::load_grants(&cfg.dir);
        // A later grant for the same single-valued setting replaces the earlier one.
        if !matches!(r.key.as_str(), "egress_allow" | "oauth") {
            grants.retain(|g| g.key != r.key);
        }
        grants.push(Grant { key: r.key.clone(), value: r.value.clone(), when: t, request: r.id.clone() });
        integrations::save_grants(&cfg.dir, &grants)?;
    }
    r.state = if allow { "allowed" } else { "denied" }.into();
    r.decided = t;
    let r = r.clone();
    drop(all);
    log(&cfg, &r);
    // The grant is saved, so the answer stands even if a running VM cannot take it now: it
    // applies when the VM's network next starts. The reload runs off the caller's (often the
    // main) thread.
    if allow && r.key.starts_with("egress") {
        let (cfg, r) = (cfg.clone(), r.clone());
        std::thread::spawn(move || {
            if let Err(e) = integrations::apply_egress(&cfg) {
                crate::vm_log(&cfg, &format!("allowed {} {} but the running network did not take it yet: {e}", r.key, r.value));
            }
        });
    }
    if allow && r.key == "oauth" {
        crate::oauth::changed_vm(&r.vm);
    }
    if allow && r.key == "clipboard" {
        crate::clipboard_setting_changed(&r.vm);
    }
    if !allow && r.key == "egress_allow" {
        DENIED.lock().unwrap().entry(r.vm.clone()).or_default().push((r.value.clone(), r.decided));
    }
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
    if key == "clipboard" {
        crate::clipboard_setting_changed(vm);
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
    if key == "egress" && value == "limited" && cfg.network != "user" {
        return Err("Limited egress needs the VM's network in user mode.".into());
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
    if key == "clipboard" {
        crate::clipboard_setting_changed(vm);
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
    // The owner's choice for a single-valued setting is the answer: an earlier grant for it
    // would otherwise keep overriding it. Grants on lists stay, listed with their Revoke.
    if !matches!(key, "egress_allow" | "oauth") {
        let mut grants = integrations::load_grants(&cfg.dir);
        let before = grants.len();
        grants.retain(|g| g.key != key);
        if grants.len() != before {
            integrations::save_grants(&cfg.dir, &grants)?;
        }
    }
    if key.starts_with("egress") {
        integrations::apply_egress(&cfg)?;
    }
    if key == "oauth" {
        crate::oauth::changed_vm(vm);
    }
    if key == "clipboard" {
        crate::clipboard_setting_changed(vm);
    }
    Ok(())
}

/// The private vault never shares its clipboard or files and uses no OAuth account, whatever a
/// request says (personal.rs checks its manifest the same way).
fn vault_rule(cfg: &Config, key: &str, value: &str) -> Result<(), String> {
    let vault = cfg.personal.as_ref().is_some_and(|t| t.is_vault());
    if vault && (key == "oauth" || matches!(key, "clipboard" | "file_drag") && value != "off") {
        return Err("The private vault keeps its clipboard, files and accounts to itself.".into());
    }
    Ok(())
}

/// The owner's Allow on a personal app's refused destination: personal apps take their
/// settings from their setup, so the owner's answer is a grant, like an allowed request.
pub(crate) fn owner_grant(vm: &str, key: &str, value: &str) -> Result<(), String> {
    let cfg = Config::load(vm)?;
    let value = value.trim().trim_end_matches('.').to_ascii_lowercase();
    requested(&integrations::effective(&cfg), key, &value)?;
    vault_rule(&cfg, key, &value)?;
    let mut grants = integrations::load_grants(&cfg.dir);
    if grants.iter().any(|g| g.key == key && g.value == value) {
        return Ok(());
    }
    grants.push(Grant { key: key.into(), value: value.clone(), when: now(), request: "owner".into() });
    integrations::save_grants(&cfg.dir, &grants)?;
    REFUSED.lock().unwrap().entry(vm.to_string()).or_default().retain(|f| f.target != value);
    if key.starts_with("egress") {
        integrations::apply_egress(&cfg)?;
    }
    if key == "clipboard" {
        crate::clipboard_setting_changed(vm);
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
    // A new call (the VM's network helper restarted) replaces the running watcher. Numbers
    // never repeat, so an old watcher can never mistake itself for the current one.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    WATCHING.lock().unwrap().insert(vm.to_string(), generation);
    if let Ok(cfg) = Config::load(vm) {
        load_denials(&cfg);
    }
    let vm = vm.to_string();
    std::thread::spawn(move || {
        let current = || WATCHING.lock().unwrap().get(&vm) == Some(&generation);
        let mut seq = 0u64;
        let mut failures = 0;
        while failures < 30 && current() {
            let Ok(cfg) = Config::load(&vm) else { break };
            match crate::ops::net_call(&cfg, &format!("/egress.txt?after={seq}&wait=25"), None, 35) {
                // A watcher replaced while it waited publishes nothing.
                Ok(_) if !current() => break,
                Ok(text) if text.starts_with("mode=") => {
                    failures = 0;
                    let (latest, blocks) = parse_refusals(&text);
                    if latest < seq {
                        // A new deskvm-net counts from 0 again.
                        seq = 0;
                        continue;
                    }
                    seq = latest;
                    if blocks.is_empty() {
                        continue;
                    }
                    let ask = integrations::effective(&cfg).egress_ask;
                    for b in blocks {
                        let target = b.target.clone();
                        // Every refusal is listed. The guest chooses the names it looks up, so
                        // only a plain host name or a single address can become a request or an
                        // Allow button (never a wildcard or a network), and one the owner denied
                        // today is not asked again.
                        let ask = ask && requestable(&b.kind, &b.target) && !denied_recently(&vm, &target);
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
        let mut w = WATCHING.lock().unwrap();
        if w.get(&vm) == Some(&generation) {
            w.remove(&vm);
        }
    });
}

/// Destinations the owner denied in the last day, per VM, kept apart from the bounded request
/// list and read back from the request log when DeskVM starts following the VM.
static DENIED: Mutex<BTreeMap<String, Vec<(String, u64)>>> = Mutex::new(BTreeMap::new());

fn load_denials(cfg: &Config) {
    let list = std::fs::read_to_string(log_path(cfg)).map(|text| denials_in(&text, now())).unwrap_or_default();
    DENIED.lock().unwrap().insert(cfg.name.clone(), list);
}

/// Destinations denied in the last day, from a request log.
fn denials_in(log: &str, t: u64) -> Vec<(String, u64)> {
    log.lines()
        .filter_map(|l| serde_json::from_str::<Request>(l).ok())
        .filter(|r| r.key == "egress_allow" && r.state == "denied" && t.saturating_sub(r.decided) < 86_400)
        .map(|r| (r.value, r.decided))
        .collect()
}

/// The owner denied this destination for this VM in the last day.
fn denied_recently(vm: &str, target: &str) -> bool {
    let t = now();
    let mut map = DENIED.lock().unwrap();
    let list = map.entry(vm.to_string()).or_default();
    list.retain(|(_, when)| t.saturating_sub(*when) < 86_400);
    list.iter().any(|(v, _)| v == target)
}

/// Either kind of [`requestable`] target.
pub(crate) fn requestable_target(target: &str) -> bool {
    requestable("address", target) || requestable("name", target)
}

/// A refused destination that may be offered for approval: one address, or a host name of
/// letters, digits and hyphens with at least one dot.
fn requestable(kind: &str, target: &str) -> bool {
    if kind == "address" {
        return target.parse::<std::net::IpAddr>().is_ok();
    }
    target.len() <= 253
        && target.contains('.')
        && target.parse::<std::net::IpAddr>().is_err()
        && target.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && l.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_'))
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
    // Return must not approve: Allow has no key equivalent, Escape is Later.
    let allow = alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Allow"));
    allow.setKeyEquivalent(&objc2_foundation::NSString::from_str(""));
    alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Deny"));
    let later = alert.addButtonWithTitle(&objc2_foundation::NSString::from_str("Later"));
    later.setKeyEquivalent(&objc2_foundation::NSString::from_str("\u{1b}"));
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
    if cmd != "policy-status" && !crate::valid_name(rest.split(' ').next().unwrap_or("")) {
        return "error: not a VM name\n".into();
    }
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
    fn denials_come_back_from_the_log() {
        let line = |value: &str, state: &str, decided: u64| {
            serde_json::to_string(&Request { id: "x".into(), vm: "v".into(), key: "egress_allow".into(), value: value.into(), reason: "r".into(), requester: "vm".into(), created: 1, state: state.into(), decided }).unwrap()
        };
        let log = [line("a.example", "denied", 100_000), line("b.example", "allowed", 100_000), line("c.example", "denied", 1), "not json".into()].join("\n");
        assert_eq!(denials_in(&log, 150_000), vec![("a.example".to_string(), 100_000)]);
    }

    #[test]
    fn only_plain_names_and_single_addresses_are_requestable() {
        assert!(requestable("name", "api.github.com") && requestable("name", "_ldap._tcp.example.com") && requestable("address", "140.82.112.6") && requestable("address", "2606:4700::1"));
        for bad in ["*.com", "0.0.0.0/0", "com", "a..b", "-x.com", "x.com/8", "Example.com", "a b.com", "10.0.0.1"] {
            assert!(!requestable("name", bad), "{bad}");
        }
        assert!(!requestable("address", "10.0.0.0/8"));
    }

    #[test]
    fn socket_requests_cannot_claim_to_be_the_vm() {
        assert!(command("policy-request", "debian egress_allow example.com vm The VM needs it").starts_with("error: the requester"));
    }

    #[test]
    fn vm_requests_are_capped_and_pending_ones_are_never_dropped() {
        let req = |id: usize, vm: &str, who: &str, state: &str| Request { id: id.to_string(), vm: vm.into(), key: "egress_allow".into(), value: format!("h{id}.example"), reason: "r".into(), requester: who.into(), created: 1, state: state.into(), decided: 0 };
        let mut all = Vec::new();
        for i in 0..MAX_VM_PENDING {
            admit(&mut all, req(i, "a", "vm", "pending")).unwrap();
        }
        assert!(admit(&mut all, req(99, "a", "vm", "pending")).is_err());
        // Another VM and an agent still get through.
        admit(&mut all, req(100, "b", "vm", "pending")).unwrap();
        admit(&mut all, req(101, "a", "agent", "pending")).unwrap();
        // Answered requests make room; pending ones stay.
        let mut all: Vec<Request> = (0..KEEP).map(|i| req(i, "c", "agent", if i < 10 { "pending" } else { "denied" })).collect();
        admit(&mut all, req(1000, "c", "agent", "pending")).unwrap();
        assert_eq!(all.len(), KEEP);
        assert_eq!(all.iter().filter(|r| r.state == "pending").count(), 11);
        let mut all: Vec<Request> = (0..MAX_PENDING).map(|i| req(i, &format!("v{i}"), "agent", "pending")).collect();
        assert!(admit(&mut all, req(5000, "z", "agent", "pending")).is_err());
    }

    #[test]
    fn wide_destinations_read_plainly() {
        assert_eq!(describe("egress_allow", "*.com"), "reach every name under com");
        assert_eq!(describe("egress_allow", "10.0.0.0/8"), "reach every address in 10.0.0.0/8");
        assert_eq!(describe("egress_allow", "api.github.com"), "reach api.github.com");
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
