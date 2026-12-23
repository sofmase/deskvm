//! deskvm — Linux desktop VMs on Apple's Virtualization.framework, with a manager window.
//!
//! GUI:  deskvm                      manager window (list, create, settings, start/stop)
//! CLI:  deskvm list
//!       deskvm create NAME [--cpus N] [--memory GiB] [--disk GiB] 
//!       deskvm start|stop|kill|status NAME
//!       deskvm ip NAME | deskvm ssh NAME [cmd…]
//!       deskvm quit
//! Each VM lives in ~/vms/NAME (vm.conf, disk, efi-vars, machine-id, ssh_key, seed.iso).
//! In a VM window, Control-Command-F toggles full screen; in full screen the guest gets
//! every key (⌘-Tab included) until you press Control-Command-F again.

mod apps;
mod gpu;
mod filedrag;
mod integrations;
mod notify;
mod oauth;
mod policy;
mod request_panel;
mod virgl;
mod personal;
mod profile_guidance;
mod personal_access;
mod audio;
mod certs;
mod cli;
mod agent_skill;
mod machine_tools;
mod debian;
mod firstboot;
mod keyboard;
mod keyboard_language;
mod workspace_input;
mod workspace_storage;
mod login;
mod omarchy;
mod ops;
mod qcow2;
mod recovery;
mod sandbox;
mod template_disk;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::ptr::NonNull;
use std::sync::{mpsc, LazyLock, Mutex, OnceLock};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSAutoresizingMaskOptions, NSBackingStoreType, NSBox, NSBoxType,
    NSButton, NSColor, NSControl, NSEvent, NSEventMask, NSEventModifierFlags, NSFont, NSMenu,
    NSMenuItem, NSProgressIndicator, NSProgressIndicatorStyle, NSScrollView, NSTextField,
    NSTitlePosition, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSData, NSError, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
    NSFileHandle, NSString, NSTimer, NSURL,
};
use objc2_virtualization::*;
use sha_crypt::{PasswordHasher, ShaCrypt};

const BAR_HEIGHT: f64 = 40.0;
const DEFAULT_VIEW_WIDTH: isize = 1280;
const DEFAULT_VIEW_HEIGHT: isize = 800;
const FEDORA_URL: &str =
    "https://download.fedoraproject.org/pub/fedora/linux/releases/43/Cloud/aarch64/images/Fedora-Cloud-Base-Generic-43-1.6.aarch64.qcow2";
const UBUNTU_URL: &str =
    "https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-arm64.img";

// ================================================================ paths & config

/// Append a timestamped line to ~/vms/NAME/deskvm.log (and stderr).
/// UI test hooks (`workspace-ui`, `panel ACTION`) press buttons and menu items for tests. They
/// could answer an owner's dialog, so they exist only in an app started with DESKVM_UI_TEST=1.
pub(crate) fn ui_test_hooks() -> bool {
    std::env::var_os("DESKVM_UI_TEST").is_some_and(|v| v == "1")
}

pub(crate) fn vm_log(cfg: &Config, msg: &str) {
    let ts = Command::new("date").arg("+%F %T").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    eprintln!("[{}] {ts} {msg}", cfg.name);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(cfg.dir.join("deskvm.log")) {
        let _ = writeln!(f, "{ts} {msg}");
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").expect("HOME"))
}

fn vms_root() -> PathBuf {
    std::env::var("DESKVM_ROOT").map(PathBuf::from).unwrap_or_else(|_| home().join("vms"))
}

fn vm_path(name: &str) -> PathBuf {
    vms_root().join(name)
}

fn socket_path() -> PathBuf {
    vms_root().join(".deskvm.sock")
}

#[derive(Clone)]
struct Config {
    name: String,
    dir: PathBuf,
    cpus: usize,
    memory_gib: u64,
    disk_gib: u64,
    mac: String,
    ip: String,
    network: String,
    ssh_port: u16,
    width: isize,
    height: isize,
    ssh_user: String,
    /// "kde" (VMs made by older versions may say "gnome"; informational).
    desktop: String,
    /// Linux distribution: "ubuntu" (24.04), "fedora" (43) or "debian" (13).
    distro: String,
    /// Forward the guest's listening TCP ports to the same port on 127.0.0.1.
    autoforward: bool,
    /// Mac folders shown in the guest at /mnt/mac/<name>.
    shares: Vec<Share>,
    /// Hostname to set in the guest once it is reachable (after a clone).
    pending_hostname: String,
    /// The VM window was full screen when last used; it opens that way again.
    fullscreen: bool,
    /// Guest pixels per window point: 2 = Sharp (Retina), 1 = Fast (a quarter of the pixels
    /// to draw; the VM has no GPU, so every pixel costs CPU).
    display_scale: u8,
    /// Private network the VM joins through deskvm-net: "", "warp", "cloudflare", "tailscale", "wireguard".
    overlay: String,
    /// Custom control server (Headscale) or Cloudflare One team; empty for the default.
    overlay_url: String,
    /// The private network is turned off: traffic goes direct (switchable while running).
    overlay_paused: bool,
    /// Install the bundled games (Craterline) in the guest. On unless `games=0`.
    games: bool,
    /// `gpu=virgl`: the desktop draws on our own virtio-gpu with VirGL (src/gpu.rs,
    /// src/virgl.rs), i.e. on the Mac GPU. `gpu=probe` (hidden) is the bare device probe.
    /// Empty when off.
    gpu: String,
    /// Route the guest's default Linux audio to Mac Speakers.
    mac_audio: bool,
    /// Start this VM when deskvm opens (with "Open deskvm at login": when you log in).
    autostart: bool,
    personal: Option<personal::Template>,
    /// What the VM may share with the Mac, before owner-approved grants
    /// (src/integrations.rs). A personal instance takes it from its pinned manifest.
    integrations: integrations::Integrations,
}

#[derive(Clone, PartialEq)]
struct Share {
    name: String,
    path: PathBuf,
    read_only: bool,
}

impl Config {
    fn distro_title(&self) -> &'static str {
        match self.distro.as_str() {
            "debian" => "Debian 13",
            "fedora" => "Fedora 43",
            "omarchy" => "Omarchy",
            _ => "Ubuntu 24.04",
        }
    }

    fn supports_apps(&self) -> bool {
        self.distro != "omarchy"
    }

    fn load(name: &str) -> Result<Config, String> {
        let dir = vm_path(name);
        let text = std::fs::read_to_string(dir.join("vm.conf"))
            .map_err(|e| format!("no VM named {name} ({e})"))?;
        let kv: HashMap<String, String> = text
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                if l.is_empty() || l.starts_with('#') {
                    return None;
                }
                let (k, v) = l.split_once('=')?;
                Some((k.trim().to_string(), v.trim().to_string()))
            })
            .collect();
        let get = |k: &str, d: &str| kv.get(k).cloned().unwrap_or_else(|| d.to_string());
        let disk_len = std::fs::metadata(dir.join("disk")).map(|m| m.len()).unwrap_or(0);
        let display_scale = if get("display_scale", "2") == "1" { 1 } else { 2 };
        let mut personal = kv.get("personal_v1").map(|s| personal::Template::parse(s)).transpose()?;
        if dir.join(".personal-v1").try_exists().map_err(|e| e.to_string())? != personal.is_some() {
            return Err("Incomplete personal workspace settings. Recreate it from the reviewed template.".into());
        }
        if let Some(t)=&personal && let Some(pin)=personal::binding(name)? {
            let doc=sandbox::templates::definitions::frozen(&pin)?;
            // The old file remains a compatibility projection. Never boot if
            // it disagrees with the instance's immutable reviewed source.
            let rendered=doc.pinned_app()?;
            if &rendered!=t || rendered.sizes()[0]!=get("cpus","") || rendered.sizes()[1]!=get("memory_gib",""){
                return Err("VM settings differ from the pinned workspace manifest.".into());
            }
            personal=Some(rendered);
        }
        if personal.is_some() && (!get("shares", "").is_empty() || get("autoforward", "1") != "0" || get("distro", "") != "debian") {
            return Err("Personal workspaces require Debian, no shared folders and no automatic port forwarding.".into());
        }
        let integrations = match &personal {
            Some(t) => t.integrations()?,
            None => integrations::Integrations::from_conf(|k| kv.get(k).cloned(), false)
                .map_err(|e| format!("{name}: vm.conf: {e}"))?,
        };
        Ok(Config {
            integrations,
            personal,
            name: name.to_string(),
            cpus: get("cpus", "4").parse().unwrap_or(4),
            memory_gib: get("memory_gib", "8").parse().unwrap_or(8),
            disk_gib: disk_len.div_ceil(1 << 30),
            mac: get("mac", ""),
            ip: get("ip", ""),
            network: get("network", "nat"),
            ssh_port: get("ssh_port", "0").parse().unwrap_or(0),
            width: get("width", "").parse().unwrap_or(DEFAULT_VIEW_WIDTH * display_scale as isize),
            height: get("height", "").parse().unwrap_or(DEFAULT_VIEW_HEIGHT * display_scale as isize),
            ssh_user: get("ssh_user", &std::env::var("USER").unwrap_or_default()),
            desktop: get("desktop", "kde"),
            distro: get("distro", "ubuntu"),
            autoforward: get("autoforward", "1") == "1",
            shares: get("shares", "")
                .split(';')
                .filter_map(|e| {
                    let mut f = e.splitn(3, '|');
                    let (n, ro, p) = (f.next()?, f.next()?, f.next()?);
                    (!n.is_empty()).then(|| Share { name: n.into(), read_only: ro == "ro", path: p.into() })
                })
                .collect(),
            pending_hostname: get("pending_hostname", ""),
            fullscreen: get("fullscreen", "0") == "1",
            display_scale,
            // NetBird was removed; a VM that used it starts without a private network.
            overlay: Some(get("overlay", "")).filter(|o| o != "netbird").unwrap_or_default(),
            overlay_url: get("overlay_url", ""),
            overlay_paused: get("overlay_paused", "0") == "1",
            games: get("games", "1") == "1",
            gpu: match get("gpu", "off").as_str() {
                m @ ("probe" | "virgl") => m.to_string(),
                _ => String::new(),
            },
            mac_audio: get("mac_audio", "1") == "1",
            autostart: get("autostart", "0") == "1",
            dir,
        })
    }

    fn save(&self) -> std::io::Result<()> {
        if self.personal.is_some() && (self.autoforward || !self.shares.is_empty()) {
            return Err(std::io::Error::other("Mac folders and automatic port forwarding are off for personal workspaces."));
        }
        let shares: Vec<String> = self
            .shares
            .iter()
            .map(|s| format!("{}|{}|{}", s.name, if s.read_only { "ro" } else { "rw" }, s.path.display()))
            .collect();
        let mut text = format!(
            "# deskvm settings for {name}\ncpus={cpus}\nmemory_gib={mem}\nmac={mac}\nip={ip}\nnetwork={net}\nssh_port={port}\nwidth={w}\nheight={h}\nssh_user={user}\ndesktop={desktop}\ndistro={distro}\nautoforward={af}\nshares={shares}\npending_hostname={ph}\nfullscreen={fs}\ndisplay_scale={ds}\noverlay={ov}\noverlay_url={ou}\noverlay_paused={op}\ngames={gm}\nmac_audio={ma}\nautostart={au}\n",
            name = self.name,
            cpus = self.cpus,
            mem = self.memory_gib,
            mac = self.mac,
            ip = self.ip,
            net = self.network,
            port = self.ssh_port,
            w = self.width,
            h = self.height,
            user = self.ssh_user,
            desktop = self.desktop,
            distro = self.distro,
            af = if self.autoforward { 1 } else { 0 },
            shares = shares.join(";"),
            ph = self.pending_hostname,
            fs = if self.fullscreen { 1 } else { 0 },
            ds = self.display_scale,
            ov = self.overlay,
            ou = self.overlay_url,
            op = if self.overlay_paused { 1 } else { 0 },
            gm = if self.games { 1 } else { 0 },
            ma = if self.mac_audio { 1 } else { 0 },
            au = if self.autostart { 1 } else { 0 },
        );
        if !self.gpu.is_empty() {
            text.push_str(&format!("gpu={}\n", self.gpu));
        }
        if let Some(t) = &self.personal {
            text.push_str(&format!("personal_v1={}\n", t.json()));
        } else {
            text.push_str(&self.integrations.conf());
        }
        let tmp = self.dir.join("vm.conf.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, self.dir.join("vm.conf"))
    }

    /// Bytes the disk image really occupies on the Mac (it is sparse).
    fn disk_used(&self) -> u64 {
        std::fs::metadata(self.dir.join("disk")).map(|m| m.blocks() * 512).unwrap_or(0)
    }
}

fn list_vms() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(vms_root())
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("vm.conf").exists())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.starts_with(['-', '.'])
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&ns(&p.to_string_lossy()))
}

// ================================================================ creating a VM

/// Progress of VMs being created, shown in the manager.
static PREPARING: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn set_progress(name: &str, msg: &str) {
    PREPARING.lock().unwrap().insert(name.to_string(), msg.to_string());
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{:?} failed: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The Ubuntu 24.04 arm64 cloud image (qcow2), cached in ~/vms/.cache.
fn base_image(name: &str, distro: &str) -> Result<PathBuf, String> {
    if distro == "debian" {
        return debian::fetch_image(|m| set_progress(name, m));
    }
    let cache = vms_root().join(".cache");
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    if distro == "fedora" {
        let img = cache.join("Fedora-Cloud-Base-Generic-43-1.6.aarch64.qcow2");
        if !img.exists() {
            set_progress(name, "downloading Fedora 43 (about 550 MB)");
            let part = cache.join("download.part");
            // The mirror redirector times out now and then; Fedora's own server is the fallback.
            let direct = FEDORA_URL.replace("download.fedoraproject.org", "dl.fedoraproject.org");
            let mut last = String::new();
            for url in [FEDORA_URL, direct.as_str()] {
                match run(Command::new("curl")
                    .args(["-fsSL", "--retry", "3", "--connect-timeout", "20", "-o"])
                    .arg(&part)
                    .arg(url))
                {
                    Ok(_) => {
                        last.clear();
                        break;
                    }
                    Err(e) => last = e,
                }
            }
            if !last.is_empty() {
                return Err(last);
            }
            std::fs::rename(&part, &img).map_err(|e| e.to_string())?;
        }
        return Ok(img);
    }
    let img = cache.join("ubuntu-24.04-server-cloudimg-arm64.img");
    if img.exists() {
        return Ok(img);
    }
    // Reuse Lima's download if there is one.
    let lima = home().join("Library/Caches/lima/download/by-url-sha256");
    if let Ok(rd) = std::fs::read_dir(&lima) {
        for e in rd.flatten() {
            let url = std::fs::read_to_string(e.path().join("url")).unwrap_or_default();
            if url.contains("ubuntu-24.04-server-cloudimg-arm64.img") && e.path().join("data").exists() {
                set_progress(name, "copying the Ubuntu image");
                std::fs::copy(e.path().join("data"), &img).map_err(|e| e.to_string())?;
                return Ok(img);
            }
        }
    }
    set_progress(name, "downloading Ubuntu 24.04 (about 600 MB)");
    let part = cache.join("download.part");
    run(Command::new("curl").args(["-fsSL", "-o"]).arg(&part).arg(UBUNTU_URL))?;
    std::fs::rename(&part, &img).map_err(|e| e.to_string())?;
    Ok(img)
}

fn host_timezone() -> String {
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy().to_string();
            s.split("zoneinfo/").nth(1).map(str::to_string)
        })
        .unwrap_or_else(|| "UTC".into())
}

/// macOS's NAT network for VMs is 192.168.64.0/24 with the Mac at .1. Its DHCP service
/// does not run on every Mac, so each VM gets a fixed address instead.
const NAT_PREFIX: &str = "192.168.64";

fn next_free_ip() -> String {
    let used: Vec<String> = list_vms()
        .iter()
        .filter_map(|n| Config::load(n).ok())
        .map(|c| c.ip)
        .collect();
    (10..250)
        .map(|i| format!("{NAT_PREFIX}.{i}"))
        .find(|ip| !used.contains(ip))
        .unwrap_or_else(|| format!("{NAT_PREFIX}.250"))
}

/// Default address on a new user-mode network. Converted VMs keep their existing address.
const USER_NET_IP: &str = "192.168.127.2";

/// deskvm-net (gvproxy's network plus private networks), shipped next to the deskvm binary.
fn net_helper_path() -> Option<PathBuf> {
    // Resolve symlinks: `deskvm` on PATH links into deskvm.app/Contents/MacOS.
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let p = exe.parent()?.join("deskvm-net");
    p.exists().then_some(p)
}

/// Files for the VM's private network.
pub(crate) fn overlay_key_file(cfg: &Config) -> PathBuf {
    cfg.dir.join("overlay.key")
}
pub(crate) fn wireguard_conf_file(cfg: &Config) -> PathBuf {
    cfg.dir.join("wireguard.conf")
}
pub(crate) fn net_api_socket(cfg: &Config) -> PathBuf {
    cfg.dir.join("net.sock")
}

fn gvproxy_path() -> Option<PathBuf> {
    ["/opt/podman/bin/gvproxy", "/opt/homebrew/bin/gvproxy", "/usr/local/bin/gvproxy"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}

fn next_free_ssh_port() -> u16 {
    let used: Vec<u16> = list_vms().iter().filter_map(|n| Config::load(n).ok()).map(|c| c.ssh_port).collect();
    (2231..2400u16)
        .find(|p| !used.contains(p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap_or(2399)
}

fn random_mac() -> String {
    let mut b = [0u8; 3];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut f, &mut b);
    }
    format!("52:55:55:{:02x}:{:02x}:{:02x}", b[0], b[1], b[2])
}

/// The fastest refresh rate among the Mac's screens (120 on ProMotion), read once when the VM
/// starts, for the guest display's EDID: the guest draws as many frames as the best screen can
/// show. A VM shown only on a slower screen still draws at this rate (more frames than it shows).
fn fastest_screen_hz() -> u32 {
    let fastest = objc2::MainThreadMarker::new()
        .and_then(|mtm| objc2_app_kit::NSScreen::screens(mtm).iter().map(|s| s.maximumFramesPerSecond()).max());
    fastest.map_or(60, |hz| hz.clamp(60, 240) as u32)
}

/// A file's lines indented for a `content: |` block in cloud-init's write_files.
fn indent(t: &str) -> String {
    t.lines().map(|l| format!("      {l}\n")).collect()
}

/// Plasma on Wayland (Fedora; Ubuntu with KDE): use deskvm's display scale, and switch to the
/// display's preferred mode (the deskvm window's size) whenever deskvm resizes it.
pub(crate) const DISPLAY_SCRIPT: &str = r#"#!/bin/sh
# deskvm (Plasma on Wayland): use deskvm's display scale, and switch to the display's
# preferred mode (the deskvm window's size) whenever deskvm resizes it.
fit() {
  k=$(cat /var/lib/deskvm-scale 2>/dev/null || echo 2)
  settings=$(kscreen-doctor -j 2>/dev/null | python3 -c 'import json, sys
from pathlib import Path

scale = float(sys.argv[1])
for output in json.load(sys.stdin).get("outputs", []):
    if output.get("connected") and output.get("enabled"):
        name = output["id"]
        current = output.get("currentModeId")
        preferred = output.get("preferredModes", [])
        # KScreen can keep the old size first in preferredModes after the host resizes.
        # The virtual DRM connector puts the current host size first in its mode list.
        connector = next(Path("/sys/class/drm").glob("card*-" + output["name"] + "/modes"), None)
        matching = []
        if connector:
            try:
                with connector.open() as modes:
                    dimensions = modes.readline().strip()
                matching = [m["id"] for m in output["modes"] if m["name"].split("@")[0] == dimensions]
            except OSError:
                pass
        if matching:
            preferred = [mode for mode in preferred if mode in matching] + matching
        if preferred and current != preferred[0] and current not in matching:
            print(f"output.{name}.mode.{preferred[0]}")
        if scale != output.get("scale"):
            print(f"output.{name}.scale.{scale:g}")
        break' "$k" 2>/dev/null) || return 1
  # Each setting is one argument, with no paths or other user data.
  [ -z "$settings" ] || kscreen-doctor $settings >/dev/null 2>&1
}
if [ "${1:-}" = --once ]; then
  fit
  exit $?
fi
# Apply as soon as KWin offers the output, then catch mode changes as login settles.
for delay in 0 0.3 0.7 1 2; do
  sleep "$delay"
  fit
done
udevadm monitor --udev --subsystem-match=drm | while read -r line; do
  case "$line" in *change*) sleep 0.5; fit ;; esac
done
"#;

/// Points kept below the Mac screen's height on the Apps mode guest display for the Plasma panel.
const APPS_PANEL_ROOM: f64 = 80.0;

fn cloud_init(cfg: &Config, desktop: &str, pubkey: &str, pw_hash: &str) -> (String, String, String) {
    if cfg.distro == "fedora" {
        return cloud_init_fedora(cfg, pubkey, pw_hash);
    }
    let user = &cfg.ssh_user;
    let tz = host_timezone();
    let prebuilt = cfg.distro == "debian";
    // Both sessions use KWin's Wayland protocols and follow the window through kscreen-doctor.
    let _ = desktop;
    let session_files = if prebuilt {
        format!(r#"  - path: /etc/greetd/config.toml
    content: |
{greetd}  - path: {loop_path}
    permissions: "0755"
    content: |
{session_loop}  - path: {type_path}
    content: |
{session_type}  # KWin resolves the helper's per-app Wayland permissions through the desktop service database.
  - path: /etc/xdg/menus/applications.menu
    content: |
{menu}"#, menu = indent(include_str!("../guest/deskvm-coherence/applications.menu")), greetd = indent(&debian::greetd_config(user)), loop_path = debian::SESSION_LOOP_PATH,
            session_loop = indent(debian::SESSION_LOOP), type_path = debian::GREETD_SESSION_TYPE_PATH,
            session_type = indent(debian::GREETD_SESSION_TYPE))
    } else {
        format!("  - path: /etc/sddm.conf.d/autologin.conf\n    content: |\n      [Autologin]\n      User={user}\n      Session=plasmawayland\n\
         \x20 - path: /etc/xdg/autostart/deskvm-display.desktop\n    content: |\n      [Desktop Entry]\n      Type=Application\n      Name=deskvm display follows window\n      Exec=/usr/local/bin/deskvm-display\n      NoDisplay=true\n")
    };
    let desktop_files = format!(
        "{session_files}  - path: /etc/deskvm-wayland\n    content: |\n      kwin\n\
         \x20 - path: /usr/local/bin/deskvm-display\n    permissions: \"0755\"\n    content: |\n{display}",
        display = indent(DISPLAY_SCRIPT),
    );
    let (gw, dns) = if cfg.network == "user" {
        ("192.168.127.1".to_string(), "192.168.127.1".to_string())
    } else {
        (format!("{NAT_PREFIX}.1"), format!("{NAT_PREFIX}.1, 1.1.1.1, 8.8.8.8"))
    };
    let settings_script = indent(GUEST_SETTINGS_SCRIPT);
    let settings_unit = indent(GUEST_SETTINGS_UNIT);
    let (packages, installer_file, installer_tasks) = if prebuilt {
        (String::new(), String::new(), "  - systemctl enable --now deskvm-settings.service\n")
    } else {
        (
            "package_update: true\npackages:\n  - openssh-server\n  - pulseaudio-utils\n  # Dependencies for the bundled game, installed separately by DeskVM.\n  - python3-pygame\n  - python3-numpy\n".into(),
            format!("  - path: /usr/local/sbin/deskvm-install-desktop\n    permissions: \"0755\"\n    content: |\n{}", indent(&firstboot::install_script("ubuntu", desktop))),
            "  - systemctl enable deskvm-settings.service\n  # A failed install stays up with its network for Retry.\n  - /usr/local/sbin/deskvm-install-desktop\npower_state:\n  mode: reboot\n  message: deskvm first-boot setup finished\n  condition: [test, -e, /var/lib/deskvm/desktop-installed]\n",
        )
    };
    let user_data = format!(
        r#"#cloud-config
hostname: {name}
timezone: {tz}
users:
  - name: {user}
    gecos: {user}
    shell: /bin/bash
    groups: [sudo, adm]
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    passwd: "{pw_hash}"
    ssh_authorized_keys:
      - {pubkey}
ssh_pwauth: false
bootcmd:
  # Keep the console readable during the first install: systemd prints a line for every SSH
  # login (deskvm reads the guest every few seconds). SIGRTMIN+21 turns its console status off.
  - [bash, -c, "kill -s SIGRTMIN+21 1"]
{packages}mounts:
  - [rosetta, /mnt/rosetta, virtiofs, "defaults,nofail", "0", "0"]
  - [deskvm, /mnt/mac, virtiofs, "defaults,nofail", "0", "0"]
write_files:
{desktop_files}{installer_file}  - path: /usr/local/sbin/deskvm-settings
    permissions: "0755"
    content: |
{settings_script}  - path: /etc/systemd/system/deskvm-settings.service
    content: |
{settings_unit}  - path: /etc/xdg/kxkbrc
    content: |
      # Mac keyboards: Command acts as Ctrl (Cmd+C, Cmd+V, Cmd+T...), Control acts as the Meta key.
      [Layout]
      Options=ctrl:swap_lwin_lctl,ctrl:swap_rwin_rctl
      ResetOldOptions=true
  - path: /etc/xdg/kdeglobals
    content: |
      # No GPU in the VM: every animation frame is drawn on the CPU (llvmpipe).
      [KDE]
      AnimationDurationFactor=0
  - path: /etc/xdg/powermanagementprofilesrc
    content: |
      # deskvm: the VM's power button (Shut down in deskvm) powers off without a prompt.
      [AC][HandleButtonEvents]
      powerButtonAction=8
      [Battery][HandleButtonEvents]
      powerButtonAction=8
      [LowBattery][HandleButtonEvents]
      powerButtonAction=8
  - path: /etc/systemd/logind.conf.d/deskvm-power.conf
    content: |
      # deskvm: Shut down (the VM's power button) powers off. Plasma 5.27 on Wayland blocks
      # logind's power key handling and then ignores the key; logind takes it regardless.
      [Login]
      HandlePowerKey=poweroff
      PowerKeyIgnoreInhibited=yes
  - path: /usr/local/sbin/deskvm-netwatch
    permissions: "0755"
    content: |
      #!/bin/sh
      # Report to the serial console (console.log on the host) whenever the gateway stops answering.
      # Quiet until the network has worked once (boot is not an outage).
      down=0; seen=0
      while :; do
        if ping -c1 -W3 {gw} >/dev/null 2>&1; then
          [ $down = 1 ] && echo "deskvm-netwatch: $(date +%T) network back" > /dev/hvc0
          down=0; seen=1
        elif [ $seen = 1 ]; then
          if [ $down = 0 ]; then
            {{ echo "deskvm-netwatch: $(date +%T) gateway {gw} not answering"; ip -br link; ip -br addr; ip route; networkctl list --no-pager; nmcli -t device 2>/dev/null; }} > /dev/hvc0 2>&1
          fi
          down=1
        fi
        sleep 10
      done
  - path: /etc/systemd/system/deskvm-netwatch.service
    content: |
      [Unit]
      Description=deskvm network watch
      After=network.target
      [Service]
      ExecStart=/usr/local/sbin/deskvm-netwatch
      Restart=always
      [Install]
      WantedBy=multi-user.target
  - path: /etc/binfmt.d/rosetta.conf
    content: |
      :rosetta:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00:\xff\xff\xff\xff\xff\xfe\xfe\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/mnt/rosetta/rosetta:OCF
runcmd:
  - systemctl enable --now deskvm-netwatch.service
{installer_tasks}"#,
        name = cfg.name,
    );
    let meta = format!("instance-id: {}-{}\nlocal-hostname: {}\n", cfg.name, std::process::id(), cfg.name);
    // DeskVM's NAT and user-mode network use IPv4. Debian's networkd can fail the whole
    // interface while setting up DHCPv6 from router advertisements on this virtual link.
    let ipv4_only = if prebuilt { "    accept-ra: false\n" } else { "" };
    let net = format!(
        "version: 2\nethernets:\n  eth0:\n    match:\n      macaddress: \"{mac}\"\n    set-name: eth0\n    renderer: networkd\n{ipv4_only}    addresses: [{ip}/24]\n    routes:\n      - to: default\n        via: {gw}\n    nameservers:\n      addresses: [{dns}]\n",
        mac = cfg.mac,
        ip = cfg.ip,
    );
    (user_data, meta, net)
}

/// First boot for Fedora 43 Cloud: dnf, the wheel group, NetworkManager, KDE Plasma on Wayland.
fn cloud_init_fedora(cfg: &Config, pubkey: &str, pw_hash: &str) -> (String, String, String) {
    let user = &cfg.ssh_user;
    let tz = host_timezone();
    let (gw, dns) = if cfg.network == "user" {
        ("192.168.127.1".to_string(), "192.168.127.1".to_string())
    } else {
        (format!("{NAT_PREFIX}.1"), format!("{NAT_PREFIX}.1, 1.1.1.1, 8.8.8.8"))
    };
    let settings_script = indent(GUEST_SETTINGS_SCRIPT);
    let settings_unit = indent(GUEST_SETTINGS_UNIT);
    let install_script = indent(&firstboot::install_script("fedora", "kde"));
    let display = indent(DISPLAY_SCRIPT);
    let user_data = format!(
        r#"#cloud-config
hostname: {name}
timezone: {tz}
users:
  - name: {user}
    gecos: {user}
    shell: /bin/bash
    groups: [wheel, adm]
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    passwd: "{pw_hash}"
    ssh_authorized_keys:
      - {pubkey}
ssh_pwauth: false
bootcmd:
  # Keep the console readable during the first install: systemd prints a line for every SSH
  # login (deskvm reads the guest every few seconds). SIGRTMIN+21 turns its console status off.
  - [bash, -c, "kill -s SIGRTMIN+21 1"]
packages:
  - pulseaudio-utils
  - python3-pygame
  - python3-numpy
mounts:
  - [rosetta, /mnt/rosetta, virtiofs, "defaults,nofail,context=system_u:object_r:bin_t:s0", "0", "0"]
  - [deskvm, /mnt/mac, virtiofs, "defaults,nofail", "0", "0"]
write_files:
  - path: /etc/sddm.conf.d/autologin.conf
    content: |
      [Autologin]
      User={user}
      Session=plasma
  - path: /usr/local/bin/deskvm-display
    permissions: "0755"
    content: |
{display}  - path: /etc/xdg/autostart/deskvm-display.desktop
    content: |
      [Desktop Entry]
      Type=Application
      Name=deskvm display follows window
      Exec=/usr/local/bin/deskvm-display
      NoDisplay=true
  - path: /usr/local/sbin/deskvm-install-desktop
    permissions: "0755"
    content: |
{install_script}  - path: /usr/local/sbin/deskvm-settings
    permissions: "0755"
    content: |
{settings_script}  - path: /etc/systemd/system/deskvm-settings.service
    content: |
{settings_unit}  - path: /etc/xdg/kxkbrc
    content: |
      # Mac keyboards: Command acts as Ctrl (Cmd+C, Cmd+V, Cmd+T...), Control acts as the Meta key.
      [Layout]
      Options=ctrl:swap_lwin_lctl,ctrl:swap_rwin_rctl
      ResetOldOptions=true
  - path: /etc/xdg/kdeglobals
    content: |
      # No GPU in the VM: every animation frame is drawn on the CPU (llvmpipe).
      [KDE]
      AnimationDurationFactor=0
  - path: /etc/xdg/powerdevilrc
    content: |
      # deskvm: the VM's power button (Shut down in deskvm) powers off without a prompt (Plasma 6).
      [AC][SuspendAndShutdown]
      PowerButtonAction=8
      [Battery][SuspendAndShutdown]
      PowerButtonAction=8
      [LowBattery][SuspendAndShutdown]
      PowerButtonAction=8
  - path: /etc/binfmt.d/rosetta.conf
    content: |
      :rosetta:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00:\xff\xff\xff\xff\xff\xfe\xfe\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/mnt/rosetta/rosetta:OCF
runcmd:
  - systemctl enable deskvm-settings.service
  # The desktop is installed here rather than through `packages:` so a dropped download is
  # retried; the VM switches to it (sddm, graphical boot) only if that worked.
  - /usr/local/sbin/deskvm-install-desktop
power_state:
  mode: reboot
  message: deskvm first-boot setup finished
  # Only into a desktop that is there; a failed install stays up, with its network, for Retry.
  condition: [test, -e, /var/lib/deskvm/desktop-installed]
"#,
        name = cfg.name,
    );
    let meta = format!("instance-id: {}-{}\nlocal-hostname: {}\n", cfg.name, std::process::id(), cfg.name);
    let net = format!(
        "version: 2\nethernets:\n  eth0:\n    match:\n      macaddress: \"{mac}\"\n    set-name: eth0\n    addresses: [{ip}/24]\n    routes:\n      - to: 0.0.0.0/0\n        via: {gw}\n    nameservers:\n      addresses: [{dns}]\n",
        mac = cfg.mac,
        ip = cfg.ip,
    );
    (user_data, meta, net)
}

fn guest_password_hash() -> Result<sha_crypt::PasswordHash, String> {
    // Twelve bytes encode to 16 characters, the maximum SHA-crypt salt Linux accepts.
    let mut salt = [0; 12];
    getrandom::fill(&mut salt).map_err(|e| format!("could not generate the guest password salt: {e}"))?;
    ShaCrypt::SHA512
        .hash_password_with_salt(b"linux", &salt)
        .map_err(|e| format!("could not generate the guest password hash: {e}"))
}

#[cfg(test)]
#[test]
fn guest_password_hash_uses_linux_compatible_salt() {
    let hash = guest_password_hash().unwrap();
    let fields: Vec<_> = hash.as_str().split('$').collect();
    assert_eq!(&fields[..3], &["", "6", "rounds=5000"]);
    assert_eq!(fields[3].len(), 16);
    assert_ne!(hash.as_str(), guest_password_hash().unwrap().as_str());
}

fn create_vm(name: &str, cpus: usize, memory_gib: u64, disk_gib: u64, desktop: &str, distro: &str) -> Result<(), String> {
    create_with_template(name, cpus, memory_gib, disk_gib, desktop, distro, None, None,None)
}

fn create_with_template(name: &str, cpus: usize, memory_gib: u64, disk_gib: u64, desktop: &str, distro: &str, template: Option<&personal::Template>, quick: Option<debian::App>, pin:Option<&sandbox::templates::definitions::Pin>) -> Result<(), String> {
    let is_omarchy = distro.eq_ignore_ascii_case("omarchy");
    let distro = if is_omarchy {
        "omarchy"
    } else if distro.eq_ignore_ascii_case("debian") {
        "debian"
    } else if distro.eq_ignore_ascii_case("fedora") {
        "fedora"
    } else {
        "ubuntu"
    };
    let desktop = if is_omarchy {
        if !desktop.eq_ignore_ascii_case("hyprland") {
            return Err("Omarchy uses its Hyprland desktop.".into());
        }
        if disk_gib < omarchy::DISK_GIB {
            return Err(format!("Omarchy needs at least {} GB of disk space.", omarchy::DISK_GIB));
        }
        "hyprland"
    } else {
        if !desktop.eq_ignore_ascii_case("kde") {
            return Err(format!("desktop {desktop} is not offered: this template uses KDE Plasma on Wayland"));
        }
        "kde"
    };
    if !valid_name(name) {
        return Err("use letters, digits, - or _ for the name".into());
    }
    let dir = vm_path(name);
    // Claim the name before downloads or disk writes. Only this creator can clean it up.
    if let Err(e) = std::fs::create_dir_all(vms_root()).and_then(|_| std::fs::create_dir(&dir)) {
        PREPARING.lock().unwrap().remove(name);
        return Err(format!("{}: {e}", dir.display()));
    }
    let result = (|| -> Result<(), String> {
        let disk = dir.join("disk");
        let mut origin = None;
        if is_omarchy {
            omarchy::create(&disk, disk_gib, |message| set_progress(name, message))?;
        } else if distro == "debian" {
            let img = base_image(name, distro)?;
            if quick.is_some() || template.is_some_and(|t| !t.is_vault()) {
                let browser = template.is_some_and(personal::Template::is_browser)
                    || matches!(quick, Some(debian::App::Firefox));
                let (firefox_ready, recipe) = sandbox::prepared::desktop::fork(&img, &disk, disk_gib << 30, browser,
                    |message| set_progress(name, message))?;
                origin = Some(workspace_storage::Origin::clean(firefox_ready, recipe));
                if let Some(t) = template && (!browser || firefox_ready) {
                    std::fs::write(dir.join(".first-app"), t.id()).map_err(|e|e.to_string())?;
                }
            } else {
                if let Some(t) = template {
                    set_progress(name, "verifying the workspace image");
                    t.verify_image(&img)?;
                }
                set_progress(name, "preparing the template disk");
                let cache = vms_root().join(".cache/template-disks-v1");
                template_disk::create(&img, &cache, &disk, disk_gib << 30, |message| set_progress(name, message))?;
            }
            if template.is_some() {
                let marker=if let Some(pin)=pin {serde_json::to_vec(pin).map_err(|e|e.to_string())?}else{b"1\n".to_vec()};
                std::fs::write(dir.join(".personal-v1"), marker).map_err(|e| e.to_string())?;
            }
        } else {
            let img = base_image(name, distro)?;
            set_progress(name, "unpacking the disk image");
            qcow2::convert_to_raw(&img, &disk, disk_gib << 30)?;
        }

        let bundled_network = net_helper_path().is_some();
        let use_helper = bundled_network || gvproxy_path().is_some();
        let cfg = Config {
            name: name.to_string(),
            dir: dir.clone(),
            cpus,
            memory_gib,
            disk_gib,
            mac: random_mac(),
            ip: if use_helper { USER_NET_IP.to_string() } else { next_free_ip() },
            network: if use_helper { "user".into() } else { "nat".into() },
            ssh_port: if use_helper { next_free_ssh_port() } else { 0 },
            width: DEFAULT_VIEW_WIDTH * 2,
            height: DEFAULT_VIEW_HEIGHT * 2,
            ssh_user: if is_omarchy { "deskvm".into() } else { std::env::var("USER").unwrap_or_else(|_| "user".into()) },
            desktop: desktop.to_string(),
            distro: distro.to_string(),
            personal: template.cloned(),
            autoforward: template.is_none(),
            shares: Vec::new(),
            pending_hostname: String::new(),
            fullscreen: false,
            display_scale: 2,
            overlay: if bundled_network && template.is_none() { "warp".into() } else { String::new() },
            overlay_url: String::new(),
            overlay_paused: false,
            games: !is_omarchy && template.is_none(),
            gpu: String::new(),
            mac_audio: !is_omarchy && template.is_none(),
            autostart: false,
            integrations: match template {
                Some(t) => t.integrations()?,
                None => integrations::Integrations::defaults(false),
            },
        };
        if template.is_none() {
            cfg.save().map_err(|e| e.to_string())?;
        }

        set_progress(name, "writing first-boot settings");
        run(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C"])
            .arg(format!("deskvm-{name}"))
            .arg("-f")
            .arg(dir.join("ssh_key")))?;
        if !is_omarchy {
            let pubkey = std::fs::read_to_string(dir.join("ssh_key.pub")).map_err(|e| e.to_string())?;
            let pw_hash = guest_password_hash()?;
            let (user_data, meta, net) = cloud_init(&cfg, desktop, pubkey.trim(), pw_hash.as_str());
            let seed_dir = dir.join(".seed");
            std::fs::create_dir_all(&seed_dir).map_err(|e| e.to_string())?;
            std::fs::write(seed_dir.join("user-data"), user_data).map_err(|e| e.to_string())?;
            std::fs::write(seed_dir.join("meta-data"), meta).map_err(|e| e.to_string())?;
            std::fs::write(seed_dir.join("network-config"), net).map_err(|e| e.to_string())?;
            run(Command::new("hdiutil")
                .args(["makehybrid", "-quiet", "-iso", "-joliet", "-default-volume-name", "cidata", "-o"])
                .arg(dir.join("seed.iso"))
                .arg(&seed_dir))?;
            let _ = std::fs::remove_dir_all(&seed_dir);
        }

        create_platform_identity(&dir)?;
        if let Some(source) = origin { source.save(&dir)?; }
        // Publish a personal VM to the Library only after its identity and seed are ready.
        if template.is_some() {
            cfg.save().map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    PREPARING.lock().unwrap().remove(name);
    result
}

// ================================================================ VZ configuration

fn create_platform_identity(dir: &Path) -> Result<(), String> {
    unsafe {
        let id = VZGenericMachineIdentifier::new();
        std::fs::write(dir.join("machine-id"), id.dataRepresentation().to_vec())
            .map_err(|e| e.to_string())?;
        VZEFIVariableStore::initCreatingVariableStoreAtURL_options_error(
            VZEFIVariableStore::alloc(),
            &file_url(&dir.join("efi-vars")),
            VZEFIVariableStoreInitializationOptions::empty(),
        )
        .map_err(|e| e.localizedDescription().to_string())?;
    }
    Ok(())
}

fn boot_configuration(dir: &Path, cpus: usize, memory_gib: u64) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    let err = |what: &str, e: Retained<NSError>| format!("{what}: {}", e.localizedDescription());
    unsafe {
        let conf = VZVirtualMachineConfiguration::new();
        conf.setCPUCount(cpus);
        conf.setMemorySize(memory_gib << 30);

        let platform = VZGenericPlatformConfiguration::new();
        let id_bytes = std::fs::read(dir.join("machine-id")).map_err(|e| format!("machine-id: {e}"))?;
        let id = VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &NSData::with_bytes(&id_bytes),
        )
        .ok_or("machine-id is damaged")?;
        platform.setMachineIdentifier(&id);
        conf.setPlatform(&platform);

        let boot = VZEFIBootLoader::new();
        let store =
            VZEFIVariableStore::initWithURL(VZEFIVariableStore::alloc(), &file_url(&dir.join("efi-vars")));
        boot.setVariableStore(Some(&store));
        conf.setBootLoader(Some(&boot));

        // Disk (+ the cloud-init seed while it exists).
        let mut disks: Vec<Retained<VZStorageDeviceConfiguration>> = Vec::new();
        // Cached + fsync, as Lima does: the default (automatic) caching corrupts ext4 on Apple
        // silicon under heavy writes (utmapp/UTM#4840).
        let disk = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_cachingMode_synchronizationMode_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &file_url(&dir.join("disk")),
            false,
            VZDiskImageCachingMode::Cached,
            VZDiskImageSynchronizationMode::Fsync,
        )
        .map_err(|e| err("disk", e))?;
        disks.push(Retained::into_super(VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &disk,
        )));
        let seed = dir.join("seed.iso");
        if seed.exists() {
            let iso = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                VZDiskImageStorageDeviceAttachment::alloc(),
                &file_url(&seed),
                true,
            )
            .map_err(|e| err("seed", e))?;
            disks.push(Retained::into_super(VZVirtioBlockDeviceConfiguration::initWithAttachment(
                VZVirtioBlockDeviceConfiguration::alloc(),
                &iso,
            )));
        }
        conf.setStorageDevices(&NSArray::from_retained_slice(&disks));

        Ok(conf)
    }
}

fn build_configuration(cfg: &Config, net_fd: Option<i32>) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    let err = |what: &str, e: Retained<NSError>| format!("{what}: {}", e.localizedDescription());
    let conf = boot_configuration(&cfg.dir, cfg.cpus, cfg.memory_gib)?;
    unsafe {
        let net = VZVirtioNetworkDeviceConfiguration::new();
        match net_fd {
            Some(fd) => {
                let handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(NSFileHandle::alloc(), fd, true);
                let att = VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
                    VZFileHandleNetworkDeviceAttachment::alloc(),
                    &handle,
                );
                net.setAttachment(Some(&att));
            }
            None => net.setAttachment(Some(&VZNATNetworkDeviceAttachment::new())),
        }
        let mac = VZMACAddress::initWithString(VZMACAddress::alloc(), &ns(&cfg.mac)).ok_or("bad mac")?;
        net.setMACAddress(&mac);
        let net_ref: &VZNetworkDeviceConfiguration = &net;
        conf.setNetworkDevices(&NSArray::from_slice(&[net_ref]));

        let gpu = VZVirtioGraphicsDeviceConfiguration::new();
        let scanout = VZVirtioGraphicsScanoutConfiguration::initWithWidthInPixels_heightInPixels(
            VZVirtioGraphicsScanoutConfiguration::alloc(),
            cfg.width,
            cfg.height,
        );
        gpu.setScanouts(&NSArray::from_slice(&[&*scanout]));
        let gpu_ref: &VZGraphicsDeviceConfiguration = &gpu;
        conf.setGraphicsDevices(&NSArray::from_slice(&[gpu_ref]));
        if !cfg.gpu.is_empty() {
            let display = (cfg.width as u32, cfg.height as u32);
            let note = gpu::add_device(&conf, &cfg.dir, cfg.gpu == "virgl", display, fastest_screen_hz())?;
            vm_log(cfg, &format!("gpu: {} device added ({note}; see gpu.log)", cfg.gpu));
        }
        let kbd = VZUSBKeyboardConfiguration::new();
        let kbd_ref: &VZKeyboardConfiguration = &kbd;
        conf.setKeyboards(&NSArray::from_slice(&[kbd_ref]));
        let ptr = VZUSBScreenCoordinatePointingDeviceConfiguration::new();
        let ptr_ref: &VZPointingDeviceConfiguration = &ptr;
        conf.setPointingDevices(&NSArray::from_slice(&[ptr_ref]));

        let sound = VZVirtioSoundDeviceConfiguration::new();
        let out = VZVirtioSoundDeviceOutputStreamConfiguration::new();
        out.setSink(Some(&VZHostAudioOutputStreamSink::new()));
        let out_ref: &VZVirtioSoundDeviceStreamConfiguration = &out;
        sound.setStreams(&NSArray::from_slice(&[out_ref]));
        let sound_ref: &VZAudioDeviceConfiguration = &sound;
        conf.setAudioDevices(&NSArray::from_slice(&[sound_ref]));

        // Serial console to console.log, then the SPICE agent port for clipboard sharing.
        let serial = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        let log = VZFileSerialPortAttachment::initWithURL_append_error(
            VZFileSerialPortAttachment::alloc(),
            &file_url(&cfg.dir.join("console.log")),
            true,
        )
        .map_err(|e| err("console log", e))?;
        serial.setAttachment(Some(&log));
        let serial_ref: &VZSerialPortConfiguration = &serial;
        conf.setSerialPorts(&NSArray::from_slice(&[serial_ref]));
        if cfg.personal.is_none() {
            let console = VZVirtioConsoleDeviceConfiguration::new();
            let port = VZVirtioConsolePortConfiguration::new();
            port.setName(Some(&VZSpiceAgentPortAttachment::spiceAgentPortName()));
            let spice = VZSpiceAgentPortAttachment::new();
            // Desktop mode's clipboard is the SPICE agent's, which copies both ways or not at all:
            // it is on only for `clipboard both`, from the VM's start.
            spice.setSharesClipboard(integrations::effective(cfg).clipboard == integrations::Flow::Both);
            port.setAttachment(Some(&spice));
            console.ports().setObject_atIndexedSubscript(Some(&port), 0);
            let console_ref: &VZConsoleDeviceConfiguration = &console;
            conf.setConsoleDevices(&NSArray::from_slice(&[console_ref]));
        }

        // vsock, for seamless guest apps (src/apps.rs).
        let vsock = VZVirtioSocketDeviceConfiguration::new();
        let vsock_ref: &VZSocketDeviceConfiguration = &vsock;
        conf.setSocketDevices(&NSArray::from_slice(&[vsock_ref]));

        // Rosetta, so x86_64 Linux programs run too.
        let mut shares: Vec<Retained<VZDirectorySharingDeviceConfiguration>> = Vec::new();
        // The class exists only on Apple silicon; asking it on Intel panics.
        if cfg!(target_arch = "aarch64")
            && VZLinuxRosettaDirectoryShare::availability() == VZLinuxRosettaAvailability::Installed
        {
            if let Ok(rosetta) =
                VZLinuxRosettaDirectoryShare::initWithError(VZLinuxRosettaDirectoryShare::alloc())
            {
                let fs = VZVirtioFileSystemDeviceConfiguration::initWithTag(
                    VZVirtioFileSystemDeviceConfiguration::alloc(),
                    &ns("rosetta"),
                );
                fs.setShare(Some(&rosetta));
                shares.push(Retained::into_super(fs));
            }
        }
        if cfg.personal.is_none() {
            // Mac folders: one device, tag "deskvm", each folder a subdirectory of /mnt/mac.
            let fs = VZVirtioFileSystemDeviceConfiguration::initWithTag(
                VZVirtioFileSystemDeviceConfiguration::alloc(),
                &ns("deskvm"),
            );
            fs.setShare(Some(&mac_folders_share(&cfg.shares)));
            shares.push(Retained::into_super(fs));
        }
        // Settings for the guest to apply at boot, before the desktop starts (tag "deskvm-meta").
        let meta_dir = write_guest_settings(cfg)?;
        let meta = VZVirtioFileSystemDeviceConfiguration::initWithTag(
            VZVirtioFileSystemDeviceConfiguration::alloc(),
            &ns("deskvm-meta"),
        );
        let meta_share = VZSingleDirectoryShare::initWithDirectory(
            VZSingleDirectoryShare::alloc(),
            &VZSharedDirectory::initWithURL_readOnly(VZSharedDirectory::alloc(), &file_url(&meta_dir), true),
        );
        meta.setShare(Some(&meta_share));
        shares.push(Retained::into_super(meta));
        conf.setDirectorySharingDevices(&NSArray::from_retained_slice(&shares));

        let ent = VZVirtioEntropyDeviceConfiguration::new();
        let ent_ref: &VZEntropyDeviceConfiguration = &ent;
        conf.setEntropyDevices(&NSArray::from_slice(&[ent_ref]));
        let balloon = VZVirtioTraditionalMemoryBalloonDeviceConfiguration::new();
        let balloon_ref: &VZMemoryBalloonDeviceConfiguration = &balloon;
        conf.setMemoryBalloonDevices(&NSArray::from_slice(&[balloon_ref]));

        conf.validateWithError().map_err(|e| err("configuration", e))?;
        Ok(conf)
    }
}

/// Where a suspended VM's memory is saved.
pub(crate) fn suspend_file(cfg: &Config) -> PathBuf {
    cfg.dir.join(recovery::STATE)
}

/// The Mac folders a VM sees, as one virtiofs share (missing folders are left out).
/// Write the files the guest reads at boot from the "deskvm-meta" share.
fn write_guest_settings(cfg: &Config) -> Result<PathBuf, String> {
    let dir = cfg.dir.join("guest");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("display-scale"), format!("{}\n", cfg.display_scale)).map_err(|e| e.to_string())?;
    if cfg.distro == "omarchy" {
        std::fs::copy(cfg.dir.join("ssh_key.pub"), dir.join("ssh_key.pub")).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

/// Runs in the guest before the display manager: applies what deskvm hands it (display scale).
pub(crate) const GUEST_SETTINGS_SCRIPT: &str = r#"#!/bin/sh
# deskvm-settings v1: apply deskvm's settings (virtiofs tag deskvm-meta) before the desktop starts.
mkdir -p /run/deskvm
mountpoint -q /run/deskvm || mount -t virtiofs -o ro deskvm-meta /run/deskvm 2>/dev/null || exit 0
s=$(tr -dc 0-9 < /run/deskvm/display-scale 2>/dev/null)
case "$s" in 1|2) ;; *) exit 0 ;; esac
[ "$(cat /var/lib/deskvm-scale 2>/dev/null)" = "$s" ] && exit 0
# Plasma on Wayland scales everything itself (deskvm-display sets the scale at login).
printf '[KDE]\nAnimationDurationFactor=0\n' > /etc/xdg/kdeglobals
echo "$s" > /var/lib/deskvm-scale
"#;

pub(crate) const GUEST_SETTINGS_UNIT: &str = "[Unit]
Description=Apply deskvm settings before the desktop starts
After=local-fs.target
Before=display-manager.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/deskvm-settings
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
";

fn mac_folders_share(shares: &[Share]) -> Retained<VZDirectoryShare> {
    let mut keys: Vec<Retained<NSString>> = Vec::new();
    let mut dirs: Vec<Retained<VZSharedDirectory>> = Vec::new();
    for s in shares.iter().filter(|s| s.path.is_dir()) {
        keys.push(ns(&s.name));
        dirs.push(unsafe {
            VZSharedDirectory::initWithURL_readOnly(VZSharedDirectory::alloc(), &file_url(&s.path), s.read_only)
        });
    }
    let k: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let d: Vec<&VZSharedDirectory> = dirs.iter().map(|d| &**d).collect();
    let dict = objc2_foundation::NSDictionary::from_slices(&k, &d);
    let share = unsafe { VZMultipleDirectoryShare::initWithDirectories(VZMultipleDirectoryShare::alloc(), &dict) };
    Retained::into_super(share)
}

/// Start this VM's gvproxy and return (child, datagram fd for VZ).
///
/// Same design as Lima's vz driver: VZ gets one end of a datagram socketpair with large
/// buffers; deskvm relays packets to gvproxy over a QEMU-protocol stream socket
/// (length-prefixed frames). The stream gives backpressure, and writes back to VZ retry on
/// ENOBUFS instead of dropping, so heavy downloads cannot wedge the guest's network.
fn start_gvproxy(cfg: &Config) -> Result<(std::process::Child, i32), String> {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    let helper = net_helper_path();
    let custom_ip = !cfg.ip.is_empty() && cfg.ip != USER_NET_IP;
    // Egress follows the saved settings, not the copy this VM started with: a helper restarted
    // later must not bring back an older, wider policy.
    let saved = Config::load(&cfg.name).ok();
    let egress_cfg = saved.as_ref().unwrap_or(cfg);
    let limited = integrations::effective(egress_cfg).egress_limited;
    if helper.is_none() && (!cfg.overlay.is_empty() || custom_ip || limited) {
        return Err("This VM needs deskvm-net next to the deskvm binary (run ./build.sh).".into());
    }
    if helper.is_some() {
        integrations::write_egress(egress_cfg)?;
    }
    let gv = match &helper {
        Some(h) => h.clone(),
        None => gvproxy_path().ok_or("gvproxy not found (install Podman or gvproxy)")?,
    };
    let gv_sock = cfg.dir.join("gv.sock");
    let pid_file = cfg.dir.join("gvproxy.pid");
    if let Ok(pid) = std::fs::read_to_string(&pid_file) {
        if let Ok(pid) = pid.trim().parse::<i32>() {
            unsafe { libc::kill(pid, libc::SIGTERM) };
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    let _ = std::fs::remove_file(&gv_sock);
    let _ = std::fs::remove_file(cfg.dir.join("vm-net.sock"));
    let _ = std::fs::remove_file(cfg.dir.join("gvapi.sock"));
    let mut cmd = Command::new(&gv);
    if helper.is_some() {
        let _ = std::fs::remove_file(net_api_socket(cfg));
        if custom_ip {
            cmd.arg("-guest-ip").arg(&cfg.ip);
        }
        cmd.arg("-api")
            .arg(format!("unix://{}", net_api_socket(cfg).display()))
            .arg("-device-mac")
            .arg(&cfg.mac)
            .arg("-mode")
            .arg(if cfg.overlay.is_empty() { "none" } else { &cfg.overlay })
            .arg("-state")
            .arg(cfg.dir.join("overlay-state"))
            .arg("-hostname")
            .arg(&cfg.name)
            .arg("-key-file")
            .arg(overlay_key_file(cfg))
            .arg("-wg-config")
            .arg(wireguard_conf_file(cfg))
            .arg("-egress")
            .arg(integrations::egress_path(&cfg.dir))
            .arg("-oauth-ca")
            .arg(oauth::ca_prefix(cfg));
        if !cfg.overlay_url.is_empty() {
            cmd.arg("-control-url").arg(&cfg.overlay_url);
        }
        if cfg.overlay_paused {
            cmd.arg("-paused");
        }
    }
    let mut child = cmd
        .arg("-listen-qemu")
        .arg(format!("unix://{}", gv_sock.display()))
        .arg("-ssh-port")
        .arg(cfg.ssh_port.to_string())
        .arg("-services")
        .arg(format!("unix://{}", cfg.dir.join("gvapi.sock").display()))
        .arg("-pid-file")
        .arg(&pid_file)
        .arg("-log-file")
        .arg(cfg.dir.join("gvproxy.log"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", gv.display()))?;
    let mut stream = None;
    for _ in 0..100 {
        if let Ok(s) = UnixStream::connect(&gv_sock) {
            stream = Some(s);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let Some(stream) = stream else {
        let _ = child.kill();
        return Err("gvproxy did not open its socket".into());
    };

    let mut fds = [0i32; 2];
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_DGRAM, 0, fds.as_mut_ptr()) } != 0 {
        let _ = child.kill();
        return Err(format!("socketpair: {}", std::io::Error::last_os_error()));
    }
    let (vz_fd, relay_fd) = (fds[0], fds[1]);
    for fd in fds {
        let snd: libc::c_int = 1 << 20;
        let rcv: libc::c_int = 4 << 20;
        let len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        unsafe {
            if libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDBUF, &snd as *const _ as *const _, len) != 0
                || libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVBUF, &rcv as *const _ as *const _, len) != 0
            {
                vm_log(cfg, &format!("socket buffers: {}", std::io::Error::last_os_error()));
            }
        }
    }

    // VZ → gvproxy
    let mut to_gv = stream.try_clone().map_err(|e| e.to_string())?;
    let log_cfg = cfg.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 65536 + 4];
        loop {
            let n = unsafe { libc::recv(relay_fd, buf[4..].as_mut_ptr() as *mut _, 65536, 0) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                vm_log(&log_cfg, &format!("relay: read from VM: {e}"));
                break;
            }
            if n == 0 {
                break;
            }
            buf[..4].copy_from_slice(&(n as u32).to_be_bytes());
            if let Err(e) = to_gv.write_all(&buf[..4 + n as usize]) {
                vm_log(&log_cfg, &format!("relay: write to gvproxy: {e}"));
                break;
            }
        }
        let _ = to_gv.shutdown(std::net::Shutdown::Both);
    });

    // gvproxy → VZ
    let mut from_gv = stream;
    let log_cfg = cfg.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 65536];
        loop {
            let mut hdr = [0u8; 4];
            if from_gv.read_exact(&mut hdr).is_err() {
                break; // gvproxy went away (VM stopped or network restarted)
            }
            let size = u32::from_be_bytes(hdr) as usize;
            if size > buf.len() {
                vm_log(&log_cfg, &format!("relay: oversized frame {size}"));
                break;
            }
            if from_gv.read_exact(&mut buf[..size]).is_err() {
                break;
            }
            loop {
                let n = unsafe { libc::send(relay_fd, buf.as_ptr() as *const _, size, 0) };
                if n >= 0 {
                    break;
                }
                let e = std::io::Error::last_os_error();
                match e.raw_os_error() {
                    Some(libc::ENOBUFS) | Some(libc::EAGAIN) => {
                        std::thread::sleep(std::time::Duration::from_micros(100))
                    }
                    Some(libc::EINTR) => {}
                    _ => {
                        vm_log(&log_cfg, &format!("relay: write to VM: {e}"));
                        unsafe { libc::shutdown(relay_fd, libc::SHUT_RDWR) };
                        return;
                    }
                }
            }
        }
        // Wake the other direction and release the relay end.
        unsafe {
            libc::shutdown(relay_fd, libc::SHUT_RDWR);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        unsafe { libc::close(relay_fd) };
    });
    vm_log(cfg, &format!("network: {} started (qemu stream relay){}", gv.file_name().and_then(|n| n.to_str()).unwrap_or("gvproxy"), if cfg.overlay.is_empty() { String::new() } else { format!(", private network: {}", cfg.overlay) }));
    Ok((child, vz_fd))
}

fn state_name(s: VZVirtualMachineState) -> &'static str {
    match s {
        VZVirtualMachineState::Stopped => "stopped",
        VZVirtualMachineState::Running => "running",
        VZVirtualMachineState::Paused => "paused",
        VZVirtualMachineState::Error => "error",
        VZVirtualMachineState::Starting => "starting",
        VZVirtualMachineState::Pausing => "pausing",
        VZVirtualMachineState::Resuming => "resuming",
        VZVirtualMachineState::Stopping => "stopping",
        _ => "unknown",
    }
}

fn is_down(s: VZVirtualMachineState) -> bool {
    s == VZVirtualMachineState::Stopped || s == VZVirtualMachineState::Error
}

// ================================================================ one VM window

struct VmIvars {
    cfg: Config,
    vm: OnceCell<Retained<VZVirtualMachine>>,
    window: OnceCell<Retained<NSWindow>>,
    view: OnceCell<Retained<VZVirtualMachineView>>,
    bar: OnceCell<Retained<NSView>>,
    status: OnceCell<Retained<NSTextField>>,
    dot: OnceCell<Retained<NSTextField>>,
    buttons: OnceCell<Vec<Retained<NSButton>>>,
    fullscreen: Cell<bool>,
    /// Leaving full screen because the VM stopped, not because the user asked: don't remember it.
    quiet_fs: Cell<bool>,
    /// What the VM view was last told about capturing system keys (full screen).
    captures_keys: Cell<bool>,
    close_when_stopped: Cell<bool>,
    last_error: RefCell<Option<String>>,
    gvproxy: RefCell<Option<std::process::Child>>,
    /// The configuration supports saving the VM's memory (suspend/resume).
    can_save: Cell<bool>,
    /// Suspend in progress: pausing, saving, then stopping.
    suspending: Cell<bool>,
    /// Apps mode: the desktop window is hidden and guest programs show as their own Mac windows.
    apps_mode: Cell<bool>,
}

/// Copy is offered only over the VM's screen in the Desktop window, not over its controls.
fn desktop_drag_op(w: &VmWindow, info: &ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>) -> objc2_app_kit::NSDragOperation {
    use objc2_app_kit::NSDraggingInfo as _;
    let over = w.ivars().view.get().is_some_and(|v| {
        let p = v.convertPoint_fromView(info.draggingLocation(), None);
        let b = v.bounds().size;
        p.x >= 0.0 && p.y >= 0.0 && p.x <= b.width && p.y <= b.height
    });
    if over && apps::drop_allowed(&w.ivars().cfg.name) {
        objc2_app_kit::NSDragOperation::Copy
    } else {
        objc2_app_kit::NSDragOperation::None
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMWindow"]
    #[ivars = VmIvars]
    struct VmWindow;

    unsafe impl NSObjectProtocol for VmWindow {}

    unsafe impl NSWindowDelegate for VmWindow {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _w: &NSWindow) -> objc2::runtime::Bool {
            if is_down(self.raw_state()) {
                return objc2::runtime::Bool::YES;
            }
            // Closing the window shuts the guest down; the window goes once it has stopped.
            self.ivars().close_when_stopped.set(true);
            self.request_stop();
            objc2::runtime::Bool::NO
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn did_enter_full_screen(&self, _n: &NSNotification) {
            vm_log(&self.ivars().cfg, "full screen: entered");
            self.ivars().fullscreen.set(true);
            self.layout();
            self.fit_display();
            self.remember_display(true);
        }

        #[unsafe(method(windowDidFailToEnterFullScreen:))]
        fn did_fail_full_screen(&self, _n: &NSWindow) {
            vm_log(&self.ivars().cfg, "full screen: macOS refused to enter");
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full_screen(&self, _n: &NSNotification) {
            self.ivars().fullscreen.set(false);
            self.layout();
            self.fit_display();
            let quiet = self.ivars().quiet_fs.replace(false);
            vm_log(&self.ivars().cfg, if quiet { "full screen: left (not recorded)" } else { "full screen: left" });
            self.remember_display(!quiet);
        }

        #[unsafe(method(windowDidEndLiveResize:))]
        fn did_end_live_resize(&self, _n: &NSNotification) {
            self.fit_display();
            self.remember_display(false);
        }

        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            // While dragging, the view scales the old frame; the guest resizes once at the end.
            // Also fires while the window is being built, before the ivars are set.
            if self.ivars().window.get().is_some_and(|w| !w.inLiveResize()) {
                self.fit_display();
            }
        }

        // Files from Finder dropped on the desktop window (the window forwards these to us).
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>) -> objc2_app_kit::NSDragOperation {
            desktop_drag_op(self, info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>) -> objc2_app_kit::NSDragOperation {
            desktop_drag_op(self, info)
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>) -> objc2::runtime::Bool {
            use objc2_app_kit::NSDraggingInfo as _;
            let name = &self.ivars().cfg.name;
            let files = apps::dragged_files(info);
            let Some(view) = self.ivars().view.get() else { return objc2::runtime::Bool::NO };
            if files.is_empty() || files.len() > crate::filedrag::MAX_FILES || !apps::drop_allowed(name) {
                return objc2::runtime::Bool::NO;
            }
            // The guest screen fills VZ's view (not flipped: y grows upwards).
            let p = view.convertPoint_fromView(info.draggingLocation(), None);
            let b = view.bounds().size;
            // Only on the VM's screen, not on the window's controls around it.
            if b.width <= 0.0 || b.height <= 0.0 || p.x < 0.0 || p.y < 0.0 || p.x > b.width || p.y > b.height {
                return objc2::runtime::Bool::NO;
            }
            apps::drop_files(name, 0, p.x / b.width, 1.0 - p.y / b.height, files);
            objc2::runtime::Bool::YES
        }
    }

    unsafe impl VZVirtualMachineDelegate for VmWindow {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _vm: &VZVirtualMachine) {
            self.after_stop();
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop_with_error(&self, _vm: &VZVirtualMachine, error: &NSError) {
            *self.ivars().last_error.borrow_mut() = Some(error.localizedDescription().to_string());
            self.after_stop();
        }

        #[unsafe(method(virtualMachine:networkDevice:attachmentWasDisconnectedWithError:))]
        fn attachment_disconnected(&self, _vm: &VZVirtualMachine, device: &VZNetworkDevice, error: &NSError) {
            let cfg = &self.ivars().cfg;
            vm_log(cfg, &format!(
                "network attachment disconnected: {} (code {})",
                error.localizedDescription(),
                error.code()
            ));
            self.reconnect_network(device);
        }
    }

    impl VmWindow {
        #[unsafe(method(startVM:))]
        fn start_action(&self, _s: Option<&AnyObject>) {
            let name = self.ivars().cfg.name.clone();
            // The manager rebuilds a stopped VM so networking starts fresh.
            MANAGER.with(|m| {
                if let Some(m) = m.get() {
                    m.start_vm(&name);
                }
            });
        }

        #[unsafe(method(stopVM:))]
        fn stop_action(&self, _s: Option<&AnyObject>) {
            self.request_stop();
        }

        #[unsafe(method(killVM:))]
        fn kill_action(&self, _s: Option<&AnyObject>) {
            self.force_stop();
        }

        #[unsafe(method(fullScreen:))]
        fn full_screen_action(&self, _s: Option<&AnyObject>) {
            self.toggle_full_screen();
        }

        #[unsafe(method(appsMode:))]
        fn apps_mode_action(&self, _s: Option<&AnyObject>) {
            apps::set_mode(&self.ivars().cfg.name, true, self.mtm());
        }

        #[unsafe(method(hideDesktop:))]
        fn hide_desktop(&self, _s: Option<&AnyObject>) {
            if self.ivars().apps_mode.get() {
                self.window().orderOut(None);
            }
        }
    }
);

impl VmWindow {
    fn new(cfg: Config, mtm: MainThreadMarker) -> Result<Retained<Self>, String> {
        let (gvproxy, net_fd) = if cfg.network == "user" {
            let (child, fd) = start_gvproxy(&cfg)?;
            if net_helper_path().is_some() {
                policy::watch_refusals(&cfg.name);
            }
            (Some(child), Some(fd))
        } else {
            if integrations::effective(&cfg).egress_limited {
                return Err("Limited egress needs the VM's network in user mode (Network → Mode).".into());
            }
            (None, None)
        };
        let conf = match build_configuration(&cfg, net_fd) {
            Ok(c) => c,
            Err(e) => {
                if let Some(mut c) = gvproxy {
                    let _ = c.kill();
                }
                return Err(e);
            }
        };
        let this = Self::alloc(mtm).set_ivars(VmIvars {
            cfg,
            vm: OnceCell::new(),
            window: OnceCell::new(),
            view: OnceCell::new(),
            bar: OnceCell::new(),
            status: OnceCell::new(),
            dot: OnceCell::new(),
            buttons: OnceCell::new(),
            fullscreen: Cell::new(false),
            quiet_fs: Cell::new(false),
            captures_keys: Cell::new(false),
            close_when_stopped: Cell::new(false),
            last_error: RefCell::new(None),
            gvproxy: RefCell::new(gvproxy),
            can_save: Cell::new(false),
            suspending: Cell::new(false),
            apps_mode: Cell::new(false),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        // Intel Macs have no save/restore: the selector does not exist there.
        if conf.respondsToSelector(sel!(validateSaveRestoreSupportWithError:)) {
            match unsafe { conf.validateSaveRestoreSupportWithError() } {
                Ok(()) => this.ivars().can_save.set(true),
                Err(e) => vm_log(&this.ivars().cfg, &format!("suspend not available: {}", e.localizedDescription())),
            }
        }
        let vm = unsafe { VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &conf) };
        unsafe { vm.setDelegate(Some(ProtocolObject::from_ref(&*this))) };
        let _ = this.ivars().vm.set(vm);
        this.build_window(mtm);
        Ok(this)
    }

    /// Desktop mode's clipboard is the SPICE agent's: give the running VM's agent port a new
    /// attachment when the setting no longer matches (VZ lets a running console port take one).
    pub(crate) fn update_spice_clipboard(&self) {
        let cfg = &self.ivars().cfg;
        let (Some(vm), Ok(now)) = (self.ivars().vm.get(), Config::load(&cfg.name)) else { return };
        if now.personal.is_some() {
            return;
        }
        let on = integrations::effective(&now).clipboard == integrations::Flow::Both;
        let devices = unsafe { vm.consoleDevices() };
        for i in 0..devices.count() {
            let Ok(device) = devices.objectAtIndex(i).downcast::<VZVirtioConsoleDevice>() else { continue };
            let ports = unsafe { device.ports() };
            let Some(port) = (unsafe { ports.objectAtIndexedSubscript(0) }) else { continue };
            let Some(Ok(current)) = unsafe { port.attachment() }.map(|a| a.downcast::<VZSpiceAgentPortAttachment>()) else { continue };
            if unsafe { current.sharesClipboard() } != on {
                let spice = unsafe { VZSpiceAgentPortAttachment::new() };
                unsafe { spice.setSharesClipboard(on) };
                unsafe { port.setAttachment(Some(&spice)) };
                vm_log(cfg, &format!("Desktop mode clipboard {}", if on { "shared" } else { "not shared" }));
            }
        }
    }

    fn vm(&self) -> &VZVirtualMachine {
        self.ivars().vm.get().unwrap()
    }

    fn raw_state(&self) -> VZVirtualMachineState {
        unsafe { self.vm().state() }
    }

    fn window(&self) -> &NSWindow {
        self.ivars().window.get().unwrap()
    }

    fn build_window(&self, mtm: MainThreadMarker) {
        let cfg = &self.ivars().cfg;
        let (mut w, mut h) = (DEFAULT_VIEW_WIDTH as f64, DEFAULT_VIEW_HEIGHT as f64);
        if let Some(screen) = objc2_app_kit::NSScreen::mainScreen(mtm) {
            let visible = screen.visibleFrame().size;
            w = w.min((visible.width - 32.0).max(840.0));
            h = h.min((visible.height - BAR_HEIGHT - 60.0).max(420.0 - BAR_HEIGHT));
        }
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h + BAR_HEIGHT)),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns(&cfg.name));
        window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        // Files dropped from Finder go into the VM (apps::drop_allowed decides per drag).
        window.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { objc2_app_kit::NSPasteboardTypeFileURL }]));

        let content = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h + BAR_HEIGHT)),
        );
        let view = unsafe {
            let v = VZVirtualMachineView::initWithFrame(
                VZVirtualMachineView::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, BAR_HEIGHT), NSSize::new(w, h)),
            );
            v.setVirtualMachine(Some(self.vm()));
            v.setCapturesSystemKeys(false);
            // deskvm sizes the display itself (fit_display): always 2x the window's points, so the
            // guest (KDE at scale 2) looks the same and stays sharp on Retina and 1x monitors.
            v.setAutomaticallyReconfiguresDisplay(false);
            v
        };
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        content.addSubview(&view);
        if cfg.gpu == "virgl" {
            // Stage 3: the guest's desktop comes from our virtio-gpu, shown over VZ's view.
            gpu::attach_view(&cfg.dir, &view, mtm);
        }

        let bar = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, BAR_HEIGHT)));
        bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let line = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::new(NSPoint::new(0.0, BAR_HEIGHT - 1.0), NSSize::new(w, 1.0)));
        line.setBoxType(NSBoxType::Separator);
        line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        bar.addSubview(&line);
        let mut x = 10.0;
        let mut buttons = Vec::new();
        for (title, action, width) in [
            ("Start", sel!(startVM:), 80.0),
            ("Shut down", sel!(stopVM:), 100.0),
            ("Force stop", sel!(killVM:), 100.0),
            ("Full screen  ⌃⌘F", sel!(fullScreen:), 150.0),
            ("Apps  ⌃⌘C", sel!(appsMode:), 110.0),
        ] {
            if action == sel!(appsMode:) && !cfg.supports_apps() {
                continue;
            }
            let b = make_button(title, action, self, mtm);
            b.setFrame(NSRect::new(NSPoint::new(x, 6.0), NSSize::new(width, 28.0)));
            bar.addSubview(&b);
            buttons.push(b);
            x += width + 6.0;
        }
        let dot = NSTextField::labelWithString(&ns("●"), mtm);
        dot.setFrame(NSRect::new(NSPoint::new(w - 236.0, 10.0), NSSize::new(16.0, 20.0)));
        dot.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        bar.addSubview(&dot);
        let status = NSTextField::labelWithString(&ns("stopped"), mtm);
        status.setFrame(NSRect::new(NSPoint::new(w - 218.0, 11.0), NSSize::new(208.0, 18.0)));
        status.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));
        bar.addSubview(&status);
        content.addSubview(&bar);

        window.setContentView(Some(&content));
        window.setContentMinSize(NSSize::new(840.0, 420.0));
        let autosave = ns(&format!("deskvm-vm-{}", cfg.name));
        if !window.setFrameUsingName(&autosave) {
            window.center();
        }
        let _ = window.setFrameAutosaveName(&autosave);
        let _ = self.ivars().dot.set(dot);
        let _ = self.ivars().buttons.set(buttons);
        let _ = self.ivars().status.set(status);
        let _ = self.ivars().bar.set(bar);
        let _ = self.ivars().view.set(view);
        let _ = self.ivars().window.set(window);
    }

    /// Full screen hides the control bar and hands every key to the guest.
    fn layout(&self) {
        let fs = self.ivars().fullscreen.get();
        let window = self.window();
        let Some(content) = window.contentView() else { return };
        let size = content.frame().size;
        let bar = self.ivars().bar.get().unwrap();
        let view = self.ivars().view.get().unwrap();
        bar.setHidden(fs);
        let y = if fs { 0.0 } else { BAR_HEIGHT };
        view.setFrame(NSRect::new(NSPoint::new(0.0, y), NSSize::new(size.width, size.height - y)));
        // Only on a change: every set reconnects Virtualization's EventTap helper, and churning
        // it (a set per layout and resize) made the helper trap (crash reports, 48 of them).
        if self.ivars().captures_keys.replace(fs) != fs {
            unsafe { view.setCapturesSystemKeys(fs) };
        }
        window.makeFirstResponder(Some(view));
    }

    /// Save the display size in pixels (so the next boot starts at the window's size, with no
    /// jump) and, when the user toggled it, whether the window is full screen.
    fn remember_display(&self, record_fullscreen: bool) {
        let (w, h) = self.display_target();
        if self.ivars().window.get().is_none() {
            return;
        }
        let Ok(mut cfg) = Config::load(&self.ivars().cfg.name) else { return };
        let fs = self.ivars().fullscreen.get();
        let mut changed = false;
        if w >= 320 && h >= 200 && (w, h) != (cfg.width, cfg.height) {
            cfg.width = w;
            cfg.height = h;
            changed = true;
        }
        if record_fullscreen && cfg.fullscreen != fs {
            cfg.fullscreen = fs;
            changed = true;
        }
        if changed {
            let _ = cfg.save();
        }
    }

    /// The guest display size for the current window: its size in points times the VM's
    /// display scale (2 Sharp, 1 Fast).
    fn display_target(&self) -> (isize, isize) {
        let Some(view) = self.ivars().view.get() else { return (0, 0) };
        let pts = view.bounds().size;
        let k = self.ivars().cfg.display_scale as f64;
        ((pts.width * k).round() as isize, (pts.height * k).round() as isize)
    }

    /// The guest display in Apps mode: the largest Mac screen, plus room below for the Plasma
    /// panel, so any Mac window size fits in the guest's work area (input only reaches what is on
    /// the guest screen, and not what is under the panel).
    fn apps_display_target(&self) -> (isize, isize) {
        let k = self.ivars().cfg.display_scale as f64;
        let screens = objc2_app_kit::NSScreen::screens(self.mtm());
        let big = screens.iter().map(|s| s.frame().size).fold((0.0f64, 0.0f64), |a, s| if s.width * s.height > a.0 * a.1 { (s.width, s.height) } else { a });
        if big.0 < 1.0 {
            return self.display_target();
        }
        ((big.0 * k).round() as isize, ((big.1 + APPS_PANEL_ROOM) * k).round() as isize)
    }

    /// Resize the guest display to match the window (the guest follows with kscreen-doctor), or
    /// in Apps mode to fit any Mac window.
    fn fit_display(&self) {
        if self.raw_state() != VZVirtualMachineState::Running {
            return;
        }
        let apps = self.ivars().apps_mode.get();
        let (w, h) = if apps { self.apps_display_target() } else { self.display_target() };
        if w < 320 || h < 200 {
            return;
        }
        let devices = unsafe { self.vm().graphicsDevices() };
        let Some(dev) = devices.firstObject() else { return };
        let displays = unsafe { dev.displays() };
        let Some(d) = displays.firstObject() else { return };
        let cur = unsafe { d.sizeInPixels() };
        if cur.width.round() as isize == w && cur.height.round() as isize == h {
            return;
        }
        match unsafe { d.reconfigureWithSizeInPixels_error(NSSize::new(w as f64, h as f64)) } {
            // Remember it, so the next boot starts at this size instead of jumping (not the Apps
            // mode size: a boot starts in Desktop mode).
            Ok(()) => {
                if !apps {
                    self.remember_display(false);
                }
                if self.ivars().cfg.gpu == "virgl" {
                    gpu::set_display_size(&self.ivars().cfg.dir, w as u32, h as u32);
                }
            }
            Err(e) => vm_log(&self.ivars().cfg, &format!("display resize to {w}x{h} failed: {}", e.localizedDescription())),
        }
    }

    fn toggle_full_screen(&self) {
        self.window().toggleFullScreen(None);
    }

    /// Control command `fullscreen NAME [on|off]`: set it like the user would; answers the state.
    pub(crate) fn full_screen(&self, want: Option<bool>) -> bool {
        if let Some(on) = want {
            if on != self.ivars().fullscreen.get() {
                self.toggle_full_screen();
            }
        }
        self.ivars().fullscreen.get()
    }

    pub(crate) fn supports_apps(&self) -> bool {
        self.ivars().cfg.supports_apps()
    }

    pub(crate) fn apps_mode(&self) -> bool {
        self.ivars().apps_mode.get()
    }

    /// Apps mode hides the desktop window (the VM keeps running); Desktop mode shows it again.
    pub(crate) fn set_apps_mode(&self, on: bool) {
        self.ivars().apps_mode.set(on);
        gpu::set_display_hidden(&self.ivars().cfg.dir, on);
        vm_log(&self.ivars().cfg, if on { "apps mode" } else { "desktop mode" });
        self.fit_display();
        if on {
            if self.ivars().fullscreen.get() {
                // Leave full screen first (quietly: full screen stays the remembered choice, and
                // Desktop mode returns to it); hide once the animation is over.
                self.ivars().quiet_fs.set(true);
                self.toggle_full_screen();
                let _: () = unsafe {
                    msg_send![self, performSelector: sel!(hideDesktop:), withObject: std::ptr::null::<AnyObject>(), afterDelay: 1.0f64]
                };
            } else {
                self.window().orderOut(None);
            }
        } else {
            self.show();
            NSApplication::sharedApplication(self.mtm()).activate();
            let remembered = Config::load(&self.ivars().cfg.name).map(|c| c.fullscreen).unwrap_or(false);
            if remembered && !self.ivars().fullscreen.get() {
                self.toggle_full_screen();
            }
        }
    }

    fn show(&self) {
        self.window().makeKeyAndOrderFront(None);
        self.window().makeFirstResponder(Some(&**self.ivars().view.get().unwrap()));
    }

    fn start(&self, show_desktop: bool, interactive: bool) {
        if !unsafe { self.vm().canStart() } {
            return;
        }
        if show_desktop {
            self.show();
            let remembered = Config::load(&self.ivars().cfg.name).map(|c| c.fullscreen).unwrap_or(self.ivars().cfg.fullscreen);
            if remembered && !self.ivars().fullscreen.get() {
                vm_log(&self.ivars().cfg, "full screen: restoring");
                self.toggle_full_screen();
            }
        }
        let state = suspend_file(&self.ivars().cfg);
        match state.try_exists() {
            Ok(false) => {
                self.cold_start();
                return;
            }
            Err(e) => {
                self.resume_failed(&e.to_string(), false);
                return;
            }
            Ok(true) => {}
        }
        if self.ivars().can_save.get() {
            let this = self.retain();
            let handler = RcBlock::new(move |err: *mut NSError| {
                match unsafe { err.as_ref() } {
                    None => {
                        let resumed = this.retain();
                        let h = RcBlock::new(move |err: *mut NSError| {
                            if let Some(e) = unsafe { err.as_ref() } {
                                resumed.resume_failed(&e.localizedDescription().to_string(), interactive);
                            } else {
                                let cfg = &resumed.ivars().cfg;
                                if let Err(e) = std::fs::remove_file(suspend_file(cfg)) {
                                    vm_log(cfg, &format!("could not remove consumed suspend file: {e}"));
                                }
                                recovery::clear_markers(&cfg.dir);
                                resumed.after_resume();
                            }
                        });
                        unsafe { this.vm().resumeWithCompletionHandler(&h) };
                    }
                    Some(e) => this.resume_failed(&e.localizedDescription().to_string(), interactive),
                }
            });
            unsafe { self.vm().restoreMachineStateFromURL_completionHandler(&file_url(&state), &handler) };
            return;
        }
        self.resume_failed("The current VM configuration cannot restore saved memory.", interactive);
    }

    fn resume_failed(&self, reason: &str, interactive: bool) {
        let cfg = &self.ivars().cfg;
        vm_log(cfg, &format!("resume failed, saved state retained: {reason}"));
        let recorded = std::fs::write(cfg.dir.join(recovery::ERROR), reason).is_ok();
        *self.ivars().last_error.borrow_mut() = Some(reason.to_owned());
        let name = cfg.name.clone();
        let report = move || {
            DispatchQueue::main().exec_async(move || MANAGER.with(|manager| {
                if let Some(manager) = manager.get() {
                    manager.close_failed_resume(&name);
                    if interactive && recorded {
                        manager.start_vm(&name);
                    }
                }
            }));
        };
        if self.raw_state() == VZVirtualMachineState::Paused && unsafe { self.vm().canStop() } {
            let closed = RcBlock::new(move |err: *mut NSError| {
                if err.is_null() { report.clone()(); }
            });
            unsafe { self.vm().stopWithCompletionHandler(&closed) };
        } else if is_down(self.raw_state()) {
            report();
        }
    }

    fn cold_start(&self) {
        let this = self.retain();
        let handler = RcBlock::new(move |err: *mut NSError| {
            match unsafe { err.as_ref() } {
                Some(err) => vm_log(&this.ivars().cfg, &format!("start failed: {}", err.localizedDescription())),
                None => {
                    keep_responsive(&this.ivars().cfg.name, true);
                    if this.supports_apps() {
                        apps::listen(this.vm(), &this.ivars().cfg.name, this.mtm());
                    }
                }
            }
        });
        unsafe { self.vm().startWithCompletionHandler(&handler) };
    }

    /// After a resume the guest clock is behind by however long it was suspended.
    fn after_resume(&self) {
        let cfg = self.ivars().cfg.clone();
        keep_responsive(&cfg.name, true);
        vm_log(&cfg, "resumed from suspend");
        if cfg.supports_apps() {
            apps::listen(self.vm(), &cfg.name, self.mtm());
        }
        if cfg.distro == "omarchy" {
            // This guest keeps its hardware clock synced and requires a password for sudo.
            return;
        }
        std::thread::spawn(move || {
            for _ in 0..20 {
                if ops::set_guest_clock(&cfg).is_ok() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });
    }

    /// Why this VM cannot be suspended right now, if it cannot.
    pub(crate) fn suspend_blocker(&self) -> Option<String> {
        if !self.ivars().can_save.get() {
            if self.ivars().cfg.gpu == "virgl" {
                return Some("it draws with the Mac GPU, which cannot save the VM's memory yet".into());
            }
            return Some("this VM's configuration does not support saving its memory".into());
        }
        if self.raw_state() != VZVirtualMachineState::Running || self.ivars().suspending.get() {
            return Some("the VM is not running".into());
        }
        // The saved state is about as large as the VM's memory.
        let need = (self.ivars().cfg.memory_gib + 1) << 30;
        if ops::host_free_bytes() < need {
            return Some(format!("the Mac needs about {} GB free to save the VM's memory", need >> 30));
        }
        None
    }

    pub(crate) fn can_suspend(&self) -> bool {
        self.suspend_blocker().is_none()
    }

    /// Pause, save memory to disk, stop. The next start resumes where it was.
    pub(crate) fn suspend(&self) {
        if !self.can_suspend() {
            return;
        }
        self.ivars().suspending.set(true);
        // Resume where it was: in Apps mode if it was in Apps mode (see `start_vm_with_desktop`).
        let marker = suspend_file(&self.ivars().cfg).with_extension("apps");
        if self.apps_mode() {
            let _ = std::fs::write(&marker, "");
        } else {
            let _ = std::fs::remove_file(&marker);
        }
        let this = self.retain();
        let paused = RcBlock::new(move |err: *mut NSError| {
            if let Some(e) = unsafe { err.as_ref() } {
                vm_log(&this.ivars().cfg, &format!("suspend: pause failed: {}", e.localizedDescription()));
                this.ivars().suspending.set(false);
                return;
            }
            let saver = this.retain();
            let saved = RcBlock::new(move |err: *mut NSError| {
                if let Some(e) = unsafe { err.as_ref() } {
                    vm_log(&saver.ivars().cfg, &format!("suspend: save failed, resuming: {}", e.localizedDescription()));
                    let _ = std::fs::remove_file(suspend_file(&saver.ivars().cfg));
                    saver.ivars().suspending.set(false);
                    let h = RcBlock::new(|_e: *mut NSError| {});
                    unsafe { saver.vm().resumeWithCompletionHandler(&h) };
                    return;
                }
                vm_log(&saver.ivars().cfg, "suspended");
                saver.ivars().close_when_stopped.set(true);
                let stopper = saver.retain();
                let stopped = RcBlock::new(move |_e: *mut NSError| {
                    stopper.ivars().suspending.set(false);
                    stopper.after_stop();
                });
                unsafe { saver.vm().stopWithCompletionHandler(&stopped) };
            });
            let file = suspend_file(&this.ivars().cfg);
            let _ = std::fs::remove_file(&file);
            unsafe { this.vm().saveMachineStateToURL_completionHandler(&file_url(&file), &saved) };
        });
        unsafe { self.vm().pauseWithCompletionHandler(&paused) };
    }

    fn request_stop(&self) {
        unsafe {
            if self.vm().canRequestStop() {
                let _ = self.vm().requestStopWithError();
            }
        }
    }

    fn force_stop(&self) {
        if !unsafe { self.vm().canStop() } {
            return;
        }
        // VZ calls no delegate method for a stop it was asked for, so clean up here (the
        // network helper outlived killed VMs).
        let this = self.retain();
        let handler = RcBlock::new(move |_err: *mut NSError| this.after_stop());
        unsafe { self.vm().stopWithCompletionHandler(&handler) };
    }

    /// Give the guest a fresh gvproxy and plug it into the running VM's network device.
    fn reconnect_network(&self, device: &VZNetworkDevice) {
        let cfg = &self.ivars().cfg;
        if cfg.network != "user" {
            unsafe { device.setAttachment(Some(&VZNATNetworkDeviceAttachment::new())) };
            vm_log(cfg, "re-attached NAT network");
            return;
        }
        self.stop_network();
        match start_gvproxy(cfg) {
            Ok((child, fd)) => {
                if net_helper_path().is_some() {
                    policy::watch_refusals(&cfg.name);
                }
                *self.ivars().gvproxy.borrow_mut() = Some(child);
                let handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(NSFileHandle::alloc(), fd, true);
                let att = unsafe {
                    VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
                        VZFileHandleNetworkDeviceAttachment::alloc(),
                        &handle,
                    )
                };
                unsafe { device.setAttachment(Some(&att)) };
                vm_log(cfg, "network reconnected to a new gvproxy");
            }
            Err(e) => vm_log(cfg, &format!("network reconnect failed: {e}")),
        }
    }

    /// Swap the Mac folders a running VM sees (virtiofs shares can change live).
    fn update_mac_folders(&self, shares: &[Share]) {
        let devices = unsafe { self.vm().directorySharingDevices() };
        for d in devices.iter() {
            if let Some(fs) = d.downcast_ref::<VZVirtioFileSystemDevice>() {
                if unsafe { fs.tag() }.to_string() == "deskvm" {
                    unsafe { fs.setShare(Some(&mac_folders_share(shares))) };
                }
            }
        }
    }

    fn stop_network(&self) {
        if let Some(mut c) = self.ivars().gvproxy.borrow_mut().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn after_stop(&self) {
        keep_responsive(&self.ivars().cfg.name, false);
        self.stop_network();
        apps::vm_stopped(&self.ivars().cfg.name);
        // Stopped while in Apps mode: show the window again so the state is visible.
        if self.ivars().apps_mode.replace(false) && !self.ivars().close_when_stopped.get() {
            self.window().makeKeyAndOrderFront(None);
        }
        if self.ivars().close_when_stopped.replace(false) {
            if self.ivars().fullscreen.get() {
                self.ivars().quiet_fs.set(true);
                self.toggle_full_screen();
            }
            self.window().close();
        }
    }

    pub(crate) fn status_text(&self) -> String {
        if self.ivars().suspending.get() {
            return "suspending".into();
        }
        if is_down(self.raw_state()) && suspend_file(&self.ivars().cfg).exists() {
            if self.ivars().cfg.dir.join(recovery::ERROR).exists() {
                return "resume failed · recovery available".into();
            }
            return "suspended".into();
        }
        let s = state_name(self.raw_state());
        match &*self.ivars().last_error.borrow() {
            Some(e) if is_down(self.raw_state()) => format!("{s}: {e}"),
            _ => s.to_string(),
        }
    }

    fn tick(&self) {
        // Catches every other way the window size and the display can drift apart (boot, resume).
        if !self.window().inLiveResize() {
            self.fit_display();
        }
        let mut text = self.status_text();
        if self.ivars().close_when_stopped.get() {
            text = "shutting down…".into();
        } else if self.raw_state() == VZVirtualMachineState::Running {
            let cfg = &self.ivars().cfg;
            text = if cfg.distro == "omarchy" {
                omarchy::setup_status(cfg).map_or(text, String::from)
            } else {
                firstboot::status_line(&cfg.name).unwrap_or(text)
            };
        }
        if let Some(l) = self.ivars().status.get() {
            l.setStringValue(&ns(&text));
        }
        self.first_boot_ui(&text);
        let state = self.raw_state();
        let up = !is_down(state);
        if let Some(d) = self.ivars().dot.get() {
            d.setTextColor(Some(&state_color(state)));
        }
        if let Some(b) = self.ivars().buttons.get() {
            b[0].setEnabled(!up);
            b[1].setEnabled(up && unsafe { self.vm().canRequestStop() });
            b[2].setEnabled(up);
            b[3].setEnabled(up);
            if let Some(apps) = b.get(4) {
                apps.setEnabled(up);
            }
        }
    }
}

fn state_color(s: VZVirtualMachineState) -> Retained<NSColor> {
    match s {
        VZVirtualMachineState::Running => NSColor::systemGreenColor(),
        VZVirtualMachineState::Error => NSColor::systemRedColor(),
        VZVirtualMachineState::Stopped => NSColor::tertiaryLabelColor(),
        _ => NSColor::systemOrangeColor(),
    }
}

fn label(text: &str, size: f64, bold: bool, secondary: bool, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&ns(text), mtm);
    let font = if bold { NSFont::boldSystemFontOfSize(size) } else { NSFont::systemFontOfSize(size) };
    l.setFont(Some(&font));
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l
}

define_class!(
    /// A view whose y axis runs downward, so the VM list fills from the top.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMFlippedView"]
    struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

fn snap_view(view: &NSView, path: &Path) -> String {
    let rect = view.bounds();
    let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(rect) else {
        return format!("could not draw {}\n", path.display());
    };
    view.cacheDisplayInRect_toBitmapImageRep(rect, &rep);
    let props = objc2_foundation::NSDictionary::new();
    match unsafe { rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &props) } {
        Some(d) if d.writeToFile_atomically(&ns(&path.to_string_lossy()), true) => format!("{}\n", path.display()),
        _ => format!("could not write {}\n", path.display()),
    }
}

fn make_button<T: objc2::Message>(title: &str, action: Sel, target: &T, mtm: MainThreadMarker) -> Retained<NSButton> {
    let target: &AnyObject = unsafe { &*(target as *const T as *const AnyObject) };
    unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
}

pub(crate) mod library;
mod workspace_launch;
use library::Manager;

fn check_limits(cpus: usize, mem: u64, disk: u64) -> Result<(), String> {
    let max_cpus = unsafe { VZVirtualMachineConfiguration::maximumAllowedCPUCount() };
    let max_mem = unsafe { VZVirtualMachineConfiguration::maximumAllowedMemorySize() } >> 30;
    if cpus == 0 || cpus > max_cpus {
        return Err(format!("CPUs must be between 1 and {max_cpus}."));
    }
    if mem < 2 || mem > max_mem {
        return Err(format!("Memory must be between 2 and {max_mem} GB."));
    }
    if !(10..=2048).contains(&disk) {
        return Err("Disk must be between 10 and 2048 GB.".into());
    }
    Ok(())
}

thread_local! {
    static MANAGER: OnceCell<Retained<Manager>> = const { OnceCell::new() };
}

/// A VM's clipboard setting changed: apply it to the running VM's Desktop mode agent.
pub(crate) fn clipboard_setting_changed(vm: &str) {
    let vm = vm.to_string();
    DispatchQueue::main().exec_async(move || {
        MANAGER.with(|m| {
            let w = m.get().and_then(|m| m.ivars().running.borrow().get(&vm).cloned());
            if let Some(w) = w {
                w.update_spice_clipboard();
            }
        })
    });
}

fn serve_control_socket() {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // One thread per client, and a client that never sends its line times out, so no
            // client can hold up the others.
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    return;
                }
                let line = line.trim().to_string();
                let (tx, rx) = mpsc::channel();
                DispatchQueue::main().exec_async(move || {
                    let out = MANAGER.with(|m| m.get().map(|m| m.handle(&line)).unwrap_or_default());
                    let _ = tx.send(out);
                });
                let reply = rx.recv().unwrap_or_default();
                let mut s = &stream;
                let _ = s.write_all(reply.as_bytes());
            });
        }
    });
}

fn add_menu(app: &NSApplication, mtm: MainThreadMarker) {
    let bar = NSMenu::new(mtm);
    let app_item = NSMenuItem::new(mtm);
    bar.addItem(&app_item);
    let app_menu = NSMenu::new(mtm);
    let quit = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns("Quit deskvm"),
            Some(sel!(terminate:)),
            &ns("q"),
        )
    };
    app_menu.addItem(&quit);
    app_item.setSubmenu(Some(&app_menu));
    apps::install_menus(&bar, mtm);
    app.setMainMenu(Some(&bar));
}

/// ⌃⌘F toggles full screen for the VM window in front, ⌃⌘C switches Desktop ↔ Apps mode,
/// before the guest sees the keys.
fn install_full_screen_hotkey() {
    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        let flags = ev.modifierFlags();
        let want = NSEventModifierFlags::Command | NSEventModifierFlags::Control;
        let is_f = ev
            .charactersIgnoringModifiers()
            .map(|s| s.to_string().eq_ignore_ascii_case("f"))
            .unwrap_or(false);
        let is_c = ev
            .charactersIgnoringModifiers()
            .map(|s| s.to_string().eq_ignore_ascii_case("c"))
            .unwrap_or(false);
        if flags.contains(want) && is_c && !ev.isARepeat() {
            if let Some(mtm) = MainThreadMarker::new() {
                if apps::toggle_front(mtm) {
                    return std::ptr::null_mut();
                }
            }
        }
        if flags.contains(want) && is_f {
            let handled = MANAGER.with(|m| {
                let Some(m) = m.get() else { return false };
                let key = NSApplication::sharedApplication(m.mtm()).keyWindow();
                for w in m.ivars().running.borrow().values() {
                    if key.as_deref().map(|k| std::ptr::eq(k, w.window())).unwrap_or(false) {
                        w.toggle_full_screen();
                        return true;
                    }
                }
                false
            });
            if handled {
                return std::ptr::null_mut();
            }
        }
        event.as_ptr()
    });
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };
    std::mem::forget(monitor);
}

thread_local! {
    /// A macOS activity per running VM (main thread).
    static ACTIVITIES: RefCell<HashMap<String, Retained<ProtocolObject<dyn NSObjectProtocol>>>> = RefCell::new(HashMap::new());
}

/// While a VM runs, tell macOS that DeskVM does latency-critical work. In Apps mode all its
/// windows can belong to Mac app processes, and App Nap would otherwise throttle the GPU
/// device and the window streams of an app with no visible window.
fn keep_responsive(vm: &str, on: bool) {
    ACTIVITIES.with(|a| {
        let mut a = a.borrow_mut();
        if !on {
            if let Some(token) = a.remove(vm) {
                unsafe { objc2_foundation::NSProcessInfo::processInfo().endActivity(&token) };
            }
        } else if !a.contains_key(vm) {
            let options = objc2_foundation::NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | objc2_foundation::NSActivityOptions::LatencyCritical;
            let token = objc2_foundation::NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &NSString::from_str(&format!("Running the virtual machine {vm}")));
            a.insert(vm.to_string(), token);
        }
    });
}

/// Holds `<root>/.deskvm.lock` for the app's lifetime and reports whether this process got it.
/// Only the lock's holder serves the control socket, so an instance that could not reach a busy
/// app never replaces that app's socket (which left the running app unreachable).
fn take_gui_lock() -> bool {
    use std::os::fd::AsRawFd;
    static LOCK: OnceLock<std::fs::File> = OnceLock::new();
    let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(vms_root().join(".deskvm.lock")) else {
        return true;
    };
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return false;
    }
    let _ = LOCK.set(file);
    true
}

/// `deskvm policy …` (docs/INTEGRATION-POLICY.md). Narrowing is direct; widening is a request
/// the owner answers in DeskVM. Returns the exit code.
fn policy_cli(args: &[String]) -> i32 {
    const USAGE: &str = "Use: deskvm policy NAME | policy NAME set KEY VALUE | policy NAME request KEY VALUE --reason TEXT [--wait SECONDS] [--as agent] | policy status ID";
    let one_line = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let ask = |line: &str| send(line);
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["status", id] => match ask(&format!("policy-status {id}")) {
            Some(r) if !r.starts_with("error:") => {
                print!("{r}");
                // The same codes as a request: 0 allowed, 3 denied or expired, 4 pending.
                match r.split('\t').nth(1).map(str::trim) {
                    Some("allowed") => 0,
                    Some("pending") => 4,
                    _ => 3,
                }
            }
            Some(r) => {
                eprint!("{r}");
                1
            }
            None => {
                eprintln!("Open DeskVM first: requests live in the running app.");
                1
            }
        },
        [vm] if valid_name(vm) => match ask(&format!("policy {vm}")) {
            Some(r) if !r.starts_with("error:") => {
                print!("{r}");
                0
            }
            Some(r) => {
                eprint!("{r}");
                1
            }
            None => match policy::describe_vm(vm) {
                Ok(t) => {
                    print!("{t}");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            },
        },
        [vm, "set", key, value] if valid_name(vm) && integrations::KEYS.contains(key) && !value.contains(char::is_whitespace) => {
            let r = ask(&format!("policy-set {vm} {key} {value}")).unwrap_or_else(|| match policy::narrow(vm, key, value) {
                Ok(()) => "ok\n".into(),
                Err(e) => format!("error: {e}\n"),
            });
            if r.starts_with("error:") {
                eprint!("{r}");
                1
            } else {
                print!("{r}");
                0
            }
        }
        [vm, "request", key, value, rest @ ..] if valid_name(vm) && integrations::KEYS.contains(key) && !value.contains(char::is_whitespace) => {
            let (mut reason, mut wait, mut requester) = (None, 0u64, "cli");
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match *a {
                    "--reason" => reason = it.next().map(|r| one_line(r)),
                    "--wait" => wait = it.next().and_then(|w| w.parse().ok()).unwrap_or(0).min(600),
                    "--as" if it.next() == Some(&"agent") => requester = "agent",
                    _ => {
                        eprintln!("{USAGE}");
                        return 2;
                    }
                }
            }
            let Some(reason) = reason else {
                eprintln!("A request needs --reason: say what you are doing and why it needs this.");
                return 2;
            };
            let Some(reply) = ask(&format!("policy-request {vm} {key} {value} {requester} {reason}")) else {
                eprintln!("Open DeskVM first: the owner answers requests there.");
                return 1;
            };
            if reply.starts_with("error:") {
                eprint!("{reply}");
                return 1;
            }
            let (id, mut state) = reply.trim().split_once('\t').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait);
            while state == "pending" && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if let Some(r) = ask(&format!("policy-status {id}")) {
                    state = r.split('\t').nth(1).unwrap_or("pending").to_string();
                }
            }
            println!("{id}\t{state}");
            match state.as_str() {
                "allowed" => 0,
                "pending" => 4,
                _ => 3,
            }
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

fn run_gui(start: Option<String>, quick: Option<debian::App>, link: Option<String>) {
    std::fs::create_dir_all(vms_root()).ok();
    // Hand the request to the running app; wait for one that holds the lock but is still
    // starting (its socket comes up shortly after).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if UnixStream::connect(socket_path()).is_ok() {
            if let Some(url) = link {
                let value = if sandbox::sessions::links::parse(&url).is_ok() { &url } else { "unavailable" };
                print!("{}", send(&format!("open-workspace {value}")).unwrap_or_default());
            } else if let Some(n) = start {
                print!("{}", send(&format!("start {n}")).unwrap_or_default());
            } else if let Some(app) = quick {
                print!("{}", send(&format!("quick-app {}", app.id())).unwrap_or_default());
            } else {
                workspace_launch::forward();
            }
            return;
        }
        if take_gui_lock() {
            break;
        }
        if std::time::Instant::now() > deadline {
            eprintln!("deskvm is already running but does not answer");
            exit(1)
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    // The Dock icon (assets/icon.png, drawn by assets/make-icon.swift).
    {
        static ICON: &[u8] = include_bytes!("../assets/icon.png");
        let data = objc2_foundation::NSData::with_bytes(ICON);
        if let Some(img) = objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data) {
            unsafe { app.setApplicationIconImage(Some(&img)) };
        }
    }
    add_menu(&app, mtm);
    notify::setup(policy::on_notification);
    keyboard_language::start(mtm);
    let manager = Manager::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*manager)));
    MANAGER.with(|m| {
        let _ = m.set(manager.clone());
    });
    manager.build_window();
    ops::start_monitor();
    serve_control_socket();
    if let Err(error) = sandbox::sessions::start() { eprintln!("Workspace service unavailable: {error}"); }
    install_full_screen_hotkey();
    let ticker = manager.clone();
    let timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(
            1.0,
            true,
            &RcBlock::new(move |_t: NonNull<NSTimer>| ticker.tick()),
        )
    };
    // Common modes too: while quitting, AppKit waits in a modal run loop mode, and the
    // tick is what force-stops VMs after 60 s and finally lets the app exit.
    unsafe { objc2_foundation::NSRunLoop::mainRunLoop().addTimer_forMode(&timer, objc2_foundation::NSRunLoopCommonModes) };
    if let Some(n) = start {
        manager.start_unattended(&n);
    }
    if let Some(app) = quick {
        manager.open_quick_app_from_menu(app, None);
    }
    if let Some(url) = link {
        manager.open_workspace_link(&url);
    }
    if !std::env::args().any(|arg| arg == "--from-mac-app") {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
    app.run();
    let _ = std::fs::remove_file(socket_path());
}

// ================================================================ CLI

fn send(line: &str) -> Option<String> {
    let mut s = UnixStream::connect(socket_path()).ok()?;
    writeln!(s, "{line}").ok()?;
    s.shutdown(std::net::Shutdown::Write).ok();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut s, &mut out).ok()?;
    Some(out)
}

fn guest_ip(cfg: &Config) -> Option<String> {
    if !cfg.ip.is_empty() {
        return Some(cfg.ip.clone());
    }
    let mac: Vec<String> = cfg
        .mac
        .split(':')
        .map(|o| u8::from_str_radix(o, 16).map(|v| format!("{v:x}")).unwrap_or_default())
        .collect();
    let want = format!("1,{}", mac.join(":"));
    let leases = std::fs::read_to_string("/var/db/dhcpd_leases").ok()?;
    for block in leases.split('{') {
        let mut addr = None;
        let mut hw = None;
        for line in block.lines() {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("ip_address=") {
                addr = Some(v.to_string());
            }
            if let Some(v) = line.strip_prefix("hw_address=") {
                hw = Some(v.to_string());
            }
        }
        if hw.as_deref() == Some(want.as_str()) {
            return addr; // newest lease comes first
        }
    }
    None
}

fn need_name(args: &[String]) -> String {
    match args.get(1) {
        Some(n) => n.clone(),
        None => {
            eprintln!("which VM? (deskvm list)");
            exit(2)
        }
    }
}

fn flag(args: &[String], name: &str, default: u64) -> u64 {
    args.windows(2)
        .find(|w| w[0] == name)
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(default)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [op, kind] = args.as_slice() && op == "__prepare-app-base" {
        if let Err(error) = sandbox::prepared::desktop::worker(kind) {
            eprintln!("{error}");
            exit(1);
        }
        return;
    }
    if apps::mac_apps::run_bundle(&args) {
        return;
    }
    let cmd = args.first().map(String::as_str).unwrap_or("gui");
    match cmd {
        "workspaces" => match library::workspaces_cli(&args[1..]) {
            Ok(text) => println!("{text}"),
            Err(e) => { eprintln!("deskvm workspaces: {e}"); exit(1); }
        },
        "profile" => match personal::profiles::cli(&args[1..]) {
            Ok(text) => println!("{text}"),
            Err(e) => { eprintln!("deskvm profile: {e}"); exit(1); }
        },
        "api" => {
            match machine_tools::api(&args[1..]) {
                Ok(data) => {
                    println!("{data}");
                    exit(data["exit_code"].as_i64().unwrap_or(1) as i32);
                }
                Err(error) => { println!("{}", serde_json::json!({"error":error})); exit(2); }
            }
        }
        "policy" => exit(policy_cli(&args[1..])),
        "oauth" => exit(oauth::cli(&args[1..])),
        "hardware" | "ports" | "logs" => {
            if args.len()<2 || !valid_name(&args[1]) || args.iter().any(|s| s.chars().any(char::is_whitespace)) {
                eprintln!("Use hardware NAME [CPUS MEMORY_GIB], ports NAME [on|off] or logs NAME.");
                exit(2)
            }
            let reply=send(&args.join(" ")).unwrap_or_else(||"error: open DeskVM first".into());
            if reply.starts_with("error:") {eprintln!("{reply}");exit(1)}
            println!("{}",reply.trim_end());
        }
        // Hidden: start virglrenderer with Apple OpenGL, without a VM (docs/GPU.md, Stage 2).
        "gpu-selftest" => match virgl::start() {
            Ok(info) => println!("{info}"),
            Err(e) => {
                eprintln!("deskvm gpu-selftest: {e}");
                exit(1)
            }
        },
        "agent" | "mcp" | "capabilities" => {
            if let Err(reason) = sandbox::sessions::agent::cli(&args) {
                eprintln!("deskvm {cmd}: {reason}");
                exit(1);
            }
        }
        "personal" => match personal::cli(&args[1..]) {
            Ok(text) => println!("{text}"),
            Err(e) => { eprintln!("deskvm personal: {e}"); exit(1); }
        },
        "gui" => run_gui(args.windows(2).find(|w| w[0] == "--start").map(|w| w[1].clone()), None, None),
        "open-workspace" => {
            if args.len() != 2 {
                eprintln!("usage: deskvm open-workspace URL");
                exit(1);
            }
            run_gui(None, None, Some(args[1].clone()));
        },
        "project" => { if let Err(e) = sandbox::projects::cli(&args[1..]) { eprintln!("deskvm project: {e}"); exit(1); } },
        "workspace" => match sandbox::sessions::cli(&args[1..]) {
            Ok(()) => (),
            Err(error) => { eprintln!("deskvm workspace: {error}"); exit(1); }
        },
        "sandbox" => match sandbox::command(&args[1..]) {
            Ok(code) => exit(code),
            Err(error) => {
                eprintln!("deskvm sandbox: {error}");
                exit(125);
            }
        },
        "skill" | "install-cli" => {
            let result = if cmd == "skill" {
                agent_skill::run(&args[1..])
            } else {
                match &args[1..] {
                    [] => cli::install(),
                    [flag, options @ ..] if flag == "--with-skill" => cli::install().and_then(|message| {
                        println!("{message}");
                        agent_skill::install(options)
                    }),
                    _ => Err("usage: deskvm install-cli [--with-skill [--global] [--agent NAME]... [--yes] | --with-skill --dir PATH]".into()),
                }
            };
            match result {
                Ok(message) if !message.is_empty() => println!("{message}"),
                Ok(_) => {}
                Err(error) => { eprintln!("{error}"); exit(1); }
            }
        }
        "debian-image" => match debian::image_command(&args[1..]) {
            Ok(result) => println!("{result}"),
            Err(e) => { eprintln!("{e}"); exit(1); }
        },
        "quick-app" => match args.get(1).and_then(|n| debian::App::parse(n)) {
            Some(app) => run_gui(None, Some(app), None),
            None => {
                eprintln!("usage: deskvm quick-app firefox|chrome|terminal|dolphin|craterline");
                exit(2);
            }
        },
        "list" => match send("list") {
            Some(out) => print!("{out}"),
            None => {
                for n in list_vms() {
                    println!("{n}\tstopped\t{}", Manager::summary(&n));
                }
            }
        },
        "create" => {
            let name = need_name(&args);
            let (cpus, mem, disk) = (flag(&args, "--cpus", 4) as usize, flag(&args, "--memory", 8), flag(&args, "--disk", 40));
            if let Err(e) = check_limits(cpus, mem, disk) {
                eprintln!("{e}");
                exit(2)
            }
            let watcher_name = name.clone();
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let done2 = done.clone();
            let watcher = std::thread::spawn(move || {
                let mut last = String::new();
                while !done2.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Some(p) = PREPARING.lock().unwrap().get(&watcher_name) {
                        if *p != last {
                            println!("{p}");
                            last = p.clone();
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            });
            let distro = args
                .windows(2)
                .find(|w| w[0] == "--distro")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| "ubuntu".into());
            let desktop = args
                .windows(2)
                .find(|w| w[0] == "--desktop")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| if distro.eq_ignore_ascii_case("omarchy") { "hyprland".into() } else { "kde".into() });
            let r = create_vm(&name, cpus, mem, disk, &desktop, &distro);
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = watcher.join();
            match r {
                Ok(()) => {
                    let _ = send("rebuild");
                    println!("created {name}; start it with: deskvm start {name}")
                }
                Err(e) => {
                    eprintln!("{e}");
                    exit(1)
                }
            }
        }
        "login" => match args.get(1).map(String::as_str) {
            Some(v @ ("on" | "off")) => match login::set(v == "on") {
                Ok(()) => println!("open deskvm at login: {v}"),
                Err(e) => {
                    eprintln!("{e}");
                    exit(1)
                }
            },
            None => println!("open deskvm at login: {}", if login::enabled() { "on" } else { "off" }),
            _ => {
                eprintln!("usage: deskvm login [on|off]");
                exit(2)
            }
        },
        "autostart" => {
            let name = need_name(&args);
            match args.get(2).map(String::as_str) {
                Some(v @ ("on" | "off")) => match login::set_autostart(&name, v == "on") {
                    Ok(()) => println!("{name} starts when deskvm opens: {v}"),
                    Err(e) => {
                        eprintln!("{e}");
                        exit(1)
                    }
                },
                _ => {
                    eprintln!("usage: deskvm autostart NAME on|off");
                    exit(2)
                }
            }
        }
        "export" => {
            let name = need_name(&args);
            let Some(file) = args.get(2) else {
                eprintln!("usage: deskvm export NAME FILE.deskvm");
                exit(2)
            };
            let cfg = Config::load(&name).unwrap_or_else(|e| {
                eprintln!("{e}");
                exit(1)
            });
            if let Some(state) = send(&format!("status {name}")) {
                if !matches!(state.trim(), "stopped" | "error" | "") {
                    eprintln!("{name} is {}: shut it down first", state.trim());
                    exit(1)
                }
            }
            match ops::export_vm(&cfg, Path::new(file)) {
                Ok(()) => println!("exported {name} to {file}"),
                Err(e) => {
                    eprintln!("{e}");
                    exit(1)
                }
            }
        }
        "import" => {
            let Some(file) = args.get(1) else {
                eprintln!("usage: deskvm import FILE.deskvm [NAME]");
                exit(2)
            };
            match ops::import_vm(Path::new(file), args.get(2).map(String::as_str)) {
                Ok(n) => println!("imported as {n}"),
                Err(e) => {
                    eprintln!("{e}");
                    exit(1)
                }
            }
        }
        "cert" | "certs" => {
            // Global (every VM): the GUI's monitor notices the change and syncs running guests.
            match (args.get(1).map(String::as_str), args.get(2)) {
                (Some("add"), Some(file)) => match certs::add(Path::new(file)) {
                    Ok(names) => println!("trusted in every VM: {}", names.join(", ")),
                    Err(e) => {
                        eprintln!("{e}");
                        exit(1)
                    }
                },
                (Some("remove"), Some(name)) => match certs::remove(name) {
                    Ok(()) => println!("removed {name}"),
                    Err(e) => {
                        eprintln!("{e}");
                        exit(1)
                    }
                },
                (None, _) | (Some("list"), _) => {
                    for c in certs::list() {
                        println!("{}\t{}\tuntil {}", c.name, c.subject, c.expires);
                    }
                }
                _ => {
                    eprintln!("usage: deskvm certs | cert add FILE | cert remove NAME");
                    exit(2)
                }
            }
        }
        "start" => {
            let name = need_name(&args);
            if Config::load(&name).is_err() {
                eprintln!("no VM named {name}");
                exit(1)
            }
            match send(&format!("start {name}")) {
                Some(out) => print!("{out}"),
                None => {
                    let exe = std::env::current_exe().expect("exe");
                    Command::new(exe)
                        .args(["gui", "--start", &name])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .expect("launch deskvm");
                    println!("starting");
                }
            }
        }
        "stop" | "kill" | "status" | "suspend" => {
            let name = need_name(&args);
            match send(&format!("{cmd} {name}")) {
                Some(out) => print!("{out}"),
                None => println!("stopped"),
            }
        }
        "quit" => print!("{}", send("quit").unwrap_or_else(|| "not running\n".into())),
        "mac-apps" | "mac-options" | "mac-save" | "mac-idle" => {
            let words = args.iter().map(String::as_str).collect::<Vec<_>>();
            if !matches!(words.as_slice(), ["mac-apps" | "mac-options", _] | ["mac-save", _, _] |
                ["mac-save", _, _, _] | ["mac-idle", _, "on" | "off"])
                || !valid_name(&args[1]) || args.iter().any(|a| a.is_empty() || a.chars().any(char::is_control))
                || args.get(2).is_some_and(|id| id.chars().any(char::is_whitespace)) {
                eprintln!("Use mac-options NAME, mac-apps NAME, mac-save NAME ID [LABEL] or mac-idle NAME on|off.");
                exit(2)
            }
            let Some(reply) = send(&args.join(" ")) else {
                eprintln!("Open DeskVM first.");
                exit(1)
            };
            if reply.starts_with("Unknown personal VM") || reply.starts_with("error:")
                || (cmd == "mac-save" && !reply.starts_with('/'))
                || (cmd == "mac-idle" && reply.trim() != "ok") {
                eprintln!("{}", reply.trim_end());
                exit(1)
            }
            print!("{reply}")
        }
        "workspace-ui" | "activity" | "snap" | "grow" | "snapshot" | "snapshots" | "restore" | "clone" | "unshare" | "display" | "network" | "app" | "apps" | "mode" | "audio" | "gpu" => {
            print!("{}", send(&args.join(" ")).unwrap_or_else(|| "deskvm is not running (start it with: deskvm)\n".into()))
        }
        "share" => {
            // Resolve the folder here, relative to the caller's directory.
            let mut a = args.clone();
            if let Some(p) = a.iter_mut().skip(2).find(|x| *x != "--ro") {
                if let Ok(abs) = std::fs::canonicalize(&*p) {
                    *p = abs.display().to_string();
                }
            }
            print!("{}", send(&a.join(" ")).unwrap_or_else(|| "deskvm is not running (start it with: deskvm)\n".into()))
        }
        "install-plasma" => {
            let name = need_name(&args);
            match Config::load(&name).and_then(|cfg| debian::install_plasma(&cfg)) {
                Ok(out) => print!("{out}"),
                Err(err) => {
                    eprintln!("{err}");
                    exit(1);
                }
            }
        }
        "ip" | "ssh" => {
            let name = need_name(&args);
            let cfg = Config::load(&name).unwrap_or_else(|e| {
                eprintln!("{e}");
                exit(1)
            });
            let Some(ip) = guest_ip(&cfg) else {
                eprintln!("no network address yet for {name}");
                exit(1)
            };
            if cmd == "ip" {
                println!("{ip}");
                return;
            }
            if !integrations::effective(&cfg).ssh {
                eprintln!("SSH access to {name} is off in its settings. Ask the owner: deskvm policy {name} request ssh on --reason \"…\"");
                exit(1)
            }
            let (host, port) = if cfg.ssh_port > 0 {
                ("127.0.0.1".to_string(), cfg.ssh_port.to_string())
            } else {
                (ip, "22".to_string())
            };
            use std::os::unix::process::CommandExt;
            let mut ssh = Command::new("ssh");
            if std::env::var("LC_CTYPE").as_deref() == Ok("UTF-8") {
                ssh.env_remove("LC_CTYPE");
            }
            let err = ssh.arg("-i")
                .arg(cfg.dir.join("ssh_key"))
                .args([
                    "-o", "StrictHostKeyChecking=no",
                    "-o", "UserKnownHostsFile=/dev/null",
                    "-o", "LogLevel=ERROR",
                    "-o", "IdentitiesOnly=yes",
                ])
                .args(["-p", &port])
                .arg(format!("{}@{host}", cfg.ssh_user))
                .args(&args[2..])
                .exec();
            eprintln!("ssh: {err}");
            exit(1)
        }
        _ => {
            eprintln!(
                "usage: deskvm api COMMAND [ARG ...] | hardware NAME [CPUS MEMORY_GIB] | ports NAME [on|off] | logs NAME\n       capabilities [FEATURE] | agent help | mcp | activity | open-workspace URL\n       project preview|save|bundle-preview|bundle-save | workspace pair|call|owner|template|profile | sandbox run [--light] -- PROGRAM\n       mac-apps NAME | mac-options NAME | mac-save NAME ID [LABEL] | mac-idle NAME on|off\n       [gui] | workspaces manifest|list|show ID|new NAME ID|storage [VM]|warm VM | profile help | personal help | install-cli [--with-skill] | skill [show|install] | list | create NAME [--distro ubuntu|fedora|debian|omarchy] [--cpus N --memory GB --disk GB]\n       debian-image list|import FILE | quick-app firefox|chrome|terminal|dolphin|craterline | install-plasma NAME\n       start|stop|kill|status|ip NAME | ssh NAME [cmd…] | quit\n       grow NAME GB | snapshot NAME [label] | snapshots NAME | restore NAME ID | clone NAME NEW\n       share NAME FOLDER [--ro] | unshare NAME SHARE\n       policy NAME | policy NAME set KEY VALUE | policy NAME request KEY VALUE --reason TEXT [--wait S] | policy status ID\n       app NAME COMMAND… (guest app as its own Mac window) | apps NAME | mode NAME apps|desktop | gpu NAME [on|off] (Mac GPU)\n       certs | cert add FILE | cert remove NAME (CA certificates trusted in every VM)\n       export NAME FILE.deskvm | import FILE.deskvm [NAME]\n       login [on|off] (open deskvm at login) | autostart NAME on|off (start with deskvm)"
            );
            exit(2)
        }
    }
}

/// True when the named VM has saved memory waiting to be resumed.
pub(crate) fn suspend_file_exists(name: &str) -> bool {
    Config::load(name).map(|c| suspend_file(&c).exists()).unwrap_or(false)
}
