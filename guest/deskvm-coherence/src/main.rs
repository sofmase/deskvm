//! deskvm-coherence: Apps mode for deskvm (like Parallels Coherence), guest side.
//!
//! Runs inside the user's KDE Plasma session (KWin on Wayland, Plasma 5.27 or 6) as a systemd
//! user service and talks to deskvm on the Mac over vsock (CID 2, port 7100), wire protocol v2
//! (docs/SEAMLESS-APPS.md). In Apps mode every KDE window is sent to the Mac as its own window:
//! - windows: a KWin script reports them to our D-Bus service (`kwin.rs`);
//! - pixels: KWin's window screencast (zkde_screencast) → PipeWire → damage diff (`pw.rs`, `frame.rs`);
//! - input: KWin fake input; clipboard: wlr data control (`wl.rs`).

mod frame;
mod gpu;
mod kwin;
mod proto;
mod pw;
mod shot;
mod trackpad;
mod transport;
mod wl;
mod workspace;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use frame::{Geo, Store};
use proto::HostMsg;
use transport::{Out, Target};

pub enum Ev {
    Host(transport::Event),
    WorkspaceSynced(workspace::Barrier),
    Kwin(String),
    KwinPolled,
    StreamNode { id: u32, node: u32 },
    StreamGone { id: u32, why: String },
    /// The stream's size changed (window resized).
    Renegotiated { id: u32 },
    Dirty(u32),
    /// A window picture in a GPU buffer (the host shows it without a copy).
    GpuFrame(pw::GpuFrame),
    /// Plasma 5.27: the window changed; take a screenshot at the display's scale.
    Shoot(u32),
    /// Plasma 5.27: KWin says the window changed; `done` answers the script once the picture is in.
    Damage { uuid: String, done: async_channel::Sender<()> },
    /// Screenshots do not work here; use the stream's pictures.
    HiresOff(u32),
    RefreshStream(u32),
    GuestClipboard(String),
    /// A file drop from the host finished (proto::DROP_*).
    DropDone { serial: u32, status: u32 },
    /// A guest drag carrying files was taken for the host: its text/uri-list.
    DragOut { serial: u32, uris: String },
    /// The cursor image from a stream's metadata (pixels BGRA premultiplied; w = 0: hidden).
    Cursor { w: u32, h: u32, hot: (i32, i32), bgra: Vec<u8> },
    Fatal(String),
    /// The virtual trackpad's fingers lifted (a held pointer move and a waiting click may go).
    TrackpadUp,
}

/// A KWin window as the script reports it (logical coordinates = Mac points).
#[derive(Clone, Debug, Default)]
struct Info {
    uuid: String,
    title: String,
    cls: String,
    desktop_file: String,
    /// The client's process (0: unknown).
    pid: u32,
    frame: [i32; 4],
    client: [i32; 4],
    buffer: [i32; 4],
    normal: bool,
    dialog: bool,
    utility: bool,
    popup: bool,
    shell: bool,
    parent: String,
    stack: i64,
    minimized: bool,
    min: [i32; 2],
    max: [i32; 2],
    /// X11 window id (Xwayland clients), else 0.
    x11: u32,
    no_border: bool,
    maximized: bool,
    full_screen: bool,
    /// KWin's MaximizeArea for the window, and whether KWin hides maximized windows' borders.
    area: [i32; 4],
    borderless: bool,
    /// The whole screen in logical units (KWin's virtualScreenSize).
    screen: [i32; 2],
}

impl Info {
    fn from_json(v: &Value) -> Option<Info> {
        let b = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let r = |k: &str| -> [i32; 4] {
            let mut o = [0; 4];
            if let Some(a) = v.get(k).and_then(Value::as_array) {
                for (i, x) in a.iter().take(4).enumerate() {
                    o[i] = x.as_f64().unwrap_or(0.0).round() as i32;
                }
            }
            o
        };
        let p = |k: &str| -> [i32; 2] {
            let a = r(k);
            [a[0], a[1]]
        };
        let uuid = s("id");
        if uuid.is_empty() {
            return None;
        }
        let cls = s("cls");
        let shell = b("desktop")
            || b("dock")
            || b("notification")
            || b("osd")
            || b("splash")
            || b("appletPopup")
            || b("dnd")
            || b("deleted")
            || SKIP_CLASSES.iter().any(|c| cls.eq_ignore_ascii_case(c));
        Some(Info {
            uuid,
            title: s("title"),
            desktop_file: s("desktopFile"),
            pid: v.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32,
            cls,
            frame: r("frame"),
            client: r("client"),
            buffer: r("buffer"),
            normal: b("normal"),
            dialog: b("dialog"),
            utility: b("utility"),
            popup: b("popup") || b("menu") || b("tooltip") || b("combo"),
            shell,
            parent: s("parent"),
            stack: v.get("stack").and_then(Value::as_i64).unwrap_or(0),
            minimized: b("minimized"),
            min: p("minSize"),
            max: p("maxSize"),
            x11: v.get("x11").and_then(Value::as_u64).unwrap_or(0) as u32,
            no_border: b("noBorder"),
            maximized: b("maximized"),
            full_screen: b("fullScreen"),
            area: r("area"),
            borderless: b("borderless"),
            screen: p("screen"),
        })
    }
    fn app_id(&self) -> &str {
        if self.desktop_file.is_empty() {
            &self.cls
        } else {
            &self.desktop_file
        }
    }
    fn managed_browser(&self) -> bool {
        self.normal && !self.minimized && self.x11 == 0
            && matches!(self.app_id().to_ascii_lowercase().as_str(), "firefox" | "firefox-esr" | "org.mozilla.firefox")
    }
    /// WindowNew/WindowDecor flags (`prev`: what the host has). A normal window or dialog
    /// without KWin's decoration draws its own title bar (Firefox, Chrome, GTK apps); the
    /// stream is the client area, so KWin's own title bar is never in it and the Mac keeps its
    /// bar for the others. No change while the decoration says nothing about the app.
    fn flags(&self, prev: u32) -> u32 {
        if self.ambiguous() || self.maximized {
            prev
        } else {
            self.own_flags()
        }
    }
    /// The flags in WindowNew. The state is settled by then, so only full screen and a
    /// borderless maximize leave the decoration ambiguous (no flag until the window leaves them).
    fn first_flags(&self) -> u32 {
        if self.full_screen || (self.borderless && self.maximized) {
            0
        } else {
            self.own_flags()
        }
    }
    /// Full screen drops KWin's decoration for every window, and so does maximizing when KWin
    /// hides maximized windows' borders. KWin drops it (and moves the frame) before it reports
    /// the new state, so a frame that fills the screen or that maximize area counts too.
    fn ambiguous(&self) -> bool {
        // Within a pixel: fractional scales may round the frame and the screen size apart.
        let near = |a: [i32; 4], b: [i32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1);
        let screen = [0, 0, self.screen[0], self.screen[1]];
        self.full_screen || (self.screen[0] > 0 && near(self.frame, screen)) || (self.borderless && near(self.frame, self.area))
    }
    /// An app that asked to draw its own decoration (xdg-decoration client mode, GTK frame
    /// extents) has no frame around its client area; KWin's `noBorder` stays false for it. On
    /// Wayland `noBorder` means the user, a rule or a borderless maximize removed KWin's
    /// decoration from an app that has no title bar of its own.
    fn own_flags(&self) -> u32 {
        let undecorated = self.frame == self.client && self.frame[2] > 0 && self.frame[3] > 0;
        if undecorated && !(self.no_border && self.x11 == 0) && !self.popup && (self.normal || self.dialog) {
            proto::FLAG_OWN_TITLEBAR
        } else {
            0
        }
    }
    fn hints(&self) -> [i32; 4] {
        let f = |x: i32| if x <= 0 || x >= 32767 { 0 } else { x };
        [f(self.min[0]), f(self.min[1]), f(self.max[0]), f(self.max[1])]
    }
}

/// Plasma 5.27 does not tell scripts where a decorated Xwayland window's content is (its
/// `bufferGeometry` is the whole frame): ask the X server (`xwininfo`, X coordinates are device
/// pixels when Xwayland apps scale themselves; the root's width says by how much).
fn x11_client(i: &mut Info) -> bool {
    if i.x11 == 0 || i.no_border || i.buffer != i.frame || i.screen[0] <= 0 {
        return true;
    }
    let q = |args: &[&str]| -> Option<HashMap<String, i32>> {
        let out = std::process::Command::new("xwininfo").args(args).stderr(std::process::Stdio::null()).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut m = HashMap::new();
        for l in text.lines() {
            if let Some((k, v)) = l.trim().split_once(':') {
                if let Ok(n) = v.trim().parse::<i32>() {
                    m.insert(k.trim().to_string(), n);
                }
            }
        }
        Some(m)
    };
    thread_local! { static ROOT_W: std::cell::Cell<i32> = const { std::cell::Cell::new(0) }; }
    let mut root_w = ROOT_W.with(|r| r.get());
    if root_w <= 0 {
        root_w = q(&["-root"]).and_then(|m| m.get("Width").copied()).unwrap_or(0);
        ROOT_W.with(|r| r.set(root_w));
    }
    let Some(m) = q(&["-id", &i.x11.to_string()]) else { return false };
    let (Some(&x), Some(&y), Some(&w), Some(&h)) = (m.get("Absolute upper-left X"), m.get("Absolute upper-left Y"), m.get("Width"), m.get("Height")) else {
        return false;
    };
    let k = if root_w > 0 { root_w as f64 / i.screen[0] as f64 } else { 1.0 };
    let c = [x as f64 / k, y as f64 / k, w as f64 / k, h as f64 / k].map(|v| v.round() as i32);
    let f = i.frame;
    // Only a rect inside the frame (a stale or odd answer keeps the script's guess).
    if c[2] > 0 && c[3] > 0 && c[0] >= f[0] && c[1] >= f[1] && c[0] + c[2] <= f[0] + f[2] && c[1] + c[3] <= f[1] + f[3] {
        i.client = c;
        return true;
    }
    false
}

/// Plasma's own windows (panel, desktop, its popups) and KWin's are never mirrored.
const SKIP_CLASSES: [&str; 6] = ["plasmashell", "org.kde.plasmashell", "ksmserver", "ksmserver-logout-greeter", "kwin_wayland", "xwaylandvideobridge"];

struct Win {
    id: u32,
    info: Info,
    /// Sent to the host (WindowNew) in this connection and mode.
    announced: bool,
    a_title: String,
    a_parent: u32,
    a_pos: (i32, i32),
    a_hints: [i32; 4],
    /// The content size the host has (announced, asked for in a Configure, or reported).
    a_size: (i32, i32),
    /// Configures received for this window (WindowSize carries it).
    cfgs: u32,
    /// When to compare the size with `a_size` (after a change settles, or after a Configure).
    size_check: Option<Instant>,
    /// Told the host about the current minimize (the guest window is being restored).
    min_sent: bool,
    /// The flags the host has (WindowNew, WindowDecor).
    a_flags: u32,
    /// Whether the window was maximized when last seen (a new maximize zooms the Mac window).
    a_max: bool,
    /// When the host was last asked to zoom (at most once a second: an app that maximizes
    /// again after every un-maximize must not flip the Mac window forever).
    zoomed_at: Option<Instant>,
    store: Arc<Mutex<Store>>,
    in_flight: bool,
    streaming: bool,
    retry_at: Option<Instant>,
    retries: u32,
    /// KWin 5.27 workaround after a resize: when to pause (0) or resume (1) the stream.
    kick: Option<(Instant, u8)>,
    /// Kicks since the stream last sent a picture.
    kicks: u8,
    /// When the stream last sent a picture.
    pic_at: Instant,
    refresh_at: Option<Instant>,
}

struct Held {
    msg: HostMsg,
    /// The raise/activate it needed has been done.
    prepared: bool,
}

/// `App::waiting` for the trackpad lift, not a KWin command.
const TRACKPAD_WAIT: u64 = u64::MAX;
/// A pointer move during a trackpad gesture counts from this far (points): the Mac sends its
/// position with every scroll event.
const MOVE_MIN: f64 = 2.0;

struct App {
    workspace: Option<workspace::Workspace>,
    kwin: kwin::Kwin,
    wl: wl::Wl,
    /// Mac trackpad scrolling as a two-finger touchpad (used once `ready`).
    trackpad: Option<trackpad::Trackpad>,
    /// Each client process's touchpad scroll gain (trackpad::engine_gain).
    gains: HashMap<u32, f64>,
    /// The gain of the window the current trackpad gesture scrolls.
    gesture_gain: f64,
    /// A pointer move was held for the trackpad lift (redo it then, with restacking).
    pointer_held: bool,
    /// Where the guest pointer was last sent (None: unknown, a drop or drag moved it).
    guest_pointer: Option<(f64, f64)>,
    /// The Mac window of the latest trackpad gesture, and whether it differs from the one
    /// before (the new gesture then goes to another window).
    gesture_window: Option<u32>,
    gesture_elsewhere: bool,
    pw: pw::Pw,
    shot: shot::Shot,
    /// Window screenshots at the display's scale work (Plasma 5.27; see shot.rs).
    hires_ok: bool,
    verbose: bool,
    host: Option<(u64, mpsc::Sender<Out>)>,
    hello: bool,
    scale: i32,
    apps: bool,
    wins: HashMap<u32, Win>,
    by_uuid: HashMap<String, u32>,
    next_id: u32,
    active: String,
    can_raise: bool,
    /// KWin 6 (Plasma 6); else 5.27.
    k6: bool,
    /// The host shows GPU buffers (protocol 3).
    host_gpu: bool,
    keys_down: HashSet<u32>,
    buttons_down: HashSet<u32>,
    key_map: HashMap<u32, u32>,
    seq: u64,
    waiting: Option<(u64, Instant)>,
    held: VecDeque<Held>,
    /// Last pointer target window and global position.
    pointer: Option<(u32, f64, f64)>,
    last_clip: Option<String>,
    /// File drops in progress: their folder in the guest (opened if no app takes the files).
    drops: HashMap<u32, String>,
    /// Hash of the cursor image last sent (streams repeat it on every buffer).
    last_cursor: u64,
    inhibit: Option<u32>,
    last_poll: Instant,
    script_loaded: Instant,
    stats: (u64, u64, u64, Instant),
}

fn main() {
    let mut target = Target::Vsock { cid: 2, port: 7100 };
    let mut verbose = false;
    let mut managed = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--tcp" => target = Target::Tcp(args.next().unwrap_or_else(|| usage())),
            "--vsock-port" => {
                let p = args.next().and_then(|p| p.parse().ok()).unwrap_or_else(|| usage());
                target = Target::Vsock { cid: 2, port: p };
            }
            "--workspace" => managed = true,
            "--verbose" | "-v" => verbose = true,
            _ => usage(),
        }
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("deskvm-coherence: no WAYLAND_DISPLAY; this needs a Plasma Wayland session");
        std::process::exit(1);
    }
    let (tx, rx) = mpsc::channel::<Ev>();
    let kwin = match kwin::Kwin::start(tx.clone()) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("deskvm-coherence: D-Bus service {}: {e}", kwin::SERVICE);
            std::process::exit(1);
        }
    };
    let (wl, caps) = match wl::start(tx.clone(), !managed) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("deskvm-coherence: {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "deskvm-coherence: screencast={} fake_input={} clipboard={} file_drag={}",
        caps.screencast, caps.fake_input, caps.data_control, caps.file_drag
    );
    if !caps.screencast || !caps.fake_input {
        eprintln!(
            "deskvm-coherence: KWin did not offer screencast/fake input: is /usr/share/applications/deskvm-coherence.desktop \
             installed with Exec={} (X-KDE-Wayland-Interfaces)?",
            std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
        );
    }
    if managed && (!caps.fake_input || !caps.screencast) {
        eprintln!("deskvm-coherence: missing managed window capabilities");
        std::process::exit(1);
    }
    let pw = match pw::start(tx.clone(), verbose) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deskvm-coherence: PipeWire: {e}");
            std::process::exit(1);
        }
    };
    let pad_tx = tx.clone();
    let mut app = App {
        workspace: managed.then(workspace::Workspace::default),
        kwin,
        wl,
        trackpad: trackpad::Trackpad::start(verbose, move || {
            let _ = pad_tx.send(Ev::TrackpadUp);
        }),
        pointer_held: false,
        guest_pointer: None,
        gesture_window: None,
        gesture_elsewhere: false,
        gesture_gain: 1.0,
        gains: HashMap::new(),
        pw,
        shot: shot::start(tx.clone()),
        hires_ok: true,
        verbose,
        host: None,
        hello: false,
        scale: 2,
        apps: false,
        wins: HashMap::new(),
        by_uuid: HashMap::new(),
        next_id: 1,
        active: String::new(),
        can_raise: false,
        k6: true,
        host_gpu: false,
        keys_down: HashSet::new(),
        buttons_down: HashSet::new(),
        key_map: key_map(),
        seq: 0,
        waiting: None,
        held: VecDeque::new(),
        pointer: None,
        last_clip: None,
        drops: HashMap::new(),
        last_cursor: 0,
        inhibit: None,
        last_poll: Instant::now(),
        script_loaded: Instant::now(),
        stats: (0, 0, 0, Instant::now()),
    };
    if let Err(e) = app.kwin.load_script() {
        eprintln!("deskvm-coherence: {e}");
    }
    let kw = app.kwin.clone();
    let _ = ctrlc_unload(kw);
    let hello_caps = if caps.file_drag { proto::CAN_DROP | proto::CAN_DRAG_OUT } else { 0 };
    transport::spawn(target, tx, hello_caps);
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => app.on_event(ev),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        app.tick();
    }
}

fn usage() -> ! {
    eprintln!("usage: deskvm-coherence [--tcp HOST:PORT | --vsock-port N] [--verbose]");
    std::process::exit(2)
}

/// Unload the KWin script on SIGTERM/SIGINT (systemd stop), so KWin does not keep polling.
fn ctrlc_unload(kwin: kwin::Kwin) -> std::io::Result<()> {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        std::thread::Builder::new().name("signals".into()).spawn(move || {
            let mut sig = 0;
            libc::sigwait(&set, &mut sig);
            kwin.unload_script();
            std::process::exit(0);
        })?;
    }
    Ok(())
}

/// The guest swaps Win and Ctrl in xkb (`ctrl:swap_lwin_lctl`, so the Mac's ⌘ key, which
/// reaches the VM as Meta, acts as Ctrl). The host already sends ⌘ as KEY_LEFTCTRL, which KWin
/// would then turn into Meta: undo the swap for injected keys.
fn key_map() -> HashMap<u32, u32> {
    let mut m = HashMap::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut opts = String::new();
    for p in [format!("{home}/.config/kxkbrc"), "/etc/xdg/kxkbrc".to_string()] {
        if let Ok(s) = std::fs::read_to_string(&p) {
            if let Some(l) = s.lines().find(|l| l.trim_start().starts_with("Options=")) {
                opts = l.to_string();
                break;
            }
        }
    }
    if opts.contains("ctrl:swap_lwin_lctl") {
        m.insert(29, 125);
        m.insert(125, 29);
    }
    if opts.contains("ctrl:swap_rwin_rctl") {
        m.insert(97, 126);
        m.insert(126, 97);
    }
    m
}

impl App {
    fn connected(&self) -> bool {
        self.host.is_some() && self.hello
    }

    fn send(&mut self, bytes: Vec<u8>, frame_of: Option<u32>) -> bool {
        let Some((_, tx)) = &self.host else { return false };
        self.stats.0 += 1;
        self.stats.1 += bytes.len() as u64;
        tx.send(Out { bytes, frame_of }).is_ok()
    }

    fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Host(h) => self.on_host(h),
            Ev::WorkspaceSynced(barrier) => self.workspace_synced(barrier),
            Ev::Kwin(json) => self.on_kwin(&json),
            Ev::KwinPolled => self.last_poll = Instant::now(),
            Ev::TrackpadUp => self.trackpad_up(),
            Ev::StreamNode { id, node } => {
                if let Some(w) = self.wins.get(&id) {
                    if w.announced {
                        if self.verbose {
                            eprintln!("deskvm-coherence: window {id} stream node {node}");
                        }
                        self.pw.send(pw::Cmd::Connect { id, node, store: w.store.clone(), gpu: self.host_gpu });
                    }
                }
            }
            Ev::StreamGone { id, why } => {
                if let Some(w) = self.wins.get_mut(&id) {
                    if w.streaming {
                        eprintln!("deskvm-coherence: window {id} ({}) stream ended: {why}", w.info.title);
                        w.streaming = false;
                        self.pw.send(pw::Cmd::Disconnect { id });
                        // Plasma 5.27 ends a window's stream when the window is resized: start a
                        // new one at once (a full Frame follows anyway, the size changed).
                        if w.announced && w.retries < 5 {
                            w.retry_at = Some(Instant::now() + Duration::from_millis(50 + 500 * w.retries as u64));
                            w.retries += 1;
                        }
                    }
                }
            }
            Ev::Renegotiated { id } => {
                if let Some(w) = self.wins.get_mut(&id) {
                    if self.verbose {
                        eprintln!("deskvm-coherence: window {id} stream renegotiated");
                    }
                    // KWin 5.27 renegotiates the size after a resize but only sends frames again
                    // after its stream changes state: pause and resume ours to make it.
                    if !self.k6 {
                        w.kicks = 0;
                        w.kick = Some((Instant::now() + Duration::from_millis(30), 0));
                    }
                }
            }
            Ev::Damage { uuid, done } => {
                let w = self.by_uuid.get(&uuid).and_then(|id| self.wins.get(id));
                match w {
                    Some(w) if w.announced && w.store.lock().unwrap().hires => {
                        self.shot.request(shot::Req { id: w.id, uuid, store: w.store.clone(), stream_generation: None, done: Some(done) })
                    }
                    _ => {
                        let _ = done.try_send(());
                    }
                }
            }
            Ev::Shoot(id) => {
                if let Some(w) = self.wins.get_mut(&id) {
                    w.pic_at = Instant::now();
                    if w.announced {
                        self.shot.request(shot::Req { id, uuid: w.info.uuid.clone(), store: w.store.clone(), stream_generation: None, done: None });
                    }
                }
            }
            Ev::RefreshStream(id) => {
                if let Some(w) = self.wins.get_mut(&id) {
                    if w.announced && w.streaming && self.workspace.is_some() {
                        w.kicks = 0;
                        w.kick = Some((Instant::now(), 0));
                    }
                }
            }
            Ev::HiresOff(id) => {
                if self.hires_ok {
                    self.hires_ok = false;
                    let ids: Vec<u32> = self.wins.values().filter(|w| w.announced).map(|w| w.id).collect();
                    for w in self.wins.values_mut() {
                        w.store.lock().unwrap().hires = false;
                    }
                    // Back to the (1x) window streams.
                    for id in ids {
                        self.stop_stream(id); // also stops the damage calls
                        let w = self.wins.get_mut(&id).unwrap();
                        let uuid = w.info.uuid.clone();
                        w.streaming = true;
                        self.wl.send(wl::Cmd::Stream { id, uuid });
                    }
                }
                let _ = id;
            }
            Ev::Dirty(id) => {
                if let Some(w) = self.wins.get_mut(&id) {
                    w.retries = 0;
                    w.pic_at = Instant::now();
                }
                self.flush(id)
            }
            Ev::GpuFrame(f) => {
                let id = f.id;
                let shown = match self.wins.get_mut(&id) {
                    Some(w) if w.announced && self.host.is_some() && self.hello => {
                        w.retries = 0;
                        w.pic_at = Instant::now();
                        let c = [f.crop.x, f.crop.y, f.crop.w, f.crop.h];
                        self.stats.2 += 1;
                        self.send(proto::gpu_frame(id, f.res, f.size, c, f.opaque, f.serial), None)
                    }
                    _ => false,
                };
                // Nobody to show it: hand the buffer back at once.
                if !shown {
                    self.pw.send(pw::Cmd::Released { id, serial: f.serial });
                }
            }
            Ev::Cursor { w, h, hot, bgra } => {
                use std::hash::{Hash, Hasher};
                let mut hs = std::collections::hash_map::DefaultHasher::new();
                (w, h, hot, &bgra).hash(&mut hs);
                let k = hs.finish() | 1;
                if k != self.last_cursor && self.connected() {
                    self.last_cursor = k;
                    if self.verbose {
                        eprintln!("deskvm-coherence: cursor {w}x{h} hot {},{}", hot.0, hot.1);
                    }
                    // Plasma 5.27 window streams (and their cursor) are 1x: the host takes the
                    // cursor at its own scale, so scale it up (pixel doubling) to keep its size.
                    let k = if self.k6 { 1 } else { self.scale.clamp(1, 4) as u32 };
                    if k > 1 && w > 0 && w * k <= 512 && h * k <= 512 {
                        let (bw, bh) = (w * k, h * k);
                        let mut big = Vec::with_capacity((bw * bh * 4) as usize);
                        for y in 0..bh {
                            let row = &bgra[((y / k) * w * 4) as usize..][..(w * 4) as usize];
                            for x in 0..bw {
                                big.extend_from_slice(&row[((x / k) * 4) as usize..][..4]);
                            }
                        }
                        self.send(proto::cursor_image(bw, bh, hot.0 * k as i32, hot.1 * k as i32, &big), None);
                    } else {
                        self.send(proto::cursor_image(w, h, hot.0, hot.1, &bgra), None);
                    }
                }
            }
            Ev::GuestClipboard(text) => {
                if self.workspace.is_some() { return; }
                if self.last_clip.as_deref() == Some(text.as_str()) {
                    return;
                }
                let first = self.last_clip.is_none();
                self.last_clip = Some(text.clone());
                if self.verbose {
                    eprintln!("deskvm-coherence: guest clipboard ({} bytes){}", text.len(), if first { ", initial" } else { "" });
                }
                if !first && self.connected() {
                    self.send(proto::clipboard(&text), None);
                }
            }
            Ev::DropDone { serial, status } => {
                eprintln!("deskvm-coherence: drop {serial}: status {status}");
                let dir = self.drops.remove(&serial);
                if let (proto::DROP_FOLDER, Some(dir)) = (status, dir) {
                    // Nobody took the files: show where they are.
                    launch(&format!("xdg-open {}", shell_quote(&dir)));
                }
                if self.connected() {
                    self.send(proto::drop_result(serial, status), None);
                }
            }
            Ev::DragOut { serial, uris } => {
                if self.connected() {
                    eprintln!("deskvm-coherence: drag out {serial}: {} files", uris.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).count());
                    self.send(proto::drag_out(serial, &uris), None);
                } else {
                    self.wl.send(wl::Cmd::CatchEnd { serial });
                }
            }
            Ev::Fatal(e) => {
                eprintln!("deskvm-coherence: {e}; exiting (systemd restarts us)");
                self.kwin.unload_script();
                std::process::exit(1);
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some((_, t)) = self.waiting {
            if now.duration_since(t) > Duration::from_millis(300) {
                if self.verbose {
                    eprintln!("deskvm-coherence: no ack from KWin in 300 ms, going on");
                }
                self.waiting = None;
                self.drain_held();
            }
        }
        // KWin script watchdog: it polls every <= 10 s; reload when it stopped (KWin restarted,
        // a D-Bus call failed).
        if now.duration_since(self.last_poll) > Duration::from_secs(30) && now.duration_since(self.script_loaded) > Duration::from_secs(30) {
            eprintln!("deskvm-coherence: KWin script stopped polling; reloading it");
            self.script_loaded = now;
            if let Err(e) = self.kwin.load_script() {
                eprintln!("deskvm-coherence: {e}");
            }
        }
        for w in self.wins.values_mut() {
            if w.refresh_at.is_some_and(|time| time <= now) {
                w.refresh_at = None;
                if w.announced && w.streaming {
                    let generation = w.store.lock().unwrap().frames_in;
                    self.shot.request(shot::Req { id: w.id, uuid: w.info.uuid.clone(),
                        store: w.store.clone(), stream_generation: Some(generation), done: None });
                }
            }
        }
        let due: Vec<u32> = self.wins.values().filter(|w| w.size_check.is_some_and(|t| t <= now)).map(|w| w.id).collect();
        for id in due {
            let w = self.wins.get_mut(&id).unwrap();
            w.size_check = None;
            let size = (w.info.client[2], w.info.client[3]);
            if w.announced && size != w.a_size && size.0 >= 4 && size.1 >= 4 {
                w.a_size = size;
                let cfgs = w.cfgs;
                if self.verbose {
                    eprintln!("deskvm-coherence: WindowSize {id} {}x{} (after {cfgs} configures)", size.0, size.1);
                }
                if self.connected() {
                    self.send(proto::window_size(id, size.0, size.1, cfgs), None);
                }
            }
        }
        let kicks: Vec<(u32, u8)> = self.wins.values().filter_map(|w| w.kick.filter(|k| k.0 <= now).map(|k| (w.id, k.1))).collect();
        for (id, phase) in kicks {
            let w = self.wins.get_mut(&id).unwrap();
            if phase == 0 {
                w.kick = Some((now + Duration::from_millis(100), 1));
                if self.verbose {
                    eprintln!("deskvm-coherence: window {id}: pausing stream");
                }
                self.pw.send(pw::Cmd::Active { id, on: false });
            } else if phase == 1 {
                // Check that pictures came back; KWin may renegotiate twice for one resize.
                w.kick = Some((now + Duration::from_millis(600), 2));
                if self.verbose {
                    eprintln!("deskvm-coherence: window {id}: resuming stream");
                }
                self.pw.send(pw::Cmd::Active { id, on: true });
            } else if w.pic_at < now - Duration::from_millis(600) && w.kicks < 3 && w.streaming {
                w.kicks += 1;
                w.kick = Some((now, 0));
                if self.verbose {
                    eprintln!("deskvm-coherence: window {id}: no picture after the resize; again");
                }
            } else {
                w.kick = None;
            }
        }
        let due: Vec<u32> = self
            .wins
            .values()
            .filter(|w| w.retry_at.is_some_and(|t| t <= now))
            .map(|w| w.id)
            .collect();
        for id in due {
            if let Some(w) = self.wins.get_mut(&id) {
                w.retry_at = None;
                if w.announced && !w.streaming {
                    w.streaming = true;
                    self.wl.send(wl::Cmd::Stream { id, uuid: w.info.uuid.clone() });
                }
            }
        }
        if self.verbose && now.duration_since(self.stats.3) > Duration::from_secs(10) {
            if self.stats.0 > 0 {
                eprintln!("deskvm-coherence: sent {} messages, {} bytes ({} frames) in the last 10 s", self.stats.0, self.stats.1, self.stats.2);
            }
            self.stats = (0, 0, 0, now);
        }
    }

    // ---- host ----

    fn on_host(&mut self, ev: transport::Event) {
        use transport::Event;
        match ev {
            Event::Connected { gen, tx } => {
                self.host = Some((gen, tx));
                self.hello = false;
            }
            Event::Disconnected { gen } => {
                if self.host.as_ref().map(|h| h.0) != Some(gen) { return; }
                self.host = None;
                self.hello = false;
                if let Some(w) = self.workspace.as_mut() { w.disconnect(); }
                self.set_apps(false, false);
                self.release_all();
            }
            Event::FrameWritten { gen, id } => {
                if self.host.as_ref().map(|h| h.0) != Some(gen) {
                    return;
                }
                if let Some(w) = self.wins.get_mut(&id) {
                    w.in_flight = false;
                }
                self.flush(id);
            }
            Event::Msg { gen, msg } => {
                if self.host.as_ref().map(|h|h.0) == Some(gen) { self.on_msg(msg); }
            }
        }
    }

    fn on_msg(&mut self, m: HostMsg) {
        if self.workspace.is_some() && !matches!(&m, HostMsg::Hello { .. } | HostMsg::SetMode { .. } | HostMsg::Workspace(_)) { return; }
        if self.verbose && !matches!(m, HostMsg::PointerMove { .. } | HostMsg::Workspace(_) | HostMsg::GpuDone { .. }) {
            match &m {
                HostMsg::Clipboard { text } => eprintln!("deskvm-coherence: host Clipboard ({} bytes)", text.len()),
                m => eprintln!("deskvm-coherence: host {m:?}"),
            }
        }
        match m {
            HostMsg::Hello { version, scale } => {
                if version != proto::VERSION {
                    eprintln!("deskvm-coherence: host protocol version {version}, ours {}", proto::VERSION);
                }
                self.scale = scale.clamp(1, 4) as i32;
                self.host_gpu = version >= 3;
                self.hello = true;
                self.last_cursor = 0; // a new host has no cursor yet
            }
            HostMsg::Workspace(request) => self.workspace_request(request),
            HostMsg::SetMode { apps } => {
                if !apps {
                    if let Some(w) = self.workspace.as_mut() { w.disconnect(); }
                }
                self.set_apps(apps, true);
            }
            HostMsg::GpuDone { id, serial } => self.pw.send(pw::Cmd::Released { id, serial }),
            HostMsg::Clipboard { text } => {
                if self.last_clip.as_deref() != Some(text.as_str()) {
                    self.last_clip = Some(text.clone());
                    self.wl.send(wl::Cmd::SetClipboard(text));
                }
            }
            HostMsg::Configure { id, w, h } => {
                if let Some(win) = self.wins.get_mut(&id) {
                    // Report back if the window does not end up at this size (the app keeps a
                    // minimum, KWin keeps it on screen, a resize got lost).
                    win.a_size = (w, h);
                    win.cfgs += 1;
                    win.size_check = Some(Instant::now() + Duration::from_millis(400));
                }
                if let Some(win) = self.wins.get(&id) {
                    if !win.info.popup {
                        let c = win.info.client;
                        if c[2] != w || c[3] != h {
                            // The decoration around the content, as we know it (the script's own
                            // guess is wrong for Xwayland windows on Plasma 5.27).
                            let (f, c) = (win.info.frame, win.info.client);
                            self.command(json!({"op": "resize", "id": win.info.uuid, "w": w.max(1), "h": h.max(1), "dw": f[2] - c[2], "dh": f[3] - c[3]}));
                        }
                    }
                }
            }
            HostMsg::CloseRequest { id } => {
                if let Some(win) = self.wins.get(&id) {
                    self.command(json!({"op": "close", "id": win.info.uuid}));
                }
            }
            HostMsg::Focus { id, focused } => {
                if focused {
                    if let Some(win) = self.wins.get(&id) {
                        if !win.info.popup {
                            let uuid = win.info.uuid.clone();
                            self.activate(&uuid);
                        }
                    }
                }
            }
            HostMsg::Launch { command } => launch(&command),
            HostMsg::DragOutEnd { serial } => self.wl.send(wl::Cmd::CatchEnd { serial }),
            m @ (HostMsg::Key { .. }
            | HostMsg::PointerMove { .. }
            | HostMsg::Button { .. }
            | HostMsg::Scroll { .. }
            | HostMsg::DropFiles { .. }
            | HostMsg::DragProbe { .. }) => {
                if self.waiting.is_some() {
                    self.held.push_back(Held { msg: m, prepared: false });
                } else {
                    self.input(m, false);
                }
            }
            HostMsg::PointerLeave { .. } => {}
            HostMsg::Unknown { ty } => eprintln!("deskvm-coherence: unknown host message type {ty}"),
        }
    }

    /// Queue a script command; returns its sequence number (the script acks it).
    fn command(&mut self, mut c: Value) -> u64 {
        self.seq += 1;
        c["seq"] = json!(self.seq);
        if self.verbose {
            eprintln!("deskvm-coherence: KWin command {c}");
        }
        self.kwin.send(c);
        self.seq
    }

    fn activate(&mut self, uuid: &str) {
        self.command(json!({"op": "activate", "id": uuid}));
        self.active = uuid.to_string();
        self.bump_stack(uuid);
    }

    fn bump_stack(&mut self, uuid: &str) {
        let top = self.wins.values().filter(|w| !w.info.shell).map(|w| w.info.stack).max().unwrap_or(0);
        if let Some(id) = self.by_uuid.get(uuid) {
            if let Some(w) = self.wins.get_mut(id) {
                if w.info.stack < top || w.info.stack == 0 {
                    w.info.stack = top + 1;
                }
            }
        }
    }

    /// Is `a` the window `b` or one of its transients (dialogs, popups)?
    fn is_family(&self, a: &str, b: &str) -> bool {
        let mut cur = a.to_string();
        for _ in 0..16 {
            if cur == b {
                return true;
            }
            let Some(w) = self.by_uuid.get(&cur).and_then(|id| self.wins.get(id)) else { return false };
            if w.info.parent.is_empty() {
                return false;
            }
            cur = w.info.parent.clone();
        }
        false
    }

    /// The topmost window at a global point (any window, panels included).
    fn top_at(&self, x: f64, y: f64) -> Option<&Win> {
        self.wins
            .values()
            .filter(|w| !w.info.minimized)
            .filter(|w| {
                let f = w.info.frame;
                x >= f[0] as f64 && y >= f[1] as f64 && x < (f[0] + f[2]) as f64 && y < (f[1] + f[3]) as f64
            })
            .max_by_key(|w| w.info.stack)
    }

    /// Before the pointer acts on window `id` at a global point, make sure KWin has it on top
    /// there. Returns the command's sequence number when one was needed.
    fn ensure_top(&mut self, id: u32, x: f64, y: f64, press: bool) -> Option<u64> {
        let w = self.wins.get(&id)?;
        if w.info.popup {
            return None;
        }
        let uuid = w.info.uuid.clone();
        let top = self.top_at(x, y)?;
        if top.id == id || top.info.shell || self.is_family(&top.info.uuid, &uuid) {
            return None;
        }
        if !press && !self.can_raise {
            return None; // KWin 5.27 cannot raise without activating; wait for the click
        }
        let seq = self.command(json!({"op": "raise", "id": uuid}));
        self.bump_stack(&uuid);
        Some(seq)
    }

    fn input(&mut self, m: HostMsg, prepared: bool) {
        match m {
            HostMsg::PointerMove { id, x, y } => {
                let Some(w) = self.wins.get(&id) else { return };
                let c = w.info.client;
                let (gx, gy) = (c[0] as f64 + x, c[1] as f64 + y);
                self.pointer = Some((id, gx, gy));
                // Held while a trackpad gesture is under way (no restacking either), unless a
                // button is down (a drag).
                let moved = self.guest_pointer.is_none_or(|(x, y)| (x - gx).abs() >= MOVE_MIN || (y - gy).abs() >= MOVE_MIN);
                if self.buttons_down.is_empty() && self.trackpad.as_ref().is_some_and(|t| t.hold_pointer(moved)) {
                    self.pointer_held |= moved;
                    return;
                }
                if !prepared && self.buttons_down.is_empty() {
                    if let Some(seq) = self.ensure_top(id, gx, gy, false) {
                        self.wait(seq, m);
                        return;
                    }
                }
                self.wl.send(wl::Cmd::Motion { x: gx, y: gy });
                self.guest_pointer = Some((gx, gy));
                if let Some(t) = &self.trackpad {
                    t.placed();
                }
            }
            HostMsg::Button { id, button, pressed } => {
                // A click while the trackpad's fingers are down lifts them first and waits
                // (trackpad_up); the held pointer move goes before it.
                if self.trackpad.as_ref().is_some_and(|t| t.lift_for_input()) {
                    self.waiting = Some((TRACKPAD_WAIT, Instant::now()));
                    self.held.push_front(Held { msg: m, prepared });
                    return;
                }
                if pressed {
                    if !self.buttons_down.insert(button) {
                        return;
                    }
                    if !prepared {
                        if let Some((pid, gx, gy)) = self.pointer {
                            let target = if self.wins.contains_key(&id) { id } else { pid };
                            if let Some(seq) = self.ensure_top(target, gx, gy, true) {
                                self.buttons_down.remove(&button);
                                self.wait(seq, m);
                                return;
                            }
                        }
                    }
                } else if !self.buttons_down.remove(&button) {
                    return;
                }
                self.wl.send(wl::Cmd::Button { button, pressed });
            }
            HostMsg::DropFiles { serial, id, x, y, uris } => {
                self.guest_pointer = None;
                let Some((gx, gy)) = self.global(id, x, y) else {
                    if self.connected() {
                        self.send(proto::drop_result(serial, proto::DROP_FAILED), None);
                    }
                    return;
                };
                // The window the files were dropped on must be the one under the point.
                if !prepared && id != 0 {
                    if let Some(seq) = self.ensure_top(id, gx, gy, true) {
                        self.wait(seq, HostMsg::DropFiles { serial, id, x, y, uris });
                        return;
                    }
                }
                if let Some(dir) = uris.lines().find_map(|l| l.trim().strip_prefix("file://")).and_then(|p| p.rsplit_once('/')) {
                    self.drops.insert(serial, uri_unescape(dir.0));
                }
                self.wl.send(wl::Cmd::Drop { serial, x: gx, y: gy, uris, screen: self.screen() });
            }
            HostMsg::DragProbe { serial, id, x, y } => {
                self.guest_pointer = None;
                if let Some((gx, gy)) = self.global(id, x, y) {
                    let (sw, sh) = self.screen();
                    let (gx, gy) = if sw > 0 && sh > 0 { (gx.clamp(0.0, sw as f64 - 1.0), gy.clamp(0.0, sh as f64 - 1.0)) } else { (gx, gy) };
                    self.wl.send(wl::Cmd::Catch { serial, x: gx, y: gy });
                }
            }
            HostMsg::Scroll { id, dx, dy, phase, momentum, precise } => {
                // A trackpad gesture (it has phases) goes to the virtual touchpad, so apps get
                // finger scrolling; wheels and older hosts keep fake-input axis events. The
                // fingers move less for apps that multiply touchpad scrolling, so every app
                // scrolls as far as the Mac would.
                if let Some(t) = self.trackpad.as_ref().filter(|t| precise && (phase | momentum) != 0 && t.ready()) {
                    // KWin scrolls the window under the guest pointer, which stays put while
                    // the fingers are down. A new gesture goes to the Mac window under the Mac
                    // pointer (placing the guest pointer brings it to the top there). Xwayland
                    // clients take scrolling as X11 steps, which the engines scale their own
                    // way: gain 1.
                    let gain = if t.continuing(trackpad::new_gesture(phase)) {
                        self.gesture_gain
                    } else {
                        let window = self.pointer.map_or(id, |(pid, ..)| pid);
                        let target = self.wins.get(&window).or_else(|| self.wins.get(&id));
                        let pid = target.filter(|w| w.info.x11 == 0).map_or(0, |w| w.info.pid);
                        self.gesture_elsewhere = self.gesture_window.is_some_and(|w| w != window);
                        self.gesture_window = Some(window);
                        *self.gains.entry(pid).or_insert_with(|| trackpad::engine_gain(pid))
                    };
                    self.gesture_gain = gain;
                    t.send(trackpad::Cmd::Scroll { dx: dx / gain, dy: dy / gain, phase, momentum, elsewhere: self.gesture_elsewhere });
                    return;
                }
                if dy != 0.0 {
                    self.wl.send(wl::Cmd::Axis { axis: 0, value: dy });
                }
                if dx != 0.0 {
                    self.wl.send(wl::Cmd::Axis { axis: 1, value: dx });
                }
            }
            HostMsg::Key { id, code, pressed } => {
                if !prepared && pressed {
                    if let Some(w) = self.wins.get(&id) {
                        let uuid = w.info.uuid.clone();
                        if !w.info.popup && !self.is_family(&self.active.clone(), &uuid) {
                            let seq = self.command(json!({"op": "activate", "id": uuid}));
                            self.active = uuid.clone();
                            self.bump_stack(&uuid);
                            self.wait(seq, m);
                            return;
                        }
                    }
                }
                // Drop unbalanced presses/releases: a stuck modifier turns typing into shortcuts.
                if pressed && !self.keys_down.insert(code) || !pressed && !self.keys_down.remove(&code) {
                    return;
                }
                let code = *self.key_map.get(&code).unwrap_or(&code);
                self.wl.send(wl::Cmd::Key { code, pressed });
            }
            _ => {}
        }
    }

    /// The screen's size in logical units (from KWin), or (0, 0) before any window is known.
    fn screen(&self) -> (i32, i32) {
        self.wins.values().map(|w| (w.info.screen[0], w.info.screen[1])).max().unwrap_or((0, 0))
    }

    /// A host point in global logical coordinates: window `id`'s content-local point, or for
    /// id 0 a fraction of the screen.
    fn global(&self, id: u32, x: f64, y: f64) -> Option<(f64, f64)> {
        if id == 0 {
            let (w, h) = self.screen();
            return (w > 0 && h > 0).then(|| (x.clamp(0.0, 1.0) * w as f64, y.clamp(0.0, 1.0) * h as f64));
        }
        let c = self.wins.get(&id)?.info.client;
        Some((c[0] as f64 + x, c[1] as f64 + y))
    }

    fn wait(&mut self, seq: u64, m: HostMsg) {
        self.waiting = Some((seq, Instant::now()));
        self.held.push_front(Held { msg: m, prepared: true });
    }

    fn drain_held(&mut self) {
        while self.waiting.is_none() {
            let Some(h) = self.held.pop_front() else { break };
            self.input(h.msg, h.prepared);
        }
    }

    /// The trackpad's fingers lifted: redo a held pointer move (it may restack windows), then
    /// let a click that waited for the lift go.
    fn trackpad_up(&mut self) {
        let waited = matches!(self.waiting, Some((TRACKPAD_WAIT, _)));
        if waited {
            self.waiting = None;
        }
        if std::mem::take(&mut self.pointer_held) {
            if let Some((id, gx, gy)) = self.pointer {
                if let Some(c) = self.wins.get(&id).map(|w| w.info.client) {
                    let m = HostMsg::PointerMove { id, x: gx - c[0] as f64, y: gy - c[1] as f64 };
                    if self.waiting.is_none() {
                        self.held.push_front(Held { msg: m, prepared: false });
                    } else if !self.held.iter().any(|h| matches!(h.msg, HostMsg::PointerMove { .. })) {
                        // Behind another wait; a newer move already queued supersedes this one.
                        self.held.push_back(Held { msg: m, prepared: false });
                    }
                }
            }
        }
        if waited || self.waiting.is_none() {
            self.drain_held();
        }
    }

    fn release_all(&mut self) {
        if let Some(t) = &self.trackpad {
            t.send(trackpad::Cmd::Lift);
        }
        self.pointer_held = false;
        for code in std::mem::take(&mut self.keys_down) {
            let code = *self.key_map.get(&code).unwrap_or(&code);
            self.wl.send(wl::Cmd::Key { code, pressed: false });
        }
        for b in std::mem::take(&mut self.buttons_down) {
            self.wl.send(wl::Cmd::Button { button: b, pressed: false });
        }
        self.held.clear();
        self.waiting = None;
    }

    // ---- KWin ----

    fn on_kwin(&mut self, json: &str) {
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            eprintln!("deskvm-coherence: bad event from KWin script: {json}");
            return;
        };
        match v.get("t").and_then(Value::as_str).unwrap_or("") {
            "hello" => {
                self.can_raise = v.get("raise").and_then(Value::as_bool).unwrap_or(false);
                self.k6 = v.get("k6").and_then(Value::as_bool).unwrap_or(false);
                self.last_poll = Instant::now();
                eprintln!(
                    "deskvm-coherence: KWin script running (Plasma {}, raise without activate: {})",
                    if v.get("k6").and_then(Value::as_bool).unwrap_or(false) { "6" } else { "5" },
                    self.can_raise
                );
            }
            "all" => {
                let list: Vec<Info> = v
                    .get("ws")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Info::from_json).collect())
                    .unwrap_or_default();
                let keep: HashSet<String> = list.iter().map(|i| i.uuid.clone()).collect();
                let gone: Vec<String> = self.by_uuid.keys().filter(|u| !keep.contains(*u)).cloned().collect();
                for u in gone {
                    self.remove(&u);
                }
                for i in list {
                    self.upsert(i);
                }
                self.sync();
            }
            "window" => {
                if let Some(i) = v.get("w").and_then(Info::from_json) {
                    self.upsert(i);
                    self.sync();
                }
            }
            "removed" => {
                if let Some(u) = v.get("id").and_then(Value::as_str) {
                    self.remove(u);
                    self.sync();
                }
            }
            "moveStart" => {
                let id = v.get("id").and_then(Value::as_str).and_then(|u| self.by_uuid.get(u)).copied();
                // Top-level windows only: the guest places child windows (WindowMove).
                if let Some(w) = id.and_then(|id| self.wins.get(&id)) {
                    if self.apps && self.connected() && w.announced && !w.info.popup && w.a_parent == 0 {
                        if self.verbose {
                            eprintln!("deskvm-coherence: window {} move started: the Mac drags it", w.id);
                        }
                        self.send(proto::window_drag(w.id), None);
                    }
                }
            }
            "active" => {
                self.active = v.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                if self.verbose {
                    eprintln!("deskvm-coherence: KWin active window {:?}", self.by_uuid.get(&self.active));
                }
            }
            "stack" => {
                if let Some(a) = v.get("s").and_then(Value::as_array) {
                    for e in a {
                        let (Some(u), Some(s)) = (e.get(0).and_then(Value::as_str), e.get(1).and_then(Value::as_i64)) else { continue };
                        if let Some(w) = self.by_uuid.get(u).and_then(|id| self.wins.get_mut(id)) {
                            w.info.stack = s;
                        }
                    }
                }
            }
            "ack" => {
                if self.verbose {
                    eprintln!("deskvm-coherence: KWin ack {:?}", v.get("seqs"));
                }
                if let (Some((seq, _)), Some(a)) = (self.waiting, v.get("seqs").and_then(Value::as_array)) {
                    if a.iter().any(|x| x.as_u64() == Some(seq)) {
                        self.waiting = None;
                        self.drain_held();
                    }
                }
            }
            _ => {}
        }
        self.refresh_kids();
    }

    /// Give each window's store the rects of the popups drawn into its stream (all popups below it).
    fn refresh_kids(&mut self) {
        let mut kids: HashMap<u32, Geo> = HashMap::new();
        for w in self.wins.values().filter(|w| w.info.popup) {
            let mut at = self.parent_of(&w.info);
            for _ in 0..16 {
                let Some(p) = at else { break };
                kids.entry(p).or_default().add_kid(w.info.client, w.info.frame, w.info.buffer);
                at = self.wins.get(&p).filter(|x| x.info.popup).and_then(|x| self.parent_of(&x.info));
            }
        }
        for w in self.wins.values() {
            let k = kids.get(&w.id).map(|g| g.kids).unwrap_or_default();
            let mut s = w.store.lock().unwrap();
            if s.geo.kids != k {
                s.geo.kids = k;
            }
        }
    }

    fn upsert(&mut self, mut info: Info) {
        if !self.k6 && !x11_client(&mut info) {
            // Mid-move the X server may lag KWin: keep the decoration we last knew.
            if let Some(old) = self.by_uuid.get(&info.uuid).and_then(|id| self.wins.get(id)).map(|w| (w.info.frame, w.info.client)) {
                let (of, oc) = old;
                if oc != of {
                    let f = info.frame;
                    info.client = [f[0] + oc[0] - of[0], f[1] + oc[1] - of[1], f[2] - (of[2] - oc[2]), f[3] - (of[3] - oc[3])];
                }
            }
        }
        if let Some(id) = self.by_uuid.get(&info.uuid) {
            if let Some(w) = self.wins.get_mut(id) {
                w.info = info;
                let mut s = w.store.lock().unwrap();
                s.geo = Geo { client: w.info.client, frame: w.info.frame, buffer: w.info.buffer, kids: s.geo.kids };
            }
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        if self.verbose {
            eprintln!("deskvm-coherence: KWin window {id} {info:?}");
        }
        self.by_uuid.insert(info.uuid.clone(), id);
        self.wins.insert(
            id,
            Win {
                id,
                info,
                announced: false,
                a_title: String::new(),
                a_parent: 0,
                a_pos: (0, 0),
                a_hints: [0; 4],
                a_size: (0, 0),
                cfgs: 0,
                size_check: None,
                min_sent: false,
                a_flags: 0,
                a_max: false,
                zoomed_at: None,
                store: Arc::new(Mutex::new(Store::new(self.scale))),
                in_flight: false,
                streaming: false,
                retry_at: None,
                retries: 0,
                kick: None,
                kicks: 0,
                pic_at: Instant::now(),
                refresh_at: None,
            },
        );
    }

    fn remove(&mut self, uuid: &str) {
        let Some(id) = self.by_uuid.remove(uuid) else { return };
        if let Some(w) = self.wins.remove(&id) {
            // A later process may get the same pid.
            if !self.wins.values().any(|o| o.info.pid == w.info.pid) {
                self.gains.remove(&w.info.pid);
            }
            if w.announced {
                self.stop_stream(id);
                if self.connected() {
                    self.send(proto::window_close(id), None);
                }
            }
        }
    }

    /// The mirrored window `info` belongs to (its nearest mirrored transient-for ancestor).
    fn parent_of(&self, info: &Info) -> Option<u32> {
        let mut p = info.parent.clone();
        for _ in 0..16 {
            if p.is_empty() {
                return None;
            }
            let id = *self.by_uuid.get(&p)?;
            let w = self.wins.get(&id)?;
            if self.mirrored(&w.info) {
                return Some(id);
            }
            p = w.info.parent.clone();
        }
        None
    }

    fn mirrored(&self, i: &Info) -> bool {
        // Tiny windows are helpers (wl-clipboard's 1x1 focus window), not something to show.
        // Our own file drag overlays are never shown either.
        if i.shell || i.client[2] < 4 || i.client[3] < 4 || i.pid == std::process::id() {
            return false;
        }
        if i.popup {
            return !i.parent.is_empty();
        }
        i.normal || i.dialog || i.utility || !i.parent.is_empty()
    }

    /// (parent id, kind, position relative to the parent's content) or None if not mirrored now.
    fn placement(&self, w: &Win) -> Option<(u32, u32, (i32, i32))> {
        if !self.mirrored(&w.info) {
            return None;
        }
        let parent = self.parent_of(&w.info);
        if w.info.popup && parent.is_none() {
            return None;
        }
        let kind = if w.info.popup {
            proto::KIND_POPUP
        } else if parent.is_some() {
            proto::KIND_DIALOG
        } else {
            proto::KIND_NORMAL
        };
        let pos = match parent.and_then(|p| self.wins.get(&p)) {
            Some(p) => (w.info.client[0] - p.info.client[0], w.info.client[1] - p.info.client[1]),
            None => (0, 0),
        };
        Some((parent.unwrap_or(0), kind, pos))
    }

    fn depth(&self, w: &Win) -> usize {
        let mut d = 0;
        let mut p = w.info.parent.clone();
        while !p.is_empty() && d < 16 {
            d += 1;
            match self.by_uuid.get(&p).and_then(|id| self.wins.get(id)) {
                Some(x) => p = x.info.parent.clone(),
                None => break,
            }
        }
        d
    }

    /// Bring the host's view in line with KWin's windows (Apps mode only).
    fn sync(&mut self) {
        if !self.apps || !self.connected() {
            return;
        }
        let mut order: Vec<(usize, u32)> = self.wins.values().map(|w| (self.depth(w), w.id)).collect();
        order.sort();
        // Closing first, children before parents.
        for &(_, id) in order.iter().rev() {
            let w = &self.wins[&id];
            // A mirrored top-level window the app minimized stays: the Mac minimizes its window.
            let top = self.placement(w).is_some_and(|(p, _, _)| p == 0);
            let want = (!w.info.minimized || (w.announced && top))
                && self.placement(w).is_some_and(|(p, _, _)| p == 0 || self.wins.get(&p).is_some_and(|x| x.announced));
            if w.announced && !want {
                self.unannounce(id, true);
            }
        }
        for &(_, id) in &order {
            let w = &self.wins[&id];
            let Some((parent, kind, pos)) = self.placement(w) else { continue };
            if w.info.minimized && w.announced && parent == 0 {
                // There is no KDE desktop to restore it from in Apps mode: minimize the Mac window
                // (the Dock brings it back) and restore the guest window so its picture stays.
                if !w.min_sent {
                    let uuid = w.info.uuid.clone();
                    if self.verbose {
                        eprintln!("deskvm-coherence: window {id} minimized by the app");
                    }
                    self.send(proto::window_minimize(id), None);
                    self.command(json!({"op": "unminimize", "id": uuid}));
                    self.wins.get_mut(&id).unwrap().min_sent = true;
                }
                continue;
            }
            if !w.info.minimized && w.min_sent {
                self.wins.get_mut(&id).unwrap().min_sent = false;
            }
            let w = &self.wins[&id];
            if w.info.minimized || (parent != 0 && !self.wins.get(&parent).is_some_and(|x| x.announced)) {
                continue;
            }
            if !w.announced {
                self.announce(id, parent, kind, pos);
                continue;
            }
            if w.a_parent != parent {
                // Re-parented (rare): announce again.
                self.unannounce(id, true);
                self.announce(id, parent, kind, pos);
                continue;
            }
            let (title, hints) = (w.info.title.clone(), w.info.hints());
            let flags = if kind == proto::KIND_POPUP { 0 } else { w.info.flags(w.a_flags) };
            // The app's own maximize button (or a double-click on its title bar) zooms the Mac
            // window; the Configure that follows ends the KDE maximize at the Mac's size.
            let wants_zoom = flags & proto::FLAG_OWN_TITLEBAR != 0 && parent == 0 && w.info.maximized && !w.a_max;
            let zoom = wants_zoom && w.zoomed_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            // A zoom held back by the limit is tried again on the window's next change.
            let max_now = w.info.maximized && !(wants_zoom && !zoom);
            if flags != w.a_flags {
                self.send(proto::window_decor(id, flags), None);
            }
            if zoom {
                if self.verbose {
                    eprintln!("deskvm-coherence: window {id} maximized by the app: zoom");
                }
                self.send(proto::window_zoom(id), None);
            }
            let w = self.wins.get_mut(&id).unwrap();
            w.a_flags = flags;
            w.a_max = max_now;
            if zoom {
                w.zoomed_at = Some(Instant::now());
            }
            let w = &self.wins[&id];
            let (t_changed, p_changed, h_changed) = (w.a_title != title, parent != 0 && w.a_pos != pos, w.a_hints != hints);
            if t_changed {
                self.send(proto::window_title(id, &title), None);
            }
            if p_changed {
                self.send(proto::window_move(id, pos.0, pos.1), None);
            }
            if h_changed {
                self.send(proto::size_hints(id, hints), None);
            }
            let w = self.wins.get_mut(&id).unwrap();
            let size = (w.info.client[2], w.info.client[3]);
            if size != w.a_size && w.size_check.is_none() {
                // Let a resize settle (apps resize in steps) before telling the host.
                w.size_check = Some(Instant::now() + Duration::from_millis(150));
            }
            if t_changed && self.workspace.is_some() && kind == 0 && parent == 0 && w.info.managed_browser() {
                w.refresh_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(300));
            }
            w.a_title = title;
            w.a_pos = pos;
            w.a_hints = hints;
        }
    }

    fn announce(&mut self, id: u32, parent: u32, kind: u32, pos: (i32, i32)) {
        let scale = self.scale;
        let w = self.wins.get_mut(&id).unwrap();
        let i = &w.info;
        // Nothing to keep yet: a window announced in full screen gets no flag until it leaves.
        let flags = if kind == proto::KIND_POPUP { 0 } else { i.first_flags() };
        // Open already maximized (an app restoring its last state): zoom the new Mac window.
        let zoom = flags & proto::FLAG_OWN_TITLEBAR != 0 && parent == 0 && i.maximized;
        let msg = proto::window_new(id, i.client[2], i.client[3], &i.title, i.app_id(), parent, pos.0, pos.1, kind, flags);
        let hints = i.hints();
        if self.verbose {
            eprintln!("deskvm-coherence: WindowNew {id} {}x{} {:?} app={} parent={parent} pos={pos:?} kind={kind} flags={flags}", i.client[2], i.client[3], i.title, i.app_id());
        }
        w.announced = true;
        // A static Firefox document can update its title while the initial
        // PipeWire picture is still black. Ask KWin for the current window
        // without sending the page a mouse or keyboard event.
        if self.workspace.is_some() && kind == 0 && parent == 0 && i.managed_browser() {
            w.refresh_at = Some(Instant::now() + Duration::from_millis(300));
        }
        w.a_title = i.title.clone();
        w.a_parent = parent;
        w.a_pos = pos;
        w.a_hints = hints;
        w.a_size = (i.client[2], i.client[3]);
        w.size_check = None;
        w.cfgs = 0; // a new host window has sent no Configure yet
        w.min_sent = false;
        w.a_flags = flags;
        w.a_max = w.info.maximized;
        w.zoomed_at = zoom.then(Instant::now);
        w.in_flight = false;
        w.retries = 0;
        let mut st = Store::new(scale);
        st.geo = Geo { client: w.info.client, frame: w.info.frame, buffer: w.info.buffer, kids: Default::default() };
        // Plasma 5.27 streams windows at 1x: take the pictures from screenshots (shot.rs) when
        // KWin says the window changed (the script's `Damage`); no stream at all.
        let hires = !self.k6 && scale > 1 && self.hires_ok;
        st.hires = hires;
        w.store = Arc::new(Mutex::new(st));
        w.streaming = true;
        let uuid = w.info.uuid.clone();
        let store = w.store.clone();
        self.send(msg, None);
        if zoom {
            self.send(proto::window_zoom(id), None);
        }
        if hints != [0; 4] {
            self.send(proto::size_hints(id, hints), None);
        }
        if hires {
            self.kwin.send(serde_json::json!({"op": "damage", "id": uuid.clone(), "on": true}));
            self.shot.request(shot::Req { id, uuid: uuid.clone(), store, stream_generation: None, done: None });
        }
        // On 5.27 at 2x the stream still carries the cursor (pictures come from shot.rs).
        self.wl.send(wl::Cmd::Stream { id, uuid });
    }

    fn unannounce(&mut self, id: u32, tell: bool) {
        self.stop_stream(id);
        if let Some(w) = self.wins.get_mut(&id) {
            w.announced = false;
            w.in_flight = false;
            w.retry_at = None;
        }
        if tell && self.connected() {
            self.send(proto::window_close(id), None);
        }
    }

    fn stop_stream(&mut self, id: u32) {
        if let Some(w) = self.wins.get_mut(&id) {
            w.streaming = false;
            if !self.k6 {
                self.kwin.send(serde_json::json!({"op": "damage", "id": w.info.uuid.clone(), "on": false}));
            }
        }
        self.wl.send(wl::Cmd::Unstream { id });
        self.pw.send(pw::Cmd::Disconnect { id });
    }

    fn set_apps(&mut self, on: bool, tell: bool) {
        if on {
            if !self.apps {
                eprintln!("deskvm-coherence: Apps mode on");
                // A locked KDE screen would take all input, and nobody can unlock it from the Mac.
                unlock_session();
                if self.inhibit.is_none() {
                    self.inhibit = self.kwin.inhibit();
                }
            }
            self.apps = true;
            // Minimized windows have no picture; in Apps mode there is no KDE desktop to restore
            // them from, so bring them back.
            let mins: Vec<String> = self
                .wins
                .values()
                .filter(|w| w.info.minimized && !w.info.popup && self.mirrored(&w.info))
                .map(|w| w.info.uuid.clone())
                .collect();
            for u in mins {
                self.command(json!({"op": "unminimize", "id": u}));
            }
            self.sync();
        } else {
            if self.apps {
                eprintln!("deskvm-coherence: Apps mode off");
            }
            if let Some(c) = self.inhibit.take() {
                self.kwin.uninhibit(c);
            }
            if let Some(t) = &self.trackpad {
                t.send(trackpad::Cmd::Lift);
            }
            self.pointer_held = false;
            self.apps = false;
            let ids: Vec<u32> = self.wins.values().filter(|w| w.announced).map(|w| w.id).collect();
            for id in ids {
                self.unannounce(id, tell);
            }
        }
    }

    /// Send the window's next Frame if it has new pixels and the last one has been written.
    fn flush(&mut self, id: u32) {
        let Some(w) = self.wins.get_mut(&id) else { return };
        if !w.announced || w.in_flight || self.host.is_none() || !self.hello {
            return;
        }
        let t0 = Instant::now();
        let mut st = w.store.lock().unwrap();
        let msg = st.encode(id);
        let rects: Vec<(i32, i32, i32, i32)> = if self.verbose { st.last_rects.iter().take(6).map(|r| (r.x, r.y, r.w, r.h)).collect() } else { Vec::new() };
        drop(st);
        let Some(msg) = msg else { return };
        w.in_flight = true;
        if self.verbose {
            eprintln!("deskvm-coherence: Frame {id} {} bytes {rects:?}, encode {:.1} ms", msg.len(), t0.elapsed().as_secs_f64() * 1000.0);
        }
        self.stats.2 += 1;
        if !self.send(msg, Some(id)) {
            if let Some(w) = self.wins.get_mut(&id) {
                w.in_flight = false;
            }
        }
    }
}

/// One shell word.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A file URI's path with its %XX escapes decoded (bytes that are not UTF-8 stay escaped).
fn uri_unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Unlock this user's graphical (Wayland) login sessions, as `loginctl unlock-session` does.
fn unlock_session() {
    let uid = unsafe { libc::getuid() };
    let out = std::process::Command::new("loginctl").args(["show-user", &uid.to_string(), "-p", "Sessions", "--value"]).output();
    let Ok(out) = out else { return };
    for s in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        let t = std::process::Command::new("loginctl").args(["show-session", s, "-p", "Type", "-p", "LockedHint"]).output();
        let Ok(t) = t else { continue };
        let t = String::from_utf8_lossy(&t.stdout);
        if t.contains("Type=wayland") && t.contains("LockedHint=yes") {
            eprintln!("deskvm-coherence: unlocking session {s} for Apps mode");
            let _ = std::process::Command::new("loginctl").args(["unlock-session", s]).status();
        }
    }
}

/// Start a program in the KDE session: its own transient systemd scope (like KDE's launcher),
/// so it outlives this service, with the session's environment.
fn launch(command: &str) {
    let have_systemd_run = std::path::Path::new("/usr/bin/systemd-run").exists();
    let mut cmd = if have_systemd_run {
        let mut c = std::process::Command::new("systemd-run");
        c.args(["--user", "--scope", "--quiet", "--collect", "--slice=app.slice", "--", "sh", "-c", command]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.stdin(std::process::Stdio::null());
    match cmd.spawn() {
        Ok(mut child) => {
            let pid = child.id();
            eprintln!("deskvm-coherence: launched pid {pid}: {command}");
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("deskvm-coherence: launch {command:?}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_paths_unescape_and_quote() {
        assert_eq!(uri_unescape("/home/u/Downloads/DeskVM/20261216-031500"), "/home/u/Downloads/DeskVM/20261216-031500");
        assert_eq!(uri_unescape("/home/u/a%20b/%D7%A9%D7%9C%D7%95%D7%9D"), "/home/u/a b/שלום");
        // A lone or broken escape stays as it was.
        assert_eq!(uri_unescape("/x/100%"), "/x/100%");
        assert_eq!(uri_unescape("/x/%zz"), "/x/%zz");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }
}
