//! deskvm — Linux desktop VMs on Apple's Virtualization.framework, with a manager window.
//!
//! GUI:  deskvm                      manager window (list, create, settings, start/stop)
//! CLI:  deskvm list
//!       deskvm create NAME [--cpus N] [--memory GiB] [--disk GiB] [--desktop kde|gnome]
//!       deskvm start|stop|kill|status NAME
//!       deskvm ip NAME | deskvm ssh NAME [cmd…]
//!       deskvm quit
//! Each VM lives in ~/vms/NAME (vm.conf, disk, efi-vars, machine-id, ssh_key, seed.iso).
//! In a VM window, Control-Command-F toggles full screen; in full screen the guest gets
//! every key (⌘-Tab included) until you press Control-Command-F again.

mod qcow2;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::ptr::NonNull;
use std::sync::{mpsc, Mutex};

use block2::RcBlock;
use dispatch2::DispatchQueue;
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

const BAR_HEIGHT: f64 = 40.0;
const UBUNTU_URL: &str =
    "https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-arm64.img";

// ================================================================ paths & config

/// Append a timestamped line to ~/vms/NAME/deskvm.log (and stderr).
fn vm_log(cfg: &Config, msg: &str) {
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
}

impl Config {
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
        Ok(Config {
            name: name.to_string(),
            cpus: get("cpus", "4").parse().unwrap_or(4),
            memory_gib: get("memory_gib", "8").parse().unwrap_or(8),
            disk_gib: disk_len.div_ceil(1 << 30),
            mac: get("mac", ""),
            ip: get("ip", ""),
            network: get("network", "nat"),
            ssh_port: get("ssh_port", "0").parse().unwrap_or(0),
            width: get("width", "1920").parse().unwrap_or(1920),
            height: get("height", "1200").parse().unwrap_or(1200),
            ssh_user: get("ssh_user", &std::env::var("USER").unwrap_or_default()),
            dir,
        })
    }

    fn save(&self) -> std::io::Result<()> {
        std::fs::write(
            self.dir.join("vm.conf"),
            format!(
                "# deskvm settings for {name}\ncpus={cpus}\nmemory_gib={mem}\nmac={mac}\nip={ip}\nnetwork={net}\nssh_port={port}\nwidth={w}\nheight={h}\nssh_user={user}\n",
                name = self.name,
                cpus = self.cpus,
                mem = self.memory_gib,
                mac = self.mac,
                ip = self.ip,
                net = self.network,
                port = self.ssh_port,
                w = self.width,
                h = self.height,
                user = self.ssh_user
            ),
        )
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

/// Progress of VMs being created, shown in the manager ("downloading…", "error: …").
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
fn base_image(name: &str) -> Result<PathBuf, String> {
    let cache = vms_root().join(".cache");
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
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

/// User-mode networking (gvproxy): the guest is always 192.168.127.2 behind its own
/// gvproxy, and SSH reaches it through a forwarded port on 127.0.0.1.
const USER_NET_IP: &str = "192.168.127.2";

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

fn cloud_init(cfg: &Config, desktop: &str, pubkey: &str, pw_hash: &str) -> (String, String, String) {
    let user = &cfg.ssh_user;
    let tz = host_timezone();
    // X11 sessions, so the SPICE agent can share the clipboard.
    let (packages, login_file) = if desktop == "kde" {
        (
            "kde-plasma-desktop plasma-nm network-manager konsole dolphin firefox sddm",
            format!(
                "  - path: /etc/sddm.conf.d/autologin.conf\n    content: |\n      [Autologin]\n      User={user}\n      Session=plasma\n"
            ),
        )
    } else {
        (
            "ubuntu-desktop-minimal network-manager",
            format!(
                "  - path: /etc/gdm3/custom.conf\n    content: |\n      [daemon]\n      AutomaticLoginEnable=true\n      AutomaticLogin={user}\n      WaylandEnable=false\n"
            ),
        )
    };
    let (gw, dns) = if cfg.network == "user" {
        ("192.168.127.1".to_string(), "192.168.127.1".to_string())
    } else {
        (format!("{NAT_PREFIX}.1"), format!("{NAT_PREFIX}.1, 1.1.1.1, 8.8.8.8"))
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
package_update: true
packages:
  - spice-vdagent
  - openssh-server
mounts:
  - [rosetta, /mnt/rosetta, virtiofs, "defaults,nofail", "0", "0"]
write_files:
{login_file}  - path: /usr/local/bin/deskvm-autoresize
    permissions: "0755"
    content: |
      #!/bin/sh
      # Follow the deskvm window: apply the display's preferred mode whenever the host resizes it.
      fit() {{ out=$(xrandr | awk '/ connected/{{print $1; exit}}'); [ -n "$out" ] && xrandr --output "$out" --auto; }}
      fit
      udevadm monitor --udev --subsystem-match=drm | while read -r line; do
        case "$line" in *change*) sleep 0.3; fit ;; esac
      done
  - path: /etc/xdg/autostart/deskvm-autoresize.desktop
    content: |
      [Desktop Entry]
      Type=Application
      Name=deskvm display follows window
      Exec=/usr/local/bin/deskvm-autoresize
      X-KDE-autostart-phase=1
      NoDisplay=true
  - path: /etc/xdg/kded5rc
    content: |
      # deskvm sizes the display from the window; KScreen's saved layouts would fight it.
      [Module-kscreen]
      autoload=false
  - path: /etc/xdg/kdeglobals
    content: |
      # The VM window renders at Retina resolution: scale 2 makes KDE look like a Mac app.
      [KScreen]
      ScaleFactor=2
      ScreenScaleFactors=Virtual-1=2;
  - path: /etc/xdg/kcmfonts
    content: |
      [General]
      forceFontDPI=192
  - path: /etc/xdg/powermanagementprofilesrc
    content: |
      # deskvm: the VM's power button (Shut down in deskvm) powers off without a prompt.
      [AC][HandleButtonEvents]
      powerButtonAction=8
      [Battery][HandleButtonEvents]
      powerButtonAction=8
      [LowBattery][HandleButtonEvents]
      powerButtonAction=8
  - path: /usr/local/sbin/deskvm-netwatch
    permissions: "0755"
    content: |
      #!/bin/sh
      # Report to the serial console (console.log on the host) whenever the gateway stops answering.
      down=0
      while :; do
        if ping -c1 -W3 {gw} >/dev/null 2>&1; then
          [ $down = 1 ] && echo "deskvm-netwatch: $(date +%T) network back" > /dev/hvc0
          down=0
        else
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
  # The desktop is installed here rather than through `packages:` so a dropped download is retried.
  - |
    export DEBIAN_FRONTEND=noninteractive
    for try in 1 2 3 4 5 6 7 8; do
      echo "deskvm: $(date +%T) installing the desktop (try $try)" > /dev/hvc0
      if apt-get -o Acquire::Retries=10 -o Dpkg::Options::=--force-confold install -y {packages} >> /var/log/deskvm-install.log 2>&1; then
        echo "deskvm: $(date +%T) desktop installed" > /dev/hvc0
        break
      fi
      tail -n 5 /var/log/deskvm-install.log > /dev/hvc0
      dpkg --configure -a >> /var/log/deskvm-install.log 2>&1
      sleep 30
    done
  # eth0 stays on systemd-networkd during setup (installing NetworkManager would take it
  # over mid-install); from the next boot NetworkManager owns it, and cloud-init leaves it alone.
  - |
    cat > /etc/netplan/60-deskvm-networkmanager.yaml <<'NETPLAN'
    network:
      version: 2
      ethernets:
        eth0:
          renderer: NetworkManager
    NETPLAN
    chmod 600 /etc/netplan/60-deskvm-networkmanager.yaml
    echo 'network: {{config: disabled}}' > /etc/cloud/cloud.cfg.d/99-deskvm-network.cfg
  - systemctl set-default graphical.target
  - systemctl disable systemd-networkd-wait-online.service || true
power_state:
  mode: reboot
  message: deskvm first-boot setup finished
  condition: true
"#,
        name = cfg.name,
    );
    let meta = format!("instance-id: {}-{}\nlocal-hostname: {}\n", cfg.name, std::process::id(), cfg.name);
    let net = format!(
        "version: 2\nethernets:\n  eth0:\n    match:\n      macaddress: \"{mac}\"\n    set-name: eth0\n    renderer: networkd\n    addresses: [{ip}/24]\n    routes:\n      - to: default\n        via: {gw}\n    nameservers:\n      addresses: [{dns}]\n",
        mac = cfg.mac,
        ip = cfg.ip,
    );
    (user_data, meta, net)
}

fn create_vm(name: &str, cpus: usize, memory_gib: u64, disk_gib: u64, desktop: &str) -> Result<(), String> {
    let desktop = if desktop.eq_ignore_ascii_case("kde") { "kde" } else { "gnome" };
    if !valid_name(name) {
        return Err("use letters, digits, - or _ for the name".into());
    }
    let dir = vm_path(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let result = (|| -> Result<(), String> {
        let img = base_image(name)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        set_progress(name, "unpacking the disk image");
        qcow2::convert_to_raw(&img, &dir.join("disk"), disk_gib << 30)?;

        let cfg = Config {
            name: name.to_string(),
            dir: dir.clone(),
            cpus,
            memory_gib,
            disk_gib,
            mac: random_mac(),
            ip: if gvproxy_path().is_some() { USER_NET_IP.to_string() } else { next_free_ip() },
            network: if gvproxy_path().is_some() { "user".into() } else { "nat".into() },
            ssh_port: if gvproxy_path().is_some() { next_free_ssh_port() } else { 0 },
            width: 1920,
            height: 1200,
            ssh_user: std::env::var("USER").unwrap_or_else(|_| "user".into()),
        };
        cfg.save().map_err(|e| e.to_string())?;

        set_progress(name, "writing first-boot settings");
        run(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C"])
            .arg(format!("deskvm-{name}"))
            .arg("-f")
            .arg(dir.join("ssh_key")))?;
        let pubkey = std::fs::read_to_string(dir.join("ssh_key.pub")).map_err(|e| e.to_string())?;
        let pw_hash = run(Command::new("openssl").args(["passwd", "-6", "linux"]))?;
        let (user_data, meta, net) = cloud_init(&cfg, desktop, pubkey.trim(), pw_hash.trim());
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

        // Platform identity and EFI variable store.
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
    })();
    match &result {
        Ok(()) => {
            PREPARING.lock().unwrap().remove(name);
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            set_progress(name, &format!("error: {e}"));
        }
    }
    result
}

// ================================================================ VZ configuration

fn build_configuration(cfg: &Config, net_fd: Option<i32>) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    let err = |what: &str, e: Retained<NSError>| format!("{what}: {}", e.localizedDescription());
    unsafe {
        let conf = VZVirtualMachineConfiguration::new();
        conf.setCPUCount(cfg.cpus);
        conf.setMemorySize(cfg.memory_gib << 30);

        let platform = VZGenericPlatformConfiguration::new();
        let id_bytes = std::fs::read(cfg.dir.join("machine-id")).map_err(|e| format!("machine-id: {e}"))?;
        let id = VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &NSData::with_bytes(&id_bytes),
        )
        .ok_or("machine-id is damaged")?;
        platform.setMachineIdentifier(&id);
        conf.setPlatform(&platform);

        let boot = VZEFIBootLoader::new();
        let store =
            VZEFIVariableStore::initWithURL(VZEFIVariableStore::alloc(), &file_url(&cfg.dir.join("efi-vars")));
        boot.setVariableStore(Some(&store));
        conf.setBootLoader(Some(&boot));

        // Disk (+ the cloud-init seed while it exists).
        let mut disks: Vec<Retained<VZStorageDeviceConfiguration>> = Vec::new();
        // Cached + fsync, as Lima does: the default (automatic) caching corrupts ext4 on Apple
        // silicon under heavy writes (utmapp/UTM#4840).
        let disk = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_cachingMode_synchronizationMode_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &file_url(&cfg.dir.join("disk")),
            false,
            VZDiskImageCachingMode::Cached,
            VZDiskImageSynchronizationMode::Fsync,
        )
        .map_err(|e| err("disk", e))?;
        disks.push(Retained::into_super(VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &disk,
        )));
        let seed = cfg.dir.join("seed.iso");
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
        let console = VZVirtioConsoleDeviceConfiguration::new();
        let port = VZVirtioConsolePortConfiguration::new();
        port.setName(Some(&VZSpiceAgentPortAttachment::spiceAgentPortName()));
        let spice = VZSpiceAgentPortAttachment::new();
        spice.setSharesClipboard(true);
        port.setAttachment(Some(&spice));
        console.ports().setObject_atIndexedSubscript(Some(&port), 0);
        let console_ref: &VZConsoleDeviceConfiguration = &console;
        conf.setConsoleDevices(&NSArray::from_slice(&[console_ref]));

        // Rosetta, so x86_64 Linux programs run too.
        let mut shares: Vec<Retained<VZDirectorySharingDeviceConfiguration>> = Vec::new();
        if VZLinuxRosettaDirectoryShare::availability() == VZLinuxRosettaAvailability::Installed {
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

/// Start this VM's gvproxy and return (child, datagram fd for VZ).
///
/// Same design as Lima's vz driver: VZ gets one end of a datagram socketpair with large
/// buffers; deskvm relays packets to gvproxy over a QEMU-protocol stream socket
/// (length-prefixed frames). The stream gives backpressure, and writes back to VZ retry on
/// ENOBUFS instead of dropping, so heavy downloads cannot wedge the guest's network.
fn start_gvproxy(cfg: &Config) -> Result<(std::process::Child, i32), String> {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    let gv = gvproxy_path().ok_or("gvproxy not found (install Podman or gvproxy)")?;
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
    let mut child = Command::new(gv)
        .arg("-listen-qemu")
        .arg(format!("unix://{}", gv_sock.display()))
        .arg("-ssh-port")
        .arg(cfg.ssh_port.to_string())
        .arg("-pid-file")
        .arg(&pid_file)
        .arg("-log-file")
        .arg(cfg.dir.join("gvproxy.log"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("gvproxy: {e}"))?;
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
    vm_log(cfg, "network: gvproxy started (qemu stream relay)");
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
    close_when_stopped: Cell<bool>,
    last_error: RefCell<Option<String>>,
    gvproxy: RefCell<Option<std::process::Child>>,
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
            self.ivars().fullscreen.set(true);
            self.layout();
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full_screen(&self, _n: &NSNotification) {
            self.ivars().fullscreen.set(false);
            self.layout();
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
    }
);

impl VmWindow {
    fn new(cfg: Config, mtm: MainThreadMarker) -> Result<Retained<Self>, String> {
        let (gvproxy, net_fd) = if cfg.network == "user" {
            let (child, fd) = start_gvproxy(&cfg)?;
            (Some(child), Some(fd))
        } else {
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
            close_when_stopped: Cell::new(false),
            last_error: RefCell::new(None),
            gvproxy: RefCell::new(gvproxy),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let vm = unsafe { VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &conf) };
        unsafe { vm.setDelegate(Some(ProtocolObject::from_ref(&*this))) };
        let _ = this.ivars().vm.set(vm);
        this.build_window(mtm);
        Ok(this)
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
        let (w, h) = (1280.0, 800.0);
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
            v.setAutomaticallyReconfiguresDisplay(true);
            v
        };
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        content.addSubview(&view);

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
        ] {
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
        window.setContentMinSize(NSSize::new(720.0, 420.0));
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
        unsafe { view.setCapturesSystemKeys(fs) };
        window.makeFirstResponder(Some(view));
    }

    fn toggle_full_screen(&self) {
        self.window().toggleFullScreen(None);
    }

    fn show(&self) {
        self.window().makeKeyAndOrderFront(None);
        self.window().makeFirstResponder(Some(&**self.ivars().view.get().unwrap()));
    }

    fn start(&self) {
        if !unsafe { self.vm().canStart() } {
            return;
        }
        self.show();
        let handler = RcBlock::new(|err: *mut NSError| {
            if let Some(err) = unsafe { err.as_ref() } {
                eprintln!("start failed: {}", err.localizedDescription());
            }
        });
        unsafe { self.vm().startWithCompletionHandler(&handler) };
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
        let handler = RcBlock::new(|_err: *mut NSError| {});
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

    fn stop_network(&self) {
        if let Some(mut c) = self.ivars().gvproxy.borrow_mut().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn after_stop(&self) {
        self.stop_network();
        if self.ivars().close_when_stopped.replace(false) {
            if self.ivars().fullscreen.get() {
                self.toggle_full_screen();
            }
            self.window().close();
        }
    }

    fn status_text(&self) -> String {
        let s = state_name(self.raw_state());
        match &*self.ivars().last_error.borrow() {
            Some(e) if is_down(self.raw_state()) => format!("{s}: {e}"),
            _ => s.to_string(),
        }
    }

    fn tick(&self) {
        let mut text = self.status_text();
        if self.ivars().close_when_stopped.get() {
            text = "shutting down…".into();
        }
        if let Some(l) = self.ivars().status.get() {
            l.setStringValue(&ns(&text));
        }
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

// ================================================================ manager window

struct Card {
    dot: Retained<NSTextField>,
    state: Retained<NSTextField>,
    info: Retained<NSTextField>,
    disk_bar: Retained<NSProgressIndicator>,
    disk_text: Retained<NSTextField>,
    open: Retained<NSButton>,
    stop: Retained<NSButton>,
    kill: Retained<NSButton>,
    settings: Retained<NSButton>,
    delete: Retained<NSButton>,
}

struct ManagerIvars {
    window: OnceCell<Retained<NSWindow>>,
    scroll: OnceCell<Retained<NSScrollView>>,
    list: OnceCell<Retained<FlippedView>>,
    subtitle: OnceCell<Retained<NSTextField>>,
    names: RefCell<Vec<String>>,
    cards: RefCell<Vec<Card>>,
    running: RefCell<HashMap<String, Retained<VmWindow>>>,
    shown_list: RefCell<Vec<String>>,
    quitting: Cell<bool>,
    quit_deadline: Cell<u32>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMManager"]
    #[ivars = ManagerIvars]
    struct Manager;

    unsafe impl NSObjectProtocol for Manager {}

    unsafe impl NSWindowDelegate for Manager {
        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            self.fit_list();
        }
    }

    unsafe impl NSApplicationDelegate for Manager {
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if self.live_vms().is_empty() {
                return NSApplicationTerminateReply::TerminateNow;
            }
            self.ivars().quitting.set(true);
            self.ivars().quit_deadline.set(60);
            for w in self.live_vms() {
                w.request_stop();
            }
            NSApplicationTerminateReply::TerminateLater
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            self.ivars().window.get().unwrap().makeKeyAndOrderFront(None);
            true
        }
    }

    impl Manager {
        #[unsafe(method(rowStart:))]
        fn row_start(&self, sender: Option<&AnyObject>) {
            if let Some(name) = self.row_name(sender) {
                self.start_vm(&name);
            }
        }

        #[unsafe(method(rowStop:))]
        fn row_stop(&self, sender: Option<&AnyObject>) {
            if let Some(name) = self.row_name(sender) {
                if let Some(w) = self.ivars().running.borrow().get(&name) {
                    w.request_stop();
                }
            }
        }

        #[unsafe(method(rowKill:))]
        fn row_kill(&self, sender: Option<&AnyObject>) {
            if let Some(name) = self.row_name(sender) {
                if let Some(w) = self.ivars().running.borrow().get(&name) {
                    w.force_stop();
                }
            }
        }

        #[unsafe(method(rowSettings:))]
        fn row_settings(&self, sender: Option<&AnyObject>) {
            if let Some(name) = self.row_name(sender) {
                self.settings_dialog(&name);
            }
        }

        #[unsafe(method(rowDelete:))]
        fn row_delete(&self, sender: Option<&AnyObject>) {
            if let Some(name) = self.row_name(sender) {
                self.delete_dialog(&name);
            }
        }

        #[unsafe(method(newVM:))]
        fn new_vm(&self, _sender: Option<&AnyObject>) {
            self.new_vm_dialog();
        }
    }
);

impl Manager {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ManagerIvars {
            window: OnceCell::new(),
            scroll: OnceCell::new(),
            list: OnceCell::new(),
            subtitle: OnceCell::new(),
            names: RefCell::new(Vec::new()),
            cards: RefCell::new(Vec::new()),
            running: RefCell::new(HashMap::new()),
            shown_list: RefCell::new(Vec::new()),
            quitting: Cell::new(false),
            quit_deadline: Cell::new(0),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn mtm(&self) -> MainThreadMarker {
        MainThreadMarker::from(self)
    }

    fn live_vms(&self) -> Vec<Retained<VmWindow>> {
        self.ivars()
            .running
            .borrow()
            .values()
            .filter(|w| !is_down(w.raw_state()))
            .cloned()
            .collect()
    }

    fn row_name(&self, sender: Option<&AnyObject>) -> Option<String> {
        let tag = sender?.downcast_ref::<NSControl>()?.tag();
        self.ivars().names.borrow().get(tag as usize).cloned()
    }

    fn alert(&self, title: &str, text: &str) {
        let a = NSAlert::new(self.mtm());
        a.setMessageText(&ns(title));
        a.setInformativeText(&ns(text));
        a.runModal();
    }

    fn start_vm(&self, name: &str) -> String {
        let existing = self.ivars().running.borrow().get(name).cloned();
        if let Some(w) = existing {
            if !is_down(w.raw_state()) {
                w.show();
                return "already running".into();
            }
            // Stopped: build it again so settings and networking start fresh.
            w.stop_network();
            w.window().close();
            self.ivars().running.borrow_mut().remove(name);
        }
        let cfg = match Config::load(name) {
            Ok(c) => c,
            Err(e) => return e,
        };
        match VmWindow::new(cfg, self.mtm()) {
            Ok(w) => {
                w.start();
                self.ivars().running.borrow_mut().insert(name.to_string(), w);
                "starting".into()
            }
            Err(e) => {
                self.alert(&format!("Cannot start {name}"), &e);
                e
            }
        }
    }

    fn vm_state(&self, name: &str) -> String {
        if let Some(p) = PREPARING.lock().unwrap().get(name) {
            return p.clone();
        }
        match self.ivars().running.borrow().get(name) {
            Some(w) => w.status_text(),
            None => "stopped".into(),
        }
    }

    fn summary(name: &str) -> String {
        match Config::load(name) {
            Ok(c) => format!(
                "{} CPUs · {} GB memory · {} GB disk ({} used) · {}",
                c.cpus,
                c.memory_gib,
                c.disk_gib,
                gib(c.disk_used()),
                if c.ssh_port > 0 {
                    format!("ssh port {}", c.ssh_port)
                } else if c.ip.is_empty() {
                    "no fixed address".to_string()
                } else {
                    c.ip.clone()
                }
            ),
            Err(_) => "being created".into(),
        }
    }

    fn build_window(&self) {
        let mtm = self.mtm();
        let (w, h) = (920.0, 560.0);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("deskvm"));
        window.setContentMinSize(NSSize::new(760.0, 360.0));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));

        let content = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
        let top = NSAutoresizingMaskOptions::ViewMinYMargin;
        let title = label("Virtual machines", 22.0, true, false, mtm);
        title.setFrame(NSRect::new(NSPoint::new(20.0, h - 46.0), NSSize::new(400.0, 28.0)));
        title.setAutoresizingMask(top);
        content.addSubview(&title);
        let subtitle = label("", 12.0, false, true, mtm);
        subtitle.setFrame(NSRect::new(NSPoint::new(21.0, h - 66.0), NSSize::new(500.0, 16.0)));
        subtitle.setAutoresizingMask(top);
        content.addSubview(&subtitle);
        let new_btn = make_button("New VM…", sel!(newVM:), self, mtm);
        new_btn.setKeyEquivalent(&ns("n"));
        new_btn.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        new_btn.setBezelColor(Some(&NSColor::controlAccentColor()));
        new_btn.setFrame(NSRect::new(NSPoint::new(w - 140.0, h - 54.0), NSSize::new(120.0, 32.0)));
        new_btn.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewMinXMargin);
        content.addSubview(&new_btn);
        let line = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::new(NSPoint::new(0.0, h - 80.0), NSSize::new(w, 1.0)));
        line.setBoxType(NSBoxType::Separator);
        line.setAutoresizingMask(top | NSAutoresizingMaskOptions::ViewWidthSizable);
        content.addSubview(&line);

        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 30.0), NSSize::new(w, h - 81.0 - 30.0)),
        );
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        let list: Retained<FlippedView> = unsafe {
            msg_send![FlippedView::alloc(mtm), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, 100.0))]
        };
        list.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        scroll.setDocumentView(Some(&list));
        content.addSubview(&scroll);

        let hint = label(
            "Open a VM to use it. ⌃⌘F switches its window to full screen and back. Settings change while a VM is stopped.",
            11.0,
            false,
            true,
            mtm,
        );
        hint.setFrame(NSRect::new(NSPoint::new(20.0, 8.0), NSSize::new(w - 40.0, 16.0)));
        hint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        content.addSubview(&hint);

        window.setContentView(Some(&content));
        let _ = self.ivars().subtitle.set(subtitle);
        let _ = self.ivars().scroll.set(scroll);
        let _ = self.ivars().list.set(list);
        let _ = self.ivars().window.set(window);
        let w = self.ivars().window.get().unwrap();
        let autosave = ns("deskvm-manager");
        if !w.setFrameUsingName(&autosave) {
            w.center();
        }
        let _ = w.setFrameAutosaveName(&autosave);
        self.rebuild();
        w.makeKeyAndOrderFront(None);
    }

    const CARD_H: f64 = 104.0;
    const GAP: f64 = 12.0;
    const PAD: f64 = 16.0;

    /// Keep the list as wide as the window and at least as tall as the visible area.
    fn fit_list(&self) {
        let (Some(scroll), Some(list)) = (self.ivars().scroll.get(), self.ivars().list.get()) else { return };
        let visible = scroll.contentSize();
        let n = self.ivars().names.borrow().len().max(1) as f64;
        let needed = Self::PAD * 2.0 + n * (Self::CARD_H + Self::GAP);
        list.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(visible.width, needed.max(visible.height))));
    }

    /// Lay the cards out again (when the set of VMs changes).
    fn rebuild(&self) {
        let mtm = self.mtm();
        let mut names = list_vms();
        for n in PREPARING.lock().unwrap().keys() {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
        names.sort();
        let list = self.ivars().list.get().unwrap();
        for v in list.subviews().to_vec() {
            v.removeFromSuperview();
        }
        *self.ivars().names.borrow_mut() = names.clone();
        self.fit_list();
        let width = list.frame().size.width;
        let cw = width - 2.0 * Self::PAD;
        let ch = Self::CARD_H;

        if names.is_empty() {
            let l = label("No virtual machines yet. Click “New VM…” to create one.", 14.0, false, true, mtm);
            l.setFrame(NSRect::new(NSPoint::new(Self::PAD + 4.0, 40.0), NSSize::new(cw, 20.0)));
            l.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            list.addSubview(&l);
        }

        let mut cards = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let y = Self::PAD + i as f64 * (ch + Self::GAP);
            let card = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::new(NSPoint::new(Self::PAD, y), NSSize::new(cw, ch)));
            card.setBoxType(NSBoxType::Custom);
            card.setTitlePosition(NSTitlePosition::NoTitle);
            card.setCornerRadius(10.0);
            card.setBorderWidth(1.0);
            card.setBorderColor(&NSColor::separatorColor());
            card.setFillColor(&NSColor::controlBackgroundColor());
            card.setContentViewMargins(NSSize::new(0.0, 0.0));
            card.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            list.addSubview(&card);
            let Some(cv) = card.contentView() else { continue };
            let right = NSAutoresizingMaskOptions::ViewMinXMargin;

            let dot = label("●", 15.0, false, false, mtm);
            dot.setFrame(NSRect::new(NSPoint::new(16.0, ch - 36.0), NSSize::new(18.0, 22.0)));
            cv.addSubview(&dot);
            let title = label(name, 16.0, true, false, mtm);
            title.setFrame(NSRect::new(NSPoint::new(36.0, ch - 36.0), NSSize::new(200.0, 22.0)));
            cv.addSubview(&title);
            title.sizeToFit();
            let name_end = 36.0 + title.frame().size.width.min(320.0);
            title.setFrame(NSRect::new(NSPoint::new(36.0, ch - 36.0), NSSize::new(name_end - 36.0, 22.0)));
            let state = label("", 12.0, false, true, mtm);
            state.setFrame(NSRect::new(NSPoint::new(name_end + 10.0, ch - 33.0), NSSize::new(260.0, 16.0)));
            cv.addSubview(&state);

            // Buttons, right-aligned and vertically centred.
            let specs = [
                ("Start", sel!(rowStart:), 84.0),
                ("Shut down", sel!(rowStop:), 96.0),
                ("Force stop", sel!(rowKill:), 96.0),
                ("Settings…", sel!(rowSettings:), 92.0),
                ("Delete", sel!(rowDelete:), 76.0),
            ];
            let total: f64 = specs.iter().map(|s| s.2 + 6.0).sum();
            let mut x = cw - 16.0 - total + 6.0;
            let mut btns = Vec::new();
            for (t, a, bw) in specs {
                let b = make_button(t, a, self, mtm);
                b.setTag(i as isize);
                b.setFrame(NSRect::new(NSPoint::new(x, ch - 44.0), NSSize::new(bw, 30.0)));
                b.setAutoresizingMask(right);
                cv.addSubview(&b);
                btns.push(b);
                x += bw + 6.0;
            }
            let text_w = cw - 52.0;
            let info = label("", 12.0, false, true, mtm);
            info.setFrame(NSRect::new(NSPoint::new(36.0, ch - 58.0), NSSize::new(text_w, 16.0)));
            info.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            cv.addSubview(&info);
            let disk_bar = NSProgressIndicator::initWithFrame(
                NSProgressIndicator::alloc(mtm),
                NSRect::new(NSPoint::new(36.0, 20.0), NSSize::new(180.0, 12.0)),
            );
            disk_bar.setStyle(NSProgressIndicatorStyle::Bar);
            disk_bar.setIndeterminate(false);
            disk_bar.setMinValue(0.0);
            disk_bar.setMaxValue(1.0);
            cv.addSubview(&disk_bar);
            let disk_text = label("", 11.0, false, true, mtm);
            disk_text.setFrame(NSRect::new(NSPoint::new(224.0, 18.0), NSSize::new(240.0, 16.0)));
            cv.addSubview(&disk_text);
            let mut it = btns.into_iter();
            cards.push(Card {
                dot,
                state,
                info,
                disk_bar,
                disk_text,
                open: it.next().unwrap(),
                stop: it.next().unwrap(),
                kill: it.next().unwrap(),
                settings: it.next().unwrap(),
                delete: it.next().unwrap(),
            });
        }
        *self.ivars().cards.borrow_mut() = cards;
        *self.ivars().shown_list.borrow_mut() = names;
        self.refresh_labels();
    }

    fn refresh_labels(&self) {
        let names = self.ivars().names.borrow().clone();
        let mut running_count = 0;
        for (name, card) in names.iter().zip(self.ivars().cards.borrow().iter()) {
            let preparing = PREPARING.lock().unwrap().get(name).cloned();
            let win = self.ivars().running.borrow().get(name).cloned();
            let vz_state = win.as_ref().map(|w| w.raw_state()).unwrap_or(VZVirtualMachineState::Stopped);
            let up = !is_down(vz_state);
            if up {
                running_count += 1;
            }
            let (state_text, color) = match &preparing {
                Some(p) => (format!("Creating: {p}"), NSColor::systemOrangeColor()),
                None => {
                    let mut t = self.vm_state(name);
                    if let Some(c) = t.get_mut(0..1) {
                        c.make_ascii_uppercase();
                    }
                    (t, state_color(vz_state))
                }
            };
            card.state.setStringValue(&ns(&state_text));
            card.dot.setTextColor(Some(&color));
            match Config::load(name) {
                Ok(c) => {
                    let access = if c.ssh_port > 0 {
                        format!("SSH 127.0.0.1:{}", c.ssh_port)
                    } else if c.ip.is_empty() {
                        "no fixed address".into()
                    } else {
                        c.ip.clone()
                    };
                    card.info.setStringValue(&ns(&format!(
                        "{} CPUs  ·  {} GB memory  ·  {}  ·  user {}",
                        c.cpus, c.memory_gib, access, c.ssh_user
                    )));
                    let used = c.disk_used();
                    let total = (c.disk_gib << 30).max(1);
                    card.disk_bar.setDoubleValue(used as f64 / total as f64);
                    card.disk_text.setStringValue(&ns(&format!("Disk: {} of {} GB used", gib(used), c.disk_gib)));
                }
                Err(_) => {
                    card.info.setStringValue(&ns("being created"));
                    card.disk_text.setStringValue(&ns(""));
                }
            }
            let busy = preparing.is_some();
            card.open.setTitle(&ns(if up { "Show" } else { "Start" }));
            card.open.setEnabled(!busy);
            card.stop.setEnabled(up);
            card.kill.setEnabled(up);
            card.settings.setEnabled(!up && !busy);
            card.delete.setEnabled(!up && !busy);
        }
        if let Some(sub) = self.ivars().subtitle.get() {
            let n = names.len();
            sub.setStringValue(&ns(&format!(
                "{n} machine{} · {running_count} running",
                if n == 1 { "" } else { "s" }
            )));
        }
    }

    fn tick(&self) {
        // Drop VMs whose window is closed and that are stopped, so new settings apply next start.
        self.ivars().running.borrow_mut().retain(|_, w| {
            w.tick();
            let gone = is_down(w.raw_state()) && !w.window().isVisible();
            if gone {
                w.stop_network();
            }
            !gone
        });
        let mut current = list_vms();
        for n in PREPARING.lock().unwrap().keys() {
            if !current.contains(n) {
                current.push(n.clone());
            }
        }
        current.sort();
        if current != *self.ivars().shown_list.borrow() {
            self.rebuild();
        } else {
            self.refresh_labels();
        }
        if self.ivars().quitting.get() {
            let live = self.live_vms();
            let left = self.ivars().quit_deadline.get().saturating_sub(1);
            self.ivars().quit_deadline.set(left);
            if left == 0 {
                live.iter().for_each(|w| w.force_stop());
            }
            if live.is_empty() {
                self.ivars().quitting.set(false);
                NSApplication::sharedApplication(self.mtm()).replyToApplicationShouldTerminate(true);
            }
        }
    }

    /// A small form inside an alert. Returns the field values, or None on Cancel.
    fn form(&self, title: &str, text: &str, ok: &str, fields: &[(&str, String)]) -> Option<Vec<String>> {
        let mtm = self.mtm();
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns(title));
        a.setInformativeText(&ns(text));
        a.addButtonWithTitle(&ns(ok));
        a.addButtonWithTitle(&ns("Cancel"));
        let h = 30.0 * fields.len() as f64;
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, h)));
        let mut inputs = Vec::new();
        for (i, (label, value)) in fields.iter().enumerate() {
            let y = h - 30.0 * (i as f64 + 1.0);
            let l = NSTextField::labelWithString(&ns(label), mtm);
            l.setFrame(NSRect::new(NSPoint::new(0.0, y + 4.0), NSSize::new(130.0, 20.0)));
            view.addSubview(&l);
            let f = NSTextField::textFieldWithString(&ns(value), mtm);
            f.setFrame(NSRect::new(NSPoint::new(135.0, y + 2.0), NSSize::new(180.0, 24.0)));
            view.addSubview(&f);
            inputs.push(f);
        }
        a.setAccessoryView(Some(&view));
        if let Some(first) = inputs.first() {
            a.window().setInitialFirstResponder(Some(first));
        }
        if a.runModal() != 1000 {
            return None;
        }
        Some(inputs.iter().map(|f| f.stringValue().to_string().trim().to_string()).collect())
    }

    fn new_vm_dialog(&self) {
        let mut n = 1;
        let existing = list_vms();
        let mut default = "ubuntu".to_string();
        while existing.contains(&default) {
            n += 1;
            default = format!("ubuntu-{n}");
        }
        let Some(v) = self.form(
            "New Ubuntu 24.04 VM",
            "First boot installs the desktop (about 10 minutes) and then restarts by itself. You are signed in automatically; the password is \"linux\".",
            "Create",
            &[
                ("Name", default),
                ("CPUs", "4".into()),
                ("Memory (GB)", "8".into()),
                ("Disk (GB)", "40".into()),
                ("Desktop (kde/gnome)", "kde".into()),
            ],
        ) else {
            return;
        };
        let name = v[0].clone();
        let desktop = v[4].to_lowercase();
        if desktop != "kde" && desktop != "gnome" {
            self.alert("Invalid desktop", "Type kde or gnome.");
            return;
        }
        let (Ok(cpus), Ok(mem), Ok(disk)) = (v[1].parse::<usize>(), v[2].parse::<u64>(), v[3].parse::<u64>()) else {
            self.alert("Invalid values", "CPUs, memory and disk must be whole numbers.");
            return;
        };
        if let Err(e) = check_limits(cpus, mem, disk) {
            self.alert("Invalid values", &e);
            return;
        }
        if !valid_name(&name) || vm_path(&name).exists() {
            self.alert("Invalid name", "Use a new name made of letters, digits, - or _.");
            return;
        }
        set_progress(&name, "preparing");
        self.rebuild();
        std::thread::spawn(move || {
            let ok = create_vm(&name, cpus, mem, disk, &desktop).is_ok();
            if ok {
                DispatchQueue::main().exec_async(move || {
                    MANAGER.with(|m| {
                        if let Some(m) = m.get() {
                            m.rebuild();
                            m.start_vm(&name);
                        }
                    })
                });
            }
        });
    }

    fn settings_dialog(&self, name: &str) {
        if let Some(w) = self.ivars().running.borrow().get(name) {
            if !is_down(w.raw_state()) {
                self.alert("Shut the VM down first", "CPU, memory and disk can only change while the VM is off.");
                return;
            }
        }
        let Ok(mut cfg) = Config::load(name) else { return };
        let max_cpus = unsafe { VZVirtualMachineConfiguration::maximumAllowedCPUCount() };
        let host_mem = unsafe { VZVirtualMachineConfiguration::maximumAllowedMemorySize() } >> 30;
        let Some(v) = self.form(
            &format!("Settings for {name}"),
            &format!(
                "Up to {max_cpus} CPUs and {host_mem} GB memory. The disk can only grow; it uses {} on your Mac now.",
                gib(cfg.disk_used())
            ),
            "Save",
            &[
                ("CPUs", cfg.cpus.to_string()),
                ("Memory (GB)", cfg.memory_gib.to_string()),
                ("Disk (GB)", cfg.disk_gib.to_string()),
                ("Screen width", cfg.width.to_string()),
                ("Screen height", cfg.height.to_string()),
            ],
        ) else {
            return;
        };
        let parsed = (
            v[0].parse::<usize>(),
            v[1].parse::<u64>(),
            v[2].parse::<u64>(),
            v[3].parse::<isize>(),
            v[4].parse::<isize>(),
        );
        let (Ok(cpus), Ok(mem), Ok(disk), Ok(width), Ok(height)) = parsed else {
            self.alert("Invalid values", "All fields must be whole numbers.");
            return;
        };
        if let Err(e) = check_limits(cpus, mem, disk) {
            self.alert("Invalid values", &e);
            return;
        }
        if disk < cfg.disk_gib {
            self.alert("Disk can only grow", &format!("It is {} GB now.", cfg.disk_gib));
            return;
        }
        if disk > cfg.disk_gib {
            if let Err(e) = std::fs::OpenOptions::new()
                .write(true)
                .open(cfg.dir.join("disk"))
                .and_then(|f| f.set_len(disk << 30))
            {
                self.alert("Could not grow the disk", &e.to_string());
                return;
            }
        }
        cfg.cpus = cpus;
        cfg.memory_gib = mem;
        cfg.width = width.clamp(640, 7680);
        cfg.height = height.clamp(480, 4320);
        if let Err(e) = cfg.save() {
            self.alert("Could not save", &e.to_string());
        }
        self.ivars().running.borrow_mut().remove(name);
        self.refresh_labels();
    }

    fn delete_dialog(&self, name: &str) {
        if let Some(w) = self.ivars().running.borrow().get(name) {
            if !is_down(w.raw_state()) {
                self.alert("Shut the VM down first", "A running VM cannot be deleted.");
                return;
            }
        }
        let a = NSAlert::new(self.mtm());
        a.setAlertStyle(NSAlertStyle::Warning);
        a.setMessageText(&ns(&format!("Delete {name}?")));
        a.setInformativeText(&ns("Its disk and everything in it is removed for good."));
        a.addButtonWithTitle(&ns("Delete"));
        a.addButtonWithTitle(&ns("Cancel"));
        if a.runModal() != 1000 {
            return;
        }
        if let Some(w) = self.ivars().running.borrow_mut().remove(name) {
            w.window().close();
        }
        PREPARING.lock().unwrap().remove(name);
        if let Err(e) = std::fs::remove_dir_all(vm_path(name)) {
            self.alert("Could not delete", &e.to_string());
        }
        self.rebuild();
    }

    fn handle(&self, line: &str) -> String {
        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("").to_string();
        match cmd {
            "list" => {
                let mut out = String::new();
                for n in list_vms() {
                    out += &format!("{n}\t{}\t{}\n", self.vm_state(&n), Self::summary(&n));
                }
                out
            }
            "status" => self.vm_state(&name) + "\n",
            "start" => self.start_vm(&name) + "\n",
            "stop" | "kill" => match self.ivars().running.borrow().get(&name) {
                Some(w) if cmd == "stop" => {
                    w.request_stop();
                    "stop requested\n".into()
                }
                Some(w) => {
                    w.force_stop();
                    "force stopped\n".into()
                }
                None => "not running\n".into(),
            },
            "rebuild" => {
                self.rebuild();
                "ok\n".into()
            }
            "snap" => {
                // Picture of the manager window, for checking the layout without screen access.
                let mut shots: Vec<(PathBuf, Retained<NSView>)> = Vec::new();
                if let Some(v) = self.ivars().window.get().and_then(|w| w.contentView()) {
                    shots.push((vms_root().join(".snap-manager.png"), v));
                }
                for (n, w) in self.ivars().running.borrow().iter() {
                    if let Some(v) = w.window().contentView() {
                        shots.push((vms_root().join(format!(".snap-vm-{n}.png")), v));
                    }
                }
                let mut out = String::new();
                for (path, view) in shots {
                    out += &snap_view(&view, &path);
                }
                out
            }
            "snap-old" => {
                let path = vms_root().join(".snap-manager.png");
                let Some(view) = self.ivars().window.get().and_then(|w| w.contentView()) else {
                    return "no window\n".into();
                };
                let rect = view.bounds();
                match view.bitmapImageRepForCachingDisplayInRect(rect) {
                    Some(rep) => {
                        view.cacheDisplayInRect_toBitmapImageRep(rect, &rep);
                        let props = objc2_foundation::NSDictionary::new();
                        let data = unsafe { rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &props) };
                        match data {
                            Some(d) if d.writeToFile_atomically(&ns(&path.to_string_lossy()), true) => format!("{}\n", path.display()),
                            _ => "could not write the picture\n".into(),
                        }
                    }
                    None => "could not draw the window\n".into(),
                }
            }
            "quit" => {
                // Not from inside this main-queue block: terminate's wait-for-VMs loop needs
                // the main queue free, or the 60 s force-stop never fires.
                let app = NSApplication::sharedApplication(self.mtm());
                let _: () = unsafe { msg_send![&*app, performSelector: sel!(terminate:), withObject: std::ptr::null::<AnyObject>(), afterDelay: 0.0f64] };
                "quitting\n".into()
            }
            _ => format!("unknown command: {line}\n"),
        }
    }
}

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

fn serve_control_socket() {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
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
    app.setMainMenu(Some(&bar));
}

/// ⌃⌘F toggles full screen for the VM window in front, before the guest sees the keys.
fn install_full_screen_hotkey() {
    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        let flags = ev.modifierFlags();
        let want = NSEventModifierFlags::Command | NSEventModifierFlags::Control;
        let is_f = ev
            .charactersIgnoringModifiers()
            .map(|s| s.to_string().eq_ignore_ascii_case("f"))
            .unwrap_or(false);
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

fn run_gui(start: Option<String>) {
    std::fs::create_dir_all(vms_root()).ok();
    if UnixStream::connect(socket_path()).is_ok() {
        // Already running: just ask it to start/show.
        if let Some(n) = start {
            print!("{}", send(&format!("start {n}")).unwrap_or_default());
        }
        let _ = Command::new("osascript").args(["-e", "tell application \"System Events\" to set frontmost of (first process whose name is \"deskvm\") to true"]).status();
        return;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    add_menu(&app, mtm);
    let manager = Manager::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*manager)));
    MANAGER.with(|m| {
        let _ = m.set(manager.clone());
    });
    manager.build_window();
    serve_control_socket();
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
        manager.start_vm(&n);
    }
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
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
    let cmd = args.first().map(String::as_str).unwrap_or("gui");
    match cmd {
        "gui" => run_gui(args.windows(2).find(|w| w[0] == "--start").map(|w| w[1].clone())),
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
            let desktop = args
                .windows(2)
                .find(|w| w[0] == "--desktop")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| "kde".into());
            let r = create_vm(&name, cpus, mem, disk, &desktop);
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
        "stop" | "kill" | "status" => {
            let name = need_name(&args);
            match send(&format!("{cmd} {name}")) {
                Some(out) => print!("{out}"),
                None => println!("stopped"),
            }
        }
        "quit" => print!("{}", send("quit").unwrap_or_else(|| "not running\n".into())),
        "snap" => print!("{}", send("snap").unwrap_or_else(|| "not running\n".into())),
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
            let (host, port) = if cfg.ssh_port > 0 {
                ("127.0.0.1".to_string(), cfg.ssh_port.to_string())
            } else {
                (ip, "22".to_string())
            };
            use std::os::unix::process::CommandExt;
            let err = Command::new("ssh")
                .arg("-i")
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
                "usage: deskvm [gui] | list | create NAME [--cpus N --memory GB --disk GB --desktop kde|gnome] | start|stop|kill|status|ip NAME | ssh NAME [cmd…] | quit"
            );
            exit(2)
        }
    }
}
