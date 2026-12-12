//! Mac-owner limits applied to a paired client and every one of its project copies.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WorkspacePolicy {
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
    pub(super) fn validate(&self) -> Result<(), String> {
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
pub(crate) struct Outbound {
    pub hosts: Vec<String>,
    pub proxy: std::net::SocketAddr,
    #[serde(default)]
    pub trusted_ca: String,
}
impl Outbound {
    fn validate(&self) -> Result<(), String> {
        if !self.proxy.ip().is_loopback() || self.proxy.port() == 0 {
            return Err("Choose the intended Mac loopback CONNECT proxy and port.".into());
        }
        if self.hosts.is_empty()
            || self.hosts.len() > 32
            || self.hosts.iter().any(|h| !valid_host(h))
        {
            return Err("Choose up to 32 exact public DNS host names.".into());
        }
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
fn valid_host(host: &str) -> bool {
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
