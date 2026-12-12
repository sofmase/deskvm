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
    pub outbound: Option<Outbound>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<super::templates::Identity>,
}
impl Default for WorkspacePolicy {
    fn default() -> Self {
        Self {
            cpus: 2,
            memory_gib: 2,
            max_command_seconds: 600,
            max_ttl_seconds: 86400,
            read_only: false,
            browser: false,
            outbound: None,
            template: None,
        }
    }
}
impl WorkspacePolicy {
    pub(super) fn validate(&self) -> Result<(), String> {
        if !(1..=4).contains(&self.cpus)
            || !(2..=4).contains(&self.memory_gib)
            || !(1..=600).contains(&self.max_command_seconds)
            || !(10..=86400).contains(&self.max_ttl_seconds)
        {
            return Err("Choose 1–4 CPUs, 2–4 GiB RAM, a 1–600 second command limit and a 10–86400 second session limit.".into());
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
