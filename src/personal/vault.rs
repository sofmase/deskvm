//! The Mac coordinates a single interactive handoff. It sees the selected VM,
//! the provider, public key and an opaque envelope. It is still a trusted admin.
use super::{App, Template};
use crate::{Config, apps::mac_apps, ops};
use serde::Serialize;
use serde_json::json;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) mod local;

pub const NAME: &str = "deskvm-vault";
pub const CONSOLE: &str = r#"foot -T "DeskVM Vault" sh -c 'umask 077
cd "/run/user/$(id -u)" || exit 1
echo "DeskVM Vault    /    Choose Vaults in Workspaces to connect."
echo "Waiting for a request. First setup can take several minutes."
for i in $(seq 1 600); do
    if mv deskvm-vault-start "deskvm-start-$$" 2>/dev/null; then
        read -r sid < "deskvm-start-$$"
        unlink "deskvm-start-$$"
        case "$sid" in *[!0-9a-f]*|"") exit 1;; esac
        (cd "deskvm-$sid" && /bin/sh begin "$sid")
        printf "\033[3J\033[2J\033[H"
        echo "Session closed. Choose Vaults on the Mac for another request."
        echo "You can close this window."

    fi
    sleep 1
done'"#;

const SETUP: &str = include_str!("../../guest/personal-vault/setup.sh");
const CHANNEL: &str = include_str!("../../guest/personal-vault/channel.py");
const PROVIDERS: &str = include_str!("../../guest/personal-vault/providers.py");
const PICKER: &str = include_str!("../../guest/personal-vault/picker.py");
const RECEIVE: &str = include_str!("../../guest/personal-vault/receive.py");
const BEGIN: &str = r#"set -eu
trap 'touch closed' EXIT
trap 'exit 1' HUP INT TERM
test ! -f cancel || exit 1
provider=$(cat provider)
echo "Preparing $provider in the vault VM. First use installs the official client."
if ! sh setup.sh "$provider" > /dev/null 2>&1; then
    echo "Client setup failed. Check network, package availability and free space. Retry from Vaults."
    sleep 8
    exit 1
fi
test ! -f cancel || exit 1
python=/usr/bin/python3
if [ "$provider" = keeper ]; then python="$HOME/.local/share/deskvm-vault/kc-18.1.12/bin/python"; fi
"$python" -I picker.py "$1"
"#;
static BUSY: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}
pub fn cancel() {
    CANCEL.store(true, Ordering::Release);
    local::disconnect();
}
pub struct Ticket(());
impl Ticket {
    pub fn acquire() -> Result<Self, String> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err("Finish the current vault request first.".into());
        }
        CANCEL.store(false, Ordering::Release);
        Ok(Self(()))
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release)
    }
}
fn check() -> Result<(), String> {
    if CANCEL.load(Ordering::Acquire) {
        return Err("Vault request canceled.".into());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Provider {
    Bitwarden,
    Keeper,
    Sample,
}
impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            Self::Bitwarden => "bitwarden",
            Self::Keeper => "keeper",
            Self::Sample => "sample",
        }
    }
}

#[derive(Clone, Serialize, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub identity: String,
    pub label: String,
    pub host: String,
    pub kind: &'static str,
}
impl Target {
    fn kind_for(t: &Template) -> Result<&'static str, String> {
        t.validate()?;
        match t.app {
            App::Browser if !t.site().is_empty() => Ok("browser"),
            App::Terminal if t.binding().is_none() => Ok("terminal"),
            _ => Err(
                "Use a dedicated browser with an HTTPS start host or an unbound personal terminal."
                    .into(),
            ),
        }
    }
    pub fn load(name: &str) -> Result<Self, String> {
        let t = super::get(name)?;
        let kind = Self::kind_for(&t)?;
        Ok(Self {
            name: name.into(),
            identity: super::instance(name)?,
            label: t.label.clone(),
            host: t.site().into(),
            kind,
        })
    }
    pub fn current(&self) -> bool {
        Self::load(&self.name).as_ref() == Ok(self)
    }
}

struct Guest {
    name: String,
    identity: String,
    sid: String,
}
impl Guest {
    fn config(&self) -> Result<Config, String> {
        if super::instance(&self.name)? != self.identity {
            return Err("The workspace changed. Start again.".into());
        }
        Config::load(&self.name)
    }
    fn open(&self) -> Result<(), String> {
        check()?;
        let cfg = self.config()?;
        mac_apps::open_personal(
            &self.name,
            cfg.personal.as_ref().ok_or("Missing personal app.")?.id(),
        )?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(240) {
            check()?;
            if crate::send(&format!("apps {}", self.name)).is_some_and(|s| {
                s.lines().any(|l| {
                    l.split_once('\t')
                        .is_some_and(|(n, _)| n.parse::<u32>().is_ok())
                })
            }) {
                self.config()?;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(650));
        }
        Err("The workspace did not open. Check the VM and retry.".into())
    }
    fn run(&self, script: &str, timeout: u64) -> Result<String, String> {
        check()?;
        let prefix = format!(
            "set -eu\numask 077\ncd /run/user/$(id -u)\nsid={}\nd=deskvm-$sid\n",
            self.sid
        );
        let result = ops::ssh_run(
            &self.config()?,
            &(prefix + script),
            Duration::from_secs(timeout),
        )
        .map_err(|_| "The guest could not complete this step. Check the VM and its connection.")?;
        self.config()?;
        check()?;
        Ok(result.trim_end().into())
    }
    fn install(&self, files: &[(&str, &str)]) -> Result<(), String> {
        let mut s = String::from("mkdir -m 700 \"$d\"\ncd \"$d\"\n");
        for (name, body) in files {
            s.push_str(&format!(
                "cat > {name} <<'DESKVM_FILE'\n{body}\nDESKVM_FILE\n"
            ))
        }
        self.run(&s, 35).map(|_| ())
    }
    fn put(&self, name: &str, value: &str) -> Result<(), String> {
        let script = format!(
            r#"cd "$d"
test ! -f cancel
cat > {name}.part <<'DESKVM_FILE'
{value}
DESKVM_FILE
mv {name}.part {name}
"#
        );
        self.run(&script, 12).map(|_| ())
    }
    fn wait(&self, file: &str, seconds: u64) -> Result<String, String> {
        let start = Instant::now();
        let command = format!(
            r#"cd "$d"
for i in $(seq 1 12); do
    if test -f {file}; then cat {file}; exit 0; fi
    if test -f closed || test -f cancel; then echo closed; exit 0; fi
    sleep .25
done
echo waiting"#
        );
        while start.elapsed() < Duration::from_secs(seconds) {
            match self.run(&command, 15)?.as_str() {
                "closed" => return Err("Vault request closed.".into()),
                "waiting" => continue,
                value => return Ok(value.into()),
            }
        }
        Err("Vault request expired. Start again.".into())
    }
    fn finish(&self) {
        if let Ok(cfg) = self.config() {
            let _ = ops::ssh_run(
                &cfg,
                &format!(
                    r#"cd /run/user/$(id -u)/deskvm-{} || exit 0
touch cancel
if [ -f packet ]; then unlink packet; fi"#,
                    self.sid
                ),
                Duration::from_secs(5),
            );
        }
    }
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn choose(
    selection: &str,
    targets: &[Target],
    fixed: bool,
    create: impl FnOnce(bool) -> Result<Target, String>,
) -> Result<Target, String> {
    let target = match selection {
        "browser" | "terminal" if !fixed => create(selection == "browser")?,
        _ => {
            let idx = selection
                .parse::<usize>()
                .map_err(|_| "Unknown destination.")?;
            if idx.to_string() != selection || (fixed && idx != 0) {
                return Err("Unexpected workspace.".into());
            }
            targets.get(idx).ok_or("Invalid destination.")?.clone()
        }
    };
    if !target.current() {
        return Err("Destination changed. Select it again.".into());
    }
    Ok(target)
}

fn launch_source(provider: Provider, config: String) -> Result<Guest, String> {
    if !crate::vm_path(NAME).exists() {
        let t = Template {
            app: App::Vault,
            ..Template::browser("DeskVM Vault", None)
        };
        super::create_app(NAME, &t)?;
    }
    if !super::get(NAME).is_ok_and(|t| t.is_vault()) {
        return Err(
            "The name deskvm-vault is already in use. No other VM can act as the vault.".into(),
        );
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Could not start a new request.")?;
    let sid = super::hex(&random);
    let source = Guest {
        name: NAME.into(),
        identity: super::instance(NAME)?,
        sid: sid.clone(),
    };
    source.open()?;
    source.install(&[
        ("channel.py", CHANNEL),
        ("providers.py", PROVIDERS),
        ("picker.py", PICKER),
        ("broker.py", include_str!("../../guest/personal-vault/broker.py")),
        ("issuer.py", include_str!("../../guest/personal-vault/issuer.py")),
        ("setup.sh", SETUP),
        ("provider", provider.id()),
        ("config", &config),
        ("begin", BEGIN),
    ])?;
    if let Err(e) = source.run(
        "echo \"$sid\" > \"$d/pending\"\nmv \"$d/pending\" deskvm-vault-start",
        10,
    ) {
        source.finish();
        return Err(e);
    }
    Ok(source)
}

pub fn start(
    _ticket: Ticket,
    provider: Provider,
    selected: Option<Target>,
    create: impl FnOnce(bool) -> Result<Target, String>,
    launch: impl FnOnce(&Target, &str) -> Result<(), String>,
) -> Result<(), String> {
    let fixed = selected.is_some();
    let targets: Vec<_> = match selected {
        Some(t) if t.current() => vec![t],
        Some(_) => return Err("Workspace changed.".into()),
        None => crate::list_vms()
            .iter()
            .filter_map(|n| Target::load(n).ok())
            .collect(),
    };
    let config =
        json!({"targets":targets,"workspace_first":fixed,"provider":provider.id()}).to_string();
    let source = launch_source(provider, config)?;
    let sid = source.sid.clone();
    let mut destination = None;
    let result = (|| {
        let selection = source.wait("selection", 900)?;
        let target = choose(&selection, &targets, fixed, create)?;
        let guest = destination.insert(Guest {
            name: target.name.clone(),
            identity: target.identity.clone(),
            sid: sid.clone(),
        });
        guest.open()?;
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Check the Mac clock.")?
            .as_secs()
            + 360;
        let context = json!({"id":sid,"target":target,"expires":expires});
        guest.install(&[
            ("channel.py", CHANNEL),
            ("receive.py", RECEIVE),
            ("setup.sh", SETUP),
            ("context", &context.to_string()),
        ])?;
        guest.run(
            &format!("cd \"$d\"\nsh setup.sh {} >/dev/null 2>&1", target.kind),
            180,
        )?;
        launch(&target, &sid)?;
        let public = guest.wait("public", 30)?;
        if !hex(&public, 64) {
            return Err("Invalid destination key.".into());
        }
        source.put(
            "offer",
            &json!({"context":context,"public":public}).to_string(),
        )?;
        let envelope = source.wait("packet", 175)?;
        if !hex(&envelope, 8312) {
            return Err("Invalid encrypted response.".into());
        }
        guest.put("packet", &envelope)?;
        if guest.wait("receipt", 15).as_deref() != Ok("received") {
            return Err("Delivery uncertain. Check the destination before retrying.".into());
        }
        source.put("receipt", "received")?;
        // Wait for acknowledgement before disarming the request.
        let _ = source.wait("closed", 10);
        Ok(())
    })();
    source.finish();
    if let Some(guest) = destination {
        guest.finish();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclude_other_workspaces() {
        for t in [
            Template::browser("Blank", None),
            Template::terminal("Check", Some(("ssh", "health"))),
            Template {
                app: App::Vault,
                ..Template::browser("Vault", None)
            },
        ] {
            assert!(Target::kind_for(&t).is_err())
        }
        assert_eq!(
            Target::kind_for(&Template::browser("Work", Some("example.org"))).unwrap(),
            "browser"
        );
        assert_eq!(
            Target::kind_for(&Template::terminal("Work", None)).unwrap(),
            "terminal"
        );
    }
    #[test]
    fn no_redirect_on_fixed_target() {
        for s in ["terminal", "browser", "-1", "01", "+0", "1", "0; date"] {
            assert!(choose(s, &[], true, |_| panic!("unexpected create")).is_err());
        }
        assert!(!hex("hello", 5));
        assert!(!hex("ffff\n", 4));
    }
}
