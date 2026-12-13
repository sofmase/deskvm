//! Mac-owner limits applied to a paired client and every one of its project copies.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WorkspacePolicy {
    /// Non-secret application settings. Included in the reviewed version.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String,String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_provider: Option<String>,
    pub cpus: usize,
    pub memory_gib: u64,
    pub max_command_seconds: u32,
    pub max_ttl_seconds: u32,
    pub read_only: bool,
    pub browser: bool,
    /// Use the sealed offline image. Start Firefox only on a window request.
    #[serde(skip_serializing_if = "is_false")]
    pub lightweight: bool,
    pub outbound: Option<Outbound>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<super::templates::Identity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guidance: Option<super::templates::Guidance>,
}
fn is_false(value: &bool) -> bool { !*value }

impl Default for WorkspacePolicy {
    fn default() -> Self {
        Self {
            env: Default::default(),
            vault_provider: None,
            cpus: 2,
            memory_gib: 2,
            max_command_seconds: 600,
            max_ttl_seconds: 86400,
            read_only: false,
            browser: false,
            lightweight: false,
            outbound: None,
            template: None,
            guidance: None,
        }
    }
}
impl WorkspacePolicy {
    /// The native editor offers only named resources on one gateway. A complete
    /// template can additionally declare a separate whole-host HTTPS policy.
    pub(crate) fn development_resources(&mut self, host: &str, names: &str, port: &str) -> Result<(), String> {
        if host.is_empty() && names.is_empty() && port.is_empty() {
            self.outbound = None;
            self.vault_provider = None;
            return Ok(());
        }
        let local_vault = host == LOCAL_VAULT;
        if self.lightweight || (!local_vault && !valid_host(host)) {
            return Err("Choose a standard workspace and the exact gateway DNS name without a scheme, port or path.".into());
        }
        let proxy = if local_vault && port.is_empty() {
            None
        } else {
            let port = port.parse::<u16>().ok().filter(|p| *p > 0)
                .ok_or("Enter the CONNECT proxy port on 127.0.0.1.")?;
            Some(([127,0,0,1],port).into())
        };
        let mut hosts = Vec::new();
        let mut bindings = Vec::new();
        for item in names.split(',').map(str::trim) {
            let (name, alias) = item.split_once('=').map_or((item, item), |(n, a)| (n.trim(), a.trim()));
            let entry = format!("{host}/deskvm/v1/{alias}");
            bindings.push(ResourceBinding { name: name.into(), destination: entry.clone() });
            if hosts.contains(&entry) || hosts.len() >= 32 {
                return Err("Enter up to 32 distinct resource names.".into());
            }
            hosts.push(entry);
        }
        let route = Outbound { hosts, bindings, tools: vec![], local_vault, proxy, trusted_ca: String::new() };
        route.validate()?;
        self.outbound = Some(route);
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.env.len() > 16 || serde_json::to_vec(&self.env).map_or(true, |v|v.len()>2048) {
            return Err("Keep public settings under 2 KiB and at most 16 entries.".into());
        }
        for (key,value) in &self.env {
            if !["APP_", "PROJECT_", "WORKSPACE_"].iter().any(|p| key.starts_with(p) && key.len()>p.len())
                || key.len()>64 || !key.bytes().all(|c|c.is_ascii_uppercase() || c.is_ascii_digit() || c==b'_')
                || ["TOKEN", "PASSWORD", "SECRET", "CREDENTIAL", "PRIVATE_KEY", "API_KEY"].iter().any(|s|key.contains(s))
                || !super::tool::direct_key(key) || value.len()>256 || value.chars().any(char::is_control) {
                return Err("Use APP_, PROJECT_ or WORKSPACE_ names and short public values. Put credentials in vault bindings.".into());
            }
            if let Some(r)=&self.outbound && r.tools.iter().any(|t|
                 t.endpoints.contains_key(key) || t.brokered.as_ref().and_then(|b|b.endpoint_env.as_ref())==Some(key)
                 || t.deliveries().iter().any(|d|d.env.as_ref()==Some(key) || d.path_env.as_ref()==Some(key))) {
                return Err("Public settings cannot shadow a tool delivery.".into());
            }
        }
        if let Some(provider)=&self.vault_provider && (!matches!(provider.as_str(),"bitwarden"|"keeper")
            || !self.outbound.as_ref().is_some_and(|r|r.local_vault)) {
            return Err("A provider pin requires a local vault and either bitwarden or keeper.".into());
        }
        if let Some(guidance) = &self.guidance {
            guidance.validate()?;
        }
        if self.lightweight && self.outbound.is_some() {
            return Err("Lightweight workspaces require an offline policy.".into());
        }
        let minimum = if self.lightweight { 1 } else { 2 };
        if !(1..=4).contains(&self.cpus)
            || !(minimum..=4).contains(&self.memory_gib)
            || !(1..=600).contains(&self.max_command_seconds)
            || !(10..=86400).contains(&self.max_ttl_seconds)
        {
            return Err(format!("Choose 1–4 CPUs, {minimum}–4 GiB RAM, a 1–600 second command limit and a 10–86400 second session limit."));
        }
        if let Some(config) = &self.outbound {
            config.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceBinding {
    pub name: String,
    pub destination: String,
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outbound {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<ResourceBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<super::tool::Tool>,
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_vault: bool,
    pub proxy: Option<std::net::SocketAddr>,
    #[serde(default)]
    pub trusted_ca: String,
}
pub(crate) const LOCAL_VAULT: &str = "vault.deskvm.invalid";
impl Outbound {
    /// For display only. A request identifier is never proof of a grant.
    pub(crate) fn direct_summary(&self, request:&str, host:&str) -> Option<String> {
        let id = request.strip_prefix("owner-tool-").unwrap_or(request);
        let (index,_) = id.strip_prefix("direct-").or_else(|| id.strip_prefix("broker-"))?.split_once('-')?;
        let tool = self.tools.get(index.parse::<usize>().ok()?)?;
        let d=tool.deliveries().iter().find(|d|self.resolve_resource(&d.resource).ok()==Some(host))?;
        if let Some(b)=&tool.brokered {
            return Some(format!("Command · {}\nOne GET · https://{} · {} · read-only service",tool.argv.join(" "),tool.connect.first()?,b.auth));
        }
        let output=if let Some(env)=&d.env {format!("Environment · {env}")}
            else {format!("Temporary file · ~/{}",d.file.as_ref()?)};
        let targets=if tool.connect.is_empty(){"No network destinations".to_string()}
            else {format!("Destinations · {}",tool.connect.join(", "))};
        Some(format!("Command · {}\n{output}  ·  {targets}",tool.argv.join(" ")))
    }

    pub(crate) fn transport(&self) -> Result<String, String> {
        match self.proxy {
            Some(addr) if addr.ip().is_loopback() && addr.port()!=0 => Ok(addr.to_string()),
            None if self.local_vault => Ok("builtin".to_owned()),
            _ => Err("Choose the intended Mac loopback CONNECT proxy and port.".into())
        }
    }
    pub(crate) fn local_resource(&self, dest:&str) -> bool {
        self.local_vault && dest.split_once('/').is_some_and(|(host,_)| host == LOCAL_VAULT)
    }

    pub(crate) fn binding_name(&self, destination: &str) -> Option<&str> {
        self.bindings.iter().find(|b| b.destination == destination).map(|b| b.name.as_str())
    }

    pub(crate) fn resolve_resource(&self, name: &str) -> Result<&str, String> {
        self.bindings.iter()
            .find(|b| b.name == name && self.hosts.contains(&b.destination))
            .map(|b| b.destination.as_str())
            .ok_or_else(|| "This resource is outside the workspace profile.".into())
    }

    /// Only a reviewed plain DNS grant covers more than one path.
    pub(crate) fn permits(&self, grant: &str, host: &str, path: &str) -> bool {
        self.hosts.iter().any(|entry| entry == grant)
            && match grant.split_once('/') {
                Some((domain, resource)) => {
                    domain == host && path.strip_prefix('/') == Some(resource)
                }
                None => host == grant,
            }
    }

    fn validate(&self) -> Result<(), String> {
        self.transport()?;
        if self.local_vault && self.tools.iter().any(|t| t.deliveries().is_empty()) {
            return Err("Use Direct or Brokered commands with the local vault.".into());
        }
        if self.hosts.is_empty()
            || self.hosts.len() > 32
            || self.hosts.iter().any(|entry| {
                let Some((host, path)) = entry.split_once('/') else {
                    return !valid_host(entry);
                };
                (if self.local_vault { host != LOCAL_VAULT } else { !valid_host(host) })
                    || self.hosts.iter().any(|other| other == host)
                    || !path.strip_prefix("deskvm/v1/").is_some_and(valid_name)
            })
        {
            return Err("Use up to 32 exact DNS names or HOST/deskvm/v1/NAME resources. Keep a resource host separate from whole-host access.".into());
        }
        let mut names = std::collections::BTreeSet::new();
        let mut targets = std::collections::BTreeSet::new();
        for b in &self.bindings {
            if !valid_name(&b.name) || !names.insert(&b.name) || !targets.insert(&b.destination)
                || !b.destination.contains('/') || !self.hosts.contains(&b.destination)
            {
                return Err("Give each approved exact resource one distinct name (letters, numbers, hyphens and underscores, up to 64 characters).".into());
            }
        }
        if self.local_vault && (self.hosts.iter().any(|h| h.contains('/') && self.binding_name(h).is_none())
            || self.bindings.iter().any(|b| !self.local_resource(&b.destination))) {
            return Err("Name every local vault resource and keep gateway rules separate.".into());
        }
        super::tool::validate(self)?;
        if !self.trusted_ca.is_empty()
            && (self.trusted_ca.len() > 16384
                || !self
                    .trusted_ca
                    .trim()
                    .starts_with("-----BEGIN CERTIFICATE-----")
                || !self
                    .trusted_ca
                    .trim()
                    .ends_with("-----END CERTIFICATE-----")
                || self.trusted_ca.contains("PRIVATE KEY"))
        {
            return Err("Supply a PEM public CA certificate for this route.".into());
        }
        Ok(())
    }
}
pub(super) fn valid_host(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && suffix.len() >= 2
        && suffix.bytes().all(|b| b.is_ascii_lowercase())
        && !matches!(
            suffix,
            "localhost" | "local" | "internal" | "lan" | "onion" | "invalid" | "test" | "arpa"
        )
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_vault_transport_is_explicit_and_separate() {
        let mut p=WorkspacePolicy::default();
        assert!(p.development_resources("example.com","demo","").is_err());
        p.development_resources(LOCAL_VAULT,"demo=test","").unwrap();
        let mut r=p.outbound.unwrap();
        assert_eq!(r.transport().unwrap(),"builtin");
        assert!(r.local_resource(r.resolve_resource("demo").unwrap()));
        r.tools=serde_json::from_str(r#"[{"argv":["python3","test.py"],"approval":"ask","direct":[{"resource":"demo","env":"TEST_TOKEN"}]}]"#).unwrap();
        r.validate().unwrap();
        let host=&r.bindings[0].destination;
        assert!(r.direct_summary("direct-0-nonce",host).unwrap().contains("python3 test.py"));
        assert!(r.direct_summary("owner-tool-direct-0-nonce",host).unwrap().contains("TEST_TOKEN"));
        assert!(r.direct_summary("direct-1-nonce",host).is_none());
        assert!(r.direct_summary("direct-0-nonce","example.org").is_none());
        r.proxy=Some("127.0.0.1:9876".parse().unwrap());
        assert_eq!(r.transport().unwrap(),"127.0.0.1:9876");
        r.local_vault=false;
        assert!(r.validate().is_err());
        r.local_vault=true;
        r.hosts.push("example.org/deskvm/v1/test".into());
        assert!(r.validate().is_err());
        r.hosts.pop();
        r.tools[0].direct.clear();
        assert!(r.validate().is_err());
    }

    #[test]
    fn exact_resource_is_bound_to_both_policy_and_grant() {
        let alias = "gw.example.org/deskvm/v1/packages";
        let mut r = Outbound {
            bindings: vec![], tools: vec![],
            hosts: vec![alias.into(), "gw.example.org/deskvm/v1/logs".into(), "example.net".into()],
            local_vault: false, proxy: Some("127.0.0.1:8080".parse().unwrap()),
            trusted_ca: String::new(),
        };
        r.validate().unwrap();
        assert!(r.permits(alias, "gw.example.org", "/deskvm/v1/packages"));
        assert!(r.permits("example.net", "example.net", "/anything"));
        for path in ["/", "/deskvm/v1/packages?x", "/deskvm/v1/logs", "//deskvm/v1/packages"] {
            assert!(!r.permits(alias, "gw.example.org", path));
        }
        assert!(!r.permits("gw.example.org", "gw.example.org", "/deskvm/v1/packages"));
        assert!(!r.permits(alias, "example.net", "/deskvm/v1/packages"));
        for invalid in ["", "/", "/deskvm/v1/", "/deskvm/v1/a/b", "/other/x", "/deskvm/v1/x?y",
                        "/deskvm/v1/%2f", "/deskvm/v1/.", "/deskvm/v1/*"] {
            r.hosts.push(format!("gw.example.org{invalid}"));
            assert!(r.validate().is_err());
            r.hosts.pop();
        }
    }

    #[test]
    fn light_is_explicit_offline_and_backward_compatible() {
        let mut policy: WorkspacePolicy = serde_json::from_str("{}").unwrap();
        assert!(!policy.lightweight);
        assert!(serde_json::to_value(&policy).unwrap().get("lightweight").is_none());
        policy.memory_gib = 1;
        assert!(policy.validate().is_err());
        policy.lightweight = true;
        policy.validate().unwrap();
        assert!(!policy.browser);
        policy.browser = true;
        policy.validate().unwrap();
        policy.outbound = Some(serde_json::from_str(
            r#"{"hosts":["example.com"],"proxy":"127.0.0.1:8080"}"#,
        ).unwrap());
        assert!(policy.validate().unwrap_err().contains("offline"));
        policy.outbound = None;
        for invalid in [0, 5] {
            policy.memory_gib = invalid;
            assert!(policy.validate().is_err());
        }
    }
}
