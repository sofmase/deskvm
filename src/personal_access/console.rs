//! Native review uses a different terminal from the requester. The SSH server assigns
//! authority. A template, an SSH alias or an API response cannot turn a check into a reviewer.
use super::{Config, Deserialize, exchange, name, request_id, run};
use crate::personal::Template;
use serde::Serialize;
use serde_json::{Value, json};

const INVALID: &str = "Unexpected access response. Check the service version and enrollment.";
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum View {
    Inbox,
    Consent,
    History,
    Shares,
}
impl View {
    fn key(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Consent => "consent",
            Self::History => "history",
            Self::Shares => "shares",
        }
    }
}
#[derive(Clone)]
pub(crate) struct Session {
    pub vm: String,
    pin: String,
    instance: String,
    pub subject: String,
    pub reviewer: Option<String>,
    pub view: View,
    pub offset: u32,
}
#[derive(Clone, Debug)]
pub(crate) enum Job {
    Refresh,
    Request,
    Use(String),
    Consent(String),
    Decline(String),
    Approve(String),
    Deny(String),
    Revoke(String, u32),
}
#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
    pub can_request: bool,
}
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    pub share: String,
    pub version: u32,
    pub state: String,
    pub operation: String,
    pub template_sha256: String,
    pub expires_at: u64,
    pub request: Option<String>,
    pub actor: Option<String>,
    pub on_behalf_of: Option<String>,
    pub target: Option<String>,
    pub provider: Option<String>,
    pub record: Option<String>,
    pub started_at: Option<u64>,
    pub decided_by: Option<String>,
    pub decided_at: Option<u64>,
}
fn valid(item: &Item, view: View, scope: Option<(&str, &str)>) -> bool {
    if !name(&item.share)
        || item.version == 0
        || item.operation != "health"
        || item.template_sha256.len() != 64
        || !item.template_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || item.expires_at == 0
        || item.expires_at > 253402300799
        || [
            item.actor.as_deref(),
            item.on_behalf_of.as_deref(),
            item.decided_by.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|v| !name(v))
    {
        return false;
    }
    if let Some((share, pin)) = scope {
        if item.share != share
            || item.template_sha256 != pin
            || view != View::History
            || item.target.is_some()
            || item.provider.is_some()
            || item.record.is_some()
            || item.decided_by.is_some()
            || item.decided_at.is_some()
        {
            return false;
        }
    } else {
        if view == View::Consent {
            return item.on_behalf_of.is_some()
                && item.actor.is_some()
                && item.actor != item.on_behalf_of
                && item.request.as_deref().is_some_and(request_id)
                && item.started_at.is_some_and(|v| v < item.expires_at)
                && item.state == "consent_required"
                && item.record.is_none() && item.provider.is_none()
                && item.decided_by.is_none() && item.decided_at.is_none()
                && item.target.as_deref().is_some_and(|target| {
                    target == "fixture://health" || (target.starts_with("https://")
                        && (9..=504).contains(&target.len())
                        && target[8..].bytes().all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b)))
                });
        }
        let Some(record) = item.record.as_deref() else {
            return false;
        };
        let Some(target) = item.target.as_deref() else {
            return false;
        };
        if !(1..=64).contains(&record.len())
            || !record
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return false;
        }
        match item.provider.as_deref() {
            Some("keeper" | "bitwarden")
                if target.starts_with("https://")
                    && target.len() <= 504
                    && target[8..]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b)) =>
            {
                ()
            }
            Some("fixture") if target == "fixture://health" => (),
            _ => return false,
        }
    }
    if view == View::Shares {
        return item.request.is_none()
            && item.actor.is_none()
            && matches!(item.state.as_str(), "active" | "expired");
    }
    item.request.as_deref().is_some_and(request_id)
        && item.actor.is_some()
        && item.started_at.is_some_and(|v| v < item.expires_at)
        && (view != View::Inbox || item.state == "pending")
        && matches!(
            item.state.as_str(),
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
                | "revoked"
        )
}
fn read_page(
    cfg: &Config,
    alias: &str,
    scope: Option<(&str, &str)>,
    view: View,
    offset: u32,
) -> Result<Page, String> {
    if offset > 1_000_000 {
        return Err("History offset out of range.".into());
    }
    let mut msg = json!({"op":"console","view":view.key(),"offset":offset});
    if let Some((share, pin)) = scope {
        msg["share"] = share.into();
        msg["template"] = pin.into();
    }
    let raw = exchange(cfg, alias, &msg.to_string())?;
    let page: Page = serde_json::from_str(&raw).map_err(|_| INVALID)?;
    if (scope.is_none() && page.can_request)
        || page.items.len() > 6
        || !page.items.iter().all(|i| valid(i, view, scope))
    {
        return Err(INVALID.into());
    }
    Ok(page)
}
pub(crate) fn mine(cfg: &Config, t: &Template, offset: u32) -> Result<String, String> {
    let (alias, share) = t.binding().ok_or(INVALID)?;
    let page = read_page(
        cfg,
        alias,
        Some((share, &t.digest())),
        View::History,
        offset,
    )?;
    serde_json::to_string(&page).map_err(|_| INVALID.into())
}
fn decision_message(view: View, job: &Job) -> Result<(Value, &'static str), String> {
    match (view, job) {
        (View::Consent, Job::Consent(id)) if request_id(id) =>
            Ok((json!({"op":"consent","request":id}), "pending")),
        (View::Consent, Job::Decline(id)) if request_id(id) =>
            Ok((json!({"op":"decline","request":id}), "denied")),
        (View::Inbox, Job::Approve(_) | Job::Deny(_)) | (View::Shares, Job::Revoke(_, _)) => owner_message(job),
        _ => Err("Open the appropriate review inbox first.".into()),
    }
}
fn owner_message(job: &Job) -> Result<(Value, &'static str), String> {
    match job {
        Job::Approve(id) if request_id(id) => {
            Ok((json!({"op":"approve","request":id}), "approved"))
        }
        Job::Deny(id) if request_id(id) => Ok((json!({"op":"deny","request":id}), "denied")),
        Job::Revoke(share, v) if name(share) && *v > 0 => {
            Ok((json!({"op":"revoke","share":share,"version":v}), "revoked"))
        }
        _ => Err("Only an explicit owner decision is allowed.".into()),
    }
}
impl Session {
    pub fn at(&self, view: View, offset: u32) -> Self {
        Self {
            view,
            offset,
            ..self.clone()
        }
    }
    pub fn new(
        vm: &str,
        t: &Template,
        reviewer: Option<String>,
        instance: String,
    ) -> Result<Self, String> {
        let view = match (&reviewer, t.binding()) {
            (Some(alias), None) if name(alias) && t.id() == "foot" => View::Inbox,
            (None, Some(_)) => View::History,
            _ => {
                return Err(
                    "Use a separate terminal for review and an enrolled check for requests.".into(),
                );
            }
        };
        Ok(Self {
            vm: vm.into(),
            pin: t.digest(),
            instance,
            subject: t
                .binding()
                .map(|(alias, share)| format!("Share {share} via guest SSH {alias}"))
                .unwrap_or_default(),
            reviewer,
            view,
            offset: 0,
        })
    }
    pub fn current(&self) -> bool {
        crate::personal::instance(&self.vm).is_ok_and(|id| id == self.instance)
    }
    pub fn perform(&self, job: Job) -> Result<(String, Page), String> {
        let cfg = Config::load(&self.vm)?;
        let t = cfg
            .personal
            .as_ref()
            .filter(|t| t.digest() == self.pin)
            .ok_or("Workspace changed. Reopen it.")?;
        if crate::send(&format!("status {}", self.vm))
            .is_none_or(|s| s.split_whitespace().next() != Some("running"))
        {
            return Err("Open this workspace, wait for Linux to start, then try again.".into());
        }
        if !self.current() {
            return Err("This workspace changed. Select it again.".into());
        }
        let mut result = String::new();
        let (alias, scope) = if let Some(alias) = &self.reviewer {
            if !matches!(job, Job::Refresh) {
                let (msg, expected) = decision_message(self.view, &job)?;
                let raw = exchange(&cfg, alias, &msg.to_string())?;
                let reply: Value = serde_json::from_str(&raw).map_err(|_| INVALID)?;
                let mut receipt = msg;
                receipt.as_object_mut().unwrap().remove("op");
                receipt["state"] = expected.into();
                if reply != receipt {
                    return Err(
                        "Decision not confirmed. Refresh before taking any further action.".into(),
                    );
                }
                result = format!("Decision recorded · {expected}");
            }
            (alias.as_str(), None)
        } else {
            let (alias, share) = t.binding().ok_or(INVALID)?;
            let raw = match job {
                Job::Request => Some(run(&cfg, alias, share, &self.pin, &["request"])?),
                Job::Use(key) => Some(run(&cfg, alias, share, &self.pin, &["use", &key])?),
                Job::Refresh => None,
                _ => return Err("A check workspace cannot review requests.".into()),
            };
            if let Some(data) = raw {
                let reply: Value = serde_json::from_str(&data).map_err(|_| INVALID)?;
                result = format!(
                    "{} · {}",
                    reply["state"].as_str().ok_or(INVALID)?,
                    reply["request"].as_str().ok_or(INVALID)?
                );
            }
            (alias, Some((share, self.pin.as_str())))
        };
        if !self.current() {
            return Err("Workspace changed. Check the outcome with the operator.".into());
        }
        match read_page(&cfg, alias, scope, self.view, self.offset) {
            Ok(page) => Ok((result, page)),
            Err(e) if !result.is_empty() => Err(format!(
                "{result}. Refresh failed. Check the service before retrying. {e}"
            )),
            Err(e) => Err(e),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delegated_consent_is_not_owner_approval() {
        let id = "b".repeat(32);
        let mut item:Item = serde_json::from_value(json!({"share":"test","version":1,"actor":"bot","on_behalf_of":"maya","state":"consent_required","operation":"health","template_sha256":"a".repeat(64),"request":id,"started_at":1,"expires_at":2,"target":"fixture://health"})).unwrap();
        assert!(valid(&item,View::Consent,None));
        assert!(!valid(&item,View::Inbox,None));
        item.record = Some("example".into());
        assert!(!valid(&item,View::Consent,None));
        let request = Job::Consent(id.clone());
        assert_eq!(decision_message(View::Consent,&request).unwrap().1,"pending");
        assert!(decision_message(View::Inbox,&request).is_err());
        assert!(decision_message(View::Consent,&Job::Approve(id)).is_err());
    }

    #[test]
    fn explicit_review_is_separate() {
        let check = Template::terminal("Check", Some(("service", "staging")));
        let owner = Template::terminal("Owner", None);
        assert!(Session::new("owner", &owner, Some("approver".into()), "test".into()).is_ok());
        assert!(Session::new("check", &check, Some("approver".into()), "test".into()).is_err());
        assert!(Session::new("owner", &owner, None, "test".into()).is_err());
        assert!(Session::new("check", &check, None, "test".into()).is_ok());
        assert!(owner_message(&Job::Use("a".repeat(32))).is_err());
        assert!(owner_message(&Job::Approve("bad".into())).is_err());
        assert_eq!(
            owner_message(&Job::Revoke("demo".into(), 3)).unwrap().0["version"],
            3
        );
    }
    #[test]
    fn console_checks_server_fields() {
        let mut item:Item=serde_json::from_value(json!({"share":"test","version":1,"actor":"maya","state":"pending","operation":"health","template_sha256":"a".repeat(64),"request":"b".repeat(32),"started_at":1,"expires_at":2,"provider":"fixture","record":"r","target":"fixture://health"})).unwrap();
        assert!(valid(&item, View::Inbox, None));
        assert!(!valid(
            &item,
            View::History,
            Some(("test", &"a".repeat(64)))
        ));
        item.target = Some("untrusted".into());
        assert!(!valid(&item, View::Inbox, None));
        item.target = None;
        item.provider = None;
        item.record = None;
        assert!(valid(&item, View::History, Some(("test", &"a".repeat(64)))));
        assert!(!valid(
            &item,
            View::History,
            Some(("wrong", &"a".repeat(64)))
        ));
    }
}
