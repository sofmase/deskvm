//! The caller selects a provisioned VM. Its own SSH alias and key, not a Mac agent,
//! identify the requester. An administrator separately pins the template at the service.
use crate::{Config, ops};
use serde::Deserialize;
use std::time::Duration;
pub(crate) mod console;

pub(crate) fn name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn request_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn message(share: &str, pin: &str, action: &[&str]) -> Result<String, String> {
    let mut msg = match action {
        ["request"] => serde_json::json!({"op":"request","share": share}),
        [op @ ("use" | "status"), id] if request_id(id) => {
            serde_json::json!({"op":op,"request":id})
        }
        _ => return Err("Use request, status ID or use ID.".into()),
    };
    msg["template"] = pin.into();
    Ok(msg.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request: String,
    state: String,
    expires_at: Option<u64>,
}
fn parse(raw: &str, action: &[&str]) -> Result<String, String> {
    let invalid = "Unexpected access service response.";
    let response: Reply = serde_json::from_str(raw).map_err(|_| invalid)?;
    let mut value = serde_json::json!({"state":response.state});
    if !matches!(
        response.state.as_str(),
        "pending"
            | "consent_required"
            | "approved"
            | "denied"
            | "claimed"
            | "unknown"
            | "rotated"
            | "unavailable"
            | "expired"
            | "healthy"
            | "unhealthy"
    ) {
        return Err(invalid.into());
    }
    if !request_id(&response.request) {
        return Err(invalid.into());
    }
    let state = response.state.as_str();
    let valid = match action {
        ["request"] => matches!(state, "pending" | "consent_required" | "approved") && response.expires_at.is_some(),
        ["status", id] => response.request == *id,
        ["use", id] => {
            response.request == *id
                && matches!(
                    state,
                    "healthy" | "unhealthy" | "unknown" | "expired" | "rotated" | "unavailable"
                )
        }
        _ => false,
    };
    if !valid {
        return Err(invalid.into());
    }
    value["request"] = response.request.into();
    if let Some(t) = response.expires_at {
        value["expires_at"] = t.into()
    }
    Ok(value.to_string())
}

pub(crate) fn run(
    cfg: &Config,
    alias: &str,
    share: &str,
    pin: &str,
    action: &[&str],
) -> Result<String, String> {
    if !name(alias)
        || !name(share)
        || pin.len() != 64
        || !pin.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid workspace binding.".into());
    }
    let msg = message(share, pin, action)?;
    parse(&exchange(cfg, alias, &msg)?, action)
}

fn exchange(cfg: &Config, alias: &str, msg: &str) -> Result<String, String> {
    if !name(alias) || msg.contains(['\'', '\n', '\r']) || msg.len() > 1024 {
        return Err("Invalid access request.".into());
    }
    // No raw guest text is ever displayed. Keep stdout below the SSH pipe capacity.
    let script = format!(
        "set -o pipefail\nprintf '%s\\n' '{msg}' | timeout 42 ssh -T -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ClearAllForwardings=yes -o ConnectTimeout=6 -o ControlMaster=no -o ControlPath=none {alias} deskvm-access-v1 2>/dev/null | head -c 12289"
    );
    let raw=ops::ssh_run(cfg,&script,Duration::from_secs(50))
        .map_err(|_|"Could not confirm the result. Check workspace enrollment and request status before retrying.")?;
    if raw.len() > 12288 {
        return Err("Unexpected response size.".into());
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_input_is_not_an_operation() {
        for n in ["", "-proxy", "host.foo", "a b", "..", "a\n", "a;", "a'"] {
            assert!(!name(n))
        }
        assert!(name("staging-check"));
        for action in [
            &["approve", "abc"][..],
            &["use", "$USER"],
            &["request", "other"],
        ] {
            assert!(message("staging", "abc", action).is_err())
        }
    }
    #[test]
    fn only_bounded_outcomes_can_be_displayed() {
        let key = "f".repeat(32);
        let ok = serde_json::json!({"state":"healthy","request":key}).to_string();
        assert!(parse(&ok, &["use", &key]).is_ok());
        assert!(parse(&ok, &["request"]).is_err());
        assert!(parse(&ok, &["status", &"a".repeat(32)]).is_err());
        assert!(parse(r#"{"state":"healthy"}"#, &["use", &key]).is_err());
        let extra = serde_json::json!({"state":"healthy","request":key,"extra":"untrusted output"})
            .to_string();
        assert!(parse(&extra, &["use", &key]).is_err());
    }
}
