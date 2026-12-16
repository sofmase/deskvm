//! The first boot: cloud-init installs the desktop, which takes 10-20 minutes. Its progress is
//! read from the guest by the monitor's regular stats poll (one more block in the same script,
//! no extra SSH connection), said in the VM window's status bar, the library window and
//! `deskvm status`, and shown over the console in the VM window until the desktop is ready.

use super::*;
use objc2_app_kit::NSAppearanceCustomization;
use std::time::{Duration, Instant};

/// Appended to the monitor's stats script. Prints `install…=` lines only while the first install
/// runs, between its end and the reboot (`restarting`), after it failed (`failed`, until a
/// retry), and during a retry; nothing on any later boot. The per-instance semaphore of
/// cloud-init's last module (power_state, our reboot) tells a finished first boot apart: written
/// during this boot means "restarting", earlier means "done".
pub(crate) const GUEST_SCRIPT: &str = r#"
d_=/var/lib/deskvm
ps_=$(ls -d /var/lib/cloud/instances/*/sem/config_power_state_change 2>/dev/null | head -n1)
progress_() {
  f_=/var/log/deskvm-install.log; l_=desktop
  sudo -n test -s $f_ || { f_=/var/log/cloud-init-output.log; l_=base; }
  echo "install_log=$l_"
  sudo -n cat $f_ 2>/dev/null | awk 'BEGIN { RS = "[\r\n]+" }
    /^Reading package lists/ { t = 0; g = 0; u = 0; s = 0 }
    / newly installed,/ { t = $1 + $3 }
    /^Get:[0-9]/ { g++ }
    /^Unpacking / { u++ }
    /^Setting up / { s++ }
    /^\[ *[0-9]+\/[0-9]+\]/ { x = $0; sub(/^\[ */, "", x); split(x, a, /[\/\]]/); n = a[1] + 0; m = a[2] + 0
      v = (x ~ /Install|Upgrad|scriptlet|Verif|Remov|Prepar/) ? "installing" : "downloading" }
    /[A-Za-z]/ { last = $0 }
    END { print "install_apt=" t + 0 " " g + 0 " " u + 0 " " s + 0
      if (m) print "install_dnf=" n " " m " " v
      gsub(/[^ -~]/, "", last); gsub(/  +/, " ", last); print "install_last=" substr(last, 1, 160) }'
}
if systemctl -q is-active deskvm-install-retry.service 2>/dev/null; then
  if [ -e $d_/desktop-installed ]; then echo "install=restarting"; else
    echo "install=running"; echo "install_stage=modules-final"
    echo "install_secs=$(( $(date +%s) - $(stat -c %Y /run/deskvm-install-retry 2>/dev/null || date +%s) ))"
    progress_
  fi
elif [ -e $d_/desktop-installed ] && [ "$(stat -c %Y $d_/desktop-installed)" -ge "$(awk '/^btime/ {print $2}' /proc/stat)" ]; then
  # Installed during this boot: the reboot into the desktop is still ahead (Fedora reports no
  # install here between the end of the install and cloud-init's power_state).
  echo "install=restarting"
elif [ -e $d_/desktop-install-failed ]; then
  echo "install=failed"
  echo "install_last=$(grep -v '^deskvm:' $d_/desktop-install-failed | grep '[A-Za-z]' | tail -n1 | tr -cd ' -~' | cut -c1-160)"
elif [ -n "$ps_" ]; then
  if [ -e /var/log/deskvm-install.log ] && [ ! -e $d_/desktop-installed ] && [ ! -e /usr/bin/sddm ] && [ ! -e /usr/sbin/gdm3 ]; then
    # A VM from before the markers whose install failed.
    echo "install=failed"
    echo "install_last=$(sudo -n tail -n 40 /var/log/deskvm-install.log 2>/dev/null | grep '^E:' | tail -n1 | tr -cd ' -~' | cut -c1-160)"
  elif [ "$(stat -c %Y "$ps_")" -ge "$(awk '/^btime/ {print $2}' /proc/stat)" ]; then
    echo "install=restarting"
  fi
elif [ -e /run/cloud-init/status.json ] && [ ! -e /run/cloud-init/result.json ]; then
  echo "install=running"
  echo "install_secs=$(cut -d. -f1 /proc/uptime)"
  echo "install_stage=$(grep -o '"stage": *"[^"]*"' /run/cloud-init/status.json | head -n1 | cut -d'"' -f4)"
  progress_
fi
# The desktop session is up (Plasma): "Desktop ready" waits for it after the reboot. Exit 0
# either way: a failing last command fails the whole ssh call, and the monitor then took the
# guest for silent (no progress during the whole first install).
if pgrep -x plasmashell >/dev/null; then echo "desktop=1"; fi
exit 0
"#;

/// The desktop packages for a distro and desktop.
pub(crate) fn desktop_packages(distro: &str, desktop: &str) -> &'static str {
    if distro == "fedora" {
        "plasma-desktop plasma-workspace-wayland kwin-wayland sddm sddm-wayland-plasma kscreen \
         konsole dolphin firefox plasma-nm breeze-icon-theme pipewire pipewire-alsa pipewire-pulseaudio wireplumber \
         dejavu-sans-fonts dejavu-serif-fonts"
    } else {
        let _ = desktop;
        // Plasma 5.27 on Wayland: plasma-workspace-wayland brings the session (plasmawayland)
        // and kwin-wayland; kscreen brings kscreen-doctor (deskvm-display).
        "kde-plasma-desktop plasma-workspace-wayland kscreen plasma-nm network-manager konsole dolphin firefox sddm \
         linux-image-generic pipewire pipewire-pulse wireplumber"
    }
}

/// `/usr/local/sbin/deskvm-install-desktop`: installs the desktop with retries, then switches
/// the VM over to it (NetworkManager, graphical boot). Only after the install worked: a VM
/// whose install failed keeps its network, so deskvm can retry over SSH. Leaves
/// `/var/lib/deskvm/desktop-installed`, or `desktop-install-failed` with the log's tail.
/// Run by cloud-init on the first boot, and by Retry in deskvm.
pub(crate) fn install_script(distro: &str, desktop: &str) -> String {
    let body = if distro == "fedora" {
        r#"# Cloud images can lack the extra sound driver. If the running kernel is no
# longer in the repositories, install the current matched kernel and modules for reboot.
kernel_package=
if ! modinfo virtio_snd >/dev/null 2>&1 &&
   ! dnf -y --setopt=retries=3 install "kernel-modules-$(uname -r)" >> "$log" 2>&1; then
  kernel_package=kernel
fi
for try in 1 2 3 4 5 6 7 8; do
  echo "deskvm: $(date +%T) installing the desktop (try $try)" > /dev/hvc0
  if dnf -y --setopt=install_weak_deps=False --setopt=retries=10 install @PACKAGES@ $kernel_package >> $log 2>&1; then
    ok=1; break
  fi
  tail -n 5 $log > /dev/hvc0
  sleep 30
done
"#
    } else {
        r#"export DEBIAN_FRONTEND=noninteractive
for try in 1 2 3 4 5 6 7 8; do
  echo "deskvm: $(date +%T) installing the desktop (try $try)" > /dev/hvc0
  if apt-get -o Acquire::Retries=10 -o DPkg::Lock::Timeout=300 -o Dpkg::Options::=--force-confold install -y @PACKAGES@ >> $log 2>&1; then
    ok=1; break
  fi
  tail -n 5 $log > /dev/hvc0
  dpkg --configure -a >> $log 2>&1
  apt-get -o Acquire::Retries=10 update >> $log 2>&1
  sleep 30
done
"#
    };
    let switch = if distro == "fedora" {
        r#"echo 'network: {config: disabled}' > /etc/cloud/cloud.cfg.d/99-deskvm-network.cfg
systemctl enable sddm.service
systemctl set-default graphical.target
"#
    } else {
        r#"# eth0 stays on systemd-networkd during setup (installing NetworkManager would take it
# over mid-install); from the next boot NetworkManager owns it, and cloud-init leaves it alone.
cat > /etc/netplan/60-deskvm-networkmanager.yaml <<'NETPLAN'
network:
  version: 2
  ethernets:
    eth0:
      renderer: NetworkManager
NETPLAN
chmod 600 /etc/netplan/60-deskvm-networkmanager.yaml
echo 'network: {config: disabled}' > /etc/cloud/cloud.cfg.d/99-deskvm-network.cfg
systemctl set-default graphical.target
systemctl disable systemd-networkd-wait-online.service || true
"#
    };
    format!(
        "#!/bin/bash\n\
         # deskvm: install the desktop, and switch the VM over to it only if that worked.\n\
         log=/var/log/deskvm-install.log\n\
         mkdir -p /var/lib/deskvm\n\
         rm -f /var/lib/deskvm/desktop-install-failed\n\
         ok=0\n\
         {body}\
         if [ $ok = 0 ]; then\n  \
           {{ echo \"deskvm: $(date +%T) desktop install failed\"; tail -n 20 $log; }} | tee /var/lib/deskvm/desktop-install-failed > /dev/hvc0\n  \
           exit 1\n\
         fi\n\
         echo \"deskvm: $(date +%T) desktop installed\" > /dev/hvc0\n\
         {switch}\
         touch /var/lib/deskvm/desktop-installed\n",
        body = body.replace("@PACKAGES@", desktop_packages(distro, desktop)),
    )
}

/// Retry a failed desktop install: put the current install script in the guest and run it in
/// the background (a transient systemd unit, so it survives the SSH session); it reboots into
/// the desktop when it worked.
pub(crate) fn retry(cfg: &Config) -> Result<(), String> {
    let script = format!(
        "set -e\nsudo mkdir -p /usr/local/sbin /var/lib/deskvm\n\
         sudo tee /usr/local/sbin/deskvm-install-desktop >/dev/null <<'DESKVM_EOF'\n{s}DESKVM_EOF\n\
         sudo chmod 755 /usr/local/sbin/deskvm-install-desktop\n\
         sudo touch /run/deskvm-install-retry\n\
         sudo systemd-run --quiet --collect --unit=deskvm-install-retry /bin/sh -c '/usr/local/sbin/deskvm-install-desktop && systemctl reboot'\n",
        s = install_script(&cfg.distro, &cfg.desktop),
    );
    crate::ops::ssh_run(cfg, &script, Duration::from_secs(30))?;
    crate::vm_log(cfg, "first boot: retrying the desktop install");
    let mut all = TRACK.lock().unwrap();
    let t = all.entry(cfg.name.clone()).or_default();
    t.seen = true;
    t.dismissed = false;
    t.ready_at = None;
    t.console = None;
    t.report = Some(Report { phase: "running".into(), stage: "modules-final".into(), log: "desktop".into(), ..Default::default() });
    t.at = Some(Instant::now());
    Ok(())
}

/// What to tell someone whose retry could not reach the guest.
pub(crate) const NO_NETWORK_HINT: &str = "If the VM has no network after a failed install (VMs created before this deskvm version switched to NetworkManager anyway), log in on its console (password: linux) and run:\nsudo rm /etc/netplan/60-deskvm-networkmanager.yaml /etc/cloud/cloud.cfg.d/99-deskvm-network.cfg && sudo netplan apply\nthen Retry again.";

/// What the guest said about its first install in one poll.
#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Report {
    /// running, restarting or failed
    pub(crate) phase: String,
    /// Guest uptime: the first install starts at the first boot.
    pub(crate) secs: u64,
    /// cloud-init stage: init-local, init, modules-config, modules-final
    pub(crate) stage: String,
    /// Which log the counts come from: `base` (cloud-init's own packages) or `desktop`.
    pub(crate) log: String,
    /// apt: packages to install, downloaded, unpacked, set up (current apt run)
    pub(crate) apt: [u64; 4],
    /// dnf: the last `[n/m]` and whether it was downloading or installing
    pub(crate) dnf: Option<(u64, u64, String)>,
    /// Last line of output, for people who want the detail.
    pub(crate) last: String,
}

/// Fill a report from one `install…=` line of the stats script; false for other keys.
pub(crate) fn parse_line(r: &mut Option<Report>, key: &str, v: &str) -> bool {
    if !key.starts_with("install") {
        return false;
    }
    let r = r.get_or_insert_with(Report::default);
    let nums = |v: &str| v.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    match key {
        "install" => r.phase = v.trim().to_string(),
        "install_secs" => r.secs = v.trim().parse().unwrap_or(0),
        "install_stage" => r.stage = v.trim().to_string(),
        "install_log" => r.log = v.trim().to_string(),
        "install_apt" => {
            let n = nums(v);
            for (i, x) in n.iter().take(4).enumerate() {
                r.apt[i] = *x;
            }
        }
        "install_dnf" => {
            let mut it = v.split_whitespace();
            let n = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let m = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let verb = it.next().unwrap_or("installing").to_string();
            if m > 0 {
                r.dnf = Some((n, m, verb));
            }
        }
        "install_last" => r.last = v.trim().to_string(),
        _ => {}
    }
    true
}

impl Report {
    /// The step now, e.g. "setting up packages", and how far the whole install is (0..1).
    pub(crate) fn step(&self) -> (String, Option<f64>) {
        match self.phase.as_str() {
            "restarting" => return ("restarting into the desktop".into(), Some(1.0)),
            "failed" => return ("the install failed".into(), None),
            _ => {}
        }
        if !self.stage.is_empty() && self.stage != "modules-final" {
            return ("preparing the system".into(), Some(0.0));
        }
        let [t, g, u, s] = self.apt;
        let base = self.log != "desktop";
        // The base packages (kernel, agents) come first; call them 0-10% of the whole.
        let scale = |f: f64| if base { f * 0.1 } else { 0.1 + f * 0.9 };
        if let Some((n, m, verb)) = &self.dnf {
            let f = *n as f64 / (*m).max(1) as f64;
            // dnf downloads everything, then installs: half each.
            let whole = if verb == "downloading" { f * 0.5 } else { 0.5 + f * 0.5 };
            let what = if base { "updating the system" } else { "installing packages" };
            return (format!("{what}, {verb} {n} of {m}"), Some(scale(whole)));
        }
        if t == 0 {
            return (if base { "updating package lists".into() } else { "preparing packages".into() }, Some(scale(0.0)));
        }
        let f = (g.min(t) + u.min(t) + s.min(t)) as f64 / (3 * t) as f64;
        // dpkg sets a few packages up while it still unpacks the rest: "setting up" once most
        // are unpacked.
        let what = if s > 0 && u * 10 >= t * 9 {
            "setting up"
        } else if u > 0 || s > 0 {
            "unpacking"
        } else {
            "downloading"
        };
        let done = match what {
            "setting up" => s,
            "unpacking" => u,
            _ => g,
        }
        .min(t);
        let label = if base { format!("base system, {what} {done} of {t}") } else { format!("{what} packages, {done} of {t}") };
        (label, Some(scale(f)))
    }
}

/// What deskvm knows about one VM's first install (this deskvm run).
#[derive(Default)]
struct Track {
    report: Option<Report>,
    /// When `report` arrived (the elapsed time keeps counting between polls).
    at: Option<Instant>,
    /// The guest reported an install this run.
    seen: bool,
    /// The install finished (the guest answered again with nothing to report).
    ready_at: Option<Instant>,
    /// The user clicked the overlay away.
    dismissed: bool,
    /// Not answering SSH yet: what the console says (checked once per run).
    console: Option<Console>,
    /// First time the monitor polled this VM (elapsed time before the guest answers).
    first_poll: Option<Instant>,
    /// After the install: the guest answers, but its desktop session is not up yet.
    waiting_desktop: Option<Instant>,
}

static TRACK: Mutex<BTreeMap<String, Track>> = Mutex::new(BTreeMap::new());

/// How long "Desktop ready" stays in the status bar.
const READY_FOR: Duration = Duration::from_secs(120);

/// What the console log says about a VM that does not answer SSH yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Console {
    /// An install never finished: this is (probably) the very first start.
    Fresh,
    /// The install gave up (the guest may have no network; see NO_NETWORK_HINT).
    Failed,
    Normal,
}

/// How long "Desktop ready" waits for a desktop session after the reboot before saying it anyway.
const DESKTOP_WAIT: Duration = Duration::from_secs(300);

/// The monitor's result for one poll of VM `name`: `Ok((report, desktop session up))` when the
/// guest answered. `console` is asked once, while the guest does not answer yet. Returns lines
/// for the VM's log.
/// Between the first install and the desktop being ready (the install seen, ready not yet):
/// installers that SSH in would be cut by the install's sshd restart or the reboot.
pub(crate) fn settling(name: &str) -> bool {
    TRACK.lock().unwrap().get(name).is_some_and(|t| t.seen && t.ready_at.is_none())
}

pub(crate) fn observe(name: &str, answer: Result<(Option<Report>, bool), ()>, console: impl FnOnce() -> Console) -> Vec<&'static str> {
    let mut log = Vec::new();
    let mut all = TRACK.lock().unwrap();
    let t = all.entry(name.to_string()).or_default();
    t.first_poll.get_or_insert_with(Instant::now);
    match answer {
        Ok((Some(r), _)) => {
            if !t.seen {
                log.push("first boot: installing the desktop");
            }
            let was = t.report.as_ref().map(|o| o.phase.clone()).unwrap_or_default();
            if r.phase == "restarting" && was != "restarting" {
                log.push("first boot: desktop installed, restarting");
            }
            if r.phase == "failed" && was != "failed" {
                log.push("first boot: the desktop install failed");
            }
            t.seen = true;
            t.ready_at = None;
            t.report = Some(r);
            t.at = Some(Instant::now());
            t.console = Some(Console::Normal);
            t.waiting_desktop = None;
        }
        Ok((None, desktop)) => {
            if t.seen && t.ready_at.is_none() {
                let since = *t.waiting_desktop.get_or_insert_with(Instant::now);
                if desktop || since.elapsed() > DESKTOP_WAIT {
                    log.push(if desktop { "first boot: desktop ready" } else { "first boot: done, but no desktop session yet" });
                    t.ready_at = Some(Instant::now());
                }
            }
            t.report = None;
            t.console = Some(Console::Normal);
        }
        Err(()) => {
            if t.console.is_none() {
                t.console = Some(console());
            }
        }
    }
    log
}

/// For a VM that does not answer yet: one that never finished its first boot still has its
/// cloud-init seed and its console never said the desktop was installed (clones have no seed;
/// older VMs said it). A console that says the install gave up means it failed.
pub(crate) fn read_console(cfg: &Config) -> Console {
    if !cfg.dir.join("seed.iso").exists() {
        return Console::Normal;
    }
    let Ok(b) = std::fs::read(cfg.dir.join("console.log")) else { return Console::Fresh };
    let has = |s: &[u8]| b.windows(s.len()).any(|w| w == s);
    if has(b"desktop installed") {
        Console::Normal
    } else if has(b"desktop install failed") || has(b"installing the desktop (try 8)") {
        Console::Failed
    } else {
        Console::Fresh
    }
}

fn elapsed_min(t: &Track) -> u64 {
    let secs = match (&t.report, t.at) {
        (Some(r), Some(at)) => r.secs + at.elapsed().as_secs(),
        _ => t.first_poll.map(|f| f.elapsed().as_secs()).unwrap_or(0),
    };
    (secs / 60).max(1)
}

/// The install's state for the UI, or None when there is nothing to say.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State {
    /// Started, the guest does not answer yet.
    Starting { min: u64 },
    Installing { min: u64, step: String, progress: Option<f64>, last: String },
    Restarting,
    /// The install gave up; `last` is its last error line, if the guest answered.
    Failed { last: String },
    Ready,
}

pub(crate) fn state(name: &str) -> Option<State> {
    let all = TRACK.lock().unwrap();
    let t = all.get(name)?;
    if let Some(at) = t.ready_at {
        return (at.elapsed() < READY_FOR).then_some(State::Ready);
    }
    match &t.report {
        Some(r) if r.phase == "restarting" => Some(State::Restarting),
        Some(r) if r.phase == "failed" => Some(State::Failed { last: r.last.clone() }),
        Some(r) => {
            let (step, progress) = r.step();
            Some(State::Installing { min: elapsed_min(t), step, progress, last: r.last.clone() })
        }
        // Answered before (now rebooting, or a slow poll): keep the last word.
        None if t.seen => Some(State::Restarting),
        None if t.console == Some(Console::Fresh) => Some(State::Starting { min: elapsed_min(t) }),
        None if t.console == Some(Console::Failed) => Some(State::Failed { last: String::new() }),
        None => None,
    }
}

/// One line for the VM window's status bar, the header and `deskvm status`.
pub(crate) fn status_line(name: &str) -> Option<String> {
    Some(match state(name)? {
        State::Starting { .. } => "Installing the desktop… starting the first boot".into(),
        State::Installing { min, step, progress, .. } => match progress {
            Some(p) if p > 0.0 => format!("Installing the desktop… {min} min (step: {step}, {:.0}%)", p * 100.0),
            _ => format!("Installing the desktop… {min} min (step: {step})"),
        },
        State::Restarting => "Desktop installed, restarting…".into(),
        State::Failed { .. } => "Desktop install failed — see Logs".into(),
        State::Ready => "Desktop ready".into(),
    })
}

/// A short form for the library's sidebar.
pub(crate) fn short_line(name: &str) -> Option<String> {
    Some(match state(name)? {
        State::Starting { .. } => "Installing the desktop".into(),
        State::Installing { min, progress, .. } => match progress {
            Some(p) if p > 0.0 => format!("Installing · {:.0}% · {min} min", p * 100.0),
            _ => format!("Installing · {min} min"),
        },
        State::Restarting => "Restarting into the desktop".into(),
        State::Failed { .. } => "Desktop install failed".into(),
        State::Ready => "Desktop ready".into(),
    })
}

/// Whether the overlay should cover the VM's display.
fn wants_overlay(name: &str) -> bool {
    let dismissed = TRACK.lock().unwrap().get(name).map(|t| t.dismissed).unwrap_or(true);
    !dismissed && matches!(state(name), Some(State::Starting { .. } | State::Installing { .. } | State::Restarting | State::Failed { .. }))
}

fn dismiss(name: &str) {
    if let Some(t) = TRACK.lock().unwrap().get_mut(name) {
        t.dismissed = true;
    }
}

// ------------------------------------------------------------------ the VM window

pub(crate) struct OverlayIvars {
    name: String,
    os: String,
    title: OnceCell<Retained<NSTextField>>,
    sub: OnceCell<Retained<NSTextField>>,
    spinner: OnceCell<Retained<NSProgressIndicator>>,
    detail: OnceCell<Retained<NSTextField>>,
    last: OnceCell<Retained<NSTextField>>,
    bar: OnceCell<Retained<NSProgressIndicator>>,
}

define_class!(
    /// Covers the VM's console while the first install runs; a click hides it.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMFirstBootOverlay"]
    #[ivars = OverlayIvars]
    pub(crate) struct Overlay;

    impl Overlay {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            // `point` is in the superview's coordinates; take every click inside, so the
            // labels do not swallow it.
            let f = self.frame();
            let inside = point.x >= f.origin.x
                && point.y >= f.origin.y
                && point.x < f.origin.x + f.size.width
                && point.y < f.origin.y + f.size.height;
            if inside && !self.isHidden() {
                self as *const Self as *mut NSView
            } else {
                std::ptr::null_mut()
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _e: &NSEvent) {
            dismiss(&self.ivars().name);
            self.removeFromSuperview();
        }
    }
);

impl Overlay {
    fn new(name: &str, distro: &str, frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(OverlayIvars {
            name: name.to_string(),
            os: if distro == "fedora" { "Fedora".into() } else { "Ubuntu".into() },
            title: OnceCell::new(),
            sub: OnceCell::new(),
            spinner: OnceCell::new(),
            detail: OnceCell::new(),
            last: OnceCell::new(),
            bar: OnceCell::new(),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        this.setWantsLayer(true);
        let full = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
        let bg = NSBox::initWithFrame(NSBox::alloc(mtm), full);
        bg.setBoxType(NSBoxType::Custom);
        bg.setBorderWidth(0.0);
        bg.setFillColor(&NSColor::colorWithCalibratedRed_green_blue_alpha(0.07, 0.08, 0.10, 0.88));
        bg.setTitlePosition(NSTitlePosition::NoTitle);
        bg.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        this.addSubview(&bg);

        // A fixed-size group that stays centered (flexible margins on every side).
        let (gw, gh) = (620.0, 230.0);
        let group = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(((frame.size.width - gw) / 2.0).max(0.0), ((frame.size.height - gh) / 2.0).max(0.0)), NSSize::new(gw, gh)),
        );
        group.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | NSAutoresizingMaskOptions::ViewMinYMargin
                | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        this.addSubview(&group);
        let white = NSColor::colorWithCalibratedWhite_alpha(1.0, 0.95);
        let grey = NSColor::colorWithCalibratedWhite_alpha(1.0, 0.62);
        let text = |s: &str, size: f64, bold: bool, color: &NSColor, y: f64, h: f64| {
            let l = label(s, size, bold, false, mtm);
            l.setTextColor(Some(color));
            l.setAlignment(objc2_app_kit::NSTextAlignment::Center);
            l.setFrame(NSRect::new(NSPoint::new(0.0, y), NSSize::new(gw, h)));
            if let Some(cell) = l.cell() {
                cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            }
            group.addSubview(&l);
            l
        };
        let spinner = NSProgressIndicator::initWithFrame(
            NSProgressIndicator::alloc(mtm),
            NSRect::new(NSPoint::new((gw - 32.0) / 2.0, gh - 36.0), NSSize::new(32.0, 32.0)),
        );
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setAppearance(objc2_app_kit::NSAppearance::appearanceNamed(unsafe { objc2_app_kit::NSAppearanceNameDarkAqua }).as_deref());
        unsafe { spinner.startAnimation(None) };
        group.addSubview(&spinner);
        let title = text("", 22.0, true, &white, gh - 76.0, 30.0);
        let sub = text(
            "This takes about 15 minutes. The VM restarts by itself when the desktop is ready.",
            13.0,
            false,
            &grey,
            gh - 102.0,
            18.0,
        );
        let bar = NSProgressIndicator::initWithFrame(
            NSProgressIndicator::alloc(mtm),
            NSRect::new(NSPoint::new(110.0, gh - 128.0), NSSize::new(gw - 220.0, 12.0)),
        );
        bar.setStyle(NSProgressIndicatorStyle::Bar);
        bar.setIndeterminate(false);
        bar.setMinValue(0.0);
        bar.setMaxValue(1.0);
        bar.setAppearance(objc2_app_kit::NSAppearance::appearanceNamed(unsafe { objc2_app_kit::NSAppearanceNameDarkAqua }).as_deref());
        group.addSubview(&bar);
        let detail = text("", 13.0, false, &white, gh - 160.0, 18.0);
        let last = text("", 11.0, false, &grey, gh - 182.0, 16.0);
        last.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(11.0, unsafe { objc2_app_kit::NSFontWeightRegular })));
        text("Click anywhere to hide this and watch the console.", 11.0, false, &grey, 4.0, 16.0);
        let _ = this.ivars().title.set(title);
        let _ = this.ivars().sub.set(sub);
        let _ = this.ivars().spinner.set(spinner);
        let _ = this.ivars().detail.set(detail);
        let _ = this.ivars().last.set(last);
        let _ = this.ivars().bar.set(bar);
        this
    }

    fn update(&self, st: &State) {
        let iv = self.ivars();
        let failed = matches!(st, State::Failed { .. });
        let (title, sub) = if failed {
            (
                "The desktop install failed".to_string(),
                "Retry it in deskvm's library window: Overview, First setup, Retry. Details are in the Logs tab.",
            )
        } else {
            (
                format!("Setting up {} for the first time", iv.os),
                "This takes about 15 minutes. The VM restarts by itself when the desktop is ready.",
            )
        };
        if let Some(l) = iv.title.get() {
            l.setStringValue(&ns(&title));
        }
        if let Some(l) = iv.sub.get() {
            l.setStringValue(&ns(sub));
        }
        if let Some(sp) = iv.spinner.get() {
            sp.setHidden(failed);
        }
        let (detail, last, progress) = match st {
            State::Starting { min } => (format!("{min} min · starting the first boot"), String::new(), Some(0.0)),
            State::Installing { min, step, progress, last } => {
                let pct = progress.filter(|p| *p > 0.0).map(|p| format!(" · {:.0}%", p * 100.0)).unwrap_or_default();
                (format!("{min} min · {step}{pct}"), last.clone(), *progress)
            }
            State::Restarting => ("The desktop is installed. Restarting…".into(), String::new(), Some(1.0)),
            State::Failed { last } => (String::new(), last.clone(), None),
            _ => (String::new(), String::new(), None),
        };
        if let Some(l) = self.ivars().detail.get() {
            l.setStringValue(&ns(&detail));
        }
        if let Some(l) = self.ivars().last.get() {
            l.setStringValue(&ns(&last));
        }
        if let Some(b) = self.ivars().bar.get() {
            match progress {
                Some(p) => {
                    b.setHidden(false);
                    b.setDoubleValue(p.clamp(0.0, 1.0));
                }
                None => b.setHidden(true),
            }
        }
    }
}

thread_local! {
    static OVERLAYS: RefCell<HashMap<String, Retained<Overlay>>> = RefCell::new(HashMap::new());
}

impl VmWindow {
    /// Called every tick: the install line in the status bar (status text already chosen by
    /// `tick`), status label width, and the overlay over the display.
    pub(crate) fn first_boot_ui(&self, text: &str) {
        let iv = self.ivars();
        let running = self.raw_state() == VZVirtualMachineState::Running;
        if let (Some(bar), Some(dot), Some(status)) = (iv.bar.get(), iv.dot.get(), iv.status.get()) {
            // Widen the status label to the left for a long install line, up to the buttons.
            let left = iv.buttons.get().and_then(|b| b.last()).map(|b| b.frame().origin.x + b.frame().size.width).unwrap_or(0.0) + 24.0;
            let right = bar.frame().size.width - 10.0;
            let want = status.fittingSize().width.ceil() + 4.0;
            let w = want.max(208.0).min((right - left - 18.0).max(120.0));
            let f = status.frame();
            if (f.size.width - w).abs() > 0.5 {
                status.setFrame(NSRect::new(NSPoint::new(right - w, f.origin.y), NSSize::new(w, f.size.height)));
                let d = dot.frame();
                dot.setFrame(NSRect::new(NSPoint::new(right - w - 18.0, d.origin.y), d.size));
            }
            if let Some(cell) = status.cell() {
                cell.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            }
            status.setToolTip(Some(&ns(text)));
        }
        let Some(view) = iv.view.get() else { return };
        let name = &iv.cfg.name;
        let want = running && wants_overlay(name);
        OVERLAYS.with(|o| {
            let mut o = o.borrow_mut();
            // A reopened VM has a new window: drop an overlay that belongs to the old one.
            let parent = unsafe { view.superview() };
            let stale = o.get(name).is_some_and(|ov| unsafe { ov.superview() }.as_deref() != parent.as_deref());
            if stale || !want {
                if let Some(ov) = o.remove(name) {
                    ov.removeFromSuperview();
                }
            }
            if !want {
                return;
            }
            let Some(parent) = parent else { return };
            let ov = o.entry(name.clone()).or_insert_with(|| {
                let ov = Overlay::new(name, &iv.cfg.distro, view.frame(), self.mtm());
                parent.addSubview_positioned_relativeTo(&ov, objc2_app_kit::NSWindowOrderingMode::Above, Some(view));
                ov
            });
            if ov.frame() != view.frame() {
                ov.setFrame(view.frame());
            }
            if let Some(st) = state(name) {
                ov.update(&st);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<Report> {
        let mut r = None;
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                parse_line(&mut r, k, v);
            }
        }
        r
    }

    #[test]
    fn apt_progress() {
        let r = parse("install=running\ninstall_secs=400\ninstall_stage=modules-final\ninstall_log=desktop\ninstall_apt=1000 1000 600 0\ninstall_last=Unpacking libfoo (1.2) ...\n").unwrap();
        let (step, p) = r.step();
        assert_eq!(step, "unpacking packages, 600 of 1000");
        let p = p.unwrap();
        assert!((p - (0.1 + 0.9 * 1600.0 / 3000.0)).abs() < 1e-9, "{p}");
        assert_eq!(r.last, "Unpacking libfoo (1.2) ...");
        // dpkg sets a few up early; still unpacking.
        let r = parse("install=running\ninstall_stage=modules-final\ninstall_log=desktop\ninstall_apt=880 880 9 3\n").unwrap();
        assert_eq!(r.step().0, "unpacking packages, 9 of 880");
        let r = parse("install=running\ninstall_stage=modules-final\ninstall_log=desktop\ninstall_apt=880 880 880 500\n").unwrap();
        assert_eq!(r.step().0, "setting up packages, 500 of 880");
    }

    #[test]
    fn early_stages_and_base() {
        let r = parse("install=running\ninstall_stage=init\ninstall_apt=0 0 0 0\n").unwrap();
        assert_eq!(r.step().0, "preparing the system");
        let r = parse("install=running\ninstall_stage=modules-final\ninstall_log=base\ninstall_apt=0 0 0 0\n").unwrap();
        assert_eq!(r.step().0, "updating package lists");
        let r = parse("install=running\ninstall_stage=modules-final\ninstall_log=base\ninstall_apt=20 20 20 10\n").unwrap();
        let (s, p) = r.step();
        assert_eq!(s, "base system, setting up 10 of 20");
        assert!(p.unwrap() < 0.1);
    }

    #[test]
    fn dnf_progress() {
        let r = parse("install=running\ninstall_stage=modules-final\ninstall_log=desktop\ninstall_apt=0 0 0 0\ninstall_dnf=300 1200 installing\n").unwrap();
        let (s, p) = r.step();
        assert_eq!(s, "installing packages, installing 300 of 1200");
        assert!((p.unwrap() - (0.1 + 0.9 * 0.625)).abs() < 1e-9);
    }

    #[test]
    fn restarting_and_silence() {
        assert_eq!(parse("install=restarting\n").unwrap().step().0, "restarting into the desktop");
        assert!(parse("os=Ubuntu\nkernel=6.8\n").is_none());
    }

    #[test]
    fn ready_after_install() {
        let n = "fb-test";
        observe(n, Ok((parse("install=running\ninstall_secs=125\ninstall_stage=modules-final\ninstall_log=desktop\ninstall_apt=10 5 0 0\n"), false)), || Console::Normal);
        assert_eq!(status_line(n).unwrap(), "Installing the desktop… 2 min (step: downloading packages, 5 of 10, 25%)");
        assert!(wants_overlay(n));
        observe(n, Ok((parse("install=restarting\n"), false)), || Console::Normal);
        assert_eq!(status_line(n).unwrap(), "Desktop installed, restarting…");
        observe(n, Err(()), || Console::Normal);
        assert_eq!(status_line(n).unwrap(), "Desktop installed, restarting…");
        // The guest is back, its desktop not yet: still restarting.
        assert!(observe(n, Ok((None, false)), || Console::Normal).is_empty());
        assert_eq!(status_line(n).unwrap(), "Desktop installed, restarting…");
        assert_eq!(observe(n, Ok((None, true)), || Console::Normal), vec!["first boot: desktop ready"]);
        assert_eq!(status_line(n).unwrap(), "Desktop ready");
        assert!(!wants_overlay(n));
    }

    #[test]
    fn fresh_vm_before_ssh() {
        observe("fb-fresh", Err(()), || Console::Fresh);
        assert_eq!(short_line("fb-fresh").unwrap(), "Installing the desktop");
        observe("fb-old", Err(()), || Console::Normal);
        assert!(status_line("fb-old").is_none());
        observe("fb-old", Ok((None, true)), || Console::Fresh);
        assert!(status_line("fb-old").is_none());
        observe("fb-broken", Err(()), || Console::Failed);
        assert_eq!(status_line("fb-broken").unwrap(), "Desktop install failed — see Logs");
    }

    #[test]
    fn failed_install_from_guest() {
        let n = "fb-failed";
        let log = observe(n, Ok((parse("install=failed\ninstall_last=E: Unable to fetch some archives\n"), false)), || Console::Normal);
        assert!(log.contains(&"first boot: the desktop install failed"));
        assert_eq!(state(n), Some(State::Failed { last: "E: Unable to fetch some archives".into() }));
        assert!(wants_overlay(n));
    }

    #[test]
    fn install_script_switches_only_on_success() {
        for distro in ["ubuntu", "fedora"] {
            let s = install_script(distro, "kde");
            let fail = s.find("exit 1").unwrap();
            let ok = s.find("touch /var/lib/deskvm/desktop-installed").unwrap();
            let target = s.find("set-default graphical.target").unwrap();
            assert!(fail < target && target < ok, "{distro}");
            assert!(s.contains("sddm"), "{distro}");
            if distro == "ubuntu" {
                assert!(s[..fail].contains("linux-image-generic pipewire pipewire-pulse wireplumber"));
                assert!(fail < s.find("renderer: NetworkManager").unwrap());
            } else {
                assert!(s[..fail].contains("kernel_package=kernel"));
                assert!(s[..fail].contains("kernel-modules-$(uname -r)"));
            }
        }
    }
}

/// `DESKVM_DUMP_CLOUD_INIT=DIR cargo test dump_cloud_init`: write the user-data deskvm generates
/// (Ubuntu, Fedora, Debian) to DIR, to check it with a YAML parser.
#[cfg(test)]
mod dump {
    use super::*;

    #[test]
    fn dump_cloud_init() {
        let dir = std::env::var("DESKVM_DUMP_CLOUD_INIT").ok();
        for (distro, desktop) in [("ubuntu", "kde"), ("fedora", "kde"), ("debian", "kde")] {
            let cfg = Config {
                name: "t1".into(),
                dir: PathBuf::from("/tmp/t1"),
                cpus: 4,
                memory_gib: 4,
                disk_gib: 20,
                mac: "52:55:55:00:00:01".into(),
                ip: "192.168.127.2".into(),
                network: "user".into(),
                ssh_port: 2240,
                width: 1920,
                height: 1200,
                ssh_user: "tester".into(),
                desktop: desktop.into(),
                distro: distro.into(),
                autoforward: true,
                shares: vec![],
                pending_hostname: String::new(),
                fullscreen: false,
                display_scale: 2,
                overlay: String::new(),
                overlay_url: String::new(),
                overlay_paused: false,
                games: true,
                gpu: String::new(),
                mac_audio: true,
                autostart: false,
                personal: None,
                integrations: crate::integrations::Integrations::defaults(false),
            };
            let (user, _, net) = crate::cloud_init(&cfg, desktop, "ssh-ed25519 AAAA test", "$6$hash");
            if distro == "debian" {
                assert!(user.contains("/etc/greetd/config.toml"));
                assert!(net.contains("accept-ra: false"));
                for step in ["package_update:", "\npackages:", "deskvm-install-desktop", "power_state:"] {
                    assert!(!user.contains(step), "unexpected provisioning step: {step}");
                }
            }
            if let Some(dir) = &dir {
                std::fs::write(format!("{dir}/{distro}-{desktop}.yaml"), user).unwrap();
            }
        }
    }
}
