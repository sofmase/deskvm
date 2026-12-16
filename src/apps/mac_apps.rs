//! Only the personal VM's Apps-mode connection comes through here. The VM, clipboard,
//! and authority to launch guest programs stay in DeskVM. AppKit windows live in one
//! regular Mac process per (machine-id, desktop id). No public presenter socket.
use super::*;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

mod bundle;
mod launch;
mod mach;
mod presenter;
mod personal_ui;
pub(crate) use personal_ui::{browser_site, start_manifest, new_name, choose_template, save_definition, save_document};
pub(crate) use personal_ui::{open_personal, personal_dialog, save_personal, save_template_dialog, reopen, personal_label, creating, preparing, skip_open, menu_command};
use bundle::Identity;
pub(crate) use bundle::catalog;
pub(crate) use launch::{add, ready, cancel, control, failed, focus_command, idle_toggle, menu, tick};
pub(crate) use presenter::run_bundle;
pub(super) use presenter::{native_shortcut, remember};
static PRESENTER: OnceLock<String> = OnceLock::new();
pub(super) fn is_presenter() -> bool {
    PRESENTER.get().is_some()
}

#[derive(Serialize, Deserialize)]
enum Request {
    List,
    Front,
    Resize(u32, f64, f64),
    Png(u32, PathBuf),
    Cursor(PathBuf),
    Stats,
    Shortcut(String),
    /// Test hook (DESKVM_UI_TEST): drop Mac files on window id at x, y, as Finder would.
    Drop(u32, f64, f64, Vec<PathBuf>),
}

fn write_packet(s: &mut UnixStream, bytes: &[u8]) -> std::io::Result<()> {
    s.write_all(&(bytes.len() as u32).to_le_bytes())?;
    s.write_all(bytes)
}

fn read_packet(s: &mut UnixStream) -> Option<Vec<u8>> {
    let mut header = [0; 4];
    s.read_exact(&mut header).ok()?;
    let len = u32::from_le_bytes(header) as usize;
    if len > 4 << 20 {
        return None;
    }
    let mut buf = vec![0; len];
    s.read_exact(&mut buf).ok()?;
    Some(buf)
}

struct Client {
    vm: String,
    app: String,
    pid: i32,
    stream: UnixStream,
    control: Mutex<UnixStream>,
}

impl Client {
    fn request(&self, op: Request) -> Option<String> {
        let mut socket = self.control.lock().ok()?;
        static ID: AtomicU64 = AtomicU64::new(0);
        let id = ID.fetch_add(1, Ordering::Relaxed);
        write_packet(&mut socket, &serde_json::to_vec(&(id, op)).ok()?).ok()?;
        // A slow animation can outlive an inspection. Never mistake its late reply
        // for the following command's result or retry an action that may have run.
        loop {
            let (reply, text): (u64, String) = serde_json::from_slice(&read_packet(&mut socket)?).ok()?;
            if reply == id {
                return Some(text);
            }
        }
    }
    fn send(&self, head: &[u8], body: &[u8]) -> bool {
        let mut s = &self.stream;
        s.write_all(head).and_then(|_| s.write_all(body)).is_ok()
    }
}

/// Tell a Mac app's own process what the guest helper can do (file drag).
fn send_caps(c: &Client, caps: u32) {
    let msg = Out::new(HOST_CAPS).u32(caps).done();
    let _ = c.send(&msg[..8], &msg[8..]);
}

#[derive(Default)]
struct Registry {
    connections: HashSet<u64>,
    windows: BTreeMap<(u64, u32), Arc<Client>>,
    /// Open file drag probes of Mac apps' own processes: serial -> (connection, process,
    /// answer forwarded). One per process; the guest's answer goes to that process once.
    probes: HashMap<u32, (u64, i32, bool)>,
}

static LIVE: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
pub(super) fn disconnect(conn: u64) {
    let mut live = LIVE.lock().unwrap();
    live.connections.remove(&conn);
    live.windows.retain(|&(c, _), _| c != conn);
    live.probes.retain(|_, p| p.0 != conn);
}

fn clients(vm: &str) -> Vec<Arc<Client>> {
    let mut seen = HashSet::new();
    LIVE.lock()
        .unwrap()
        .windows
        .values()
        .rev()
        .filter(|c| (vm.is_empty() || c.vm == vm) && seen.insert(c.pid))
        .cloned()
        .collect()
}

fn client(vm: &str, id: u32) -> Option<Arc<Client>> {
    LIVE.lock()
        .unwrap()
        .windows
        .iter()
        .find(|((_, i), c)| *i == id && c.vm == vm)
        .map(|(_, c)| c.clone())
}

pub(super) fn has(vm: &str, id: u32) -> bool {
    client(vm, id).is_some()
}
pub(super) fn count(vm: &str) -> usize {
    LIVE.lock().unwrap().windows.values().filter(|c| c.vm == vm).count()
}
pub(super) fn rows(vm: &str) -> (usize, String) {
    let mut rows = String::new();
    for c in clients(vm) {
        if let Some(list) = c.request(Request::List) {
            if let Some((_, lines)) = list.split_once('\n') {
                rows.push_str(lines);
            }
        }
    }
    (count(vm), rows)
}
pub(super) fn front(vm: &str, app: Option<&str>) -> bool {
    if ops::guest_screen_locked(vm) {
        return false;
    }
    let Some(c) = clients(vm).into_iter().find(|c| app.is_none_or(|a| c.app == a)) else {
        return false;
    };
    activate(c.pid);
    std::thread::spawn(move || {
        if c.request(Request::Front).is_some() {
            // A background manager may lack activation rights after a slow VM boot.
            // Ask Launch Services to reopen only this live, already-registered app.
            objc2::rc::autoreleasepool(|_| {
                if let Some(app) =
                    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(c.pid)
                {
                    if !app.isActive() && !app.isTerminated() {
                        if let Some(url) = app.bundleURL().and_then(|u| u.path()) {
                            let path = PathBuf::from(url.to_string());
                            if path.is_dir()
                                && (path.starts_with(bundle::root()) || path.starts_with(bundle::folder()))
                            {
                                let _ = Command::new("/usr/bin/open")
                                    .arg(path)
                                    .args(["--args", "--focus-only"])
                                    .status();
                            }
                        }
                    }
                }
            });
        }
    });
    true
}

fn activate(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    if let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        if let Some(mtm) = MainThreadMarker::new().filter(|_| !is_presenter()) {
            let manager = NSApplication::sharedApplication(mtm);
            if manager.isActive() {
                manager.yieldActivationToApplication(&running);
            }
        }
        #[allow(deprecated)]
        running.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}

pub(super) fn active_vm() -> Option<String> {
    let all = clients("");
    if all.is_empty() {
        return None;
    }
    let pid = objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()?
        .processIdentifier();
    all.into_iter().find(|c| c.pid == pid).map(|c| c.vm.clone())
}
pub(super) fn resize(vm: &str, id: u32, w: f64, h: f64) -> Option<String> {
    client(vm, id)?.request(Request::Resize(id, w, h))
}
pub(super) fn drop_on(vm: &str, id: u32, x: f64, y: f64, files: &[PathBuf]) -> Option<String> {
    client(vm, id)?.request(Request::Drop(id, x, y, files.to_vec()))
}
pub(super) fn png(vm: &str, id: u32, path: &Path) -> Option<String> {
    client(vm, id)?.request(Request::Png(id, path.into()))
}
pub(super) fn cursor(vm: &str, path: &Path) -> Option<String> {
    clients(vm).first()?.request(Request::Cursor(path.into()))
}
pub(super) fn stats(mut totals: [u64; 5]) -> [u64; 5] {
    for c in clients("") {
        if let Some(s) = c.request(Request::Stats) {
            for (val, n) in totals.iter_mut().zip(s.split_whitespace()) {
                *val += n.parse::<u64>().unwrap_or(0);
            }
        }
    }
    totals
}

pub(super) struct Router {
    conn: u64,
    vm: String,
    scale: u32,
    tx: mpsc::Sender<Vec<u8>>,
    /// The guest helper's CAN_* bits, for the Mac apps' own processes.
    caps: u32,
}

impl Router {
    pub(super) fn vm(&self) -> &str {
        &self.vm
    }

    pub(super) fn new(vm: &str, scale: u32, tx: mpsc::Sender<Vec<u8>>) -> Self {
        Self {
            conn: 0,
            vm: vm.into(),
            scale,
            tx,
            caps: 0,
        }
    }

    /// The guest said what its helper can do: tell this connection's Mac app processes.
    pub(super) fn set_caps(&mut self, caps: u32) {
        self.caps = caps;
        let mut seen = HashSet::new();
        let all: Vec<Arc<Client>> = LIVE
            .lock()
            .unwrap()
            .windows
            .iter()
            .filter(|((c, _), w)| *c == self.conn && seen.insert(w.pid))
            .map(|(_, w)| w.clone())
            .collect();
        for c in all {
            send_caps(&c, caps);
        }
    }
    pub(super) fn connect(&mut self, id: u64) {
        self.conn = id;
        LIVE.lock().unwrap().connections.insert(id);
    }

    fn open(&self, body: &[u8]) -> Option<Arc<Client>> {
        let mut r = In(body);
        let id = r.u32();
        let _size = (r.i32(), r.i32());
        let (title, raw) = (r.str(), r.str());
        let parent = r.u32();
        if [&title, &raw]
            .iter()
            .any(|s| matches!(s.as_str(), "waybar" | "swaybg" | "fuzzel"))
        {
            return None;
        }
        let owner = if parent != 0 { client(&self.vm, parent) } else { None };
        let client = if let Some(c) = owner {
            c
        } else {
            // A child whose parent fell back to DeskVM must stay with that parent.
            if parent != 0 {
                return None;
            }
            let app = bundle::resolve(&self.vm, &raw, &title);
            if let Some(existing) = clients(&self.vm).into_iter().find(|c| c.app == app.id) {
                existing
            } else {
                match self.spawn(app) {
                    Ok(c) => c,
                    Err(e) => {
                        vm_log_name(&self.vm, &format!("Mac app unavailable, using DeskVM window: {e}"));
                        return None;
                    }
                }
            }
        };
        let mut live = LIVE.lock().unwrap();
        if !live.connections.contains(&self.conn) {
            return None;
        }
        live.windows.insert((self.conn, id), client.clone());
        Some(client)
    }

    fn spawn(&self, app: Identity) -> Result<Arc<Client>, String> {
        let exe = bundle::prepare(&self.vm, &app, None)?;
        let (stream, child_in) = UnixStream::pair().map_err(err)?;
        let (control, child_out) = UnixStream::pair().map_err(err)?;
        stream.set_write_timeout(Some(Duration::from_secs(4))).map_err(err)?;
        let timeout = Some(Duration::from_millis(1500));
        control.set_read_timeout(timeout).map_err(err)?;
        control.set_write_timeout(timeout).map_err(err)?;
        let mut command = Command::new(exe);
        if let Some(service) = mach::service() {
            command.env("DESKVM_SURFACES", service);
        }
        let mut child = command
            .args(["--present", &self.vm, &self.scale.to_string()])
            .stdin(Stdio::from(OwnedFd::from(child_in)))
            .stdout(Stdio::from(OwnedFd::from(child_out)))
            .env("DESKVM_ROOT", vms_root())
            .spawn()
            .map_err(err)?;
        let pid = child.id() as i32;
        DispatchQueue::main().exec_async(move || activate(pid));
        let c = Arc::new(Client {
            vm: self.vm.clone(),
            app: app.id.clone(),
            stream,
            control: Mutex::new(control),
            pid,
        });
        send_caps(&c, self.caps);
        let (conn, tx, vm) = (self.conn, self.tx.clone(), self.vm.clone());
        // A weak client reference avoids keeping the presenter alive after its last window closes.
        let weak = Arc::downgrade(&c);
        let mut input = c.stream.try_clone().map_err(err)?;
        std::thread::spawn(move || {
            Self::inputs(&mut input, conn, pid, &vm, &tx);
            drop(input);
            LIVE.lock().unwrap().probes.retain(|_, p| p.1 != pid);
            let _ = child.wait();
            mach::forget(pid);
            if weak.upgrade().is_some() {
                let unexpected = {
                    let mut live = LIVE.lock().unwrap();
                    let before = live.windows.len();
                    live.windows.retain(|_, w| w.pid != pid);
                    before != live.windows.len()
                };
                if unexpected {
                    // Re-enumerate a running guest after an unexpected presenter failure.
                    DispatchQueue::main().exec_async(move || {
                        let vm = STATE.with(|s| s.borrow().conns.get(&conn).map(|c| c.vm.clone()));
                        if vm.is_some_and(|vm| vm_apps_mode(&vm)) {
                            let _ = tx.send(Out::new(SET_MODE).u32(0).done());
                            let _ = tx.send(Out::new(SET_MODE).u32(1).done());
                        }
                    });
                }
            }
        });
        Ok(c)
    }

    fn inputs(input: &mut UnixStream, conn: u64, pid: i32, vm: &str, tx: &mpsc::Sender<Vec<u8>>) {
        // Only presenter input for windows assigned to this PID. Never relay LAUNCH,
        // clipboard, machine control or an id belonging to another guest application.
        // File drag messages pass only while the VM's policy allows that direction.
        loop {
            let mut header = [0; 8];
            if input.read_exact(&mut header).is_err() {
                return;
            }
            let size = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
            let kind = u16::from_le_bytes(header[4..6].try_into().unwrap());
            // A file drag message over its limit is dropped by itself; ordinary input goes on.
            if matches!(kind, DROP_FILES | DRAG_PROBE | DRAG_OUT_END) && size > if kind == DROP_FILES { 1 << 20 } else { 128 } {
                if size > 16 << 20 || std::io::copy(&mut (&mut *input).take(size as u64 - 4), &mut std::io::sink()).is_err() {
                    return;
                }
                continue;
            }
            let max = if kind == DROP_FILES { 1 << 20 } else { 128 };
            if !(8..=max).contains(&size)
                || !matches!(
                    kind,
                    CONFIGURE
                        | CLOSE_REQUEST
                        | FOCUS
                        | KEY
                        | POINTER_MOVE
                        | BUTTON
                        | SCROLL
                        | POINTER_LEAVE
                        | DROP_FILES
                        | DRAG_PROBE
                        | DRAG_OUT_END
                )
            {
                return;
            }
            let mut msg = header.to_vec();
            msg.resize(size + 4, 0);
            if input.read_exact(&mut msg[8..]).is_err() {
                return;
            }
            let (first, second) = (In(&msg[8..]).u32(), In(&msg[12..]).u32());
            let policy = || crate::integrations::for_vm(vm);
            let id = match kind {
                // serial, window id, x, y, files the process copied into the VM
                DROP_FILES if policy().is_some_and(|s| s.file_drag.to_vm()) => second,
                // serial, window id, x, y
                DRAG_PROBE if first != 0 && policy().is_some_and(|s| s.file_drag.from_vm()) => second,
                DROP_FILES | DRAG_PROBE => continue,
                DRAG_OUT_END => {
                    // Only the end of this process's own probe.
                    let mine = {
                        let mut live = LIVE.lock().unwrap();
                        let mine = live.probes.get(&first).is_some_and(|p| p.0 == conn && p.1 == pid);
                        if mine {
                            live.probes.remove(&first);
                        }
                        mine
                    };
                    if mine && tx.send(msg).is_err() {
                        return;
                    }
                    continue;
                }
                _ => first,
            };
            if LIVE
                .lock()
                .unwrap()
                .windows
                .get(&(conn, id))
                .is_some_and(|c| c.pid == pid)
            {
                if kind == DRAG_PROBE {
                    let mut live = LIVE.lock().unwrap();
                    live.probes.retain(|_, p| p.1 != pid);
                    // A serial another process holds is not taken over (random serials).
                    if live.probes.contains_key(&first) {
                        continue;
                    }
                    live.probes.insert(first, (conn, pid, false));
                }
                if kind == FOCUS || (kind == KEY && In(&msg[12..]).u32() == 47) {
                    // Keep Cmd+V immediately after copying synchronized through the host.
                    let (ack, wait) = mpsc::channel();
                    DispatchQueue::main().exec_async(move || {
                        clipboard::tick();
                        let _ = ack.send(());
                    });
                    let _ = wait.recv_timeout(Duration::from_millis(100));
                }
                if tx.send(msg).is_err() {
                    return;
                }
            }
        }
    }

    /// Window `id` of this connection belongs to a Mac app's own process.
    pub(super) fn owns(&self, id: u32) -> bool {
        LIVE.lock().unwrap().windows.contains_key(&(self.conn, id))
    }

    /// Hands the picture of window `id` to its Mac app's process without copying it. False
    /// when that process cannot take one, so the caller sends the pixels instead.
    pub(super) fn picture(&self, id: u32, surface: &Surface) -> bool {
        let pid = LIVE.lock().unwrap().windows.get(&(self.conn, id)).map(|c| c.pid);
        pid.is_some_and(|pid| mach::send(pid, id, surface))
    }

    pub(super) fn route(&self, kind: u16, head: &[u8], body: &[u8]) -> bool {
        if kind == DRAG_OUT {
            // The answer to a Mac app process's probe goes to that process, once; others are
            // answers to DeskVM's own windows.
            let serial = In(body).u32();
            let target = {
                let mut live = LIVE.lock().unwrap();
                match live.probes.get_mut(&serial) {
                    Some(p) if p.0 == self.conn => {
                        let (pid, first) = (p.1, !p.2);
                        p.2 = true;
                        if first { live.windows.values().find(|c| c.pid == pid).cloned() } else { None }
                    }
                    _ => return false,
                }
            };
            if let Some(c) = target && !c.send(head, body) {
                let _ = c.stream.shutdown(std::net::Shutdown::Both);
            }
            return true;
        }
        match kind {
            CURSOR | CURSOR_IMAGE => {
                for c in clients(&self.vm) {
                    c.send(head, body);
                }
                return false;
            }
            WINDOW_NEW | WINDOW_TITLE | WINDOW_SIZE | WINDOW_MINIMIZE | WINDOW_MOVE | FRAME | SIZE_HINTS
            | WINDOW_CLOSE | WINDOW_DECOR | WINDOW_DRAG | WINDOW_ZOOM => (),
            _ => return false,
        }
        let key = (self.conn, In(body).u32());
        if kind == WINDOW_NEW && !LIVE.lock().unwrap().connections.contains(&self.conn) {
            return true;
        }
        let target = if kind == WINDOW_NEW {
            self.open(body)
        } else {
            LIVE.lock().unwrap().windows.get(&key).cloned()
        };
        let Some(c) = target else { return false };
        if !c.send(head, body) {
            let _ = c.stream.shutdown(std::net::Shutdown::Both);
        }
        if kind == WINDOW_CLOSE {
            LIVE.lock().unwrap().windows.remove(&key);
        }
        true
    }
}

// Close the write side even though a reader holds another descriptor for this socket.
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
