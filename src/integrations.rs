//! What a VM may share with the Mac, one setting model for every interface
//! (docs/INTEGRATION-POLICY.md). The baseline comes from `vm.conf` for a general VM and
//! from the pinned workspace manifest for a personal instance. Owner-approved requests are
//! grants on top of the baseline (`<vm>/policy-grants`), listed and revocable in the Library.
//! Narrowing is always allowed; widening needs the owner.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Which way something may cross between the Mac and the VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Flow {
    Both,
    ToVm,
    FromVm,
    Off,
}

impl Flow {
    pub(crate) fn parse(s: &str) -> Option<Flow> {
        Some(match s {
            "both" | "on" => Flow::Both,
            "to-vm" => Flow::ToVm,
            "from-vm" => Flow::FromVm,
            "off" => Flow::Off,
            _ => return None,
        })
    }
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Flow::Both => "both",
            Flow::ToVm => "to-vm",
            Flow::FromVm => "from-vm",
            Flow::Off => "off",
        }
    }
    pub(crate) fn to_vm(self) -> bool {
        matches!(self, Flow::Both | Flow::ToVm)
    }
    pub(crate) fn from_vm(self) -> bool {
        matches!(self, Flow::Both | Flow::FromVm)
    }
    /// Every direction `self` allows is allowed by `other`.
    fn within(self, other: Flow) -> bool {
        (!self.to_vm() || other.to_vm()) && (!self.from_vm() || other.from_vm())
    }
    pub(crate) fn title(self) -> &'static str {
        match self {
            Flow::Both => "Both ways",
            Flow::ToVm => "Mac to VM only",
            Flow::FromVm => "VM to Mac only",
            Flow::Off => "Off",
        }
    }
}

/// The settings, in the order the Library and `deskvm policy` show them.
pub(crate) const KEYS: [&str; 8] = ["clipboard", "file_drag", "keyboard_language", "ssh", "egress", "egress_allow", "egress_ask", "oauth"];

/// The most entries `egress_allow` and `oauth` hold.
const MAX_LIST: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Integrations {
    pub(crate) clipboard: Flow,
    pub(crate) file_drag: Flow,
    pub(crate) keyboard_language: bool,
    pub(crate) ssh: bool,
    pub(crate) egress_limited: bool,
    pub(crate) egress_allow: BTreeSet<String>,
    pub(crate) egress_ask: bool,
    pub(crate) oauth: BTreeSet<String>,
}

/// The optional `integrations` object of a workspace manifest's app template. Absent fields
/// keep the personal defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) clipboard: Option<Flow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) file_drag: Option<Flow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) keyboard_language: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ssh: Option<bool>,
    /// "open" or "limited".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) egress: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) egress_allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) egress_ask: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) oauth: Vec<String>,
}

impl Spec {
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.apply(Integrations::defaults(true)).map(|_| ())
    }
    /// The settings this spec gives on top of `base`.
    pub(crate) fn apply(&self, mut base: Integrations) -> Result<Integrations, String> {
        if let Some(f) = self.clipboard {
            base.clipboard = f;
        }
        if let Some(f) = self.file_drag {
            base.file_drag = f;
        }
        if let Some(b) = self.keyboard_language {
            base.keyboard_language = b;
        }
        if let Some(b) = self.ssh {
            base.ssh = b;
        }
        if let Some(e) = &self.egress {
            base.set("egress", e)?;
        }
        if let Some(b) = self.egress_ask {
            base.egress_ask = b;
        }
        for a in &self.egress_allow {
            base.add("egress_allow", a)?;
        }
        for o in &self.oauth {
            base.add("oauth", o)?;
        }
        Ok(base)
    }
}

/// A name (`github.com`), a wildcard below a name (`*.github.com`), an address or a network.
/// The same rules as deskvm-net's policy file (net/egress.go).
pub(crate) fn valid_destination(entry: &str) -> bool {
    if entry.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    if let Some((addr, bits)) = entry.split_once('/') {
        // deskvm-net (Go netip) takes plain decimal bits only: no sign, no leading zero.
        if bits.is_empty() || !bits.bytes().all(|b| b.is_ascii_digit()) || bits.len() > 1 && bits.starts_with('0') {
            return false;
        }
        return match (addr.parse::<std::net::IpAddr>(), bits.parse::<u8>()) {
            (Ok(std::net::IpAddr::V4(_)), Ok(b)) => b <= 32,
            (Ok(std::net::IpAddr::V6(_)), Ok(b)) => b <= 128,
            _ => false,
        };
    }
    let name = entry.strip_prefix("*.").unwrap_or(entry);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|l| (1..=63).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
}

pub(crate) fn valid_provider(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn on_off(s: &str) -> Result<bool, String> {
    match s {
        "on" | "1" | "true" => Ok(true),
        "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{s:?} is not on or off")),
    }
}

impl Integrations {
    /// A general VM shares everything it shared before these settings existed. A personal
    /// app keeps its clipboard and files to itself.
    pub(crate) fn defaults(personal: bool) -> Integrations {
        let share = if personal { Flow::Off } else { Flow::Both };
        Integrations {
            clipboard: share,
            file_drag: share,
            keyboard_language: true,
            ssh: true,
            egress_limited: false,
            egress_allow: BTreeSet::new(),
            egress_ask: true,
            oauth: BTreeSet::new(),
        }
    }

    /// Read the settings from `vm.conf` keys; a missing key keeps the default.
    pub(crate) fn from_conf(get: impl Fn(&str) -> Option<String>, personal: bool) -> Result<Integrations, String> {
        let mut s = Integrations::defaults(personal);
        for key in KEYS {
            if let Some(v) = get(key) {
                match key {
                    "egress_allow" | "oauth" => {
                        for item in v.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                            s.add(key, item)?;
                        }
                    }
                    _ => s.set(key, &v)?,
                }
            }
        }
        Ok(s)
    }

    /// The `vm.conf` lines.
    pub(crate) fn conf(&self) -> String {
        KEYS.iter().map(|k| format!("{k}={}\n", self.get(k))).collect()
    }

    pub(crate) fn get(&self, key: &str) -> String {
        let flag = |b: bool| if b { "on" } else { "off" }.to_string();
        match key {
            "clipboard" => self.clipboard.as_str().into(),
            "file_drag" => self.file_drag.as_str().into(),
            "keyboard_language" => flag(self.keyboard_language),
            "ssh" => flag(self.ssh),
            "egress" => if self.egress_limited { "limited" } else { "open" }.into(),
            "egress_allow" => self.egress_allow.iter().cloned().collect::<Vec<_>>().join(","),
            "egress_ask" => flag(self.egress_ask),
            "oauth" => self.oauth.iter().cloned().collect::<Vec<_>>().join(","),
            _ => String::new(),
        }
    }

    /// Set one setting. For `egress_allow` and `oauth` the value is the whole list.
    pub(crate) fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let flow = || Flow::parse(value).ok_or_else(|| format!("{key} is both, to-vm, from-vm or off, not {value:?}"));
        match key {
            "clipboard" => self.clipboard = flow()?,
            "file_drag" => self.file_drag = flow()?,
            "keyboard_language" => self.keyboard_language = on_off(value)?,
            "ssh" => self.ssh = on_off(value)?,
            "egress_ask" => self.egress_ask = on_off(value)?,
            "egress" => {
                self.egress_limited = match value {
                    "open" => false,
                    "limited" => true,
                    _ => return Err(format!("egress is open or limited, not {value:?}")),
                }
            }
            "egress_allow" | "oauth" => {
                let mut list = BTreeSet::new();
                std::mem::swap(if key == "oauth" { &mut self.oauth } else { &mut self.egress_allow }, &mut list);
                for item in value.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                    if let Err(e) = self.add(key, item) {
                        std::mem::swap(if key == "oauth" { &mut self.oauth } else { &mut self.egress_allow }, &mut list);
                        return Err(e);
                    }
                }
            }
            _ => return Err(format!("no setting named {key:?}; the settings are {}", KEYS.join(", "))),
        }
        Ok(())
    }

    /// Add one entry to `egress_allow` or `oauth`.
    pub(crate) fn add(&mut self, key: &str, item: &str) -> Result<(), String> {
        let item = item.trim().to_ascii_lowercase();
        let item = item.trim_end_matches('.').to_string();
        let (list, ok) = match key {
            "egress_allow" => (&mut self.egress_allow, valid_destination(&item)),
            "oauth" => (&mut self.oauth, valid_provider(&item)),
            _ => return Err(format!("{key} is not a list")),
        };
        if !ok {
            return Err(format!("{item:?} is not a valid {key} entry"));
        }
        if list.len() >= MAX_LIST && !list.contains(&item) {
            return Err(format!("{key} holds at most {MAX_LIST} entries"));
        }
        list.insert(item);
        Ok(())
    }

    /// Would changing `key` to `value` give the VM more than it has? Lists compare as sets;
    /// a request's single list entry is an addition.
    pub(crate) fn widens(&self, key: &str, value: &str) -> Result<bool, String> {
        let mut next = self.clone();
        next.set(key, value)?;
        Ok(!next.within(self) || key == "egress_ask" && next.egress_ask != self.egress_ask)
    }

    /// Everything `self` allows is allowed by `other`.
    pub(crate) fn within(&self, other: &Integrations) -> bool {
        let list_within = |a: &BTreeSet<String>, b: &BTreeSet<String>| a.is_subset(b);
        self.clipboard.within(other.clipboard)
            && self.file_drag.within(other.file_drag)
            && (!self.keyboard_language || other.keyboard_language)
            && (!self.ssh || other.ssh)
            && (self.egress_limited || !other.egress_limited)
            // Always compared: an open VM's list matters as soon as it is limited, so adding to
            // it while open and then limiting would widen in two "narrowing" steps.
            && list_within(&self.egress_allow, &other.egress_allow)
            && list_within(&self.oauth, &other.oauth)
    }

    /// deskvm-net's policy file (net/egress.go).
    pub(crate) fn egress_file(&self) -> String {
        let mut out = String::from("# Written by DeskVM from the VM's settings. Edit them in DeskVM, not here.\n");
        out.push_str(if self.egress_limited { "mode limited\n" } else { "mode open\n" });
        for a in &self.egress_allow {
            out.push_str(&format!("allow {a}\n"));
        }
        out
    }
}

/// An owner-approved change on top of the baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    pub(crate) key: String,
    pub(crate) value: String,
    pub(crate) when: u64,
    pub(crate) request: String,
}

impl Grant {
    fn line(&self) -> String {
        format!("{}\t{}\t{}\t{}\n", self.key, self.value, self.when, self.request)
    }
    fn parse(line: &str) -> Option<Grant> {
        let mut f = line.split('\t');
        let g = Grant { key: f.next()?.into(), value: f.next()?.into(), when: f.next()?.parse().ok()?, request: f.next().unwrap_or("").into() };
        KEYS.contains(&g.key.as_str()).then_some(g)
    }
    /// Apply to `s`: a list entry is added, any other setting replaced.
    pub(crate) fn apply(&self, s: &mut Integrations) -> Result<(), String> {
        match self.key.as_str() {
            "egress_allow" | "oauth" => s.add(&self.key, &self.value),
            k => s.set(k, &self.value),
        }
    }
}

pub(crate) fn grants_file(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("policy-grants")
}

pub(crate) fn load_grants(dir: &std::path::Path) -> Vec<Grant> {
    std::fs::read_to_string(grants_file(dir)).unwrap_or_default().lines().filter_map(Grant::parse).collect()
}

pub(crate) fn save_grants(dir: &std::path::Path, grants: &[Grant]) -> Result<(), String> {
    let path = grants_file(dir);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, grants.iter().map(Grant::line).collect::<String>()).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}

/// The baseline with every grant applied. A grant that no longer applies is skipped.
pub(crate) fn with_grants(mut base: Integrations, grants: &[Grant]) -> Integrations {
    for g in grants {
        let _ = g.apply(&mut base);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf(pairs: &[(&str, &str)], personal: bool) -> Result<Integrations, String> {
        let map: std::collections::HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Integrations::from_conf(|k| map.get(k).cloned(), personal)
    }

    /// The same table is in net/egress_test.go (TestEgressEntriesMatchDeskVM): an entry
    /// deskvm-net rejects would make every later reload fail.
    #[test]
    fn destinations_match_deskvm_net() {
        for (entry, ok) in [
            ("10.0.0.0/8", true), ("10.0.0.0/08", false), ("10.0.0.0/+8", false), ("10.0.0.0/024", false),
            ("10.0.0.0/33", false), ("::1/128", true), ("2001:db8::/32", true), ("192.0.2.7", true),
            ("*.example.com", true), ("api.example.com", true), ("_srv._tcp.example.com", true),
        ] {
            assert_eq!(valid_destination(entry), ok, "{entry}");
        }
    }

    #[test]
    fn defaults_keep_todays_behaviour() {
        let general = conf(&[], false).unwrap();
        assert_eq!(general.clipboard, Flow::Both);
        assert!(general.ssh && general.keyboard_language && !general.egress_limited && general.egress_ask);
        let personal = conf(&[], true).unwrap();
        assert_eq!((personal.clipboard, personal.file_drag), (Flow::Off, Flow::Off));
        // The vm.conf text reads back the same.
        let mut s = general.clone();
        s.set("egress", "limited").unwrap();
        s.add("egress_allow", "GitHub.com.").unwrap();
        s.add("egress_allow", "*.npmjs.org").unwrap();
        s.add("oauth", "github").unwrap();
        let text = s.conf();
        let back = conf(&text.lines().map(|l| l.split_once('=').unwrap()).collect::<Vec<_>>(), false).unwrap();
        assert_eq!(back, s);
        assert!(s.egress_file().contains("mode limited\nallow *.npmjs.org\nallow github.com\n"));
    }

    #[test]
    fn rejects_bad_values() {
        for (k, v) in [("clipboard", "sometimes"), ("ssh", "maybe"), ("egress", "closed"), ("egress_allow", "exa mple.com"), ("egress_allow", "a..b"), ("egress_allow", "10.0.0.0/33"), ("oauth", "Git Hub")] {
            assert!(conf(&[(k, v)], false).is_err(), "{k}={v} accepted");
        }
        let mut s = Integrations::defaults(false);
        assert!(s.set("nope", "on").is_err(), "an unknown setting was accepted");
        s.set("egress_allow", "a.com,b.com").unwrap();
        assert!(s.set("egress_allow", "c.com,bad name").is_err());
        assert_eq!(s.get("egress_allow"), "a.com,b.com", "a failed set kept the old list");
        assert!(valid_destination("2001:db8::/32") && valid_destination("192.0.2.1") && valid_destination("host.deskvm.internal"));
        assert!(!valid_destination("*.") && !valid_destination("") && !valid_destination("http://x.com"));
    }

    #[test]
    fn widening_is_detected() {
        let mut s = Integrations::defaults(false);
        s.set("clipboard", "to-vm").unwrap();
        s.set("egress", "limited").unwrap();
        s.set("egress_allow", "github.com").unwrap();
        s.set("ssh", "off").unwrap();
        let widens = |k: &str, v: &str| s.widens(k, v).unwrap();
        assert!(widens("clipboard", "both") && widens("clipboard", "from-vm"));
        assert!(!widens("clipboard", "off") && !widens("clipboard", "to-vm"));
        assert!(widens("ssh", "on") && !widens("ssh", "off"));
        assert!(widens("egress", "open") && !widens("egress", "limited"));
        assert!(widens("egress_allow", "github.com,api.example.com") && !widens("egress_allow", ""));
        assert!(widens("oauth", "github") && !widens("oauth", ""));
        assert!(widens("egress_ask", "off"), "hiding refusals is the owner's call");
        // An open VM's allow list counts too: it applies the moment the VM is limited.
        let open = Integrations::defaults(false);
        assert!(open.widens("egress_allow", "anything.example").unwrap());
        assert!(!open.widens("egress", "limited").unwrap());
    }

    #[test]
    fn grants_apply_on_top_and_survive_a_round_trip() {
        let dir = std::env::temp_dir().join(format!("deskvm-grants-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let g = vec![
            Grant { key: "egress_allow".into(), value: "api.example.com".into(), when: 1, request: "r1".into() },
            Grant { key: "clipboard".into(), value: "both".into(), when: 2, request: "r2".into() },
        ];
        save_grants(&dir, &g).unwrap();
        assert_eq!(load_grants(&dir), g);
        let mut base = Integrations::defaults(true);
        base.set("egress", "limited").unwrap();
        let eff = with_grants(base.clone(), &load_grants(&dir));
        assert!(eff.egress_allow.contains("api.example.com") && eff.clipboard == Flow::Both && eff.egress_limited);
        assert!(base.within(&eff) && !eff.within(&base));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manifest_spec_is_strict() {
        let spec: Spec = serde_json::from_str(r#"{"clipboard":"to-vm","egress":"limited","egress_allow":["github.com"],"oauth":["github"]}"#).unwrap();
        let s = spec.apply(Integrations::defaults(true)).unwrap();
        assert_eq!(s.clipboard, Flow::ToVm);
        assert!(s.egress_limited && s.oauth.contains("github"));
        assert!(serde_json::from_str::<Spec>(r#"{"clipboard":"to-vm","password":"x"}"#).is_err());
        assert!(serde_json::from_str::<Spec>(r#"{"egress":"wide"}"#).unwrap().validate().is_err());
    }
}

/// The VM's settings now: the baseline and every owner-approved grant.
pub(crate) fn effective(cfg: &crate::Config) -> Integrations {
    let mut s = with_grants(cfg.integrations.clone(), &load_grants(&cfg.dir));
    // The private vault shares neither clipboard nor files and uses no account, whatever a
    // grant or a hand-edited file says.
    if cfg.personal.as_ref().is_some_and(|t| t.is_vault()) {
        s.clipboard = Flow::Off;
        s.file_drag = Flow::Off;
        s.oauth.clear();
    }
    s
}

/// The settings of the VM named `vm`; nothing is shared with a VM whose settings cannot be read.
pub(crate) fn for_vm(vm: &str) -> Option<Integrations> {
    crate::Config::load(vm).ok().map(|c| effective(&c))
}

pub(crate) fn clipboard_to_vm(vm: &str) -> bool {
    for_vm(vm).is_some_and(|s| s.clipboard.to_vm())
}

pub(crate) fn clipboard_from_vm(vm: &str) -> bool {
    for_vm(vm).is_some_and(|s| s.clipboard.from_vm())
}

pub(crate) fn egress_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("egress")
}

/// Write deskvm-net's policy file from the VM's settings now.
pub(crate) fn write_egress(cfg: &crate::Config) -> Result<(), String> {
    let path = egress_path(&cfg.dir);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, effective(cfg).egress_file()).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Write the policy file and have the VM's running deskvm-net reread it. A VM that is not
/// running reads it when it starts. One writer at a time, each from the settings as saved
/// now, so a reload queued earlier cannot put back an older policy.
pub(crate) fn apply_egress(cfg: &crate::Config) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = &crate::Config::load(&cfg.name)?;
    write_egress(cfg)?;
    match crate::ops::net_call(cfg, "/egress/reload", Some(""), 5) {
        Ok(out) if out.trim() == "ok" => Ok(()),
        Ok(out) => Err(format!("deskvm-net refused the policy: {}", out.trim())),
        Err(e) if e == "no deskvm-net" => Ok(()),
        Err(e) => Err(e),
    }
}
