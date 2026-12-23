//! VM operations that do not need the UI: talking to the guest over SSH, guest stats,
//! automatic port forwarding through gvproxy, snapshots, clones and growing the disk.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------------ SSH

/// The ssh control socket for the VM: one connection to the guest that every ssh command
/// shares (ControlMaster). Each new connection is a new logind session in the guest, and
/// systemd prints a line for every one on the console. Unix socket paths are limited to
/// 104 bytes and ssh adds a 17-character suffix while it sets one up, so a deep VM folder gets a
/// short path in /tmp instead.
pub(crate) fn ssh_control_path(cfg: &Config) -> String {
    let p = cfg.dir.join("ssh.ctl").display().to_string();
    if p.len() + 18 < 104 {
        return p;
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for b in p.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("/tmp/deskvm-{h:016x}.ctl")
}

/// Arguments for a non-interactive ssh into the guest. Commands share one connection per VM
/// (ControlMaster), kept for a minute after the last one; ServerAlive drops it soon after the
/// guest goes away (reboot, stop), and the next command opens a new one.
pub(crate) fn ssh_args(cfg: &Config) -> Vec<String> {
    let (host, port) = if cfg.ssh_port > 0 {
        ("127.0.0.1".to_string(), cfg.ssh_port.to_string())
    } else {
        (cfg.ip.clone(), "22".to_string())
    };
    vec![
        "-i".into(),
        cfg.dir.join("ssh_key").display().to_string(),
        "-o".into(),
        "StrictHostKeyChecking=no".into(),
        "-o".into(),
        "UserKnownHostsFile=/dev/null".into(),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=3".into(),
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}", ssh_control_path(cfg)),
        "-o".into(),
        "ControlPersist=60".into(),
        "-o".into(),
        "ServerAliveInterval=5".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        "-p".into(),
        port,
        format!("{}@{host}", cfg.ssh_user),
    ]
}

/// Run a shell script in the guest; gives up after `timeout`.
pub(crate) fn ssh_run(cfg: &Config, script: &str, timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("ssh")
        .args(ssh_args(cfg))
        .arg("bash -s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the guest did not answer".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("exit {}", out.status) } else { err })
    }
}

/// A .command file that opens Terminal with an ssh session into the guest.
pub(crate) fn open_terminal(cfg: &Config) -> Result<(), String> {
    if !crate::integrations::effective(cfg).ssh {
        return Err(format!("SSH access to {} is off in its settings (Sharing).", cfg.name));
    }
    let path = cfg.dir.join("Terminal.command");
    let mut args = ssh_args(cfg);
    if let Some(i) = args.iter().position(|a| a == "BatchMode=yes") {
        args.drain(i - 1..=i);
    }
    let cleaned: Vec<String> = args.iter().map(|arg| shell_arg(arg)).collect();
    // Terminal.app can export the macOS locale "UTF-8", which Linux does not recognize.
    // Let the guest choose its locale in that case and keep forwarding other locales.
    std::fs::write(&path, format!(
        "#!/bin/sh\nif [ \"${{LC_CTYPE:-}}\" = UTF-8 ]; then unset LC_CTYPE; fi\nclear\nexec ssh {}\n",
        cleaned.join(" ")
    )).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .map_err(|e| e.to_string())?;
    run(Command::new("open").arg(&path)).map(|_| ())
}

fn shell_arg(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn ssh_command_line(cfg: &Config) -> String {
    let executable = crate::cli::executable().map(|p| shell_arg(&p.to_string_lossy())).unwrap_or_else(|_| "deskvm".into());
    format!("{executable} ssh {}", shell_arg(&cfg.name))
}

// ------------------------------------------------------------------ guest stats

#[derive(Clone, Default)]
pub(crate) struct GuestInfo {
    pub(crate) os: String,
    pub(crate) kernel: String,
    pub(crate) uptime: String,
    pub(crate) cpus: u32,
    pub(crate) load1: f64,
    pub(crate) mem_total: u64,
    pub(crate) mem_used: u64,
    pub(crate) disk_total: u64,
    pub(crate) disk_used: u64,
    /// Listening TCP ports reachable from outside the guest, with the process name.
    pub(crate) ports: Vec<(u16, String)>,
    pub(crate) updated: Option<Instant>,
    pub(crate) error: Option<String>,
    /// The first install (cloud-init), while it runs.
    pub(crate) install: Option<crate::firstboot::Report>,
    /// A desktop session (Plasma, GNOME) is running.
    pub(crate) desktop: bool,
    pub(crate) plasma: crate::debian::Plasma,
    pub(crate) debian_base: bool,
    pub(crate) screen_locked: bool,
    locker_owner: Option<String>,
    pub(crate) craterline_runtime: bool,
}

impl GuestInfo {
    /// Names the guest's desktop session (the bus name of its screen locker, which KWin
    /// owns): it changes when KWin starts again. Empty when unknown.
    pub(crate) fn session(&self) -> &str {
        self.locker_owner.as_deref().unwrap_or("")
    }
}

#[derive(Clone, PartialEq)]
pub(crate) enum Forward {
    Active,
    HostBusy,
    Failed(String),
}

static GUEST: Mutex<BTreeMap<String, GuestInfo>> = Mutex::new(BTreeMap::new());
static WATCH: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static WATCH_APPS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static FORWARDS: Mutex<BTreeMap<String, BTreeMap<u16, Forward>>> = Mutex::new(BTreeMap::new());

pub(crate) fn guest_info(name: &str) -> Option<GuestInfo> {
    GUEST.lock().unwrap().get(name).cloned()
}

pub(crate) fn guest_screen_locked(name: &str) -> bool {
    GUEST.lock().unwrap().get(name).is_some_and(|g| g.error.is_none() && g.screen_locked)
}

pub(crate) fn forwards(name: &str) -> BTreeMap<u16, Forward> {
    FORWARDS.lock().unwrap().get(name).cloned().unwrap_or_default()
}

/// The VMs the monitor polls (the running ones).
pub(crate) fn watched() -> Vec<String> {
    WATCH.lock().unwrap().iter().cloned().collect()
}

/// Which VMs the monitor should poll (the running ones).
pub(crate) fn set_watched(names: BTreeSet<String>, apps: BTreeSet<String>) {
    let mut w = WATCH.lock().unwrap();
    for gone in w.difference(&names) {
        GUEST.lock().unwrap().remove(gone);
        FORWARDS.lock().unwrap().remove(gone);
        AUDIO_CHECKED.lock().unwrap().remove(gone);
        crate::audio::stop(gone);
        GAMES.lock().unwrap().remove(gone);
        crate::keyboard_language::forget(gone);
        close_ssh(gone);
    }
    *w = names;
    *WATCH_APPS.lock().unwrap() = apps;
}

const STATS_SCRIPT: &str = r#"
. /etc/os-release 2>/dev/null; echo "os=$PRETTY_NAME"
echo "kernel=$(uname -r)"
echo "uptime=$(uptime -p 2>/dev/null | sed 's/^up //')"
echo "cpus=$(nproc)"
echo "load=$(cut -d' ' -f1 /proc/loadavg)"
free -b | awk '/^Mem:/ {print "mem=" $2 " " $3}'
df -B1 --output=size,used / | awk 'NR==2 {print "disk=" $1 " " $2}'
sudo -n ss -tlnpH 2>/dev/null | awk '{print "port=" $4 " " $6}'
"#;

/// Close the VM's shared ssh connection (the VM stopped or is pausing), in the background.
fn close_ssh(name: &str) {
    let Ok(cfg) = Config::load(name) else { return };
    if !std::path::Path::new(&ssh_control_path(&cfg)).exists() {
        return;
    }
    std::thread::spawn(move || {
        let mut args = ssh_args(&cfg);
        let dest = args.pop().unwrap_or_default();
        let _ = Command::new("ssh")
            .args(&args)
            .args(["-O", "exit", &dest])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

fn parse_stats(text: &str, guest_ip: &str) -> GuestInfo {
    let mut g = GuestInfo::default();
    let mut ports = BTreeMap::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        if crate::firstboot::parse_line(&mut g.install, k, v) {
            continue;
        }
        let mut nums = v.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
        match k {
            "os" => g.os = v.to_string(),
            "kernel" => g.kernel = v.to_string(),
            "desktop" => g.desktop = v.trim() == "1",
            "debian_base" => g.debian_base = v == "1",
            "screen_locked" => g.screen_locked = v == "1",
            "locker_owner" => g.locker_owner = Some(v.to_string()),
            "craterline_runtime" => g.craterline_runtime = v == "1",
            "plasma" => {
                use crate::debian::Plasma;
                g.plasma = match v {
                    "running" => Plasma::Running,
                    "installing" => Plasma::Installing,
                    "restart" => Plasma::Restart,
                    "failed" => Plasma::Failed,
                    _ => Plasma::Available,
                };
            }
            "uptime" => g.uptime = v.to_string(),
            "cpus" => g.cpus = v.trim().parse().unwrap_or(0),
            "load" => g.load1 = v.trim().parse().unwrap_or(0.0),
            "mem" => {
                g.mem_total = nums.next().unwrap_or(0);
                g.mem_used = nums.next().unwrap_or(0);
            }
            "disk" => {
                g.disk_total = nums.next().unwrap_or(0);
                g.disk_used = nums.next().unwrap_or(0);
            }
            "port" => {
                // "0.0.0.0:8080 users:(("python3",pid=1,fd=3))"
                let (addr, procs) = v.split_once(' ').unwrap_or((v, ""));
                let Some((host, port)) = addr.rsplit_once(':') else { continue };
                let Ok(port) = port.parse::<u16>() else { continue };
                let reachable = matches!(host, "0.0.0.0" | "*" | "[::]") || host == guest_ip;
                if !reachable || port == 22 {
                    continue;
                }
                let proc_name = procs.split('"').nth(1).unwrap_or("").to_string();
                ports.insert(port, proc_name);
            }
            _ => {}
        }
    }
    g.ports = ports.into_iter().collect();
    g
}

/// What deskvm-net reports about the VM's private network.
#[derive(Clone, Default, Debug)]
pub(crate) struct NetStatus {
    pub mode: String,
    pub state: String,
    pub name: String,
    pub ips: Vec<String>,
    pub auth_url: String,
    pub error: String,
    pub detail: String,
    pub peers: u32,
    pub search: String,
    pub paused: bool,
}

static NET: Mutex<BTreeMap<String, NetStatus>> = Mutex::new(BTreeMap::new());

pub(crate) fn net_status(name: &str) -> Option<NetStatus> {
    NET.lock().unwrap().get(name).cloned()
}

/// Turn the running VM's private network off or on, right away (no restart).
pub(crate) fn set_net_paused(cfg: &Config, paused: bool) -> Result<(), String> {
    let out = net_api(cfg, "/pause", Some(if paused { "1" } else { "0" }))?;
    if out.trim() != format!("paused={paused}") {
        return Err(format!("deskvm-net answered {out:?}"));
    }
    if let Some(st) = NET.lock().unwrap().get_mut(&cfg.name) {
        st.paused = paused;
    }
    Ok(())
}

/// Call deskvm-net's API on its unix socket.
fn net_api(cfg: &Config, path: &str, body: Option<&str>) -> Result<String, String> {
    net_call(cfg, path, body, 3)
}

/// Call deskvm-net's API with a timeout in seconds (long polls wait longer).
pub(crate) fn net_call(cfg: &Config, path: &str, body: Option<&str>, timeout: u32) -> Result<String, String> {
    let sock = crate::net_api_socket(cfg);
    if !sock.exists() {
        return Err("no deskvm-net".into());
    }
    let mut cmd = Command::new("curl");
    cmd.args(["-s", "-m", &timeout.to_string(), "--unix-socket"]).arg(&sock);
    if let Some(b) = body {
        cmd.args(["-X", "POST", "--data-binary", b]);
    }
    let out = cmd.arg(format!("http://deskvm{path}")).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("deskvm-net API {path} failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn refresh_net(cfg: &Config) {
    let Ok(text) = net_api(cfg, "/status.txt", None) else {
        NET.lock().unwrap().remove(&cfg.name);
        return;
    };
    let mut st = NetStatus::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.to_string();
        match k {
            "mode" => st.mode = v,
            "state" => st.state = v,
            "name" => st.name = v,
            "ips" => st.ips = v.split(',').filter(|x| !x.is_empty()).map(String::from).collect(),
            "auth_url" => st.auth_url = v,
            "error" => st.error = v,
            "detail" => st.detail = v,
            "peers" => st.peers = v.parse().unwrap_or(0),
            "search" => st.search = v,
            "paused" => st.paused = v == "true",
            _ => {}
        }
    }
    // Short names (`ssh mybox`) right away: the DHCP search domain only reaches the guest at its
    // next start, so tell its resolver now.
    if st.state == "connected" && !st.search.is_empty() && is_dns_name(&st.search) {
        let done = SEARCH_SET.lock().unwrap().get(&cfg.name) == Some(&st.search);
        if !done {
            let cmd = format!(
                "dev=$(ip -o route show default | awk '{{print $5; exit}}'); [ -n \"$dev\" ] && sudo resolvectl domain \"$dev\" {}",
                st.search
            );
            if ssh_run(cfg, &cmd, Duration::from_secs(10)).is_ok() {
                SEARCH_SET.lock().unwrap().insert(cfg.name.clone(), st.search.clone());
            }
        }
    }
    NET.lock().unwrap().insert(cfg.name.clone(), st);
}

/// VMs whose guest resolver already has the private network's search domain (this deskvm run).
static SEARCH_SET: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn is_dns_name(s: &str) -> bool {
    !s.is_empty() && s.len() < 254 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// Craterline, packed by build.rs from games/craterline.
static CRATERLINE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/craterline.tar.gz"));
const CRATERLINE_VERSION: &str = env!("CRATERLINE_VERSION");

/// The game installation for each running VM. Old workers keep their own readiness flag.
static GAMES: Mutex<BTreeMap<String, Arc<AtomicBool>>> = Mutex::new(BTreeMap::new());

/// Install or update the bundled games (Craterline) in the guest, in the background: after
/// cloud-init, with the distro's pygame. Return true when the current build can be launched.
pub(crate) fn ensure_games(cfg: &Config) -> bool {
    let ready = {
        let mut games = GAMES.lock().unwrap();
        if let Some(ready) = games.get(&cfg.name) {
            return ready.load(Ordering::Acquire);
        }
        let ready = Arc::new(AtomicBool::new(false));
        games.insert(cfg.name.clone(), ready.clone());
        ready
    };
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        match install_craterline(&cfg) {
            Ok(()) => ready.store(true, Ordering::Release),
            Err(e) => {
                crate::vm_log(&cfg, &format!("games: Craterline not installed: {e}"));
                let mut games = GAMES.lock().unwrap();
                if games.get(&cfg.name).is_some_and(|current| Arc::ptr_eq(current, &ready)) {
                    games.remove(&cfg.name); // try again on the next pass
                }
            }
        }
    });
    false
}

pub(crate) fn install_craterline(cfg: &Config) -> Result<(), String> {
    let b64 = base64_encode(CRATERLINE);
    let script = format!(
        r#"set -e
mkdir -p "$HOME/.cache"
exec 9>"$HOME/.cache/deskvm-craterline.lock"
flock -w 300 9
want={v}
[ -x /usr/local/bin/craterline ] && [ "$(cat /opt/craterline/.deskvm-version 2>/dev/null)" = "$want" ] && exit 0
sudo cloud-init status --wait >/dev/null 2>&1 || true
if command -v apt-get >/dev/null; then
  dpkg -s python3-pygame python3-numpy fonts-dejavu-core >/dev/null 2>&1 ||
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q python3-pygame python3-numpy fonts-dejavu-core >/dev/null
elif command -v dnf >/dev/null; then
  rpm -q python3-pygame python3-numpy dejavu-sans-fonts >/dev/null 2>&1 ||
    sudo dnf install -y -q python3-pygame python3-numpy dejavu-sans-fonts dejavu-serif-fonts >/dev/null
fi
tmp=$(mktemp -d)
base64 -d > "$tmp/c.tgz" <<'DESKVM_EOF'
{b64}
DESKVM_EOF
tar -xzf "$tmp/c.tgz" -C "$tmp"
sudo sh "$tmp/craterline/install.sh" "$(id -un)" >/dev/null
echo "$want" | sudo tee /opt/craterline/.deskvm-version >/dev/null
rm -rf "$tmp"
echo installed
"#,
        v = CRATERLINE_VERSION
    );
    let out = ssh_run(cfg, &script, Duration::from_secs(1800))?;
    if out.contains("installed") {
        crate::vm_log(cfg, "games: Craterline installed");
    }
    Ok(())
}

static COHERENCE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/deskvm-coherence.tar.gz"));
const COHERENCE_VERSION: &str = env!("COHERENCE_VERSION");

/// The agent built on Debian 13 arm64 from these sources (gzip; build.rs, DESKVM_DEBIAN_AGENT),
/// or empty in builds made without it. Debian VMs install it without building anything.
static DEBIAN_AGENT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/deskvm-coherence-debian.gz"));

/// VMs checked for the Apps mode guest agent this run, or being installed now.
static APPS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The script that builds and installs deskvm-coherence (Apps mode, guest side) from its
/// embedded source: the distro's Rust and PipeWire/KWin headers, a build kept in
/// ~/.cache/deskvm-coherence (later versions build incrementally), then install.sh, which
/// also retires the old deskvm-apps. Plasma on Wayland only; a no-op when current.
pub(crate) fn coherence_script(b64: &str) -> String {
    format!(
        r#"set -e
want={v}
[ "$(cat /usr/local/lib/deskvm-coherence/.version 2>/dev/null)" = "$want" ] && exit 0
sudo cloud-init status --wait >/dev/null 2>&1 || true
[ -f /etc/fedora-release ] || [ -f /etc/deskvm-wayland ] || {{ echo "not Plasma on Wayland"; exit 0; }}
if command -v dnf >/dev/null; then
  pk="rust cargo gcc clang-devel pipewire-devel plasma-wayland-protocols pkgconf-pkg-config"
  rpm -q $pk >/dev/null 2>&1 || sudo dnf install -y -q --setopt=install_weak_deps=False $pk >/dev/null
  CARGO=cargo
else
  pk="rustc-1.97 cargo-1.97 clang libclang-dev libpipewire-0.3-dev plasma-wayland-protocols pkg-config"
  dpkg -s $pk >/dev/null 2>&1 || sudo DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 install -y -q $pk >/dev/null
  CARGO=cargo-1.97
  export RUSTC=rustc-1.97
fi
top="$HOME/.cache/deskvm-coherence"
mkdir -p "$top"
rm -rf "$top/deskvm-coherence"
base64 -d <<'DESKVM_EOF' | tar -xzf - -C "$top"
{b64}
DESKVM_EOF
cd "$top/deskvm-coherence"
CARGO_TARGET_DIR="$top/target" nice $CARGO build --release --locked -q 2>"$top/build.log" || {{ tail -n 15 "$top/build.log" >&2; exit 1; }}
sh ./install.sh "$top/target/release/deskvm-coherence" >/dev/null
sudo mkdir -p /usr/local/lib/deskvm-coherence
echo "$want" | sudo tee /usr/local/lib/deskvm-coherence/.version >/dev/null
echo installed
"#,
        v = COHERENCE_VERSION
    )
}

/// Installs the bundled Debian build of deskvm-coherence (`bin`, gzip) with its install files
/// (`src`, the source tarball) when the VM's agent is another version. Debian 13 arm64 with
/// Plasma on Wayland only; a binary that lacks a library in this guest is not installed.
/// `restart`: restart an agent that is running now; otherwise its session keeps it and the next
/// session starts the new one.
pub(crate) fn debian_agent_script(src: &str, bin: &str, restart: bool) -> String {
    format!(
        r#"set -e
want={v}
[ "$(cat /usr/local/lib/deskvm-coherence/.version 2>/dev/null)" = "$want" ] && exit 0
# One install at a time (the app's check and a Quick Launch can overlap).
exec 9>"/tmp/deskvm-agent-install.$(id -u).lock"
flock -w 300 9
[ "$(cat /usr/local/lib/deskvm-coherence/.version 2>/dev/null)" = "$want" ] && exit 0
. /etc/os-release
[ "$ID/$VERSION_ID/$(uname -m)" = debian/13/aarch64 ] || {{ echo "not Debian 13 arm64"; exit 0; }}
[ -f /etc/deskvm-wayland ] || {{ echo "not Plasma on Wayland"; exit 0; }}
top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT
base64 -d <<'DESKVM_EOF' | tar -xzf - -C "$top"
{src}
DESKVM_EOF
base64 -d <<'DESKVM_EOF' | gzip -dc > "$top/agent"
{bin}
DESKVM_EOF
chmod 755 "$top/agent"
if ldd "$top/agent" | grep -q 'not found'; then
  echo "not installed, this VM lacks: $(ldd "$top/agent" | grep 'not found' | awk '{{print $1}}' | tr '\n' ' ')"
  exit 0
fi
cd "$top/deskvm-coherence"
DESKVM_AGENT_KEEP_RUNNING={keep} sh ./install.sh "$top/agent" >/dev/null </dev/null
sudo mkdir -p /usr/local/lib/deskvm-coherence
echo "$want" | sudo tee /usr/local/lib/deskvm-coherence/.version >/dev/null
echo installed
"#,
        v = COHERENCE_VERSION,
        keep = if restart { 0 } else { 1 }
    )
}

/// The bundled agent's install script, or None in builds made without it.
pub(crate) fn debian_agent_install(restart: bool) -> Option<String> {
    (!DEBIAN_AGENT.is_empty()).then(|| debian_agent_script(&base64_encode(COHERENCE), &base64_encode(DEBIAN_AGENT), restart))
}

/// Install or update the Apps mode guest agent in the background, once per VM per deskvm run.
/// `debian_base`: a VM from the Debian base template (Quick Launch, agent workspaces), which
/// gets the agent but not the desktop launcher.
pub(crate) fn ensure_apps(cfg: &Config, debian_base: bool) {
    if cfg.desktop != "kde" || !APPS.lock().unwrap().insert(cfg.name.clone()) {
        return;
    }
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        let mut steps = Vec::new();
        if cfg.distro == "debian" && !debian_base {
            // Upgrade older copies of the template with the small desktop launcher while
            // leaving their session running.
            let install = include_str!("../guest/debian-desktop/install.sh");
            steps.push((format!(r#"set -e
[ -f /etc/deskvm-template ] && [ ! -f /usr/lib/systemd/user/deskvm-desktop.service ] || exit 0
if ! command -v waybar >/dev/null || ! command -v swaybg >/dev/null || ! command -v fuzzel >/dev/null; then
    sudo -n apt-get -q -o Acquire::Retries=2 update >/dev/null
    sudo -n env DEBIAN_FRONTEND=noninteractive apt-get -q -y --no-install-recommends \
        -o Acquire::Retries=2 -o DPkg::Lock::Timeout=180 install waybar swaybg fuzzel >/dev/null
fi
sudo -n sh -s <<'DESKVM_DESKTOP_EOF'
{install}
DESKVM_DESKTOP_EOF
export XDG_RUNTIME_DIR=/run/user/$(id -u)
if [ -S "$XDG_RUNTIME_DIR/bus" ]; then
    systemctl --user daemon-reload
    if systemctl --user --quiet is-active deskvm-coherence.service; then
        systemctl --user start deskvm-desktop.service
    fi
fi
echo installed
"#), "Debian desktop launcher"));
        }
        if cfg.distro == "debian" {
            // The template's agent is as old as the template: replace it with this build's.
            // Builds made without the Debian agent leave it as it is.
            // A base VM's agent may be serving a Quick Launch that is starting now: leave it
            // running (Quick Launch installs the new one before it starts the session).
            if let Some(script) = debian_agent_install(!debian_base) {
                steps.push((script, "deskvm-coherence"));
            }
        } else {
            steps.push((coherence_script(&base64_encode(COHERENCE)), "deskvm-coherence"));
        }
        // Each step on its own: the agent needs no network, the launcher may.
        let mut failed = false;
        for (script, package) in steps {
            match ssh_run(&cfg, &script, Duration::from_secs(3600)) {
                Ok(out) if out.trim() == "installed" || out.trim().ends_with("\ninstalled") => {
                    crate::vm_log(&cfg, &format!("apps: {package} installed"))
                }
                Ok(out) if !out.trim().is_empty() => crate::vm_log(&cfg, &format!("apps: {package}: {}", out.trim())),
                Ok(_) => {}
                Err(e) => {
                    crate::vm_log(&cfg, &format!("apps: {package} not installed: {e}"));
                    failed = true;
                }
            }
        }
        if failed {
            // Try again later, not on every status poll.
            std::thread::sleep(Duration::from_secs(300));
            APPS.lock().unwrap().remove(&cfg.name);
        }
    });
}

#[cfg(test)]
mod coherence_tests {
    #[test]
    fn debian_agent_script_parses() {
        let s = super::debian_agent_script("QUJD", "REVG", false);
        assert!(s.contains(super::COHERENCE_VERSION) && s.contains("QUJD\nDESKVM_EOF") && s.contains("REVG\nDESKVM_EOF"));
        assert!(s.contains("DESKVM_AGENT_KEEP_RUNNING=1 sh ./install.sh"));
        assert!(super::debian_agent_script("QUJD", "REVG", true).contains("DESKVM_AGENT_KEEP_RUNNING=0 sh ./install.sh"));
        let out = std::process::Command::new("bash").args(["-n", "-c", &s]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn coherence_script_parses() {
        let s = super::coherence_script("QUJD");
        let out = std::process::Command::new("bash").arg("-n").arg("-c").arg(&s).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(!super::COHERENCE.is_empty() && s.contains(super::COHERENCE_VERSION));
    }
}

pub(crate) fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + data.len() / 57 + 4);
    for (i, c) in data.chunks(3).enumerate() {
        if i > 0 && i % 19 == 0 {
            out.push('\n'); // 76-column lines
        }
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// VMs whose guest has the current display and settings helpers (checked once per deskvm run).
static SETTINGS_OK: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Install or update the guest's boot hook that applies deskvm settings (display scale) before
/// the desktop starts. VMs created before it existed get it this way.
/// SELinux guests (Fedora): the Rosetta share has no SELinux labels, so systemd-binfmt may not
/// execute it ("Failed Units: systemd-binfmt.service" at every login). Mount it as bin_t, as
/// new VMs do; for VMs made before.
const ROSETTA_SELINUX_FIX: &str = r#"if [ -e /sys/fs/selinux/enforce ] && grep -q '^rosetta[[:space:]].*/mnt/rosetta' /etc/fstab && ! grep -q '/mnt/rosetta.*context=' /etc/fstab; then
  sudo sed -i '/\/mnt\/rosetta/ s/defaults,nofail/defaults,nofail,context=system_u:object_r:bin_t:s0/' /etc/fstab
  sudo systemctl daemon-reload
  # Remount now only when Rosetta is not registered (a registered one keeps the share busy).
  if [ ! -e /proc/sys/fs/binfmt_misc/rosetta ] && sudo umount /mnt/rosetta 2>/dev/null; then
    sudo mount /mnt/rosetta && sudo systemctl restart systemd-binfmt
  fi
fi
"#;

fn guest_settings_script(distro: &str) -> String {
    let script = format!(
        "if ! cmp -s /usr/local/sbin/deskvm-settings - <<'DESKVM_EOF'\n{s}DESKVM_EOF\nthen\n\
         sudo tee /usr/local/sbin/deskvm-settings >/dev/null <<'DESKVM_EOF'\n{s}DESKVM_EOF\n\
         sudo chmod 755 /usr/local/sbin/deskvm-settings\n\
         sudo tee /etc/systemd/system/deskvm-settings.service >/dev/null <<'DESKVM_EOF'\n{u}DESKVM_EOF\n\
         sudo systemctl daemon-reload && sudo systemctl enable deskvm-settings.service\nfi\n{rosetta}",
        s = crate::GUEST_SETTINGS_SCRIPT,
        u = crate::GUEST_SETTINGS_UNIT,
        rosetta = ROSETTA_SELINUX_FIX,
    );
    let script = format!(
        r#"{script}
if [ -x /usr/local/bin/deskvm-display ] && ! cmp -s /usr/local/bin/deskvm-display - <<'DESKVM_EOF'
{display}DESKVM_EOF
then
  sudo -n install -m 755 /dev/stdin /usr/local/bin/deskvm-display <<'DESKVM_EOF'
{display}DESKVM_EOF
  if systemctl --user is-active --quiet deskvm-coherence.service; then
    systemd-run --user --quiet --collect -p RuntimeMaxSec=5s /usr/local/bin/deskvm-display --once || true
  fi
fi
"#,
        display = crate::DISPLAY_SCRIPT,
    );
    if matches!(distro, "debian" | "fedora") {
        // Let Plasma apply this at its next login, or immediately if the panel is already running.
        let launchers = include_str!("../guest/plasma-default-launchers.js");
        format!(r#"{script}
pin_fix=/usr/share/plasma/shells/org.kde.plasma.desktop/contents/updates/deskvm-default-launchers-v2.js
if ! cmp -s "$pin_fix" - <<'DESKVM_LAUNCHERS'
{launchers}DESKVM_LAUNCHERS
then
  sudo -n install -D -m 644 /dev/stdin "$pin_fix" <<'DESKVM_LAUNCHERS' || exit $?
{launchers}DESKVM_LAUNCHERS
fi
if busctl --user --timeout=3 status org.kde.plasmashell >/dev/null 2>&1; then
  busctl --user --quiet --timeout=3 call org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell \
    evaluateScript s "$(cat "$pin_fix")" || true
fi
"#)
    } else {
        script
    }
}

pub(crate) fn ensure_guest_settings(cfg: &Config) -> Result<(), String> {
    ssh_run(cfg, &guest_settings_script(&cfg.distro), Duration::from_secs(15)).map(|_| ())
}

#[cfg(test)]
mod guest_clock_tests {
    use std::time::Duration;

    #[test]
    fn only_a_real_gap_counts_as_a_sleep() {
        let s = Duration::from_secs;
        assert_eq!(super::time_asleep(s(52_004), s(4)), Some(s(52_000)));
        assert_eq!(super::time_asleep(s(60), s(60)), None);
        assert_eq!(super::time_asleep(s(6), s(4)), None);
        assert_eq!(super::time_asleep(s(1), s(4)), None);
    }

    #[test]
    fn the_guest_clock_is_set_only_when_it_is_off() {
        // The guest's clock says 1000. What the script prints, and the time it sets.
        let run = |now: u64| {
            let stubs = r#"date() { if [ "$1" = +%s ]; then echo 1000; else echo "$@" >&2; fi; }; sudo() { shift; "$@"; };"#;
            let out = std::process::Command::new("bash").args(["-c", &format!("{stubs}{}", super::guest_clock_script(now))]).output().unwrap();
            assert!(out.status.success());
            (String::from_utf8(out.stdout).unwrap().trim().to_owned(), String::from_utf8(out.stderr).unwrap().trim().to_owned())
        };
        assert_eq!(run(53_000), ("52000".into(), "-s @53000".into()));
        assert_eq!(run(900), ("-100".into(), "-s @900".into()));
        assert_eq!(run(1002), (String::new(), String::new()));
    }
}

#[cfg(test)]
mod guest_settings_tests {
    #[test]
    fn guest_settings_scripts_parse() {
        for distro in ["debian", "fedora", "ubuntu"] {
            let script = super::guest_settings_script(distro);
            let output = std::process::Command::new("bash")
                .args(["-n", "-c", &script])
                .output()
                .unwrap();
            assert!(output.status.success(), "{distro}: {}", String::from_utf8_lossy(&output.stderr));
        }
    }
}

/// One audio check per VM and running kernel. Recheck after a full VM stop.
static AUDIO_CHECKED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

// The VirtIO bus device ID for sound is 0x0019. Guard on it so guests carrying
// other sound cards aren't changed. A module loaded into the running kernel is
// picked up by WirePlumber without restarting applications or the desktop.
const CHECK_AUDIO: &str = r#"set -eu
grep -q 'virtio-snd' /proc/asound/cards 2>/dev/null && exit 0
grep -qx '0x0019' /sys/bus/virtio/devices/*/device 2>/dev/null || exit 0

if ! sudo -n modinfo virtio_snd >/dev/null 2>&1; then
  . /etc/os-release
  case "$ID" in
    ubuntu)
      module_package="linux-modules-extra-$(uname -r)"
      install_module() {
        sudo -n env DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l apt-get -q -y \
          -o Acquire::Retries=3 -o DPkg::Lock::Timeout=180 install --no-install-recommends "$module_package" >/dev/null
      }
      if ! install_module; then
        sudo -n apt-get -q -o Acquire::Retries=3 update >/dev/null
        install_module
      fi
      ;;
    fedora)
      sudo -n dnf -q -y --setopt=retries=3 install "kernel-modules-$(uname -r)" >/dev/null
      ;;
    *)
      echo "virtio_snd is missing for the running kernel $(uname -r)" >&2
      exit 1
      ;;
  esac
fi

sudo -n modprobe virtio_snd
if ! grep -q 'virtio-snd' /proc/asound/cards; then
  echo 'virtio_snd loaded but no VirtIO sound card was registered' >&2
  exit 1
fi
echo 'VirtIO sound card ready'
"#;

fn ensure_guest_audio(cfg: &Config, kernel: &str) {
    if kernel.is_empty() {
        return;
    }
    let mut checked = AUDIO_CHECKED.lock().unwrap();
    if checked.get(&cfg.name).is_some_and(|old| old == kernel) {
        return;
    }
    checked.insert(cfg.name.clone(), kernel.to_string());
    let cfg = cfg.clone();
    std::thread::spawn(move || match ssh_run(&cfg, CHECK_AUDIO, Duration::from_secs(600)) {
        Ok(out) if !out.trim().is_empty() => crate::vm_log(&cfg, out.trim()),
        Ok(_) => {}
        Err(e) => crate::vm_log(&cfg, &format!("audio setup: {e}")),
    });
}

/// Debian VMs: greetd autologins into `deskvm-session-loop`, which starts the session again
/// after a logout or crash. Older VMs (and the broken 2026-12-10 config that made the session
/// greetd's greeter) are rewritten once per run. When greetd gave up or sits at its text
/// greeter, the session is started again now (greetd only runs initial_session once per boot,
/// tracked by /run/greetd.run).
fn ensure_autologin(cfg: &Config) {
    static DONE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if !DONE.lock().unwrap().insert(cfg.name.clone()) {
        return;
    }
    let config = crate::debian::greetd_config(&cfg.ssh_user);
    let script = format!(r#"set -e
loop={loop_path}
if ! cmp -s "$loop" - <<'DESKVM_LOOP'
{session_loop}DESKVM_LOOP
then
  sudo -n install -m 755 /dev/stdin "$loop" <<'DESKVM_LOOP'
{session_loop}DESKVM_LOOP
  gpu_loop=1
fi
session_type={session_type_path}
if ! cmp -s "$session_type" - <<'DESKVM_TYPE'
{session_type}DESKVM_TYPE
then
  sudo -n install -d "$(dirname "$session_type")"
  sudo -n install -m 644 /dev/stdin "$session_type" <<'DESKVM_TYPE'
{session_type}DESKVM_TYPE
  sudo -n systemctl daemon-reload
fi
# A VM that boots with the Mac GPU before its loop knew about it: start the desktop again in
# the first minute of the boot (a new user manager, so KWin starts again too), so KWin draws on
# the GPU. The setting only changes while the VM is shut down, and this runs right after
# deskvm starts the VM.
if [ -n "${{gpu_loop:-}}" ] && [ "$(cut -d. -f1 /proc/uptime)" -lt 60 ] \
   && grep -l 0x0010 /sys/bus/virtio/devices/virtio*/device 2>/dev/null | while read f; do cut -c1 "${{f%/device}}/features"; done | grep -q 1; then
  uid=$(id -u)
  sudo -n sh -c "systemctl stop greetd && systemctl stop user@$uid.service && rm -f /run/greetd.run && systemctl start greetd" && echo gpu
fi
if ! cmp -s /etc/greetd/config.toml - <<'DESKVM_GREETD'
{config}DESKVM_GREETD
then
  sudo -n install -m 644 /dev/stdin /etc/greetd/config.toml <<'DESKVM_GREETD'
{config}DESKVM_GREETD
  echo fixed
fi
power=/etc/systemd/logind.conf.d/deskvm-power.conf
if ! cmp -s "$power" - <<'DESKVM_POWER'
{power_conf}DESKVM_POWER
then
  sudo -n install -d /etc/systemd/logind.conf.d
  sudo -n install -m 644 /dev/stdin "$power" <<'DESKVM_POWER'
{power_conf}DESKVM_POWER
  sudo -n systemctl reload systemd-logind && echo power
fi
if systemctl is-enabled --quiet greetd && {{ systemctl is-failed --quiet greetd || pgrep -x agreety >/dev/null; }}; then
  sudo -n rm -f /run/greetd.run
  sudo -n systemctl reset-failed greetd || true
  sudo -n systemctl restart greetd && echo restarted
fi
"#, loop_path = crate::debian::SESSION_LOOP_PATH, session_loop = crate::debian::SESSION_LOOP,
        session_type_path = crate::debian::GREETD_SESSION_TYPE_PATH, session_type = crate::debian::GREETD_SESSION_TYPE,
        power_conf = crate::debian::POWER_KEY_CONF);
    match ssh_run(cfg, &script, Duration::from_secs(20)) {
        Ok(out) if out.contains("restarted") => crate::vm_log(cfg, "the desktop session had stopped: started it again"),
        Ok(out) if out.contains("fixed") => crate::vm_log(cfg, "greetd: the session now starts again after a logout"),
        Ok(out) if out.contains("gpu") => crate::vm_log(cfg, "gpu: the desktop session started again to draw on the Mac GPU"),
        Ok(out) if out.contains("power") => crate::vm_log(cfg, "Shut Down and Restart now work with Plasma (logind takes the power key)"),
        Ok(_) => {}
        Err(e) => {
            DONE.lock().unwrap().remove(&cfg.name);
            crate::vm_log(cfg, &format!("greetd session check: {e}"));
        }
    }
}

/// Keep an idle-lock inhibitor alive for as long as its SSH input is open. This also
/// covers guests whose preinstalled Apps helper tried to inhibit before Plasma was ready.
struct AppsLockInhibitor {
    owner: String,
    ssh: std::process::Child,
}

impl AppsLockInhibitor {
    fn start(cfg: &Config, owner: &str) -> std::io::Result<Self> {
        let ssh = Command::new("ssh")
            .args(["-o", "ControlMaster=no", "-o", "ControlPath=none", "-o", "ControlPersist=no"])
            .args(ssh_args(cfg))
            .arg(r#"set -e
export XDG_RUNTIME_DIR="/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
command -v kde-inhibit >/dev/null
kde-inhibit --screenSaver tail --pid="$$" -f /dev/null </dev/null &
inhibitor=$!
trap 'kill "$inhibitor" 2>/dev/null || true; wait "$inhibitor" 2>/dev/null || true' EXIT
cat >/dev/null
"#)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self { owner: owner.into(), ssh })
    }
}

impl Drop for AppsLockInhibitor {
    fn drop(&mut self) {
        self.ssh.stdin.take();
        let _ = self.ssh.kill();
        let _ = self.ssh.wait();
    }
}

/// How long the Mac slept between two moments. `Instant` stops while the Mac sleeps and
/// `SystemTime` does not, so the difference is the time asleep. A few seconds are not a sleep.
fn time_asleep(wall: Duration, awake: Duration) -> Option<Duration> {
    wall.checked_sub(awake).filter(|gap| *gap >= Duration::from_secs(5))
}

/// Sets the guest's clock to the Mac's when they differ. The guest's clock stops while the Mac
/// sleeps or the VM is suspended, and a clock hours behind breaks sign-ins and certificates.
/// Answers how many seconds it was behind, or None when it was right.
pub(crate) fn set_guest_clock(cfg: &Config) -> Result<Option<i64>, String> {
    let started = Instant::now();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let out = ssh_run(cfg, &guest_clock_script(now), Duration::from_secs(5))?;
    // The time was read before the connection was made: a slow one sets the clock back by that.
    if started.elapsed() > Duration::from_secs(2) {
        return Err("the guest answered too slowly to set its clock".into());
    }
    Ok(out.trim().parse().ok())
}

fn guest_clock_script(now: u64) -> String {
    format!("d=$(({now} - $(date +%s))); if [ \"${{d#-}}\" -gt 2 ]; then sudo -n date -s @{now} >/dev/null && echo \"$d\"; fi")
}

/// Background thread: every few seconds, read each running guest's stats, keep port
/// forwards in step with what it listens on, apply a pending
/// hostname, and correct its clock after the Mac slept.
pub(crate) fn start_monitor() {
    let mut inhibitors = BTreeMap::<String, AppsLockInhibitor>::new();
    // VMs whose clock is still to be corrected after the Mac slept, and the tries left.
    let mut clocks = BTreeMap::<String, u32>::new();
    let mut seen = (std::time::SystemTime::now(), Instant::now());
    std::thread::spawn(move || loop {
        let names: Vec<String> = WATCH.lock().unwrap().iter().cloned().collect();
        let now = (std::time::SystemTime::now(), Instant::now());
        if now.0.duration_since(seen.0).ok().and_then(|wall| time_asleep(wall, now.1 - seen.1)).is_some() {
            clocks = names.iter().map(|name| (name.clone(), 20)).collect();
        }
        seen = now;
        clocks.retain(|name, _| names.contains(name));
        inhibitors.retain(|name, _| WATCH_APPS.lock().unwrap().contains(name));
        for name in names {
            let Ok(mut cfg) = Config::load(&name) else { continue };
            let script = match cfg.distro.as_str() {
                "debian" => format!("{STATS_SCRIPT}{}", crate::debian::PLASMA_STATS),
                "omarchy" => STATS_SCRIPT.into(),
                _ => format!("{STATS_SCRIPT}{}", crate::firstboot::GUEST_SCRIPT),
            };
            if let Some(tries) = clocks.get_mut(&name) {
                *tries -= 1;
                // Omarchy corrects its own clock and asks for a password for sudo.
                let answer = if cfg.distro == "omarchy" { Ok(None) } else { set_guest_clock(&cfg) };
                if let Ok(Some(behind)) = &answer {
                    crate::vm_log(&cfg, &format!("the Mac slept; corrected the VM's clock by {behind} s"));
                }
                if answer.is_ok() || *tries == 0 {
                    if let Err(e) = answer {
                        crate::vm_log(&cfg, &format!("the VM's clock could not be corrected after the Mac slept: {e}"));
                    }
                    clocks.remove(&name);
                }
            }
            // Before the stats: this is what brings a dead session back, and without a session
            // the stats can fail too.
            if cfg.distro == "debian" {
                ensure_autologin(&cfg);
            }
            let mut info = match ssh_run(&cfg, &script, Duration::from_secs(8)) {
                Ok(text) => parse_stats(&text, &cfg.ip),
                Err(e) => {
                    // Gone (reboot, stop): its layout is set again when it answers.
                    crate::keyboard_language::forget(&name);
                    let mut old = guest_info(&name).unwrap_or_default();
                    old.error = Some(e);
                    old
                }
            };
            if !matches!(cfg.distro.as_str(), "debian" | "omarchy") {
                let answer = if info.error.is_none() { Ok((info.install.clone(), info.desktop)) } else { Err(()) };
                for line in crate::firstboot::observe(&name, answer, || crate::firstboot::read_console(&cfg)) {
                    crate::vm_log(&cfg, line);
                }
            }
            let should_inhibit = info.error.is_none() && !info.screen_locked
                && WATCH_APPS.lock().unwrap().contains(&name);
            let owner = info.locker_owner.as_deref().filter(|_| should_inhibit);
            let current = inhibitors.get_mut(&name).is_some_and(|inhibitor| {
                owner == Some(inhibitor.owner.as_str()) && matches!(inhibitor.ssh.try_wait(), Ok(None))
            });
            if !current {
                inhibitors.remove(&name);
                if let Some(owner) = owner {
                    if let Ok(inhibitor) = AppsLockInhibitor::start(&cfg, owner) {
                        inhibitors.insert(name.clone(), inhibitor);
                    }
                }
            }
            if info.error.is_none() {
                info.updated = Some(Instant::now());
                if cfg.network == "user" {
                    sync_forwards(&cfg, &info.ports);
                    refresh_net(&cfg);
                    crate::oauth::ensure(&cfg, info.install.is_none() && !crate::firstboot::settling(&name));
                }
                if cfg.supports_apps() && !SETTINGS_OK.lock().unwrap().contains(&name) && ensure_guest_settings(&cfg).is_ok() {
                    SETTINGS_OK.lock().unwrap().insert(name.clone());
                }
                // Not while the first install runs: its package upgrades restart sshd, which
                // cut these sessions ("not installed: exit status 255") and they waited anyway.
                if cfg.supports_apps() && info.install.is_none() && !crate::firstboot::settling(&name) {
                    ensure_guest_audio(&cfg, &info.kernel);
                    if WATCH.lock().unwrap().contains(&name) {
                        if let Ok(current) = Config::load(&name) {
                            crate::audio::ensure(&current);
                        }
                    }
                    certs::ensure(&cfg);
                    if cfg.games && (cfg.distro != "debian" || info.craterline_runtime) {
                        ensure_games(&cfg);
                    }
                    ensure_apps(&cfg, info.debian_base);
                    crate::keyboard_language::sync(&cfg, info.session());
                }
                if !cfg.pending_hostname.is_empty() {
                    let h = cfg.pending_hostname.clone();
                    if ssh_run(&cfg, &format!("sudo hostnamectl set-hostname {h} && sudo sed -i 's/^127.0.1.1.*/127.0.1.1 {h}/' /etc/hosts"), Duration::from_secs(10)).is_ok() {
                        cfg.pending_hostname.clear();
                        let _ = cfg.save();
                    }
                }
            }
            if WATCH.lock().unwrap().contains(&name) {
                GUEST.lock().unwrap().insert(name, info);
            }
        }
        std::thread::sleep(Duration::from_secs(4));
    });
}

// ------------------------------------------------------------------ port forwarding (gvproxy API)

fn gv_api(cfg: &Config, path: &str, body: Option<&str>) -> Result<String, String> {
    let sock = cfg.dir.join("gvapi.sock");
    if !sock.exists() {
        return Err("gvproxy API not available".into());
    }
    let mut c = Command::new("curl");
    c.args(["-sS", "-m", "3", "--unix-socket"]).arg(&sock);
    if let Some(b) = body {
        c.args(["-X", "POST", "-H", "Content-Type: application/json", "--data-raw", b]);
    }
    c.arg(format!("http://gvproxy{path}"));
    let out = c.output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() && !text.to_lowercase().contains("error") {
        Ok(text)
    } else {
        Err(format!("{} {}", text.trim(), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn host_port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn sync_forwards(cfg: &Config, ports: &[(u16, String)]) {
    let wanted: BTreeSet<u16> = if cfg.autoforward { ports.iter().map(|p| p.0).collect() } else { BTreeSet::new() };
    let mut all = FORWARDS.lock().unwrap();
    let current = all.entry(cfg.name.clone()).or_default();
    // Remove forwards for ports the guest closed.
    let stale: Vec<u16> = current.keys().filter(|p| !wanted.contains(p)).cloned().collect();
    for p in stale {
        if current.get(&p) == Some(&Forward::Active) {
            let _ = gv_api(cfg, "/services/forwarder/unexpose", Some(&format!(r#"{{"local":"127.0.0.1:{p}","protocol":"tcp"}}"#)));
        }
        current.remove(&p);
    }
    for p in wanted {
        if current.get(&p) == Some(&Forward::Active) {
            continue;
        }
        let state = if !host_port_free(p) {
            Forward::HostBusy
        } else {
            match gv_api(
                cfg,
                "/services/forwarder/expose",
                Some(&format!(r#"{{"local":"127.0.0.1:{p}","remote":"{}:{p}","protocol":"tcp"}}"#, cfg.ip)),
            ) {
                Ok(_) => Forward::Active,
                Err(e) => Forward::Failed(e),
            }
        };
        current.insert(p, state);
    }
}

// ------------------------------------------------------------------ snapshots

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) created: u64,
}

fn snapshots_dir(cfg: &Config) -> PathBuf {
    cfg.dir.join("snapshots")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn when(secs: u64) -> String {
    run(Command::new("date").args(["-r", &secs.to_string(), "+%d %b %Y, %H:%M"])).unwrap_or_default().trim().to_string()
}

/// Copy-on-write on APFS, with `cp`'s copy fallback on other volumes.
pub(crate) fn clone_file(src: &Path, dst: &Path) -> Result<(), String> {
    run(Command::new("cp").arg("-c").arg(src).arg(dst)).map(|_| ())
}

pub(crate) fn list_snapshots(cfg: &Config) -> Vec<Snapshot> {
    let mut out: Vec<Snapshot> = std::fs::read_dir(snapshots_dir(cfg))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let id = e.file_name().into_string().ok()?;
                    let meta = std::fs::read_to_string(e.path().join("snapshot.info")).ok()?;
                    let mut label = String::new();
                    let mut created = 0;
                    for l in meta.lines() {
                        if let Some(v) = l.strip_prefix("label=") {
                            label = v.to_string();
                        } else if let Some(v) = l.strip_prefix("created=") {
                            created = v.parse().unwrap_or(0);
                        }
                    }
                    Some(Snapshot { id, label, created })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|s| std::cmp::Reverse(s.created));
    out
}

const SNAPSHOT_FILES: [&str; 3] = ["disk", "efi-vars", "vm.conf"];

pub(crate) fn take_snapshot(cfg: &Config, label: &str) -> Result<(), String> {
    if cfg.personal.is_some() { return Err("Personal workspaces keep sign-ins on their own disk. Use deskvm personal export to share only the setup.".into()); }
    let created = now_secs();
    let id = format!("{created}");
    let dir = snapshots_dir(cfg).join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for f in SNAPSHOT_FILES {
        if let Err(e) = clone_file(&cfg.dir.join(f), &dir.join(f)) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    }
    let label = if label.trim().is_empty() { when(created) } else { label.trim().replace('\n', " ") };
    std::fs::write(dir.join("snapshot.info"), format!("label={label}\ncreated={created}\n")).map_err(|e| e.to_string())
}

/// Put the VM back to a snapshot. The current state is snapshotted first, so this can be undone.
pub(crate) fn restore_snapshot(cfg: &Config, id: &str) -> Result<(), String> {
    if cfg.personal.is_some() { return Err("Personal workspaces keep sign-ins on their own disk. Use deskvm personal export to share only the setup.".into()); }
    let dir = snapshots_dir(cfg).join(id);
    if !dir.join("disk").exists() {
        return Err("that snapshot is gone".into());
    }
    take_snapshot(cfg, &format!("Before restoring, {}", when(now_secs())))?;
    // Saved memory belongs to the disk being replaced.
    let _ = std::fs::remove_file(crate::suspend_file(cfg));
    let conf = cfg.dir.join("vm.conf");
    let kept = cfg.dir.join("vm.conf.before-restore");
    std::fs::copy(&conf, &kept).map_err(|e| e.to_string())?;
    for f in SNAPSHOT_FILES {
        let tmp = cfg.dir.join(format!("{f}.restore"));
        let _ = std::fs::remove_file(&tmp);
        if f == "vm.conf" {
            // The snapshot's settings with this VM's own ssh port, folders, forwarding and
            // integration settings, written in one step: what the VM may share is the owner's
            // current choice, not the snapshot's.
            let snap = std::fs::read_to_string(dir.join(f)).map_err(|e| e.to_string())?;
            let now = std::fs::read_to_string(cfg.dir.join(f)).map_err(|e| e.to_string())?;
            std::fs::write(&tmp, merge_restored_conf(&snap, &now)).map_err(|e| e.to_string())?;
        } else {
            clone_file(&dir.join(f), &tmp)?;
        }
        std::fs::rename(&tmp, cfg.dir.join(f)).map_err(|e| e.to_string())?;
    }
    // A snapshot whose settings no longer load leaves the VM with its current settings file.
    if let Err(e) = Config::load(&cfg.name) {
        std::fs::rename(&kept, &conf).map_err(|e| e.to_string())?;
        return Err(format!("restored the disk, but kept the VM's current settings: the snapshot's do not load ({e})"));
    }
    let _ = std::fs::remove_file(&kept);
    Ok(())
}

/// A snapshot's vm.conf with the current file's lines for the settings that belong to the VM
/// now, not to the moment of the snapshot.
fn merge_restored_conf(snapshot: &str, current: &str) -> String {
    let own = |line: &str| {
        line.split_once('=').is_some_and(|(k, _)| {
            let k = k.trim();
            matches!(k, "ssh_port" | "shares" | "autoforward") || crate::integrations::KEYS.contains(&k)
        })
    };
    let mut out = String::new();
    for line in snapshot.lines().filter(|l| !own(l)).chain(current.lines().filter(|l| own(l))) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub(crate) fn delete_snapshot(cfg: &Config, id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') {
        return Err("bad snapshot id".into());
    }
    std::fs::remove_dir_all(snapshots_dir(cfg).join(id)).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ clone, grow

fn copy_chrome_keyring(src: &Path, dest: &Path) -> Result<(), String> {
    let relative = Path::new(crate::debian::CHROME_KEYRING_FILE);
    let source = src.join(relative);
    match std::fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err("The Chrome keyring key is not a regular file.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    }
    let destination = dest.join(relative);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    clone_file(&source, &destination)
}

/// A new VM from a stopped one: same disk (APFS clone), new MAC, SSH port, machine id and hostname.
pub(crate) fn clone_vm(src: &Config, new_name: &str) -> Result<(), String> {
    if src.personal.is_some() { return Err("Personal workspaces keep sign-ins on their own disk. Use deskvm personal export to share only the setup.".into()); }
    if !valid_name(new_name) {
        return Err("use letters, digits, - or _ for the name".into());
    }
    let dir = vm_path(new_name);
    if dir.exists() {
        return Err(format!("{new_name} already exists"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        for f in ["disk", "efi-vars", "ssh_key", "ssh_key.pub"] {
            clone_file(&src.dir.join(f), &dir.join(f))?;
        }
        copy_chrome_keyring(&src.dir, &dir)?;
        let mut cfg = src.clone();
        cfg.name = new_name.to_string();
        cfg.dir = dir.clone();
        // With user networking every VM has its own private network (its own gvproxy), so the
        // clone keeps the MAC: the guest's network config is matched to it. On the shared NAT
        // network it needs a new MAC and address.
        if cfg.network == "user" {
            cfg.ssh_port = next_free_ssh_port();
        } else {
            cfg.mac = random_mac();
            cfg.ip = next_free_ip();
            cfg.ssh_port = 0;
        }
        cfg.pending_hostname = new_name.to_string();
        cfg.save().map_err(|e| e.to_string())?;
        let id = unsafe { VZGenericMachineIdentifier::new() };
        let data = unsafe { id.dataRepresentation() };
        std::fs::write(dir.join("machine-id"), data.to_vec()).map_err(|e| e.to_string())?;
        crate::workspace_storage::Origin::parent(&src.dir).save(&dir)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

/// Grow the disk image (the VM must be stopped). The guest grows its partition and
/// filesystem by itself on the next boot (cloud-init growpart + resizefs).
pub(crate) fn grow_disk(cfg: &Config, new_gib: u64) -> Result<(), String> {
    if new_gib <= cfg.disk_gib {
        return Err(format!("The disk is already {} GB; it can only grow.", cfg.disk_gib));
    }
    // A suspended VM's saved memory expects the old disk size.
    let _ = std::fs::remove_file(crate::suspend_file(cfg));
    if !(10..=2048).contains(&new_gib) {
        return Err("Disk must be between 10 and 2048 GB.".into());
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(cfg.dir.join("disk"))
        .and_then(|f| f.set_len(new_gib << 30))
        .map_err(|e| e.to_string())
}

/// Free space on the Mac volume that holds the VMs.
pub(crate) fn host_free_bytes() -> u64 {
    let path = std::ffi::CString::new(vms_root().to_string_lossy().as_bytes()).unwrap_or_default();
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut st) } == 0 {
        st.f_bavail * st.f_bsize as u64
    } else {
        0
    }
}

/// Make sure an older guest mounts the Mac folders share at /mnt/mac.
pub(crate) fn ensure_guest_mount(cfg: &Config) -> Result<(), String> {
    ssh_run(
        cfg,
        "grep -q ' /mnt/mac ' /etc/fstab || echo 'deskvm /mnt/mac virtiofs defaults,nofail 0 0' | sudo tee -a /etc/fstab >/dev/null\n\
         sudo mkdir -p /mnt/mac\n\
         mountpoint -q /mnt/mac || sudo mount /mnt/mac",
        Duration::from_secs(15),
    )
    .map(|_| ())
}

// ------------------------------------------------------------------ export / import

/// Export a stopped VM to one Apple Archive file (`.deskvm`, LZFSE): disk, firmware variables,
/// SSH key, Chrome keyring key and settings. Private-network keys and state stay behind (sign in again after
/// import); snapshots and logs are not included.
pub(crate) fn export_vm(cfg: &Config, dest: &Path) -> Result<(), String> {
    if cfg.personal.is_some() { return Err("Personal workspaces keep sign-ins on their own disk. Use deskvm personal export to share only the setup.".into()); }
    if crate::suspend_file_exists(&cfg.name) {
        return Err(format!("{} is suspended: resume it and shut it down first", cfg.name));
    }
    let stage_root = vms_root().join(format!(".export-{}-{}", cfg.name, std::process::id()));
    let stage = stage_root.join(&cfg.name);
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        for f in ["disk", "efi-vars", "ssh_key", "ssh_key.pub", "machine-id"] {
            if cfg.dir.join(f).exists() {
                clone_file(&cfg.dir.join(f), &stage.join(f))?;
            }
        }
        copy_chrome_keyring(&cfg.dir, &stage)?;
        let mut c = cfg.clone();
        c.dir = stage.clone();
        c.overlay.clear();
        c.overlay_url.clear();
        // The owner's accounts stay with this Mac.
        c.integrations.oauth.clear();
        c.save().map_err(|e| e.to_string())?;
        let out = Command::new("/usr/bin/aa")
            .args(["archive", "-a", "lzfse", "-d"])
            .arg(&stage_root)
            .arg("-o")
            .arg(dest)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let _ = std::fs::remove_file(dest);
            return Err(format!("aa archive: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&stage_root);
    result
}

/// Import a `.deskvm` file as a new VM (named after the exported one, or `name`). It gets its
/// own SSH port, machine identity and, on the shared network, MAC and address. Returns the name.
pub(crate) fn import_vm(file: &Path, name: Option<&str>) -> Result<String, String> {
    let tmp = vms_root().join(format!(".import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = (|| -> Result<String, String> {
        let out = Command::new("/usr/bin/aa")
            .args(["extract", "-i"])
            .arg(file)
            .arg("-d")
            .arg(&tmp)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("not a deskvm export ({})", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let inner = std::fs::read_dir(&tmp)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.join("vm.conf").exists() && p.join("disk").exists())
            .ok_or("not a deskvm export (no vm.conf and disk inside)")?;
        let base = name
            .map(str::to_string)
            .or_else(|| inner.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "imported".into());
        if !valid_name(&base) {
            return Err("use letters, digits, - or _ for the name".into());
        }
        let mut new_name = base.clone();
        let mut n = 2;
        while vm_path(&new_name).exists() {
            new_name = format!("{base}-{n}");
            n += 1;
        }
        // Extraction writes the empty parts of the disk as zeros: make it sparse again.
        sparsify(&inner.join("disk"))?;
        let chrome_key = inner.join(crate::debian::CHROME_KEYRING_FILE);
        match std::fs::symlink_metadata(&chrome_key) {
            Ok(metadata) if metadata.is_file() => {
                if !std::fs::symlink_metadata(inner.join("guest")).is_ok_and(|m| m.is_dir()) {
                    return Err("The Chrome keyring key must be in the guest settings directory.".into());
                }
                std::fs::set_permissions(chrome_key, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                    .map_err(|e| e.to_string())?;
            }
            Ok(_) => return Err("The Chrome keyring key is not a regular file.".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        let old_name = inner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        std::fs::rename(&inner, vm_path(&new_name)).map_err(|e| e.to_string())?;
        let mut cfg = Config::load(&new_name)?;
        if new_name != old_name {
            cfg.pending_hostname = new_name.clone();
        }
        if cfg.network == "user" {
            cfg.ssh_port = next_free_ssh_port();
        } else {
            cfg.mac = random_mac();
            cfg.ip = next_free_ip();
            cfg.ssh_port = 0;
        }
        // Shared folders point at paths on the exporting Mac: keep only those that exist here.
        cfg.shares.retain(|s| s.path.is_dir());
        // Accounts are this Mac owner's to give: none come with a file, and no proxy CA or
        // placeholder from another Mac is kept.
        cfg.integrations.oauth.clear();
        let grants = crate::integrations::load_grants(&cfg.dir);
        if grants.iter().any(|g| g.key == "oauth") {
            crate::integrations::save_grants(&cfg.dir, &grants.into_iter().filter(|g| g.key != "oauth").collect::<Vec<_>>())?;
        }
        for f in ["oauth-ca.key", "oauth-ca.crt", "oauth-id"] {
            let _ = std::fs::remove_file(cfg.dir.join(f));
        }
        cfg.save().map_err(|e| e.to_string())?;
        let id = unsafe { VZGenericMachineIdentifier::new() };
        let data = unsafe { id.dataRepresentation() };
        std::fs::write(cfg.dir.join("machine-id"), data.to_vec()).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(cfg.dir.join("ssh_key"), std::os::unix::fs::PermissionsExt::from_mode(0o600));
        vm_log(&cfg, &format!("imported from {}", file.display()));
        Ok(new_name)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Turn runs of zero bytes into holes in place (APFS `F_PUNCHHOLE`), so an extracted disk
/// uses only the space of its data. Rewriting with seeks is not enough: APFS fills small gaps.
fn sparsify(path: &Path) -> Result<(), String> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct PunchHole {
        flags: u32,
        reserved: u32,
        offset: i64,
        length: i64,
    }
    const F_PUNCHHOLE: libc::c_int = 99;
    const BLOCK: usize = 4096;
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
    let fd = f.as_raw_fd();
    let mut buf = vec![0u8; 8 << 20];
    let mut pos = 0u64;
    let mut hole: Option<u64> = None; // start of the current zero run
    let punch = |start: u64, end: u64| -> Result<(), String> {
        if end <= start {
            return Ok(());
        }
        let arg = PunchHole { flags: 0, reserved: 0, offset: start as i64, length: (end - start) as i64 };
        if unsafe { libc::fcntl(fd, F_PUNCHHOLE, &arg) } != 0 {
            return Err(format!("punch hole: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    };
    loop {
        let mut n = 0;
        while n < buf.len() {
            let r = f.read(&mut buf[n..]).map_err(|e| e.to_string())?;
            if r == 0 {
                break;
            }
            n += r;
        }
        if n == 0 {
            break;
        }
        for i in (0..n).step_by(BLOCK) {
            let at = pos + i as u64;
            let zero = buf[i..(i + BLOCK).min(n)].iter().all(|&b| b == 0);
            match (zero, hole) {
                (true, None) => hole = Some(at),
                (false, Some(start)) => {
                    punch(start, at)?;
                    hole = None;
                }
                _ => {}
            }
        }
        pos += n as u64;
    }
    if let Some(start) = hole {
        // Not past the last whole block: the file keeps its length.
        punch(start, pos - pos % BLOCK as u64)?;
    }
    f.sync_all().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_restored_snapshot_keeps_the_vms_current_policy() {
        let snap = "# deskvm\ncpus=2\nssh_port=2222\nshares=old|rw|/tmp/old\nclipboard=both\negress=open\negress_allow=\n";
        let now = "# deskvm\ncpus=4\nssh_port=2231\nshares=\nautoforward=0\nclipboard=off\negress=limited\negress_allow=github.com\nssh=off\n";
        let merged = super::merge_restored_conf(snap, now);
        assert_eq!(merged, "# deskvm\ncpus=2\nssh_port=2231\nshares=\nautoforward=0\nclipboard=off\negress=limited\negress_allow=github.com\nssh=off\n");
    }
}
