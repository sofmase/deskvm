//! One vault console can serve one controller of one run. Only the owner app
//! publishes a live receipt. The VM worker still needs a consumed tool grant.
pub(crate) mod broker;
use super::*;
use crate::sandbox::sessions::{self, Session};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

type Result<T> = std::result::Result<T, String>;
const UNAVAILABLE: &str = "Connect the local vault for this run in Run details.";
static ACTIVE: Mutex<Option<PathBuf>> = Mutex::new(None);

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(crate) fn eligible(s: &Session) -> bool {
    s.profile == "approved_https"
        && s.phase == "ready"
        && s.expires > now()
        && !s.deadlines.closed()
        && matches!(s.owner.as_str(), "agent" | "human")
        && s.policy
            .outbound
            .as_ref()
            .is_some_and(|r| r.local_vault && !r.tools.is_empty())
}

fn scope(s: &Session) -> String {
    sessions::digest(
        json!([s.session, s.run, s.client, s.version, s.owner])
            .to_string()
            .as_bytes(),
    )
}

fn location(key: &str) -> PathBuf {
    crate::vms_root()
        .join(".workspaces")
        .join(format!("vault-{key}"))
}

#[derive(Serialize, serde::Deserialize)]
struct Receipt {
    owner_pid: u32,
    sid: String,
    identity: String,
    until: i64,
}

fn read(path: &std::path::Path, time: i64) -> Option<Receipt> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    // A stale file after an app exit can never reactivate a console.
    // Readers must never appear to each other as an active writer on a stale file.
    let held = |f: &File| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock));
    if !held(&file) {
        return None;
    }
    let mut data = String::new();
    Read::by_ref(&mut file)
        .take(1024)
        .read_to_string(&mut data)
        .ok()?;
    let r: Receipt = serde_json::from_str(&data).ok()?;
    use std::os::unix::fs::MetadataExt;
    let current = fs::symlink_metadata(path).ok()?;
    let opened = file.metadata().ok()?;
    if !current.is_file()
        || opened.ino() != current.ino()
        || opened.dev() != current.dev()
        || r.owner_pid == 0
        || r.owner_pid > i32::MAX as u32
        || unsafe { libc::kill(r.owner_pid as i32, 0) } != 0
        || !held(&file)
    {
        return None;
    }
    (r.until > time && hex(&r.sid, 32)).then_some(r)
}

pub(crate) fn activation(s: &Session) -> Option<String> {
    eligible(s)
        .then(|| read(&location(&scope(s)), now()))?
        .map(|r| r.sid)
}
pub(crate) fn connected(s: &Session) -> bool {
    activation(s).is_some()
}

pub(super) fn disconnect() {
    if let Some(file) = ACTIVE.lock().unwrap().take() {
        let _ = fs::remove_file(file);
    }
}

struct Published {
    _lock: File,
}
impl Drop for Published {
    fn drop(&mut self) {
        disconnect();
        let _ = self._lock.unlock();
    }
}

fn publish(path: PathBuf, receipt: Receipt) -> Result<Published> {
    let mut active = ACTIVE.lock().unwrap();
    check()?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| UNAVAILABLE)?;
    file.try_lock().map_err(|_| UNAVAILABLE)?;
    file.set_len(0).map_err(|_| UNAVAILABLE)?;
    file.write_all(&serde_json::to_vec(&receipt).map_err(|_| UNAVAILABLE)?)
        .map_err(|_| UNAVAILABLE)?;
    *active = Some(path);
    Ok(Published { _lock: file })
}

pub(crate) fn start(_ticket: Ticket, provider: Provider, s: Session) -> Result<()> {
    if s.policy.vault_provider.as_deref().is_some_and(|expected|expected != provider.id()) {
        return Err("The selected vault does not match the reviewed workspace provider.".into());
    }
    let key = scope(&s);
    let current = || {
        sessions::library_session(&s.session).is_ok_and(|row| eligible(&row) && scope(&row) == key)
    };
    if !current() {
        return Err(UNAVAILABLE.into());
    }
    let route = s.policy.outbound.as_ref().ok_or(UNAVAILABLE)?;
    route.transport()?;
    let mut rules = BTreeMap::<String, Vec<serde_json::Value>>::new();
    for (index, tool) in route.tools.iter().enumerate() {
        for d in tool.deliveries() {
            let dest = route.resolve_resource(&d.resource)?;
            let alias = dest.rsplit('/').next().ok_or(UNAVAILABLE)?;
            rules.entry(alias.to_owned()).or_default().push(json!({
                "argv":tool.argv, "approval":tool.approval, "connect":tool.connect, "index":index,
                "brokered":tool.brokered.as_ref().map(|b|json!({"auth":b.auth,"username":b.username}))
            }));
        }
    }
    let expires = s.expires.min(s.deadlines.cutoff());
    // Stable only for this reviewed connection, project, controller type and policy.
    let pairing = sessions::digest(
        json!([
            "local-vault-v1",
            s.client,
            s.project,
            s.baseline,
            s.owner,
            s.policy
        ])
        .to_string()
        .as_bytes(),
    );
    let config = json!({"provider":provider.id(),"mode":"direct","scope":key,"pairing":pairing,
        "project":s.project,"run":s.run,"controller":s.owner,"version":s.version,
        "expires":expires,"rules":rules,"trusted_ca":route.trusted_ca});
    let source = launch_source(provider, config.to_string())?;
    let result = (|| {
        let mut receipt = None;
        let start = Instant::now();
        while current() && start.elapsed() < Duration::from_secs(900) {
            let status = source.run(
                r#"cd "$d"
if test -f closed || test -f cancel; then echo closed
elif test -S issuer.sock && test -f ready; then cat ready
else echo preparing; fi"#,
                8,
            )?;
            match status.as_str() {
                "closed" => break,
                "preparing" if receipt.is_none() => {}
                "preparing" => break,
                _ if receipt.is_none() => {
                    let until = status.parse::<i64>().map_err(|_| UNAVAILABLE)?;
                    if until <= now() || until > expires || until > now() + 910 || !current() {
                        break;
                    }
                    receipt = Some(publish(
                        location(&key),
                        Receipt {
                            owner_pid: std::process::id(),
                            sid: source.sid.clone(),
                            identity: source.identity.clone(),
                            until,
                        },
                    )?);
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(1250));
        }
        drop(receipt);
        Ok(())
    })();
    source.finish();
    result
}

// Called only by egress after the policy, grant and recipient checks. The
// issuer socket lives inside the vault guest. No Mac port or credential file.
pub(crate) fn deliver(
    s: &Session,
    version: i64,
    expires: i64,
    dest: &str,
    public: &str,
    sid: &str,
) -> Result<Vec<u8>> {
    if !eligible(s) || s.version != version || !hex(public, 64) || expires <= now() {
        return Err(UNAVAILABLE.into());
    }
    let route = s.policy.outbound.as_ref().ok_or(UNAVAILABLE)?;
    if !route.local_resource(dest) || route.binding_name(dest).is_none() {
        return Err(UNAVAILABLE.into());
    }
    let key = scope(s);
    let r = read(&location(&key), now())
        .filter(|r| r.sid == sid)
        .ok_or(UNAVAILABLE)?;
    let source = Guest {
        name: NAME.into(),
        sid: r.sid,
        identity: r.identity,
    };
    let request = json!({"scope":key,"alias":dest.rsplit('/').next().ok_or(UNAVAILABLE)?,
        "recipient":public,"expires":expires.min(r.until)});
    let packet = source
        .run(
            &format!(
                r#"cd "$d"
test -S issuer.sock && test -f ready && test ! -f cancel || exit 1
/usr/bin/python3 -I issuer.py <<'DESKVM_REQUEST'
{request}
DESKVM_REQUEST
"#
            ),
            40,
        )
        .map_err(|_| "Local vault unavailable. Check the selection and sign-in in the vault VM.")?;
    if !hex(&packet, 8312) || activation(s).as_deref() != Some(sid) || expires <= now() {
        return Err(UNAVAILABLE.into());
    }
    Ok(packet.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_receipt_requires_a_live_owner_and_bounded_time() {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).unwrap();
        let path =
            std::env::temp_dir().join(format!("deskvm-local-{}", super::super::super::hex(&bytes)));
        let mut file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let r = Receipt {
            owner_pid: std::process::id(),
            sid: "a".repeat(32),
            identity: "synthetic".into(),
            until: 100,
        };
        file.write_all(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert!(read(&path, 90).is_none());
        file.try_lock().unwrap();
        assert_eq!(read(&path, 90).unwrap().sid, r.sid);
        assert!(read(&path, 100).is_none());
        // An inherited descriptor must not extend normal owner shutdown.
        let inherited = file.try_clone().unwrap();
        file.unlock().unwrap();
        drop(file);
        assert!(read(&path, 90).is_none());
        drop(inherited);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..128 {
                        assert!(read(&path, 90).is_none());
                    }
                });
            }
        });
        fs::remove_file(path).unwrap();
    }
}
