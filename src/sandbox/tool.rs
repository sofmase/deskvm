//! Owner-defined, exact commands with an isolated loopback service for approved reads.
use super::policy::Outbound;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Approval {
    Ask,
    Automatic,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Direct {
    pub resource: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Brokered {
    pub delivery: Direct,
    pub auth: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_env: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tool {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brokered: Option<Brokered>,
    pub argv: Vec<String>,
    pub approval: Approval,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<Direct>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub endpoints: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub binaries: BTreeMap<String, String>,
    /// Pinned JSON documents can point to other exact paths in the same tool.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub json_links: BTreeMap<String, BTreeMap<String, String>>,
}

impl Tool {
    pub(crate) fn deliveries(&self) -> &[Direct] {
        match &self.brokered {
            Some(b) => std::slice::from_ref(&b.delivery),
            None => &self.direct,
        }
    }
}

// One exact HTTPS service. The broker owns the upstream method and header.
// Using a separate wire field makes older builds reject, not downgrade, this rule.
pub(crate) fn broker_path(p: &str) -> bool {
    if p == "/" {
        return true;
    }
    if p.len() > 512 || p.contains("//") {
        return false;
    }
    // Scoped packages can encode the separator after the scope, never an
    // arbitrary escape, empty segment or traversal component.
    let canonical = p.replace("%2f", "/").replace("%2F", "/");
    p.split('/')
        .filter(|s| s.contains('%'))
        .all(|s| s.starts_with('@') && s.matches('%').count() == 1)
        && !canonical.contains("//")
        && path(canonical.strip_suffix('/').unwrap_or(&canonical))
}

fn validate_broker(t: &Tool, b: &Brokered, route: &Outbound) -> Result<(), String> {
    if !route.local_vault || !t.direct.is_empty() || t.connect.len() != 1 {
        return Err(
            "Brokered needs a local vault, one service hostname and no Direct bindings.".into(),
        );
    }
    match b.auth.as_str() {
        "basic" if b.username.as_deref().is_some_and(simple) => (),
        "bearer" | "api_key" if b.username.is_none() => (),
        _ => return Err("Choose Bearer, X-API-Key or Basic with a simple username.".into()),
    }
    if let Some(name) = &b.endpoint_env {
        if !direct_key(name)
            || [b.delivery.env.as_ref(), b.delivery.path_env.as_ref()].contains(&Some(name))
        {
            return Err("Use a separate variable for the local endpoint.".into());
        }
    } else if !b
        .delivery
        .template
        .as_deref()
        .is_some_and(|s| s.contains("{{endpoint}}"))
    {
        return Err("Set an endpoint variable or include {{endpoint}} in the file.".into());
    }
    if route.tools.iter().any(|other| {
        other
            .direct
            .iter()
            .any(|d| d.resource == b.delivery.resource)
    }) {
        return Err("Keep Brokered resources separate from Direct credentials.".into());
    }
    Ok(())
}

fn simple(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}
fn pin(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn path(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 512
        && s.split('/').skip(1).all(|s| {
            !matches!(s, "" | "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
        })
}

pub(super) fn direct_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    (1..=80).contains(&key.len())
        && key.as_bytes()[0].is_ascii_alphabetic()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            upper.as_str(),
            "PATH"
                | "HOME"
                | "LANG"
                | "SHELL"
                | "ENV"
                | "BASH_ENV"
                | "NODE_OPTIONS"
                | "NODE_EXTRA_CA_CERTS"
                | "SSL_CERT_FILE"
                | "CURL_CA_BUNDLE"
                | "TMPDIR"
                | "IFS"
                | "PS4"
                | "BASHOPTS"
                | "SHELLOPTS"
        )
        && !upper.ends_with("PROXY")
        && !["PYTHON", "LD_", "DESKVM_", "DYLD_"]
            .iter()
            .any(|p| upper.starts_with(p))
}

fn validate_direct(t: &Tool, route: &Outbound) -> Result<(), String> {
    if !t.endpoints.is_empty()
        || !t.routes.is_empty()
        || !t.json_links.is_empty()
        || t.direct.len() > 8
        || t.connect.len() > 16
    {
        return Err("Keep Direct separate from mediated reads. Use up to 8 credentials and 16 destination hosts.".into());
    }
    let mut hosts = BTreeSet::new();
    for host in &t.connect {
        if !super::policy::valid_host(host) || !hosts.insert(host) || !route.hosts.contains(host) {
            return Err(
                "Direct needs each named CONNECT destination in the reviewed host list.".into(),
            );
        }
    }
    let mut names = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for binding in t.deliveries() {
        route.resolve_resource(&binding.resource)?;
        if !sources.insert(&binding.resource)
            || binding.env.is_some() == binding.file.is_some()
            || (binding.env.is_some() && (binding.path_env.is_some() || binding.template.is_some()))
        {
            return Err(
                "Give each Direct source exactly one environment variable or temporary file."
                    .into(),
            );
        }
        for name in binding.env.iter().chain(&binding.path_env) {
            if !direct_key(name) || !names.insert(name) {
                return Err("Choose distinct, safe credential environment variable names.".into());
            }
        }
        if let Some(file) = &binding.file {
            if !simple(file.strip_prefix('.').unwrap_or(file)) || !files.insert(file) {
                return Err(
                    "Choose a distinct filename such as .npmrc inside the temporary home.".into(),
                );
            }
        }
        if let Some(text) = &binding.template
            && (text.matches("{{secret}}").count() != 1
                || text.len() > 4096
                || text.chars().any(|c| c.is_control() && c != '\n'))
        {
            return Err("Use one {{secret}} marker in the temporary file template.".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_pin(name: &str, sha: &str) -> Result<(), String> {
    if !simple(name) || !pin(sha) {
        return Err("Use a simple tool name and a lowercase SHA-256 digest.".into());
    }
    Ok(())
}

pub(super) fn validate(route: &Outbound) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut files = BTreeMap::new();
    if route.tools.len() > 12
        || serde_json::to_vec(&route.tools)
            .map_err(|e| e.to_string())?
            .len()
            > 16384
    {
        return Err("Use at most 12 tool rules and 16 KiB of configuration.".into());
    }
    for t in &route.tools {
        if t.argv.is_empty()
            || !simple(&t.argv[0])
            || t.argv.len() > 32
            || !seen.insert(&t.argv)
            || t.argv
                .iter()
                .any(|a| a.is_empty() || a.len() > 256 || !a.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err("Specify a unique exact argument list starting with a tool name.".into());
        }
        if let Some(b) = &t.brokered {
            validate_broker(t, b, route)?;
        }
        if !t.deliveries().is_empty() {
            validate_direct(t, route)?;
        } else if !t.connect.is_empty() {
            return Err("CONNECT destinations require an explicit Direct rule.".into());
        }
        if (t.routes.is_empty() && t.deliveries().is_empty())
            || t.routes.len() > 32
            || t.routes
                .iter()
                .any(|(p, r)| !path(p) || route.resolve_resource(r).is_err())
        {
            return Err("Map each exact tool path to an approved resource in this profile.".into());
        }
        if (t.endpoints.is_empty() && t.deliveries().is_empty())
            || t.endpoints.len() > 8
            || t.endpoints.iter().any(|(key, v)| {
                !(1..=80).contains(&key.len())
                    || !key.as_bytes()[0].is_ascii_alphabetic()
                    || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || matches!(
                        key.as_str(),
                        "PATH" | "HOME" | "LANG" | "SHELL" | "ENV" | "BASH_ENV" | "NODE_OPTIONS"
                    )
                    || ["LD_", "DESKVM_", "PYTHON"]
                        .iter()
                        .any(|prefix| key.starts_with(prefix))
                    || !(v == "/" || t.routes.contains_key(v))
            })
        {
            return Err(
                "Choose URL environment variables mapped to / or an exact tool path.".into(),
            );
        }
        for (document, links) in &t.json_links {
            if !t.routes.contains_key(document)
                || links.is_empty()
                || links.iter().any(|(url, destination)| {
                    !url.starts_with("https://")
                        || url.len() > 1024
                        || !url
                            .bytes()
                            .all(|b| b.is_ascii_graphic() && !b"?#@\\".contains(&b))
                        || !t.routes.contains_key(destination)
                })
            {
                return Err(
                    "Map exact HTTPS links in a configured JSON response to reviewed tool paths."
                        .into(),
                );
            }
        }
        for (name, sha) in &t.binaries {
            if files.insert(name, sha).is_some_and(|other| other != sha) {
                return Err(
                    "Use one verified digest per executable name across this profile.".into(),
                );
            }
            validate_pin(name, sha)?;
            if files.len() > 12 || t.binaries.len() > 12 {
                return Err("Use simple executable names and up to 12 pinned guest files.".into());
            }
        }
    }
    Ok(())
}

fn cache() -> PathBuf {
    super::vms_root().join(".cache/workspace-tools-v1")
}
const MAX: u64 = 192 * 1024 * 1024;
fn checked(path: &Path, sha: &str) -> Result<Vec<u8>, String> {
    if !pin(sha) {
        return Err("Expected a lowercase SHA-256.".into());
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| format!("Import the guest tool matching {sha} first."))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || !(1..=MAX).contains(&meta.len()) {
        return Err("Choose a regular guest executable up to 192 MiB.".into());
    }
    let mut bytes = Vec::new();
    f.take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 != meta.len() || super::sessions::digest(&bytes) != sha {
        return Err("Guest tool changed or does not match the reviewed SHA-256.".into());
    }
    Ok(bytes)
}

pub(crate) fn import_reviewed(
    path: &Path,
    pins: BTreeSet<&String>,
) -> Result<serde_json::Value, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || !(1..=MAX).contains(&meta.len()) {
        return Err("Choose a regular guest executable up to 192 MiB.".into());
    }
    let digest = crate::template_disk::sha256(&mut file)?;
    if !pins.contains(&digest) {
        return Err("No matching SHA-256 in the reviewed tool rules.".into());
    }
    import(path, &digest)
}

pub(crate) fn import(path: &Path, sha: &str) -> Result<serde_json::Value, String> {
    let bytes = checked(path, sha)?;
    let dir = cache();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let scratch = dir.join(format!(
        ".import-{}",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&scratch)
        .map_err(|e| e.to_string())?;
    let result = f
        .write_all(&bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&scratch, dir.join(sha)));
    if let Err(e) = result {
        let _ = fs::remove_file(&scratch);
        return Err(e.to_string());
    }
    Ok(serde_json::json!({"sha256":sha,"bytes":bytes.len()}))
}

// The VM receives only opaque files. Nothing is unpacked or run on the Mac.
// Numbered ISO entries and validated filenames never interpolate arbitrary argv.
pub(super) fn seed(seed: &Path, route: &Outbound) -> Result<String, String> {
    let mut total = 0;
    let mut commands = String::from("  - [install, -d, -m, '0755', /opt/deskvm/bin]\n");
    let files: BTreeMap<_, _> = route.tools.iter().flat_map(|t| &t.binaries).collect();
    for (j, (name, sha)) in files.into_iter().enumerate() {
        let data = checked(&cache().join(sha), sha)?;
        total += data.len();
        if total > 384 * 1024 * 1024 {
            return Err("Tool files exceed the 384 MiB workspace limit.".into());
        }
        let file = format!("tool{j}");
        File::create_new(seed.join(&file))
            .and_then(|mut f| f.write_all(&data))
            .map_err(|e| e.to_string())?;
        let dst = format!("/opt/deskvm/bin/{name}");
        commands.push_str(&format!(
            "  - [install, -m, '0555', /run/deskvm-source/{file}, {dst}]\n"
        ));
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::WorkspacePolicy;
    use serde_json::json;

    #[test]
    fn brokered_paths_and_policy_are_narrow() {
        for p in ["/", "/@team%2fwidget", "/artifacts/1.2/a.tgz", "/api/v1/"] {
            assert!(broker_path(p));
        }
        for p in [
            "//", "/a/../b", "/a/%2f", "/@a%2F..", "/a?#", "/@a%252f", "/a//b", "/a%00",
        ] {
            assert!(!broker_path(p));
        }
        let mut p = WorkspacePolicy::default();
        p.development_resources(super::super::policy::LOCAL_VAULT, "demo=test", "")
            .unwrap();
        let mut r = p.outbound.unwrap();
        r.hosts.push("example.org".into());
        let good = json!({"argv":["read"],"connect":["example.org"],"approval":"ask",
            "brokered":{"auth":"bearer","endpoint_env":"SERVICE","delivery":{"resource":"demo","env":"TOKEN"}}});
        r.tools = vec![serde_json::from_value(good.clone()).unwrap()];
        validate(&r).unwrap();
        for change in [
            json!({"connect":[]}),
            json!({"connect":["example.com"]}),
            json!({"direct":[{"env":"KEY","resource":"demo"}]}),
            json!({"routes":{"/":"demo"}}),
            json!({"brokered":{"auth":"unsupported","endpoint_env":"SERVICE","delivery":{"resource":"demo","env":"TOKEN"}}}),
            json!({"brokered":{"auth":"bearer","endpoint_env":"TOKEN","delivery":{"resource":"demo","env":"TOKEN"}}}),
        ] {
            let mut v = good.clone();
            v.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            r.tools = vec![serde_json::from_value(v).unwrap()];
            assert!(validate(&r).is_err());
        }
        r.tools = vec![
            serde_json::from_value(good).unwrap(),
            serde_json::from_value(json!(
            {"argv":["other"],"approval":"ask","direct":[{"env":"KEY","resource":"demo"}]}))
            .unwrap(),
        ];
        assert!(validate(&r).is_err());
    }

    #[test]
    fn guest_tool_pin_uses_the_same_contract_for_dialog_and_template() {
        let digest = "a".repeat(64);
        assert!(validate_pin("runner-1.0", &digest).is_ok());
        for name in ["", "bin/runner", ".hidden", "a b", "a=b"] {
            assert!(validate_pin(name, &digest).is_err());
        }
        for invalid in ["A".repeat(64), "g".repeat(64), "1".repeat(63)] {
            assert!(validate_pin("runner", &invalid).is_err());
        }
    }

    #[test]
    fn direct_requires_reviewed_sources_and_isolated_targets() {
        let mut p = WorkspacePolicy::default();
        p.development_resources("gateway.example.org", "asset=sample", "8080")
            .unwrap();
        let mut r = p.outbound.unwrap();
        let base = json!({"argv":["tool","action"],"direct":[{"resource":"asset","env":"TEST_TOKEN"}],"approval":"ask"});
        r.tools = vec![serde_json::from_value(base.clone()).unwrap()];
        assert!(validate(&r).is_ok());
        for change in [
            json!({"direct":[{"resource":"other","env":"TEST_TOKEN"}]}),
            json!({"direct":[{"resource":"asset","env":"PATH"}]}),
            json!({"direct":[{"resource":"asset","file":"../file"}]}),
            json!({"direct":[{"resource":"asset","file":".npmrc","env":"TEST_TOKEN"}]}),
            json!({"direct":[{"resource":"asset","file":".npmrc","template":"missing marker"}]}),
            json!({"direct":[{"resource":"asset","file":"x","path_env":"HOME"}]}),
            json!({"connect":["other.example.org"]}),
            json!({"routes":{"/file":"asset"}}),
        ] {
            let mut rule = base.clone();
            rule.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            r.tools = vec![serde_json::from_value(rule).unwrap()];
            assert!(validate(&r).is_err(), "accepted {change}");
        }
    }

    #[test]
    fn validate_exact_tool_grants_and_deny_misconfigured_access() {
        let mut p = WorkspacePolicy::default();
        p.development_resources("gateway.example.org", "asset=sample", "8080")
            .unwrap();
        let mut r = p.outbound.unwrap();
        let ok = json!({"argv":["tool","action"],"endpoints":{"BASE_URL":"/"},"routes":{"/file":"asset"},"approval":"ask"});
        r.tools.push(serde_json::from_value(ok.clone()).unwrap());
        assert!(validate(&r).is_ok());
        r.tools.push(r.tools[0].clone());
        assert!(validate(&r).is_err());
        for change in [
            json!({"argv":["/bin/sh"]}),
            json!({"argv":[]}),
            json!({"endpoints":{"PATH":"/"}}),
            json!({"endpoints":{"ENV":"https://example.com"}}),
            json!({"routes":{"/dir/../file":"asset"}}),
            json!({"routes":{"/file?q":"asset"}}),
            json!({"routes":{"/unknown":"other"}}),
            json!({"approval":"always"}),
            json!({"binaries":{"../app":"bad"}}),
            json!({"token":"unacceptable"}),
            json!({"json_links":{"/file":{"https://example.org/f":"/missing"}}}),
        ] {
            let mut v = ok.clone();
            v.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            if let Ok(t) = serde_json::from_value::<Tool>(v.clone()) {
                r.tools = vec![t];
                assert!(validate(&r).is_err(), "accepted {v}");
            }
        }
        let mut missing = ok;
        missing.as_object_mut().unwrap().remove("approval");
        assert!(serde_json::from_value::<Tool>(missing).is_err());
    }
}
