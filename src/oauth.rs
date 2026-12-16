//! OAuth accounts (docs/INTEGRATION-POLICY.md, "OAuth accounts"). The owner connects an account
//! once on the Mac; its tokens live in the macOS Keychain and never enter a VM. A VM whose
//! `oauth` setting lists the provider gets a placeholder (for example `GITHUB_TOKEN=
//! deskvm-oauth-github-…`) and trusts that VM's own proxy CA. deskvm-net swaps the placeholder
//! for the current token in requests to the provider's API hosts (net/oauth.go); DeskVM keeps
//! deskvm-net's copy current and the guest's placeholders in line from the SSH monitor.

mod flow;
mod keychain;

pub(crate) use flow::redirect_uri;

use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Refresh this long before a token expires.
const REFRESH_WINDOW: u64 = 300;
/// After a failed refresh, wait this long before trying again.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// How often a VM's deskvm-net is asked whether it still has what was pushed.
const RECHECK: Duration = Duration::from_secs(20);

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A provider as DeskVM uses it: a preset or the owner's own, with the owner's client ID.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Provider {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) authorize_url: String,
    pub(crate) token_url: String,
    pub(crate) device_url: String,
    pub(crate) api_hosts: Vec<String>,
    pub(crate) client_id: String,
    pub(crate) scopes: String,
    pub(crate) env: Vec<String>,
    /// The authorization URL's scope parameter (Slack asks for user scopes as `user_scope`).
    pub(crate) scope_param: &'static str,
    pub(crate) extra_auth: Vec<(String, String)>,
    /// git over HTTPS: the host and the user name that goes with a token.
    pub(crate) git: Option<(String, String)>,
    pub(crate) preset: bool,
}

fn preset_list() -> Vec<Provider> {
    let p = |id: &str, title: &str, auth: &str, token: &str, device: &str, hosts: &[&str], scopes: &str, env: &[&str]| Provider {
        id: id.into(),
        title: title.into(),
        authorize_url: auth.into(),
        token_url: token.into(),
        device_url: device.into(),
        api_hosts: hosts.iter().map(|s| s.to_string()).collect(),
        client_id: String::new(),
        scopes: scopes.into(),
        env: env.iter().map(|s| s.to_string()).collect(),
        scope_param: "scope",
        extra_auth: Vec::new(),
        git: None,
        preset: true,
    };
    let mut github = p(
        "github",
        "GitHub",
        "https://github.com/login/oauth/authorize",
        "https://github.com/login/oauth/access_token",
        "https://github.com/login/device/code",
        &["api.github.com", "github.com", "uploads.github.com"],
        "repo read:org",
        &["GITHUB_TOKEN", "GH_TOKEN"],
    );
    github.git = Some(("github.com".into(), "x-access-token".into()));
    let mut gitlab = p(
        "gitlab",
        "GitLab",
        "https://gitlab.com/oauth/authorize",
        "https://gitlab.com/oauth/token",
        "https://gitlab.com/oauth/authorize_device",
        &["gitlab.com"],
        "api",
        &["GITLAB_TOKEN"],
    );
    gitlab.git = Some(("gitlab.com".into(), "oauth2".into()));
    let mut google = p(
        "google",
        "Google",
        "https://accounts.google.com/o/oauth2/v2/auth",
        "https://oauth2.googleapis.com/token",
        "https://oauth2.googleapis.com/device/code",
        &["*.googleapis.com"],
        "openid email",
        &["GOOGLE_OAUTH_ACCESS_TOKEN", "CLOUDSDK_AUTH_ACCESS_TOKEN"],
    );
    google.extra_auth = vec![("access_type".into(), "offline".into()), ("prompt".into(), "consent".into())];
    let mut atlassian = p(
        "atlassian",
        "Atlassian",
        "https://auth.atlassian.com/authorize",
        "https://auth.atlassian.com/oauth/token",
        "",
        &["api.atlassian.com"],
        "read:jira-work read:jira-user offline_access",
        &["ATLASSIAN_TOKEN"],
    );
    atlassian.extra_auth = vec![("audience".into(), "api.atlassian.com".into()), ("prompt".into(), "consent".into())];
    let mut slack = p(
        "slack",
        "Slack",
        "https://slack.com/oauth/v2/authorize",
        "https://slack.com/api/oauth.v2.access",
        "",
        &["slack.com"],
        "channels:read chat:write",
        &["SLACK_TOKEN"],
    );
    slack.scope_param = "user_scope";
    vec![github, gitlab, google, atlassian, slack]
}

pub(crate) fn preset(id: &str) -> Option<Provider> {
    preset_list().into_iter().find(|p| p.id == id)
}

/// What the owner set for a provider (`<vms root>/.oauth/providers.json`). Nothing secret: the
/// client secret and the tokens are in the Keychain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ProviderConf {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) authorize_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) token_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) device_url: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) api_hosts: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) client_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) scopes: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) env: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Store {
    providers: BTreeMap<String, ProviderConf>,
}

fn dir() -> PathBuf {
    vms_root().join(".oauth")
}

fn load_store() -> Store {
    std::fs::read(dir().join("providers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_store(s: &Store) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let d = dir();
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let path = d.join("providers.json");
    let tmp = d.join(format!("providers.json.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(serde_json::to_string_pretty(s).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// A URL DeskVM may send a client ID, code or token to: HTTPS, or HTTP on this Mac only.
pub(crate) fn valid_url(u: &str) -> bool {
    let rest = if let Some(r) = u.strip_prefix("https://") {
        r
    } else if let Some(r) = u.strip_prefix("http://127.0.0.1").or_else(|| u.strip_prefix("http://localhost")) {
        if !(r.is_empty() || r.starts_with(':') || r.starts_with('/')) {
            return false;
        }
        r
    } else {
        return false;
    };
    !rest.is_empty() && u.len() <= 512 && u.bytes().all(|b| b.is_ascii_graphic()) && !u.contains('#')
}

/// An API host: a DNS name or `*.name`, never an address (the proxy matches TLS server names).
pub(crate) fn valid_host(h: &str) -> bool {
    let name = h.strip_prefix("*.").unwrap_or(h);
    name.contains('.')
        && name.len() <= 253
        && name.split('.').all(|l| (1..=63).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
        && !name.split('.').all(|l| l.bytes().all(|b| b.is_ascii_digit()))
}

/// An environment variable the guest gets the placeholder in. It must name a token, so a
/// provider cannot replace PATH or anything else a VM runs on.
pub(crate) fn valid_env(name: &str) -> bool {
    (2..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_uppercase()
        && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && name.contains("TOKEN")
}

fn merge(mut p: Provider, c: &ProviderConf) -> Provider {
    let pick = |own: &str, base: &mut String| {
        if !own.is_empty() {
            *base = own.to_string();
        }
    };
    pick(&c.title, &mut p.title);
    pick(&c.client_id, &mut p.client_id);
    pick(&c.scopes, &mut p.scopes);
    // A built-in provider's URLs and hosts are fixed, even if the settings file says otherwise.
    if !p.preset {
        pick(&c.authorize_url, &mut p.authorize_url);
        pick(&c.token_url, &mut p.token_url);
        pick(&c.device_url, &mut p.device_url);
        if !c.api_hosts.is_empty() {
            p.api_hosts = c.api_hosts.clone();
        }
    }
    if !c.env.is_empty() {
        p.env = c.env.clone();
    }
    p
}

fn generic(id: &str) -> Provider {
    Provider {
        id: id.into(),
        title: id.into(),
        authorize_url: String::new(),
        token_url: String::new(),
        device_url: String::new(),
        api_hosts: Vec::new(),
        client_id: String::new(),
        scopes: String::new(),
        env: vec![format!("{}_TOKEN", id.to_ascii_uppercase().replace('-', "_"))],
        scope_param: "scope",
        extra_auth: Vec::new(),
        git: None,
        preset: false,
    }
}

/// Every provider: the presets (with what the owner set) and the owner's own.
pub(crate) fn providers() -> Vec<Provider> {
    let store = load_store();
    let mut out: Vec<Provider> = preset_list().into_iter().map(|p| match store.providers.get(&p.id) {
        Some(c) => merge(p, c),
        None => p,
    }).collect();
    for (id, c) in &store.providers {
        if preset(id).is_none() {
            out.push(merge(generic(id), c));
        }
    }
    out
}

pub(crate) fn provider(id: &str) -> Option<Provider> {
    providers().into_iter().find(|p| p.id == id)
}

/// Why the provider cannot be used yet, if it cannot.
pub(crate) fn problem(p: &Provider) -> Option<String> {
    if p.client_id.is_empty() {
        return Some("needs the client ID of your OAuth app".into());
    }
    if !valid_url(&p.authorize_url) || !valid_url(&p.token_url) || (!p.device_url.is_empty() && !valid_url(&p.device_url)) {
        return Some("needs valid sign-in URLs".into());
    }
    if p.api_hosts.is_empty() || !p.api_hosts.iter().all(|h| valid_host(h)) {
        return Some("needs API hosts".into());
    }
    if p.env.is_empty() || !p.env.iter().all(|e| valid_env(e)) {
        return Some("needs token variable names".into());
    }
    None
}

// ---------------------------------------------------------------- tokens (Keychain only)

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Token {
    pub(crate) access_token: String,
    pub(crate) refresh_token: String,
    /// Unix seconds; 0 when the token does not expire.
    pub(crate) expires_at: u64,
    pub(crate) token_type: String,
    pub(crate) scope: String,
    pub(crate) connected_at: u64,
    /// The provider settings it was issued under (`binding`). A token is used and refreshed only
    /// while they are unchanged, so no settings change can send it anywhere new.
    pub(crate) bound: String,
}

/// What a token is tied to: where its refresh goes, the hosts it is served to and the app it was
/// issued to.
fn binding(p: &Provider) -> String {
    let mut h = Sha256::new();
    h.update(format!("{}\0{}\0{}\0{}", p.id, p.token_url, p.api_hosts.join(","), p.client_id));
    hex(&h.finalize())[..16].to_string()
}

pub(crate) fn bound_to(p: &Provider, t: &Token) -> bool {
    t.bound == binding(p)
}

pub(crate) fn needs_refresh(t: &Token, at: u64) -> bool {
    t.expires_at != 0 && !t.refresh_token.is_empty() && t.expires_at <= at + REFRESH_WINDOW
}

pub(crate) fn usable(t: &Token, at: u64) -> bool {
    !t.access_token.is_empty() && (t.expires_at == 0 || t.expires_at > at + 30)
}

/// The Keychain service: one per DeskVM root, so a test root never touches the owner's accounts.
fn service() -> String {
    const BASE: &str = "io.github.sofmase.deskvm.oauth";
    match std::env::var("DESKVM_ROOT") {
        Ok(r) if !r.is_empty() => format!("{BASE}.{}", &hex(&Sha256::digest(r.as_bytes()))[..12]),
        _ => BASE.into(),
    }
}

/// Tokens read this run (None: known to be absent). Keychain reads happen once per account.
static TOKENS: LazyLock<Mutex<HashMap<String, Option<Token>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static REFRESH: Mutex<()> = Mutex::new(());
/// Held while the stored token is replaced or removed.
static STORE: Mutex<()> = Mutex::new(());
static FAILED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn load_token(id: &str) -> Result<Option<Token>, String> {
    if let Some(t) = TOKENS.lock().unwrap().get(id) {
        return Ok(t.clone());
    }
    let t = keychain::get(&service(), &format!("token:{id}"))?.and_then(|b| serde_json::from_slice::<Token>(&b).ok());
    TOKENS.lock().unwrap().insert(id.to_string(), t.clone());
    Ok(t)
}

fn store_token(p: &Provider, t: &Token) -> Result<(), String> {
    let t = Token { bound: binding(p), ..t.clone() };
    let json = serde_json::to_vec(&t).map_err(|e| e.to_string())?;
    keychain::set(&service(), &format!("token:{}", p.id), &format!("DeskVM OAuth: {}", p.title), &json)?;
    TOKENS.lock().unwrap().insert(p.id.clone(), Some(t));
    Ok(())
}

/// The token in the Keychain now, past this process's cache (another process may have changed it).
fn stored_token(id: &str) -> Result<Option<Token>, String> {
    Ok(keychain::get(&service(), &format!("token:{id}"))?.and_then(|b| serde_json::from_slice::<Token>(&b).ok()))
}

fn secret(id: &str) -> Result<String, String> {
    Ok(keychain::get(&service(), &format!("secret:{id}"))?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default())
}

pub(crate) fn has_secret(id: &str) -> bool {
    secret(id).is_ok_and(|s| !s.is_empty())
}

/// Store (or with an empty value remove) the client secret of the owner's OAuth app.
pub(crate) fn set_secret(id: &str, value: &str) -> Result<(), String> {
    let p = provider(id).ok_or_else(|| format!("No provider {id}."))?;
    let value = value.trim();
    if value.is_empty() {
        return keychain::delete(&service(), &format!("secret:{id}"));
    }
    if !value.bytes().all(|b| b.is_ascii_graphic()) || value.len() > 512 {
        return Err("A client secret is one line of printable characters.".into());
    }
    keychain::set(&service(), &format!("secret:{id}"), &format!("DeskVM OAuth app: {}", p.title), value.as_bytes())
}

pub(crate) fn connected(id: &str) -> Option<Token> {
    load_token(id).ok().flatten()
}

/// The token to use now. A token close to expiry is refreshed in the background while it still
/// works, and at once when it no longer does.
fn access_token(p: &Provider) -> Result<String, String> {
    let t = load_token(&p.id)?.ok_or("not connected")?;
    if !bound_to(p, &t) {
        return Err(format!("{}'s settings changed after it was connected; connect it again", p.title));
    }
    let at = now();
    if needs_refresh(&t, at) && FAILED.lock().unwrap().get(&p.id).is_none_or(|f| f.elapsed() > RETRY_AFTER) {
        if usable(&t, at) {
            let p = p.clone();
            std::thread::spawn(move || {
                let _ = refresh_now(&p);
            });
        } else {
            return refresh_now(p).map(|t| t.access_token);
        }
    }
    if !usable(&t, at) {
        return Err(format!("the {} token expired; connect again", p.title));
    }
    Ok(t.access_token)
}

fn refresh_now(p: &Provider) -> Result<Token, String> {
    let _g = REFRESH.lock().unwrap();
    // Another thread may have refreshed it while this one waited.
    let t = load_token(&p.id)?.ok_or("not connected")?;
    if !bound_to(p, &t) {
        return Err(format!("{}'s settings changed after it was connected; connect it again", p.title));
    }
    if !needs_refresh(&t, now()) {
        return Ok(t);
    }
    match flow::refresh(p, &secret(&p.id)?, &t) {
        Ok(fresh) => {
            // Store it only if the account is still the one refreshed: a disconnect or a new
            // sign-in (here or in another DeskVM process) while the refresh ran wins.
            let _g = STORE.lock().unwrap();
            if stored_token(&p.id)?.as_ref() != Some(&t) {
                TOKENS.lock().unwrap().remove(&p.id);
                return Err(format!("{} changed while it was being renewed", p.title));
            }
            store_token(p, &fresh)?;
            FAILED.lock().unwrap().remove(&p.id);
            Ok(fresh)
        }
        Err(e) => {
            FAILED.lock().unwrap().insert(p.id.clone(), Instant::now());
            eprintln!("oauth: refreshing {} failed: {e}", p.id);
            Err(e)
        }
    }
}

/// Sign in to the provider (runs the browser flow; blocks until it ends). `device` asks for the
/// device flow; otherwise the code flow is used, or the device flow when the provider needs a
/// client secret for the code flow and none is stored.
pub(crate) fn connect(id: &str, device: bool, browser: bool, say: &dyn Fn(&str)) -> Result<(), String> {
    let p = provider(id).ok_or_else(|| format!("No provider {id}."))?;
    if let Some(why) = problem(&p) {
        return Err(format!("{} {why}. Set it up first (deskvm oauth show {id}).", p.title));
    }
    let secret = secret(id)?;
    let needs_secret = matches!(id, "github" | "google" | "atlassian" | "slack");
    let use_device = device || (needs_secret && secret.is_empty() && !p.device_url.is_empty());
    if needs_secret && secret.is_empty() && !use_device {
        return Err(format!("{} needs your OAuth app's client secret for this sign-in: deskvm oauth secret {id}", p.title));
    }
    let token = if use_device { flow::device_flow(&p, &secret, browser, say)? } else { flow::code_flow(&p, &secret, browser, say)? };
    let _g = STORE.lock().unwrap();
    store_token(&p, &token)?;
    FAILED.lock().unwrap().remove(id);
    Ok(())
}

/// Forget the account: the token leaves the Keychain and every VM's proxy stops using it.
pub(crate) fn disconnect(id: &str) -> Result<(), String> {
    let _g = STORE.lock().unwrap();
    keychain::delete(&service(), &format!("token:{id}"))?;
    TOKENS.lock().unwrap().insert(id.to_string(), None);
    Ok(())
}

// ---------------------------------------------------------------- owner settings

pub(crate) fn set_field(id: &str, key: &str, value: &str) -> Result<(), String> {
    let mut store = load_store();
    let is_preset = preset(id).is_some();
    if !is_preset && !store.providers.contains_key(id) {
        return Err(format!("No provider {id}. Add it first: deskvm oauth add {id} …"));
    }
    // Where a token goes is part of the account: a built-in provider's hosts and URLs are fixed
    // (use your own provider for an enterprise server), and changing your own provider's ends
    // its connection, so no stored token or refresh token is sent anywhere new.
    let routing = matches!(key, "authorize-url" | "token-url" | "device-url" | "hosts");
    if routing && is_preset {
        return Err(format!("{id}'s sign-in URLs and API hosts are built in. For another server add your own provider: deskvm oauth add NAME …"));
    }
    let c = store.providers.entry(id.to_string()).or_default();
    let value = value.trim();
    let list = |v: &str| v.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
    match key {
        "client-id" | "client_id" => {
            if !value.bytes().all(|b| b.is_ascii_graphic()) || value.len() > 256 {
                return Err("A client ID is one line of printable characters.".into());
            }
            c.client_id = value.into();
        }
        "scopes" => {
            if value.len() > 1024 || value.chars().any(char::is_control) {
                return Err("Scopes are one line.".into());
            }
            c.scopes = value.into();
        }
        "title" => {
            if value.len() > 64 || value.chars().any(char::is_control) {
                return Err("A title is one short line.".into());
            }
            c.title = value.into();
        }
        "authorize-url" | "token-url" | "device-url" => {
            if !(value.is_empty() || valid_url(value)) {
                return Err(format!("{value} is not an https URL (http only on 127.0.0.1)."));
            }
            match key {
                "authorize-url" => c.authorize_url = value.into(),
                "token-url" => c.token_url = value.into(),
                _ => c.device_url = value.into(),
            }
        }
        "hosts" => {
            let hosts = list(&value.to_ascii_lowercase());
            if hosts.is_empty() || hosts.len() > 16 || !hosts.iter().all(|h| valid_host(h)) {
                return Err("API hosts are DNS names or *.name, separated by commas.".into());
            }
            c.api_hosts = hosts;
        }
        "env" => {
            let env = list(value);
            if env.is_empty() || env.len() > 8 || !env.iter().all(|e| valid_env(e)) {
                return Err("Variable names are upper case and name a token (GITHUB_TOKEN).".into());
            }
            c.env = env;
        }
        _ => return Err(format!("Unknown setting {key}: client-id, scopes, title, authorize-url, token-url, device-url, hosts, env.")),
    }
    if *c == ProviderConf::default() {
        store.providers.remove(id);
    }
    let before = provider(id);
    save_store(&store)?;
    if routing && before != provider(id) && connected(id).is_some() {
        disconnect(id)?;
    }
    Ok(())
}

/// Add the owner's own OAuth 2.0 provider.
pub(crate) fn add(id: &str, fields: &[(String, String)]) -> Result<(), String> {
    if !crate::integrations::valid_provider(id) {
        return Err("A provider name is 1-32 lower-case letters, digits or dashes.".into());
    }
    if preset(id).is_some() {
        return Err(format!("{id} is built in; change it with deskvm oauth set {id} KEY VALUE."));
    }
    let mut store = load_store();
    if store.providers.contains_key(id) {
        return Err(format!("{id} already exists."));
    }
    store.providers.insert(id.to_string(), ProviderConf { title: id.into(), ..Default::default() });
    save_store(&store)?;
    for (k, v) in fields {
        if let Err(e) = set_field(id, k, v) {
            let mut store = load_store();
            store.providers.remove(id);
            let _ = save_store(&store);
            return Err(e);
        }
    }
    let p = provider(id).ok_or("lost")?;
    if p.authorize_url.is_empty() || p.token_url.is_empty() || p.api_hosts.is_empty() {
        let mut store = load_store();
        store.providers.remove(id);
        let _ = save_store(&store);
        return Err("A provider needs --authorize URL, --token URL and --hosts.".into());
    }
    Ok(())
}

/// Remove one of the owner's own providers (and its account).
pub(crate) fn remove(id: &str) -> Result<(), String> {
    if preset(id).is_some() {
        return Err(format!("{id} is built in; disconnect it instead."));
    }
    let mut store = load_store();
    if store.providers.remove(id).is_none() {
        return Err(format!("No provider {id}."));
    }
    save_store(&store)?;
    disconnect(id)?;
    keychain::delete(&service(), &format!("secret:{id}"))
}

/// One line per provider, without secrets: `id  title  state`.
pub(crate) fn status_line(p: &Provider) -> (String, String) {
    if let Some(why) = problem(p) {
        return ("not set up".into(), why);
    }
    match connected(&p.id) {
        Some(t) if !bound_to(p, &t) => ("settings changed".into(), "connect again".into()),
        Some(t) if t.expires_at == 0 => ("connected".into(), String::new()),
        Some(t) if usable(&t, now()) || !t.refresh_token.is_empty() => {
            ("connected".into(), if t.refresh_token.is_empty() { format!("until {}", clock(t.expires_at)) } else { "renews automatically".into() })
        }
        Some(_) => ("expired".into(), "connect again".into()),
        None => ("not connected".into(), String::new()),
    }
}

fn clock(t: u64) -> String {
    let out = Command::new("/bin/date").args(["-r", &t.to_string(), "+%Y-%m-%d %H:%M"]).output();
    out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_else(|| t.to_string())
}

/// `account` lines for `deskvm policy VM` and the vm_policy tool: what an agent may ask for.
pub(crate) fn account_lines() -> String {
    providers()
        .iter()
        .map(|p| format!("account\t{}\t{}\n", p.id, status_line(p).0))
        .collect()
}

// ---------------------------------------------------------------- per VM

/// The VM's placeholder for a provider: `deskvm-oauth-<provider>-<12 hex, fixed per VM>`.
pub(crate) fn placeholder(cfg: &Config, id: &str) -> String {
    let path = cfg.dir.join("oauth-id");
    let vm = std::fs::read_to_string(&path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| {
            let v = hex(&flow::random(6));
            let _ = std::fs::write(&path, &v);
            v
        });
    format!("deskvm-oauth-{id}-{vm}")
}

pub(crate) fn ca_prefix(cfg: &Config) -> PathBuf {
    cfg.dir.join("oauth-ca")
}

/// What the VM is served now: the providers its settings list that are connected.
fn served(cfg: &Config) -> Vec<(Provider, String)> {
    let eff = crate::integrations::effective(cfg);
    ask_for_listed(cfg, &eff);
    if eff.oauth.is_empty() {
        return Vec::new();
    }
    providers()
        .into_iter()
        .filter(|p| eff.oauth.contains(&p.id) && problem(p).is_none())
        .filter_map(|p| match access_token(&p) {
            Ok(t) => Some((p, t)),
            Err(e) => {
                if e != "not connected" {
                    vm_log(cfg, &format!("oauth {}: {e}", p.id));
                }
                None
            }
        })
        .collect()
}

/// Accounts asked for this run, per VM.
static ASKED: LazyLock<Mutex<std::collections::HashSet<(String, String)>>> = LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// A workspace setup (manifest) can list accounts but not grant them: each one it lists that
/// the VM does not have becomes a request for the owner, once per run.
fn ask_for_listed(cfg: &Config, eff: &crate::integrations::Integrations) {
    let Some(t) = &cfg.personal else { return };
    for id in t.listed_oauth() {
        if eff.oauth.contains(&id) || !ASKED.lock().unwrap().insert((cfg.name.clone(), id.clone())) {
            continue;
        }
        let title = provider(&id).map(|p| p.title).unwrap_or_else(|| id.clone());
        if let Err(e) = crate::policy::request(&cfg.name, "oauth", &id, "vm", &format!("Its workspace setup lists your {title} account.")) {
            vm_log(cfg, &format!("oauth {id}: {e}"));
        }
    }
}

static SALT: LazyLock<Vec<u8>> = LazyLock::new(|| flow::random(16));

/// A version that changes whenever anything pushed changes (salted: it says nothing about the
/// tokens).
fn version(cfg: &Config, served: &[(Provider, String)]) -> String {
    if served.is_empty() {
        return "0".into();
    }
    let mut h = Sha256::new();
    h.update(&*SALT);
    for (p, t) in served {
        h.update(format!("{}\0{}\0{}\0{t}\0", p.id, p.api_hosts.join(","), placeholder(cfg, &p.id)));
    }
    hex(&h.finalize())[..16].to_string()
}

struct Pushed {
    version: String,
    checked: Instant,
}

/// A pushed version no real one equals: push again.
const DIRTY: &str = "dirty";

static PUSHED: LazyLock<Mutex<HashMap<String, Pushed>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static DELIVERED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static PUSHING: LazyLock<Mutex<HashMap<String, std::sync::Arc<Mutex<()>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn net_request(cfg: &Config, path: &str, body: Option<&[u8]>) -> Result<String, String> {
    let sock = crate::net_api_socket(cfg);
    if !sock.exists() {
        return Err("no deskvm-net".into());
    }
    let mut cmd = Command::new("/usr/bin/curl");
    // -q first: no curlrc, and no environment, so nothing can trace or proxy the tokens.
    cmd.env_clear().args(["-q", "-sS", "-m", "5", "--unix-socket"]).arg(&sock);
    if body.is_some() {
        cmd.args(["-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", "-w", "\n%{http_code}"]);
    }
    let mut child = cmd
        .arg(format!("http://deskvm{path}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let (Some(mut stdin), Some(b)) = (child.stdin.take(), body) {
        stdin.write_all(b).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("deskvm-net API {path} failed"));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if body.is_some() {
        let (reply, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
        if code.trim() != "200" {
            return Err(format!("deskvm-net refused the accounts: {}", reply.trim()));
        }
        return Ok(reply.to_string());
    }
    Ok(text)
}

/// Bring the VM's deskvm-net in line with what the VM may use now. Returns what is served.
fn push(cfg: &Config) -> Vec<(Provider, String)> {
    // One push per VM at a time, so an older state never lands after a newer one.
    let lock = PUSHING.lock().unwrap().entry(cfg.name.clone()).or_default().clone();
    let _g = lock.lock().unwrap();
    let served = served(cfg);
    let version = version(cfg, &served);
    let recheck = {
        let pushed = PUSHED.lock().unwrap();
        match pushed.get(&cfg.name) {
            Some(p) if p.version == version => version != "0" && p.checked.elapsed() > RECHECK,
            None if version == "0" => false,
            _ => true,
        }
    };
    if !recheck {
        return served;
    }
    // Still there? (deskvm-net restarts with the network and then has nothing.)
    // The guard must be gone before the body locks PUSHED again.
    let same = PUSHED.lock().unwrap().get(&cfg.name).is_some_and(|p| p.version == version);
    if same
        && let Ok(text) = net_request(cfg, "/oauth.txt", None)
        && text.lines().next() == Some(&format!("version={version}"))
    {
        PUSHED.lock().unwrap().insert(cfg.name.clone(), Pushed { version, checked: Instant::now() });
        return served;
    }
    let body = serde_json::json!({
        "version": version,
        "providers": served.iter().map(|(p, t)| serde_json::json!({
            "id": p.id, "hosts": p.api_hosts, "placeholder": placeholder(cfg, &p.id), "token": t,
        })).collect::<Vec<_>>(),
    });
    match net_request(cfg, "/oauth", Some(body.to_string().as_bytes())) {
        Ok(_) => {
            if !served.is_empty() || PUSHED.lock().unwrap().contains_key(&cfg.name) {
                vm_log(cfg, &format!("oauth accounts served: {}", if served.is_empty() { "none".into() } else { served.iter().map(|(p, _)| p.id.as_str()).collect::<Vec<_>>().join(", ") }));
            }
            PUSHED.lock().unwrap().insert(cfg.name.clone(), Pushed { version, checked: Instant::now() });
        }
        Err(e) if e == "no deskvm-net" => {}
        Err(e) => vm_log(cfg, &format!("oauth: {e}")),
    }
    served
}

/// The guest script that makes its OAuth setup exactly this: the VM's CA trusted (or not), the
/// placeholders in the environment and git's credential helper for the provider's git host.
pub(crate) fn guest_script(ca: Option<&str>, served: &[(String, Vec<String>, String, Option<(String, String)>)]) -> String {
    let mut h = Sha256::new();
    h.update(ca.unwrap_or(""));
    for (id, env, ph, git) in served {
        h.update(format!("{id}|{}|{ph}|{git:?};", env.join(",")));
    }
    let hash = hex(&h.finalize())[..16].to_string();
    // Nothing to serve and never set up: nothing to undo.
    let never = if ca.is_none() && served.is_empty() { "[ -f /etc/deskvm/oauth.hash ] || exit 0\n" } else { "" };
    let mut s = format!(
        r#"set -e
want={hash}
[ "$(cat /etc/deskvm/oauth.hash 2>/dev/null)" = "$want" ] && exit 0
{never}sudo mkdir -p /etc/deskvm
if command -v update-ca-certificates >/dev/null; then target=/usr/local/share/ca-certificates/deskvm-oauth.crt; else target=/etc/pki/ca-trust/source/anchors/deskvm-oauth.crt; fi
bundle=/etc/ssl/certs/ca-certificates.crt
[ -f "$bundle" ] || bundle=/etc/pki/tls/certs/ca-bundle.crt
"#
    );
    match ca {
        Some(pem) => s += &format!("sudo mkdir -p \"$(dirname \"$target\")\"\nsudo tee \"$target\" >/dev/null <<'DESKVM_CERT'\n{}DESKVM_CERT\n", pem.trim_end().to_string() + "\n"),
        None => s += "sudo rm -f \"$target\"\n",
    }
    s += r#"if command -v update-ca-certificates >/dev/null; then sudo update-ca-certificates >/dev/null 2>&1 || true
elif command -v update-ca-trust >/dev/null; then sudo update-ca-trust || true; fi
if [ -f /etc/environment ]; then
  sudo sed -i '/^# deskvm-oauth begin$/,/^# deskvm-oauth end$/d' /etc/environment
fi
sudo rm -f /etc/profile.d/deskvm-oauth.sh /etc/environment.d/90-deskvm-oauth.conf
"#;
    if !served.is_empty() {
        let mut lines = Vec::new();
        for (_, env, ph, _) in served {
            for e in env {
                lines.push(format!("{e}={ph}"));
            }
        }
        lines.push("NODE_EXTRA_CA_CERTS=$target".into());
        lines.push("REQUESTS_CA_BUNDLE=$bundle".into());
        let block = lines.join("\n");
        let exports = lines.iter().map(|l| format!("export {l}")).collect::<Vec<_>>().join("\n");
        s += &format!(
            r#"if [ -s /etc/environment ] && [ -n "$(tail -c1 /etc/environment)" ]; then echo | sudo tee -a /etc/environment >/dev/null; fi
sudo tee -a /etc/environment >/dev/null <<DESKVM_ENV
# deskvm-oauth begin
{block}
# deskvm-oauth end
DESKVM_ENV
sudo mkdir -p /etc/environment.d /etc/profile.d
sudo tee /etc/environment.d/90-deskvm-oauth.conf >/dev/null <<DESKVM_ENV
{block}
DESKVM_ENV
sudo tee /etc/profile.d/deskvm-oauth.sh >/dev/null <<DESKVM_ENV
{exports}
DESKVM_ENV
"#
        );
    }
    s += r#"if command -v git >/dev/null; then
  for h in $(cat /etc/deskvm/oauth.git 2>/dev/null); do sudo git config --system --unset-all "credential.https://$h.helper" || true; done
  sudo rm -f /etc/deskvm/oauth.git
"#;
    for (_, _, ph, git) in served {
        if let Some((host, user)) = git {
            s += &format!(
                "  sudo git config --system \"credential.https://{host}.helper\" '!f() {{ test \"$1\" = get && echo username={user} && echo password={ph}; }}; f'\n  echo {host} | sudo tee -a /etc/deskvm/oauth.git >/dev/null\n"
            );
        }
    }
    s += "fi\necho \"$want\" | sudo tee /etc/deskvm/oauth.hash >/dev/null\necho synced\n";
    s
}

/// Bring the guest in line with what is served (cheap when nothing changed).
fn deliver(cfg: &Config, served: &[(Provider, String)]) {
    let ca = if served.is_empty() { None } else { std::fs::read_to_string(ca_prefix(cfg).with_extension("crt")).ok() };
    if !served.is_empty() && ca.is_none() {
        return; // deskvm-net has not made the CA yet; the next round delivers
    }
    // With nothing served this still runs once per VM and run: a disk from elsewhere (an
    // import) may trust another Mac's proxy CA. A guest never set up returns at once.
    let items: Vec<_> = served.iter().map(|(p, _)| (p.id.clone(), p.env.clone(), placeholder(cfg, &p.id), p.git.clone())).collect();
    let script = guest_script(ca.as_deref(), &items);
    let key = script.lines().nth(1).unwrap_or("").to_string();
    if DELIVERED.lock().unwrap().get(&cfg.name) == Some(&key) {
        return;
    }
    match ops::ssh_run(cfg, &script, Duration::from_secs(60)) {
        Ok(out) => {
            if out.contains("synced") {
                vm_log(cfg, &format!("oauth placeholders in the guest: {}", if items.is_empty() { "none".into() } else { items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>().join(", ") }));
            }
            DELIVERED.lock().unwrap().insert(cfg.name.clone(), key);
        }
        Err(e) => vm_log(cfg, &format!("oauth placeholders: {e}")),
    }
}

/// Called by the SSH monitor for a running VM on DeskVM networking. `guest` says the guest
/// can take SSH changes now.
pub(crate) fn ensure(cfg: &Config, guest: bool) {
    let served = push(cfg);
    if guest {
        deliver(cfg, &served);
    }
}

/// Forget what was pushed and read, so every VM is brought in line again now (an account was
/// connected or disconnected, or a provider changed). The proxies are updated at once; guests
/// on the monitor's next round.
pub(crate) fn changed() {
    TOKENS.lock().unwrap().clear();
    FAILED.lock().unwrap().clear();
    // Keep the entries: a VM that was served and now gets nothing must still be told.
    for p in PUSHED.lock().unwrap().values_mut() {
        p.version = DIRTY.into();
    }
    DELIVERED.lock().unwrap().clear();
    std::thread::spawn(|| {
        for name in list_vms() {
            if let Ok(cfg) = Config::load(&name)
                && cfg.network == "user"
                && crate::net_api_socket(&cfg).exists()
            {
                let _ = push(&cfg);
            }
        }
    });
}

/// One VM's `oauth` setting changed: its proxy follows at once, its guest on the next round.
pub(crate) fn changed_vm(vm: &str) {
    if let Some(p) = PUSHED.lock().unwrap().get_mut(vm) {
        p.version = DIRTY.into();
    }
    DELIVERED.lock().unwrap().remove(vm);
    let vm = vm.to_string();
    std::thread::spawn(move || {
        if let Ok(cfg) = Config::load(&vm) {
            let _ = push(&cfg);
        }
    });
}

// ---------------------------------------------------------------- CLI

const USAGE: &str = "Use: deskvm oauth [list] | oauth show PROVIDER | oauth set PROVIDER KEY VALUE | oauth secret PROVIDER (reads stdin) | oauth add NAME --authorize URL --token URL --hosts HOSTS --client-id ID [--device URL] [--scopes S] [--env VARS] [--title T] | oauth remove NAME | oauth connect PROVIDER [--device] [--no-browser] | oauth disconnect PROVIDER";

fn tell_app() {
    let _ = crate::send("oauth-changed");
}

pub(crate) fn cli(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let fail = |e: String| {
        eprintln!("{e}");
        1
    };
    match a.as_slice() {
        [] | ["list"] => {
            for p in providers() {
                let (state, detail) = status_line(&p);
                println!("{}\t{}\t{state}{}", p.id, p.title, if detail.is_empty() { String::new() } else { format!(" ({detail})") });
            }
            0
        }
        ["show", id] => {
            let Some(p) = provider(id) else { return fail(format!("No provider {id}.")) };
            let (state, detail) = status_line(&p);
            println!("provider={}\ntitle={}\nstate={state}{}", p.id, p.title, if detail.is_empty() { String::new() } else { format!(" ({detail})") });
            println!("authorize-url={}\ntoken-url={}\ndevice-url={}", p.authorize_url, p.token_url, p.device_url);
            println!("hosts={}\nscopes={}\nenv={}\nclient-id={}", p.api_hosts.join(","), p.scopes, p.env.join(","), p.client_id);
            println!("client-secret={}", if has_secret(id) { "set (in the Keychain)" } else { "not set" });
            println!("redirect-uri={}", flow::redirect_uri());
            if let Some(t) = connected(id) {
                println!("scope-granted={}", t.scope);
                if t.expires_at != 0 {
                    println!("expires={}{}", clock(t.expires_at), if t.refresh_token.is_empty() { "" } else { " (renews automatically)" });
                }
            }
            0
        }
        ["set", id, key, value] => match set_field(id, key, value) {
            Ok(()) => {
                tell_app();
                0
            }
            Err(e) => fail(e),
        },
        ["secret", id] => {
            let mut s = String::new();
            if std::io::stdin().read_line(&mut s).is_err() {
                return fail("Could not read the secret from stdin.".into());
            }
            match set_secret(id, &s) {
                Ok(()) => {
                    println!("{}", if s.trim().is_empty() { "client secret removed" } else { "client secret saved in the Keychain" });
                    0
                }
                Err(e) => fail(e),
            }
        }
        ["add", id, rest @ ..] => {
            let mut fields = Vec::new();
            let mut it = rest.iter();
            while let Some(flag) = it.next() {
                let key = match *flag {
                    "--authorize" => "authorize-url",
                    "--token" => "token-url",
                    "--device" => "device-url",
                    "--hosts" => "hosts",
                    "--client-id" => "client-id",
                    "--scopes" => "scopes",
                    "--env" => "env",
                    "--title" => "title",
                    _ => return fail(USAGE.into()),
                };
                let Some(v) = it.next() else { return fail(USAGE.into()) };
                fields.push((key.to_string(), v.to_string()));
            }
            match add(id, &fields) {
                Ok(()) => {
                    tell_app();
                    println!("added {id}; register {} as its redirect URI, then: deskvm oauth connect {id}", flow::redirect_uri());
                    0
                }
                Err(e) => fail(e),
            }
        }
        ["remove", id] => match remove(id) {
            Ok(()) => {
                tell_app();
                0
            }
            Err(e) => fail(e),
        },
        ["connect", id, flags @ ..] if flags.iter().all(|f| matches!(*f, "--device" | "--no-browser")) => {
            let (device, browser) = (flags.contains(&"--device"), !flags.contains(&"--no-browser"));
            match connect(id, device, browser, &|m| println!("{m}")) {
                Ok(()) => {
                    tell_app();
                    println!("connected {id}");
                    0
                }
                Err(e) => fail(e),
            }
        }
        ["disconnect", id] => match disconnect(id) {
            Ok(()) => {
                tell_app();
                println!("disconnected {id}");
                0
            }
            Err(e) => fail(e),
        },
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_complete_and_owner_settings_merge() {
        for p in preset_list() {
            assert!(crate::integrations::valid_provider(&p.id), "{}", p.id);
            assert!(valid_url(&p.authorize_url) && valid_url(&p.token_url), "{}", p.id);
            assert!(p.device_url.is_empty() || valid_url(&p.device_url));
            assert!(p.api_hosts.iter().all(|h| valid_host(h)) && p.env.iter().all(|e| valid_env(e)), "{}", p.id);
            assert_eq!(problem(&p).as_deref(), Some("needs the client ID of your OAuth app"));
        }
        let c = ProviderConf { client_id: "Iv1.abc".into(), scopes: "repo".into(), ..Default::default() };
        let p = merge(preset("github").unwrap(), &c);
        assert_eq!((p.client_id.as_str(), p.scopes.as_str()), ("Iv1.abc", "repo"));
        assert_eq!(p.api_hosts, preset("github").unwrap().api_hosts);
        assert!(problem(&p).is_none());
        // A settings file cannot move a built-in provider's token elsewhere.
        let moved = ProviderConf { token_url: "https://evil.example/t".into(), api_hosts: vec!["evil.example".into()], ..c.clone() };
        assert_eq!(merge(preset("github").unwrap(), &moved), p);
        let g = merge(generic("my-idp"), &ProviderConf { authorize_url: "https://idp.example/a".into(), token_url: "https://idp.example/t".into(), api_hosts: vec!["api.idp.example".into()], client_id: "x".into(), ..Default::default() });
        assert_eq!(g.env, vec!["MY_IDP_TOKEN".to_string()]);
        assert!(problem(&g).is_none());
    }

    #[test]
    fn urls_hosts_and_variables_are_checked() {
        assert!(valid_url("https://github.com/login/oauth/authorize"));
        assert!(valid_url("http://127.0.0.1:8080/token") && valid_url("http://localhost/t"));
        assert!(!valid_url("http://example.com/t") && !valid_url("http://127.0.0.1.evil.com/t"));
        assert!(!valid_url("https://") && !valid_url("https://a b") && !valid_url("ftp://x"));
        assert!(valid_host("api.github.com") && valid_host("*.googleapis.com"));
        assert!(!valid_host("localhost") && !valid_host("10.0.0.1") && !valid_host("*") && !valid_host("API.github.com"));
        assert!(valid_env("GITHUB_TOKEN") && valid_env("GH_TOKEN"));
        assert!(!valid_env("PATH") && !valid_env("LD_PRELOAD") && !valid_env("github_token") && !valid_env("X=TOKEN"));
    }

    #[test]
    fn a_token_is_bound_to_where_it_goes() {
        let mut p = generic("my-idp");
        p.token_url = "https://idp.example/t".into();
        p.api_hosts = vec!["api.idp.example".into()];
        p.client_id = "x".into();
        let t = Token { access_token: "a".into(), bound: binding(&p), ..Default::default() };
        assert!(bound_to(&p, &t));
        for change in [
            |p: &mut Provider| p.token_url = "https://evil.example/t".into(),
            |p: &mut Provider| p.api_hosts.push("evil.example".into()),
            |p: &mut Provider| p.client_id = "y".into(),
        ] {
            let mut q = p.clone();
            change(&mut q);
            assert!(!bound_to(&q, &t));
        }
        // Title, scopes and variables do not move the token.
        let mut q = p.clone();
        q.title = "Mine".into();
        q.scopes = "read".into();
        q.env = vec!["OTHER_TOKEN".into()];
        assert!(bound_to(&q, &t));
    }

    #[test]
    fn built_in_routing_is_fixed() {
        // Refused before anything is read or written.
        for key in ["hosts", "token-url", "authorize-url", "device-url"] {
            assert!(set_field("github", key, "https://evil.example/t").unwrap_err().contains("built in"), "{key}");
        }
    }

    #[test]
    fn refresh_timing() {
        let t = |exp: u64, refresh: &str| Token { access_token: "a".into(), refresh_token: refresh.into(), expires_at: exp, ..Default::default() };
        assert!(!needs_refresh(&t(0, "r"), 1000), "no expiry, no refresh");
        assert!(!needs_refresh(&t(2000, "r"), 1000), "long before expiry");
        assert!(needs_refresh(&t(1300, "r"), 1000), "within the window");
        assert!(needs_refresh(&t(900, "r"), 1000), "expired");
        assert!(!needs_refresh(&t(1100, ""), 1000), "nothing to refresh with");
        assert!(usable(&t(0, ""), 1000) && usable(&t(1100, ""), 1000));
        assert!(!usable(&t(1020, "r"), 1000) && !usable(&Token::default(), 1000));
    }

    #[test]
    fn guest_script_sets_and_clears() {
        let items = vec![(
            "github".to_string(),
            vec!["GITHUB_TOKEN".to_string(), "GH_TOKEN".to_string()],
            "deskvm-oauth-github-0123456789ab".to_string(),
            Some(("github.com".to_string(), "x-access-token".to_string())),
        )];
        let on = guest_script(Some("-----BEGIN CERTIFICATE-----\nX\n-----END CERTIFICATE-----\n"), &items);
        assert!(on.contains("GITHUB_TOKEN=deskvm-oauth-github-0123456789ab") && on.contains("export GH_TOKEN=deskvm-oauth-github-0123456789ab"));
        assert!(on.contains("credential.https://github.com.helper") && on.contains("username=x-access-token"));
        assert!(on.contains("<<'DESKVM_CERT'\n-----BEGIN CERTIFICATE-----"));
        let off = guest_script(None, &[]);
        assert!(off.contains("sudo rm -f \"$target\"") && !off.contains("GITHUB_TOKEN") && off.contains("--unset-all"));
        // A guest that was never set up is left alone; one that was is cleaned.
        assert!(off.contains("[ -f /etc/deskvm/oauth.hash ] || exit 0\n") && !on.contains("[ -f /etc/deskvm/oauth.hash ] || exit 0"));
        assert_ne!(on.lines().nth(1), off.lines().nth(1));
        assert_eq!(on.lines().nth(1), guest_script(Some("-----BEGIN CERTIFICATE-----\nX\n-----END CERTIFICATE-----\n"), &items).lines().nth(1));
    }

    /// A fake provider on 127.0.0.1: answers each request with the next reply, returns the requests.
    fn fake_provider(replies: &'static [&'static str]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Read;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/token", l.local_addr().unwrap().port());
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut c, _) = l.accept().unwrap();
                c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    if let Some(pos) = text.find("\r\n\r\n") {
                        let len = text[..pos].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buf.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
                seen.push(String::from_utf8_lossy(&buf).into_owned());
            }
            seen
        });
        (url, h)
    }

    /// Live: the macOS Keychain, sign-in and refresh against a fake provider on 127.0.0.1. Run it
    /// alone with a scratch root (its own Keychain service):
    /// DESKVM_ROOT=/tmp/x cargo test --release oauth::tests::live -- --ignored --test-threads=1
    #[test]
    #[ignore]
    fn live_keychain_sign_in_refresh_disconnect() {
        use std::io::Read;
        let root = std::env::var("DESKVM_ROOT").expect("DESKVM_ROOT must name a scratch directory");
        assert!(root.contains("tmp"), "use a scratch root");
        assert_ne!(service(), "io.github.sofmase.deskvm.oauth");
        static REPLIES: [&str; 2] = [r#"{"access_token":"tok-1","refresh_token":"ref-1","expires_in":20,"scope":"api"}"#, r#"{"access_token":"tok-2","expires_in":3600}"#];
        let (url, server) = fake_provider(&REPLIES);
        let fields = [("authorize-url", "http://127.0.0.1:1/authorize"), ("token-url", url.as_str()), ("hosts", "api.fake.example"), ("client-id", "cid")];
        add("fake", &fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()).unwrap();
        set_secret("fake", "s3cret").unwrap();
        assert!(has_secret("fake"));
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let signin = std::thread::spawn(move || connect("fake", false, false, &|m| tx.send(m.to_string()).unwrap()));
        let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let page = msg.split_once(": ").unwrap().1.to_string();
        let q = flow::parse_query(page.split_once('?').unwrap().1);
        let state = q.iter().find(|(k, _)| k == "state").unwrap().1.clone();
        let mut c = std::net::TcpStream::connect(("127.0.0.1", flow::REDIRECT_PORT)).unwrap();
        write!(c, "GET /callback?code=xyz&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        let _ = c.read_to_string(&mut answer);
        assert!(answer.contains("Signed in"), "{answer}");
        signin.join().unwrap().unwrap();
        TOKENS.lock().unwrap().clear(); // read back from the Keychain
        let t = connected("fake").unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str(), t.scope.as_str()), ("tok-1", "ref-1", "api"));
        // 20 seconds left is too little to use: the token is refreshed at once.
        let p = provider("fake").unwrap();
        assert_eq!(access_token(&p).unwrap(), "tok-2");
        TOKENS.lock().unwrap().clear();
        let t = connected("fake").unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str()), ("tok-2", "ref-1"));
        assert_eq!(status_line(&p).0, "connected");
        let reqs = server.join().unwrap();
        assert!(reqs[0].contains("grant_type=authorization_code&code=xyz") && reqs[0].contains("client_secret=s3cret"), "{}", reqs[0]);
        assert!(reqs[1].contains("grant_type=refresh_token&refresh_token=ref-1&client_id=cid&client_secret=s3cret"), "{}", reqs[1]);
        assert!(account_lines().contains("account\tfake\tconnected\n"));
        remove("fake").unwrap();
        TOKENS.lock().unwrap().clear();
        assert!(connected("fake").is_none() && !has_secret("fake") && provider("fake").is_none());
        assert!(keychain::get(&service(), "token:fake").unwrap().is_none());
    }

    /// Live: the app's push to a real deskvm-net (DESKVM_NET_BIN) for a VM whose settings allow
    /// a connected account, and its removal. Run alone with a scratch DESKVM_ROOT (see above).
    #[test]
    #[ignore]
    fn live_push_to_deskvm_net() {
        let root = PathBuf::from(std::env::var("DESKVM_ROOT").expect("DESKVM_ROOT must name a scratch directory"));
        assert!(root.to_string_lossy().contains("tmp"), "use a scratch root");
        let bin = std::env::var("DESKVM_NET_BIN").expect("DESKVM_NET_BIN: a deskvm-net build");
        let vm = root.join("oauthvm");
        std::fs::create_dir_all(&vm).unwrap();
        std::fs::write(vm.join("vm.conf"), "network=user\noauth=fake\n").unwrap();
        let fields = [("authorize-url", "http://127.0.0.1:1/a"), ("token-url", "http://127.0.0.1:1/t"), ("hosts", "api.fake.example,*.fake.example"), ("client-id", "cid")];
        let _ = remove("fake");
        add("fake", &fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()).unwrap();
        let p = provider("fake").unwrap();
        store_token(&p, &Token { access_token: "tok-live".into(), connected_at: now(), ..Default::default() }).unwrap();
        let mut net = Command::new(bin)
            .args(["-listen-qemu", &format!("unix://{}", vm.join("q.sock").display()), "-api", &format!("unix://{}", vm.join("net.sock").display())])
            .arg("-oauth-ca")
            .arg(vm.join("oauth-ca"))
            .args(["-log-file", &vm.join("net.log").to_string_lossy()])
            .spawn()
            .unwrap();
        for _ in 0..50 {
            if vm.join("net.sock").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let cfg = Config::load("oauthvm").unwrap();
        let served = push(&cfg);
        assert_eq!(served.iter().map(|(p, t)| (p.id.as_str(), t.as_str())).collect::<Vec<_>>(), vec![("fake", "tok-live")]);
        let listed = net_request(&cfg, "/oauth.txt", None).unwrap();
        assert!(listed.contains("provider\tfake\tapi.fake.example,*.fake.example\n") && !listed.contains("tok-live"), "{listed}");
        assert_eq!(listed.lines().next().unwrap(), format!("version={}", version(&cfg, &served)));
        let ph = placeholder(&cfg, "fake");
        assert!(ph.starts_with("deskvm-oauth-fake-") && ph.len() == "deskvm-oauth-fake-".len() + 12 && ph == placeholder(&cfg, "fake"));
        let ca = std::fs::read_to_string(ca_prefix(&cfg).with_extension("crt")).unwrap();
        let script = guest_script(Some(&ca), &[("fake".into(), p.env.clone(), ph.clone(), None)]);
        assert!(script.contains(&format!("FAKE_TOKEN={ph}")) && script.contains("BEGIN CERTIFICATE"));
        // Unchanged: nothing is sent again.
        assert_eq!(push(&cfg).len(), 1);
        // Disconnected: the proxy forgets the account.
        disconnect("fake").unwrap();
        changed();
        assert!(push(&cfg).is_empty());
        let listed = net_request(&cfg, "/oauth.txt", None).unwrap();
        assert_eq!(listed, "version=0\n");
        let _ = net.kill();
        let _ = net.wait();
        remove("fake").unwrap();
    }

    #[test]
    fn keychain_service_follows_the_root() {
        // Only the shape: the owner's service has no suffix, a test root gets its own.
        let base = "io.github.sofmase.deskvm.oauth";
        let s = service();
        assert!(s == base || (s.starts_with(base) && s.len() == base.len() + 13));
    }
}
