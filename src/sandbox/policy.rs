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
}
impl Default for WorkspacePolicy {
    fn default() -> Self {
        Self {
            cpus: 2,
            memory_gib: 2,
            max_command_seconds: 600,
            max_ttl_seconds: 86400,
            read_only: false,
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
        Ok(())
    }
}
