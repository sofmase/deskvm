//! Mac trackpad scrolling through a virtual two-finger touchpad (uinput).
//!
//! KWin's fake input reports scrolling with no axis source, so toolkits take it for a mouse
//! wheel: Chrome multiplies each value by 12 and animates it, GTK turns it into wheel clicks.
//! A touchpad gets what a Linux laptop gets instead: finger-source scrolling in pixels, and
//! `axis_stop` when the fingers lift. The Mac's own momentum events keep
//! the fingers moving, so a flick glides with the Mac's curve, and the fingers lift only after
//! the motion has settled, so apps add no second fling of their own.
//!
//! libinput turns two fingers moving 1 mm into 10.516 scroll units on a touchpad with the
//! adaptive profile (1000 dpi normalisation × TP_MAGIC_SLOWDOWN 0.2968 × baseline 0.9, at any
//! speed setting), and KWin multiplies by the device's scroll factor (the user's, 1 by
//! default). This module sets that profile over KWin's D-Bus and moves the fingers by the
//! Mac's point deltas divided by 10.516 and by the app's engine gain (`engine_gain`), so apps
//! scroll as far as on the Mac.
//!
//! Needs write access to /dev/uinput (install.sh adds a udev rule for the session user) and
//! the libinput quirk that turns off touch-jump detection for this device: libinput scales each
//! frame's motion to a 12 ms interval, so the frames written together as the fingers land, and
//! fast flicks, would count as jumps and be dropped. Scrolls go to the device only once KWin
//! has it and took the settings (`ready`); until then, or without /dev/uinput, they stay on
//! fake input.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The device name; the libinput quirk (deskvm-trackpad.quirks) matches it.
pub const NAME: &str = "DeskVM Mac trackpad";

/// NSEventPhase bits as the host sends them.
pub const PHASE_BEGAN: u32 = 1;
pub const PHASE_STATIONARY: u32 = 2;
pub const PHASE_CHANGED: u32 = 4;
pub const PHASE_ENDED: u32 = 8;
pub const PHASE_CANCELLED: u32 = 16;
pub const PHASE_MAY_BEGIN: u32 = 32;

/// Scroll units libinput posts per millimetre of two-finger motion (see the module comment).
const UNITS_PER_MM: f64 = 39.370_078_740 * 0.2968 * 0.9;
/// Device resolution, units per millimetre.
const RES: i32 = 100;
/// Axis range: 10 m, so one gesture can travel about 31 000 points before it is restarted.
const MAX: i32 = 1_000_000;
const CENTER: f64 = MAX as f64 / 2.0;
/// Restart a gesture whose fingers moved further than this from the centre (device units).
const TRAVEL: f64 = MAX as f64 * 0.3;
/// Half the distance between the two fingers.
const SPREAD: f64 = 10.0 * RES as f64;
/// libinput decides "scroll" once both touches moved 1.5 mm from where they landed, and only
/// starts posting from the frame after the one where a touch first moves. The fingers move
/// this much as they land, in two frames, so both happen before the first Mac delta, which
/// already scrolls.
const PRIME_MM: f64 = 1.6;
/// After the fingers lift on the Mac (or momentum ends), keep them down this long: momentum
/// usually begins within a frame or two, and apps see a stop with no speed left. Touching the
/// trackpad to move the pointer cuts the Mac's momentum mid-glide; an app that measures the
/// speed of the last frames before the lift would then fling the page on by itself. Chromium
/// starts no fling once the lift comes more than 200 ms after the last motion
/// (`kFlingStartTimeoutMs`); Firefox and GTK look at a shorter window.
const SETTLE: Duration = Duration::from_millis(250);
/// How long after a lift the held pointer move (or a waiting click) goes out.
const MOVE_AFTER_LIFT: Duration = Duration::from_millis(50);
/// How long a new gesture waits for the main thread to place the pointer (KWin may take up to
/// its 300 ms ack limit to restack).
const PLACE_WITHIN: Duration = Duration::from_millis(350);
/// Before ending a gesture for a new one in another window, the fingers rest this long, past
/// Chromium's 200 ms fling cutoff.
const QUIET: Duration = Duration::from_millis(210);
/// Frames, and their spacing, over which motion that queued during such a wait plays out.
const CATCH_UP_FRAMES: u32 = 4;
const FRAME: Duration = Duration::from_millis(8);
/// Lift if nothing arrives for this long (the end of a gesture went to another window).
const IDLE: Duration = Duration::from_millis(1000);

pub enum Cmd {
    /// One Mac scroll event: deltas in points, positive = content moves up (wl_pointer axis sign).
    /// `elsewhere`: a new gesture that goes to another window than the one under way.
    Scroll { dx: f64, dy: f64, phase: u32, momentum: u32, elsewhere: bool },
    /// Lift now (Apps mode off, host gone).
    Lift,
}

/// How many pixels an app scrolls per pixel of touchpad scrolling, by the engine it is built
/// on (`pid`: the window's client; 0 or unreadable: 1). GTK and Qt apps scroll the pixels
/// they get. Chromium (Chrome, Edge, Electron apps) multiplies every Wayland axis value by 12
/// (`kAxisValueScale`, unless its WaylandUnscaledTouchpadScrolling feature is on) and Gecko
/// (Firefox, Thunderbird) scrolls 4 pixels per pixel (GTK's 1/10 step times
/// `apz.gtk.pangesture.pixel_delta_mode_multiplier`, 40). Measured in Debian 13 at scale 2:
/// Chrome 159 12.2, Firefox ESR 153 4.0 CSS pixels per Mac point.
pub fn engine_gain(pid: u32) -> f64 {
    if pid == 0 {
        return 1.0;
    }
    let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) else { return 1.0 };
    // The path is in the process's own root (a Flatpak sandbox, say): look there first.
    let inside = std::path::Path::new(&format!("/proc/{pid}/root")).join(exe.strip_prefix("/").unwrap_or(&exe));
    match gain_of(&inside) {
        g if g != 1.0 => g,
        _ => gain_of(&exe),
    }
}

/// The engine's gain from the files next to its executable: Chromium builds ship ICU's data
/// beside the binary, Gecko builds ship libxul.
fn gain_of(exe: &std::path::Path) -> f64 {
    let Some(dir) = exe.parent() else { return 1.0 };
    if dir.join("icudtl.dat").is_file() {
        12.0
    } else if dir.join("libxul.so").is_file() {
        4.0
    } else {
        1.0
    }
}

/// How long to keep trying to open /dev/uinput (udev may not have granted it yet).
const OPEN_FOR: Duration = Duration::from_secs(60);

pub struct Trackpad {
    tx: Sender<Cmd>,
    ready: Arc<AtomicBool>,
    hold: Arc<Mutex<Hold>>,
    /// Counts the pointer moves the main thread sent to KWin (`placed`).
    placed: Arc<AtomicU64>,
}

/// While the fingers are down the guest pointer stays where the gesture began, as a laptop's
/// pointer does during a two-finger scroll; the main thread moves it (restacking windows as
/// for any move) once they lifted.
/// Apps that judge the speed at the lift by the time since their last pointer event (Chromium)
/// would otherwise see the Mac's moving mouse as fresh scroll frames and fling the page on.
#[derive(Default)]
struct Hold {
    down: bool,
    /// The lift is being written; moves are still held until it is done.
    lifting: bool,
    /// A pointer move was held.
    pointer: bool,
    /// A click waits for the lift.
    click: bool,
}

/// Starts a new gesture on the Mac (fingers touch or start to move).
pub fn new_gesture(phase: u32) -> bool {
    phase & (PHASE_BEGAN | PHASE_MAY_BEGIN) != 0
}

impl Trackpad {
    /// Starts the thread that creates the device and has KWin set it up; `ready` turns true
    /// when that is done. None only if the thread cannot start.
    /// `lifted` runs after every lift: the main thread then makes the held pointer move and
    /// lets a waiting click go.
    pub fn start(verbose: bool, lifted: impl Fn() + Send + 'static) -> Option<Trackpad> {
        let (tx, rx) = mpsc::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let hold = Arc::new(Mutex::new(Hold::default()));
        let placed = Arc::new(AtomicU64::new(0));
        let (r, h, p) = (ready.clone(), hold.clone(), placed.clone());
        std::thread::Builder::new()
            .name("trackpad".into())
            .spawn(move || run(rx, r, h, p, Box::new(lifted), verbose))
            .ok()?;
        Some(Trackpad { tx, ready, hold, placed })
    }

    /// The main thread sent a pointer move to KWin.
    pub fn placed(&self) {
        self.placed.fetch_add(1, Ordering::Release);
    }

    /// A scroll now continues the gesture the fingers are in (same window, same gain): they
    /// are down and not lifting, and it is not a new gesture after the pointer moved.
    pub fn continuing(&self, new: bool) -> bool {
        let h = self.hold.lock().unwrap();
        h.down && !h.lifting && !(new && h.pointer)
    }

    /// Holds a pointer move until the lift while the fingers are down; false: move it now.
    /// `moved`: it goes somewhere else (the Mac also sends its position with every scroll).
    pub fn hold_pointer(&self, moved: bool) -> bool {
        let mut h = self.hold.lock().unwrap();
        h.pointer |= h.down && moved;
        h.down
    }

    /// A click (press or release) while the fingers are down lifts them first: true means
    /// wait for `lifted` before sending it.
    pub fn lift_for_input(&self) -> bool {
        let mut h = self.hold.lock().unwrap();
        if h.down && !h.lifting && !h.click {
            h.click = true;
            let _ = self.tx.send(Cmd::Lift);
        }
        h.down
    }

    /// KWin has the device with the settings this module needs; send scrolls here.
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// Tells the main thread the fingers lifted.
type Lifted = Box<dyn Fn() + Send>;

fn run(rx: Receiver<Cmd>, ready: Arc<AtomicBool>, hold: Arc<Mutex<Hold>>, placed: Arc<AtomicU64>, lifted: Lifted, verbose: bool) {
    let until = Instant::now() + OPEN_FOR;
    let mut pad = loop {
        match Pad::create() {
            Ok(mut p) => {
                p.hold = Some((hold, placed, lifted));
                break p;
            }
            Err(e) if Instant::now() > until => {
                eprintln!("deskvm-coherence: no virtual trackpad ({e}); trackpad scrolling uses wheel events");
                return;
            }
            Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
    };
    let Some(node) = pad.event_node() else {
        eprintln!("deskvm-coherence: virtual trackpad: no event node in sysfs; trackpad scrolling uses wheel events");
        return;
    };
    if !configure(&node, verbose) {
        eprintln!("deskvm-coherence: virtual trackpad not in use; trackpad scrolling uses wheel events");
        return;
    }
    // Lifts queued before this are moot: the fingers are up.
    while rx.try_recv().is_ok() {}
    ready.store(true, Ordering::Release);
    loop {
        let wait = match (pad.down, pad.lift_at) {
            (false, _) => Duration::from_secs(3600),
            (true, Some(t)) => t.saturating_duration_since(Instant::now()),
            (true, None) => (pad.last + IDLE).saturating_duration_since(Instant::now()),
        };
        match rx.recv_timeout(wait) {
            Ok(Cmd::Scroll { dx, dy, phase, momentum, elsewhere }) => {
                if pad.scroll(dx, dy, phase, momentum, elsewhere) {
                    // It waited to start a new gesture: what came meanwhile plays out over a few
                    // frames, not in one burst libinput and the app would take for a jump.
                    let (mut sum, mut last, mut lift) = ((0.0, 0.0), None, false);
                    while let Ok(c) = rx.try_recv() {
                        match c {
                            Cmd::Scroll { dx, dy, phase, momentum, .. } => {
                                sum = (sum.0 + dx, sum.1 + dy);
                                last = Some((phase, momentum));
                            }
                            Cmd::Lift => {
                                lift = true;
                                break;
                            }
                        }
                    }
                    if sum != (0.0, 0.0) {
                        for _ in 0..CATCH_UP_FRAMES {
                            std::thread::sleep(FRAME);
                            pad.scroll(sum.0 / CATCH_UP_FRAMES as f64, sum.1 / CATCH_UP_FRAMES as f64, PHASE_CHANGED, 0, false);
                        }
                    }
                    if let Some((phase, momentum)) = last {
                        pad.scroll(0.0, 0.0, phase, momentum, false);
                    }
                    if lift {
                        pad.lift();
                    }
                }
            }
            Ok(Cmd::Lift) => pad.lift(),
            Err(RecvTimeoutError::Timeout) => {
                if pad.down {
                    pad.lift();
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                pad.lift();
                return;
            }
        }
    }
}

/// Have KWin treat the device the same everywhere: the adaptive profile (its scroll scale
/// is fixed), no natural scrolling (the Mac already applied the user's direction), and no
/// tapping, typing or external-mouse suppression. The scroll speed stays KDE's own setting
/// for this device (System Settings → Touchpad): 1, pixel-exact, unless the user changes it.
/// KWin adds the device a moment after it appears, so this waits for it. True once KWin has
/// it enabled.
fn configure(node: &str, verbose: bool) -> bool {
    let path = format!("/org/kde/KWin/InputDevice/{node}");
    let conn = match zbus::blocking::Connection::session() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("deskvm-coherence: virtual trackpad: D-Bus: {e}");
            return false;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let proxy = loop {
        let p = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&conn)
            .destination("org.kde.KWin")
            .and_then(|b| b.path(path.as_str()))
            .and_then(|b| b.interface("org.kde.KWin.InputDevice"))
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
            .and_then(|b| b.build());
        if let Ok(p) = p {
            if p.get_property::<String>("name").map(|n| n == NAME).unwrap_or(false) {
                break p;
            }
        }
        if Instant::now() > deadline {
            eprintln!("deskvm-coherence: virtual trackpad: KWin has no {path}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let set = |name: &str, v: zbus::zvariant::Value| {
        if let Err(e) = proxy.set_property(name, v) {
            eprintln!("deskvm-coherence: virtual trackpad: {name}: {e}");
        }
    };
    set("enabled", true.into());
    set("pointerAccelerationProfileAdaptive", true.into());
    set("naturalScroll", false.into());
    set("scrollTwoFinger", true.into());
    set("tapToClick", false.into());
    set("disableWhileTyping", false.into());
    set("disableEventsOnExternalMouse", false.into());
    let enabled = proxy.get_property::<bool>("enabled").unwrap_or(false);
    if !enabled {
        eprintln!("deskvm-coherence: virtual trackpad: KWin keeps {node} disabled");
    } else if verbose {
        eprintln!("deskvm-coherence: virtual trackpad {node} configured");
    }
    enabled
}

struct Pad {
    fd: OwnedFd,
    down: bool,
    /// Shared with Trackpad (hold, placed moves), and the lift notice.
    hold: Option<(Arc<Mutex<Hold>>, Arc<AtomicU64>, Lifted)>,
    /// The fingers touched again on the Mac while these were down (a new gesture may follow).
    touched: bool,
    /// When the fingers last moved.
    moved_at: Instant,
    /// Finger offset from where the gesture started, in device units.
    pos: (f64, f64),
    /// Device coordinates last written, to skip frames that do not move.
    written: (i32, i32),
    tracking: i32,
    lift_at: Option<Instant>,
    last: Instant,
}

impl Pad {
    fn create() -> Result<Pad, String> {
        let raw = unsafe { libc::open(c"/dev/uinput".as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if raw < 0 {
            return Err(format!("/dev/uinput: {}", std::io::Error::last_os_error()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let f = fd.as_raw_fd();
        let int = |req: u64, v: i32| -> Result<(), String> {
            if unsafe { libc::ioctl(f, req as _, v as libc::c_int) } < 0 {
                return Err(format!("uinput ioctl {req:#x}: {}", std::io::Error::last_os_error()));
            }
            Ok(())
        };
        int(UI_SET_EVBIT, EV_SYN)?;
        int(UI_SET_EVBIT, EV_KEY)?;
        int(UI_SET_EVBIT, EV_ABS)?;
        for k in [BTN_LEFT, BTN_RIGHT, BTN_TOUCH, BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP, BTN_TOOL_TRIPLETAP] {
            int(UI_SET_KEYBIT, k)?;
        }
        int(UI_SET_PROPBIT, INPUT_PROP_POINTER)?;
        for (code, max, res) in [
            (ABS_X, MAX, RES),
            (ABS_Y, MAX, RES),
            (ABS_MT_SLOT, 1, 0),
            (ABS_MT_POSITION_X, MAX, RES),
            (ABS_MT_POSITION_Y, MAX, RES),
            (ABS_MT_TRACKING_ID, 65535, 0),
        ] {
            int(UI_SET_ABSBIT, code)?;
            let s = AbsSetup { code: code as u16, _pad: 0, info: AbsInfo { value: 0, minimum: 0, maximum: max, fuzz: 0, flat: 0, resolution: res } };
            if unsafe { libc::ioctl(f, UI_ABS_SETUP as _, &s as *const AbsSetup) } < 0 {
                return Err(format!("UI_ABS_SETUP: {}", std::io::Error::last_os_error()));
            }
        }
        let mut setup = Setup { bustype: BUS_VIRTUAL, vendor: 0, product: 0, version: 1, name: [0; 80], ff_effects_max: 0 };
        setup.name[..NAME.len()].copy_from_slice(NAME.as_bytes());
        if unsafe { libc::ioctl(f, UI_DEV_SETUP as _, &setup as *const Setup) } < 0 {
            return Err(format!("UI_DEV_SETUP: {}", std::io::Error::last_os_error()));
        }
        if unsafe { libc::ioctl(f, UI_DEV_CREATE as _) } < 0 {
            return Err(format!("UI_DEV_CREATE: {}", std::io::Error::last_os_error()));
        }
        Ok(Pad { fd, down: false, hold: None, touched: false, moved_at: Instant::now(), pos: (0.0, 0.0), written: (i32::MIN, i32::MIN), tracking: 0, lift_at: None, last: Instant::now() })
    }

    /// `eventN` of this device, from its sysfs directory.
    fn event_node(&self) -> Option<String> {
        let mut name = [0u8; 64];
        let req = ioc(IOC_READ, b'U', 44, name.len());
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), req as _, name.as_mut_ptr()) } < 0 {
            return None;
        }
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        let sys = std::str::from_utf8(&name[..end]).ok()?;
        for _ in 0..50 {
            if let Ok(dir) = std::fs::read_dir(format!("/sys/devices/virtual/input/{sys}")) {
                for e in dir.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with("event") {
                        return Some(n);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// True when it first waited to end the previous gesture (see run).
    fn scroll(&mut self, dx: f64, dy: f64, phase: u32, momentum: u32, elsewhere: bool) -> bool {
        let mut waited = false;
        let moving = dx != 0.0 || dy != 0.0;
        if self.down && new_gesture(phase) {
            self.touched = true;
        }
        if self.down && self.touched && moving && momentum == 0 && self.hold.as_ref().is_some_and(|(h, ..)| h.lock().unwrap().pointer) {
            // The fingers touched again and move, after the pointer moved: a new gesture that
            // belongs where the pointer is now (two fingers that only rest keep the old one,
            // and it ends as usual). End the old one, and land only after the main thread put
            // the pointer (and the window under it) in place. In the same window a fling the
            // app starts at this lift stops at the new gesture's first scroll (Chromium cancels
            // it then); another window gets no such scroll, so there the old one first rests
            // past Chromium's 200 ms fling cutoff.
            let before = self.hold.as_ref().map_or(0, |(_, p, _)| p.load(Ordering::Acquire));
            if elsewhere {
                if let Some(d) = (self.moved_at + QUIET).checked_duration_since(Instant::now()) {
                    std::thread::sleep(d);
                }
                self.lift();
            } else {
                self.lift_now();
            }
            let until = Instant::now() + PLACE_WITHIN;
            while self.hold.as_ref().is_some_and(|(_, p, _)| p.load(Ordering::Acquire) == before) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
            }
            waited = true;
        }
        let now = Instant::now();
        if moving {
            if !self.down {
                self.land(dx, dy);
            } else if self.pos.0.abs() > TRAVEL || self.pos.1.abs() > TRAVEL {
                // Out of pad: a new touch for the same gesture (the pointer stays held).
                self.lift_touches();
                self.land(dx, dy);
            }
            let k = RES as f64 / UNITS_PER_MM;
            self.pos.0 += dx * k;
            self.pos.1 += dy * k;
            self.frame();
        }
        if !self.down {
            return waited;
        }
        self.last = now;
        let ends = phase & (PHASE_ENDED | PHASE_CANCELLED) != 0 || momentum & (PHASE_ENDED | PHASE_CANCELLED) != 0;
        let touching = phase & (PHASE_BEGAN | PHASE_STATIONARY | PHASE_CHANGED | PHASE_MAY_BEGIN) != 0
            || momentum & (PHASE_BEGAN | PHASE_CHANGED) != 0;
        if ends {
            self.lift_at = Some(now + SETTLE);
        } else if moving || touching {
            self.lift_at = None;
        }
        waited
    }

    /// Two fingers land at the centre and move PRIME_MM towards the first delta in two frames;
    /// libinput posts nothing for them (see PRIME_MM).
    fn land(&mut self, dx: f64, dy: f64) {
        self.touched = false;
        // Two ids per landing, both within the declared 0..=65535.
        self.tracking = (self.tracking + 2) % 65534;
        self.pos = (0.0, 0.0);
        let mut ev = Vec::with_capacity(16);
        for (slot, x) in [(0, CENTER - SPREAD), (1, CENTER + SPREAD)] {
            ev.push((EV_ABS, ABS_MT_SLOT, slot));
            ev.push((EV_ABS, ABS_MT_TRACKING_ID, self.tracking + slot));
            ev.push((EV_ABS, ABS_MT_POSITION_X, x as i32));
            ev.push((EV_ABS, ABS_MT_POSITION_Y, CENTER as i32));
        }
        ev.push((EV_KEY, BTN_TOUCH, 1));
        ev.push((EV_KEY, BTN_TOOL_DOUBLETAP, 1));
        ev.push((EV_ABS, ABS_X, (CENTER - SPREAD) as i32));
        ev.push((EV_ABS, ABS_Y, CENTER as i32));
        self.write(&mut ev);
        self.down = true;
        if let Some((h, ..)) = &self.hold {
            h.lock().unwrap().down = true;
        }
        self.written = (0, 0);
        let len = dx.hypot(dy);
        for p in [PRIME_MM / 2.0, PRIME_MM] {
            let p = p * RES as f64;
            self.pos = (dx / len * p, dy / len * p);
            self.frame();
        }
    }

    /// Writes the fingers' current position if it changed.
    fn frame(&mut self) {
        let at = (self.pos.0.round() as i32, self.pos.1.round() as i32);
        if at == self.written {
            return;
        }
        self.written = at;
        self.moved_at = Instant::now();
        let y = CENTER as i32 + at.1;
        let mut ev = Vec::with_capacity(8);
        for (slot, x) in [(0, CENTER - SPREAD), (1, CENTER + SPREAD)] {
            ev.push((EV_ABS, ABS_MT_SLOT, slot));
            ev.push((EV_ABS, ABS_MT_POSITION_X, x as i32 + at.0));
            ev.push((EV_ABS, ABS_MT_POSITION_Y, y));
        }
        ev.push((EV_ABS, ABS_X, (CENTER - SPREAD) as i32 + at.0));
        ev.push((EV_ABS, ABS_Y, y));
        self.write(&mut ev);
    }

    /// Ends the gesture: lifts the fingers, then lets the held pointer move and a waiting
    /// click go.
    fn lift(&mut self) {
        self.lift_with(true);
    }

    /// The same for a new gesture that follows at once: no wait for the lift to land.
    fn lift_now(&mut self) {
        self.lift_with(false);
    }

    fn lift_with(&mut self, settle: bool) {
        self.lift_at = None;
        if !self.down {
            return;
        }
        if let Some((h, ..)) = &self.hold {
            h.lock().unwrap().lifting = true;
        }
        self.lift_touches();
        if let Some((h, _, lifted)) = &self.hold {
            // The lift (uinput, through libinput) and the pointer move or click (fake input,
            // over Wayland) reach KWin by different paths: let the lift land first, or the app
            // sees a pointer event just before it. Moves keep being held meanwhile.
            let wait = settle && {
                let h = h.lock().unwrap();
                h.pointer || h.click
            };
            if wait {
                std::thread::sleep(MOVE_AFTER_LIFT);
            }
            *h.lock().unwrap() = Hold::default();
            lifted();
        }
    }

    /// Both touches up.
    fn lift_touches(&mut self) {
        self.lift_at = None;
        self.down = false;
        self.touched = false;
        let mut ev = vec![
            (EV_ABS, ABS_MT_SLOT, 0),
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            (EV_ABS, ABS_MT_SLOT, 1),
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            (EV_KEY, BTN_TOUCH, 0),
            (EV_KEY, BTN_TOOL_DOUBLETAP, 0),
        ];
        self.write(&mut ev);
    }

    /// One evdev frame: the events, then SYN_REPORT.
    fn write(&self, ev: &mut Vec<(i32, i32, i32)>) {
        ev.push((EV_SYN, SYN_REPORT, 0));
        let buf: Vec<InputEvent> = ev
            .iter()
            .map(|&(t, c, v)| InputEvent { sec: 0, usec: 0, kind: t as u16, code: c as u16, value: v })
            .collect();
        let bytes = std::mem::size_of_val(buf.as_slice());
        let n = unsafe { libc::write(self.fd.as_raw_fd(), buf.as_ptr() as *const libc::c_void, bytes) };
        if n != bytes as isize {
            eprintln!("deskvm-coherence: virtual trackpad write: {}", std::io::Error::last_os_error());
        }
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        unsafe { libc::ioctl(self.fd.as_raw_fd(), UI_DEV_DESTROY as _) };
    }
}

// linux/input.h and linux/uinput.h.
#[repr(C)]
struct InputEvent {
    sec: libc::time_t,
    usec: libc::suseconds_t,
    kind: u16,
    code: u16,
    value: i32,
}
#[repr(C)]
struct AbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}
#[repr(C)]
struct AbsSetup {
    code: u16,
    _pad: u16,
    info: AbsInfo,
}
#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;
const fn ioc(dir: u64, ty: u8, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | nr
}
const UI_DEV_CREATE: u64 = ioc(0, b'U', 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, b'U', 2, 0);
const UI_DEV_SETUP: u64 = ioc(IOC_WRITE, b'U', 3, std::mem::size_of::<Setup>());
const UI_ABS_SETUP: u64 = ioc(IOC_WRITE, b'U', 4, std::mem::size_of::<AbsSetup>());
const UI_SET_EVBIT: u64 = ioc(IOC_WRITE, b'U', 100, 4);
const UI_SET_KEYBIT: u64 = ioc(IOC_WRITE, b'U', 101, 4);
const UI_SET_ABSBIT: u64 = ioc(IOC_WRITE, b'U', 103, 4);
const UI_SET_PROPBIT: u64 = ioc(IOC_WRITE, b'U', 110, 4);

const EV_SYN: i32 = 0;
const EV_KEY: i32 = 1;
const EV_ABS: i32 = 3;
const SYN_REPORT: i32 = 0;
const BTN_LEFT: i32 = 0x110;
const BTN_RIGHT: i32 = 0x111;
const BTN_TOOL_FINGER: i32 = 0x145;
const BTN_TOUCH: i32 = 0x14a;
const BTN_TOOL_DOUBLETAP: i32 = 0x14d;
const BTN_TOOL_TRIPLETAP: i32 = 0x14e;
const ABS_X: i32 = 0;
const ABS_Y: i32 = 1;
const ABS_MT_SLOT: i32 = 0x2f;
const ABS_MT_POSITION_X: i32 = 0x35;
const ABS_MT_POSITION_Y: i32 = 0x36;
const ABS_MT_TRACKING_ID: i32 = 0x39;
const INPUT_PROP_POINTER: i32 = 0;
const BUS_VIRTUAL: u16 = 0x06;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_linux_headers() {
        assert_eq!(std::mem::size_of::<Setup>(), 92);
        assert_eq!(std::mem::size_of::<AbsSetup>(), 28);
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
        assert_eq!(UI_DEV_CREATE, 0x5501);
        assert_eq!(UI_DEV_SETUP, 0x405c_5503);
        assert_eq!(UI_ABS_SETUP, 0x401c_5504);
        assert_eq!(UI_SET_EVBIT, 0x4004_5564);
    }

    #[test]
    fn one_point_is_one_scroll_unit() {
        // 1 mm of motion posts UNITS_PER_MM; the measured value on libinput 1.28 is 10.52.
        assert!((UNITS_PER_MM - 10.516).abs() < 0.001);
    }

    #[test]
    fn gain_follows_the_engine_beside_the_binary() {
        let dir = std::env::temp_dir().join(format!("deskvm-gain-{}", std::process::id()));
        let app = |name: &str, file: Option<&str>| {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            if let Some(f) = file {
                std::fs::write(d.join(f), b"").unwrap();
            }
            d.join(name)
        };
        assert_eq!(gain_of(&app("chrome", Some("icudtl.dat"))), 12.0);
        assert_eq!(gain_of(&app("firefox-esr", Some("libxul.so"))), 4.0);
        assert_eq!(gain_of(&app("konsole", None)), 1.0);
        assert_eq!(engine_gain(0), 1.0);
        assert_eq!(engine_gain(std::process::id()), 1.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
