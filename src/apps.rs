//! Seamless guest apps: each Wayland toplevel in the guest becomes its own Mac window.
//!
//! The guest compositor (`guest/deskvm-apps`) connects to vsock port 7100. This side accepts the
//! connection, draws the frames it sends into one NSWindow per toplevel, and sends input, resizes
//! and close requests back. Wire protocol v1 is in docs/SEAMLESS-APPS.md.

use super::*;
use objc2_app_kit::{NSCursor, NSImage, NSMenuDelegate, NSTrackingArea, NSTrackingAreaOptions, NSWindowButton, NSWindowOrderingMode, NSWindowTitleVisibility};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingInfo, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSFilePromiseProvider, NSFilePromiseProviderDelegate,
};
use objc2_foundation::NSOperationQueue;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use objc2_core_foundation::{CFDictionary, CFString};
use objc2_io_surface::{
    kIOSurfaceBytesPerElement, kIOSurfaceBytesPerRow, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
    IOSurfaceLockOptions, IOSurfaceRef,
};
use std::collections::HashSet;
use std::io::Read;
use std::os::fd::FromRawFd;

mod status_panel;
pub(crate) mod mac_apps;

pub(crate) const PORT: u32 = 7100;
/// 3: the host shows windows from the guest's GPU buffers (GPU_FRAME, GPU_DONE). 4: file drag
/// (DROP_FILES, DRAG_PROBE, DRAG_OUT_END; DROP_RESULT, DRAG_OUT) and the guest's capabilities in
/// its HELLO.
const VERSION: u32 = 4;
/// Guest HELLO capabilities (version 4).
const CAN_DROP: u32 = 1;
const CAN_DRAG_OUT: u32 = 2;

// Host → guest
const HOST_HELLO: u16 = 100;
const CONFIGURE: u16 = 101;
const CLOSE_REQUEST: u16 = 102;
const FOCUS: u16 = 103;
const KEY: u16 = 104;
const POINTER_MOVE: u16 = 105;
const BUTTON: u16 = 106;
const SCROLL: u16 = 107;
const LAUNCH: u16 = 108;
const POINTER_LEAVE: u16 = 109;
const SET_MODE: u16 = 110;
const CLIPBOARD_TO_GUEST: u16 = 111;
const GPU_DONE: u16 = 113;
const DROP_FILES: u16 = 114;
const DRAG_PROBE: u16 = 115;
const DRAG_OUT_END: u16 = 116;
/// DeskVM to a Mac app's own process only, never to or from a guest: `u32 caps`, the guest
/// helper's CAN_* bits, so that process offers file drag only when the helper can do it.
pub(super) const HOST_CAPS: u16 = 0x7f10;

// Guest → host
const HELLO: u16 = 1;
const WINDOW_NEW: u16 = 2;
const WINDOW_TITLE: u16 = 3;
const FRAME: u16 = 4;
const WINDOW_CLOSE: u16 = 5;
const SIZE_HINTS: u16 = 6;
const CURSOR: u16 = 7;
const WINDOW_MOVE: u16 = 8;
const CLIPBOARD_FROM_GUEST: u16 = 9;
const CURSOR_IMAGE: u16 = 10;
const WINDOW_SIZE: u16 = 11;
const WINDOW_MINIMIZE: u16 = 12;
const GPU_FRAME: u16 = 14;
const WINDOW_DECOR: u16 = 15;
const WINDOW_DRAG: u16 = 16;
const WINDOW_ZOOM: u16 = 17;
/// WindowNew/WindowDecor flags: the app draws its own title bar, so the Mac window hides its own.
const OWN_TITLEBAR: u32 = 1;
const DROP_RESULT: u16 = 18;
const DRAG_OUT: u16 = 19;

// ------------------------------------------------------------------ codec

/// One outgoing message: header plus payload.
pub(crate) struct Out(Vec<u8>);

impl Out {
    fn new(kind: u16) -> Self {
        let mut v = Vec::with_capacity(32);
        v.extend_from_slice(&[0; 4]);
        v.extend_from_slice(&kind.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        Out(v)
    }
    fn u32(mut self, x: u32) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn i32(mut self, x: i32) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn f64(mut self, x: f64) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn str(mut self, s: &str) -> Self {
        self.0.extend_from_slice(&(s.len() as u32).to_le_bytes());
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    fn done(mut self) -> Vec<u8> {
        let len = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&len.to_le_bytes());
        self.0
    }
}

/// Reads fields from one incoming payload; running short yields zeros, which the caller ignores.
struct In<'a>(&'a [u8]);

impl In<'_> {
    fn u32(&mut self) -> u32 {
        if self.0.len() < 4 {
            self.0 = &[];
            return 0;
        }
        let (a, b) = self.0.split_at(4);
        self.0 = b;
        u32::from_le_bytes(a.try_into().unwrap())
    }
    fn i32(&mut self) -> i32 {
        self.u32() as i32
    }
    fn str(&mut self) -> String {
        let n = (self.u32() as usize).min(self.0.len());
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        String::from_utf8_lossy(a).into_owned()
    }
}

// ------------------------------------------------------------------ messages to the main thread

enum Msg {
    /// The guest's protocol version and capabilities (CAN_*).
    Hello(u32, u32),
    /// A file drop finished: 0 an app took the files, 1 the guest opened their folder, 2 failed.
    DropResult { serial: u32, status: u32 },
    /// A guest drag carrying files left a window: its text/uri-list.
    DragOut { serial: u32, uris: String },
    /// In a Mac app's own process: the guest helper's capabilities, from DeskVM.
    Caps(u32),
    /// `parent` 0 = top level; else x, y are points from the parent's content top-left.
    /// kind: 0 normal, 1 dialog, 2 popup/menu/tooltip.
    /// flags: OWN_TITLEBAR.
    New { id: u32, w: i32, h: i32, title: String, app_id: String, parent: u32, x: i32, y: i32, kind: u32, flags: u32 },
    /// The window's flags changed after New.
    Decor { id: u32, flags: u32 },
    /// The app started moving its window (its own title bar): drag the Mac window.
    Drag { id: u32 },
    /// The app maximized a window that has its own title bar: zoom the Mac window.
    Zoom { id: u32 },
    Move { id: u32, x: i32, y: i32 },
    Clip(String),
    Title { id: u32, title: String },
    /// A new frame for this window is waiting in `LATEST`.
    Image { id: u32 },
    Close { id: u32 },
    Hints { id: u32, min: (i32, i32), max: (i32, i32) },
    /// The guest window's content size changed on its own; `cfgs` = our Configures it had seen.
    Size { id: u32, w: i32, h: i32, cfgs: u32 },
    /// The app minimized its window in the guest.
    Minimize { id: u32 },
    Cursor(u32),
    /// The guest's cursor as pixels (BGRA premultiplied, guest pixels); w = 0: hidden.
    CursorImage { w: u32, h: u32, hot: (i32, i32), bgra: Vec<u8> },
    Gone,
}

/// A window's pixels: an IOSurface the reader thread writes damage into and the window's layer
/// shows directly (no full-frame copies; only changed rectangles are written).
#[derive(Clone)]
pub(crate) struct Surface(objc2_core_foundation::CFRetained<IOSurfaceRef>);
// SAFETY: IOSurfaces are made for sharing across threads (and processes); writes are bracketed
// by IOSurfaceLock/Unlock.
unsafe impl Send for Surface {}

/// Windows with a frame not yet shown, with their surface. Only the newest state is shown, so a
/// busy main thread skips frames instead of queueing them.
static LATEST: std::sync::LazyLock<Mutex<HashMap<(u64, u32), Surface>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// The IOSurfaceRef behind a surface, for C APIs.
pub(crate) fn surface_ptr(s: &Surface) -> *const std::ffi::c_void {
    &*s.0 as *const IOSurfaceRef as *const std::ffi::c_void
}

/// Shows a surface as the contents of a layer (main thread).
pub(crate) fn show_on_layer(layer: &AnyObject, s: &Surface, scale: f64) {
    unsafe {
        let _: () = msg_send![layer, setContentsScale: scale];
        let obj = &*s.0 as *const IOSurfaceRef as *const AnyObject;
        let _: () = msg_send![layer, setContents: obj];
    }
}

/// Writes a surface to a 24-bit BMP file (a debugging aid for the GPU display).
pub(crate) fn surface_to_bmp(s: &Surface, path: &std::path::Path) -> std::io::Result<()> {
    let sf = &*s.0;
    unsafe { sf.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
    let (w, h, stride) = (sf.width(), sf.height(), sf.bytes_per_row());
    let base = sf.base_address().as_ptr() as *const u8;
    let row = (w * 3).div_ceil(4) * 4;
    let mut out = Vec::with_capacity(54 + row * h);
    let size = (54 + row * h) as u32;
    out.extend_from_slice(b"BM");
    for v in [size, 0, 54, 40] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, (row * h) as u32, 2835, 2835, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // BMP rows go bottom to top; the surface is BGRA, top to bottom.
    for y in (0..h).rev() {
        let src = unsafe { std::slice::from_raw_parts(base.add(y * stride), w * 4) };
        for px in src.chunks_exact(4) {
            out.extend_from_slice(&px[0..3]);
        }
        out.resize(out.len() + (row - w * 3), 0);
    }
    unsafe { sf.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
    std::fs::write(path, out)
}

pub(crate) fn new_surface(w: usize, h: usize) -> Option<Surface> {
    use objc2_foundation::{NSDictionary, NSNumber};
    let cf = |k: &CFString| -> Retained<NSString> { unsafe { Retained::retain(k as *const CFString as *mut NSString) }.unwrap() };
    let keys = unsafe {
        [
            cf(kIOSurfaceWidth),
            cf(kIOSurfaceHeight),
            cf(kIOSurfaceBytesPerElement),
            cf(kIOSurfaceBytesPerRow),
            cf(kIOSurfacePixelFormat),
        ]
    };
    let row = (w * 4).div_ceil(64) * 64;
    let vals = [
        NSNumber::new_usize(w),
        NSNumber::new_usize(h),
        NSNumber::new_usize(4),
        NSNumber::new_usize(row),
        NSNumber::new_u32(0x4247_5241), // 'BGRA'
    ];
    let k: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let v: Vec<&NSNumber> = vals.iter().map(|v| &**v).collect();
    let dict = NSDictionary::from_slices(&k, &v);
    let dict = unsafe { &*(Retained::as_ptr(&dict) as *const CFDictionary) };
    unsafe { IOSurfaceRef::new(dict) }.map(Surface)
}

/// Frame statistics: received/shown frames, bytes, time spent writing surfaces (µs).
static STATS: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
fn stat(i: usize, v: u64) {
    STATS[i].fetch_add(v, std::sync::atomic::Ordering::Relaxed);
}

/// Take and reset the statistics: (received, shown, bytes, write µs, skipped).
pub(crate) fn take_stats() -> [u64; 5] {
    mac_apps::stats(std::array::from_fn(|i| STATS[i].swap(0, std::sync::atomic::Ordering::Relaxed)))
}

/// The surfaces of one window on the reader thread: two, used in turn, so the layer always gets
/// a different object to show (Core Animation then redraws for sure) and the one on screen is not
/// written while it is shown. `carry` is the previous frame's damage, not yet in the back one.
struct Pixels {
    w: usize,
    h: usize,
    surfaces: [Surface; 2],
    back: usize,
    carry: Vec<(usize, usize, usize, usize)>,
}

/// Runs this thread at the user-interactive QoS: window pictures and input wait on it.
pub(crate) fn interactive() {
    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
}

/// A FRAME message (header, body) with the whole picture of `sf`, for a Mac app's process.
fn frame_message(id: u32, sf: &Surface) -> (Vec<u8>, Vec<u8>) {
    let s = &sf.0;
    let (w, h) = (s.width(), s.height());
    let mut body = Vec::with_capacity(32 + w * h * 4);
    for v in [id, w as u32, h as u32, 1, 0, 0, w as u32, h as u32] {
        body.extend_from_slice(&v.to_le_bytes());
    }
    unsafe {
        s.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        let stride = s.bytes_per_row();
        let base = s.base_address().as_ptr() as *const u8;
        for row in 0..h {
            body.extend_from_slice(std::slice::from_raw_parts(base.add(row * stride), w * 4));
        }
        s.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
    }
    let mut head = Vec::with_capacity(8);
    head.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    head.extend_from_slice(&FRAME.to_le_bytes());
    head.extend_from_slice(&[0, 0]);
    (head, body)
}

/// Copy rectangles (pixels) from one locked surface to another of the same size.
unsafe fn copy_rects(from: &IOSurfaceRef, to: &IOSurfaceRef, rects: &[(usize, usize, usize, usize)]) {
    let (fs, ts) = (from.bytes_per_row(), to.bytes_per_row());
    let (fb, tb) = (from.base_address().as_ptr() as *const u8, to.base_address().as_ptr() as *mut u8);
    for &(x, y, w, h) in rects {
        for row in y..y + h {
            unsafe { std::ptr::copy_nonoverlapping(fb.add(row * fs + x * 4), tb.add(row * ts + x * 4), w * 4) };
        }
    }
}

fn reader(conn: u64, mut stream: std::fs::File, mut router: Option<mac_apps::Router>, guest: Option<mpsc::Sender<Vec<u8>>>) {
    interactive();
    let mut pixels: HashMap<u32, Pixels> = HashMap::new();
    let mut head = [0u8; 8];
    let mut body = Vec::new();
    let mut version = if router.is_some() { 1 } else { VERSION };
    // Only the VM that draws with the Mac GPU names GPU resources; another VM's guest must not
    // get the GPU VM's textures into its windows.
    let gpu_vm = router.as_ref().is_some_and(|rt| crate::gpu::is_virgl(rt.vm()));
    loop {
        if stream.read_exact(&mut head).is_err() {
            break;
        }
        let len = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        let kind = u16::from_le_bytes(head[4..6].try_into().unwrap());
        if len < 4 || len > 512 << 20 {
            break;
        }
        // A file list is bounded before its body is read; a larger one ends the connection.
        // The guest helper sends at most 1 MiB of URI list (dnd.rs), plus its fields.
        if (kind == DRAG_OUT && len > (1 << 20) + 64) || (kind == DROP_RESULT && len > 64) || (kind == HOST_CAPS && len > 64) {
            break;
        }
        body.resize(len - 4, 0);
        if stream.read_exact(&mut body).is_err() {
            break;
        }
        // A closing window drops its GPU copies here: a Mac app's window is routed below.
        if kind == WINDOW_CLOSE && router.is_some() && body.len() >= 4 {
            let id = u32::from_le_bytes(body[..4].try_into().unwrap());
            crate::virgl::forget_windows(|k| *k != (conn, id));
        }
        // Both compositor versions share the window prefix. Version 1 omits
        // parent and position, which decode as zero in the presenter.
        if router.as_mut().is_some_and(|r| r.route(kind, &head, &body)) {
            continue;
        }
        let mut r = In(&body);
        let msg = match kind {
            HELLO => {
                version = r.u32();
                let caps = r.u32();
                // A Mac app's own process learns what the helper can do from DeskVM.
                if let Some(rt) = router.as_mut() {
                    rt.set_caps(if version >= 4 { caps } else { 0 });
                }
                Msg::Hello(version, caps)
            }
            HOST_CAPS if router.is_none() && mac_apps::is_presenter() => Msg::Caps(r.u32()),
            DROP_RESULT => Msg::DropResult { serial: r.u32(), status: r.u32() },
            DRAG_OUT => Msg::DragOut { serial: r.u32(), uris: r.str() },
            WINDOW_NEW => {
                let id = r.u32();
                let (w, h) = (r.i32(), r.i32());
                let (title, app_id) = (r.str(), r.str());
                let (parent, x, y, kind) = if version >= 2 { (r.u32(), r.i32(), r.i32(), r.u32()) } else { (0, 0, 0, 0) };
                // Older guests end before the flags (read as 0: the Mac title bar stays).
                let flags = if version >= 2 { r.u32() } else { 0 };
                Msg::New { id, w, h, title, app_id, parent, x, y, kind, flags }
            }
            WINDOW_DECOR => Msg::Decor { id: r.u32(), flags: r.u32() },
            WINDOW_DRAG => Msg::Drag { id: r.u32() },
            WINDOW_ZOOM => Msg::Zoom { id: r.u32() },
            WINDOW_MOVE => Msg::Move { id: r.u32(), x: r.i32(), y: r.i32() },
            WINDOW_MINIMIZE => Msg::Minimize { id: r.u32() },
            WINDOW_SIZE => Msg::Size { id: r.u32(), w: r.i32(), h: r.i32(), cfgs: r.u32() },
            CLIPBOARD_FROM_GUEST => Msg::Clip(r.str()),
            WINDOW_TITLE => Msg::Title { id: r.u32(), title: r.str() },
            FRAME => {
                let id = r.u32();
                let (bw, bh, n) = (r.u32() as usize, r.u32() as usize, r.u32());
                if bw == 0 || bh == 0 || bw > 16384 || bh > 16384 {
                    continue;
                }
                if pixels.get(&id).is_none_or(|p| p.w != bw || p.h != bh) {
                    let (Some(a), Some(b)) = (new_surface(bw, bh), new_surface(bw, bh)) else { continue };
                    pixels.insert(id, Pixels { w: bw, h: bh, surfaces: [a, b], back: 0, carry: Vec::new() });
                }
                let p = pixels.get_mut(&id).unwrap();
                let sf = &p.surfaces[p.back].0;
                let front = &p.surfaces[1 - p.back].0;
                let t0 = Instant::now();
                stat(0, 1);
                stat(2, body.len() as u64);
                unsafe { sf.lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()) };
                if !p.carry.is_empty() {
                    unsafe {
                        front.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                        copy_rects(front, sf, &p.carry);
                        front.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                    }
                }
                let mut damage = Vec::with_capacity(n as usize);
                let stride = sf.bytes_per_row();
                let base = sf.base_address().as_ptr() as *mut u8;
                for _ in 0..n {
                    let (x, y, w, h) = (r.u32() as usize, r.u32() as usize, r.u32() as usize, r.u32() as usize);
                    let size = w * h * 4;
                    if r.0.len() < size {
                        break;
                    }
                    let (data, rest) = r.0.split_at(size);
                    r.0 = rest;
                    // Clip to the buffer; a rect past the edge would be a guest bug.
                    let cw = w.min(bw.saturating_sub(x));
                    damage.push((x, y, cw, h.min(bh.saturating_sub(y))));
                    for row in 0..h.min(bh.saturating_sub(y)) {
                        let src = &data[row * w * 4..row * w * 4 + cw * 4];
                        // SAFETY: (x + cw, y + row) is inside the surface, which is locked.
                        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), base.add((y + row) * stride + x * 4), cw * 4) };
                    }
                }
                unsafe { sf.unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()) };
                stat(3, t0.elapsed().as_micros() as u64);
                let shown = p.surfaces[p.back].clone();
                p.carry = damage;
                p.back = 1 - p.back;
                if LATEST.lock().unwrap().insert((conn, id), shown).is_some() {
                    stat(4, 1);
                    continue; // the main thread has not shown the previous one yet
                }
                Msg::Image { id }
            }
            GPU_FRAME => {
                let (id, res) = (r.u32(), r.u32());
                let _size = (r.i32(), r.i32());
                let crop = (r.i32(), r.i32(), r.i32(), r.i32());
                let opaque = r.u32() & 1 != 0;
                let serial = r.u32();
                let t0 = Instant::now();
                let shown = if gpu_vm { crate::virgl::present_window((conn, id), res, crop, opaque) } else { None };
                // The guest keeps the buffer from KWin until this answer, then sends the next.
                if let Some(tx) = &guest {
                    let _ = tx.send(Out::new(GPU_DONE).u32(id).u32(serial).done());
                }
                let Some(shown) = shown else { continue };
                stat(0, 1);
                stat(3, t0.elapsed().as_micros() as u64);
                // A Mac app's own process shows this window: it gets the pixels.
                if let Some(rt) = router.as_ref().filter(|rt| rt.owns(id)) {
                    if !rt.picture(id, &shown) {
                        let (head, body) = frame_message(id, &shown);
                        rt.route(FRAME, &head, &body);
                    }
                    continue;
                }
                if LATEST.lock().unwrap().insert((conn, id), shown).is_some() {
                    stat(4, 1);
                    continue;
                }
                Msg::Image { id }
            }
            WINDOW_CLOSE => {
                let id = r.u32();
                pixels.remove(&id);
                Msg::Close { id }
            }
            SIZE_HINTS => {
                let id = r.u32();
                let min = (r.i32(), r.i32());
                Msg::Hints { id, min, max: (r.i32(), r.i32()) }
            }
            CURSOR => Msg::Cursor(r.u32()),
            CURSOR_IMAGE => {
                let (w, h) = (r.u32(), r.u32());
                let hot = (r.i32(), r.i32());
                if (w as usize) * (h as usize) * 4 > r.0.len() || w > 512 || h > 512 {
                    continue;
                }
                Msg::CursorImage { w, h, hot, bgra: r.0[..w as usize * h as usize * 4].to_vec() }
            }
            _ => continue,
        };
        DispatchQueue::main().exec_async(move || on_main(conn, msg));
    }
    let presenter = router.is_none();
    if !presenter {
        crate::virgl::forget_windows(|k| k.0 != conn);
    }
    DispatchQueue::main().exec_async(move || {
        on_main(conn, Msg::Gone);
        if presenter {
            exit(0);
        }
    });
}

fn writer(mut stream: std::fs::File, rx: mpsc::Receiver<Vec<u8>>) {
    interactive();
    while let Ok(m) = rx.recv() {
        if stream.write_all(&m).is_err() {
            break;
        }
    }
}

// ------------------------------------------------------------------ main-thread state

struct Conn {
    vm: String,
    tx: mpsc::Sender<Vec<u8>>,
    _socket: Option<Retained<VZVirtioSocketConnection>>,
    windows: BTreeMap<u32, Retained<AppView>>,
    /// The guest's protocol version (from its Hello): 1 = own compositor, 2 = KDE windows.
    version: u32,
    /// Guest pixels per point (what our Hello told the guest).
    scale: u32,
    /// What the guest helper can do (CAN_* from its Hello).
    caps: u32,
}

#[derive(Default)]
struct State {
    next: u64,
    conns: HashMap<u64, Conn>,
    /// The live connection of each VM (the guest reconnects after a restart).
    by_vm: HashMap<String, u64>,
    listeners: HashMap<String, (Retained<VZVirtioSocketListener>, Retained<Listener>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn on_main(conn: u64, msg: Msg) {
    let mut became_ready = None;
    let mut drag_out: Option<(Retained<AppView>, u32, Vec<String>)> = None;
    let mtm = MainThreadMarker::new().expect("main thread");
    // Windows are closed after the borrow ends: closing calls back into the window delegate.
    let mut closing: Vec<Retained<AppView>> = Vec::new();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Msg::Gone = msg {
            mac_apps::disconnect(conn);
            LATEST.lock().unwrap().retain(|k, _| k.0 != conn);
            if let Some(c) = s.conns.remove(&conn) {
                if s.by_vm.get(&c.vm) == Some(&conn) {
                    s.by_vm.remove(&c.vm);
                    CURSORS.with(|m| m.borrow_mut().remove(&c.vm));
                }
                closing.extend(c.windows.into_values());
            }
            return;
        }
        let Some(c) = s.conns.get_mut(&conn) else { return };
        match msg {
            Msg::Hello(version, caps) => {
                if version >= 2 && c.version < 2 { became_ready=Some(c.vm.clone()); }
                c.version = version;
                // File drag needs a helper that says it can (protocol 4); DeskVM installs the
                // agent bundled with it on each start (ops::ensure_apps), so a VM gets it then.
                c.caps = if version >= 4 { caps } else { 0 };
                refresh_installed(&c.vm);
                if version >= 2 {
                    let on = vm_apps_mode(&c.vm);
                    let _ = c.tx.send(Out::new(SET_MODE).u32(on as u32).done());
                    if crate::integrations::clipboard_to_vm(&c.vm) && let Some(text) = clipboard::current() {
                        let _ = c.tx.send(Out::new(CLIPBOARD_TO_GUEST).str(&text).done());
                    }
                }
            }
            Msg::New { id, w, h, title, app_id, parent, x, y, kind, flags } => {
                // KWin can report the Debian layer-shell desktop chrome as ordinary windows.
                // Keep it in the guest display, including on older guest helpers.
                if [title.as_str(), app_id.as_str()].iter().any(|name| {
                    matches!(*name, "waybar" | "swaybg" | "fuzzel")
                }) && Config::load(&c.vm).is_ok_and(|cfg| cfg.distro == "debian") {
                    return;
                }
                let view = AppView::new(&c.vm, id, c.tx.clone(), mtm);
                let parent = c.windows.get(&parent).map(|p| p.window().retain());
                let nth = c.windows.values().filter(|v| v.window().parentWindow().is_none()).count();
                view.open(w, h, &title, &app_id, nth, parent.as_deref(), (x, y), kind, flags);
                if let Some(old) = c.windows.insert(id, view) {
                    closing.push(old);
                }
            }
            Msg::Minimize { id } => {
                if let Some(v) = c.windows.get(&id) {
                    v.window().miniaturize(None);
                }
            }
            Msg::Decor { id, flags } => {
                if let Some(v) = c.windows.get(&id) {
                    let own = flags & OWN_TITLEBAR != 0;
                    v.set_own_titlebar(own);
                    vm_log_name(&c.vm, &format!("app window {id}: {} title bar", if own { "its own" } else { "the Mac" }));
                }
            }
            Msg::Drag { id } => {
                if let Some(v) = c.windows.get(&id) {
                    let took = v.want_drag();
                    vm_log_name(&c.vm, &format!("app window {id}: the app moves it{}", if took { "; the Mac drags it" } else { " (no button down here)" }));
                }
            }
            Msg::Zoom { id } => {
                if let Some(v) = c.windows.get(&id) {
                    vm_log_name(&c.vm, &format!("app window {id}: the app maximized it; the Mac zooms it"));
                    v.window().zoom(None);
                }
            }
            Msg::Size { id, w, h, cfgs } => {
                if let Some(v) = c.windows.get(&id) {
                    v.follow((w, h), cfgs);
                }
            }
            Msg::Move { id, x, y } => {
                if let Some(v) = c.windows.get(&id) {
                    v.place((x, y));
                }
            }
            Msg::Clip(text) => {
                if crate::integrations::clipboard_from_vm(&c.vm) {
                    clipboard::set_from_guest(&text);
                }
            }
            Msg::Title { id, title } => {
                if let Some(v) = c.windows.get(&id) {
                    v.window().setTitle(&ns(&personal::title(&c.vm, &title)));
                }
            }
            Msg::Image { id } => {
                let surface = LATEST.lock().unwrap().remove(&(conn, id));
                if let (Some(v), Some(surface)) = (c.windows.get(&id), surface) {
                    stat(1, 1);
                    v.show_surface(&surface.0);
                }
            }
            Msg::Close { id } => closing.extend(c.windows.remove(&id)),
            Msg::Hints { id, min, max } => {
                if let Some(v) = c.windows.get(&id) {
                    let w = v.window();
                    w.setContentMinSize(NSSize::new(min.0.max(120) as f64, min.1.max(80) as f64));
                    let big = 100_000.0;
                    let mw = if max.0 > 0 { max.0 as f64 } else { big };
                    let mh = if max.1 > 0 { max.1 as f64 } else { big };
                    w.setContentMaxSize(NSSize::new(mw, mh));
                }
            }
            Msg::CursorImage { w, h, hot, bgra } => {
                let scale = c.scale;
                let cursor = cursor_image(w, h, hot, &bgra, scale);
                let inside = c.windows.values().any(|v| v.mouse_inside());
                CURSORS.with(|m| m.borrow_mut().insert(c.vm.clone(), cursor.clone()));
                if inside {
                    cursor.set();
                }
            }
            Msg::Cursor(shape) => {
                let key = c.windows.values().any(|v| v.window().isKeyWindow());
                if key {
                    set_cursor(shape);
                }
            }
            Msg::DropResult { serial, status } => {
                let what = match status { 0 => "an app took the files", 1 => "no app took them; the guest opened their folder", _ => "the drop failed" };
                vm_log_name(&c.vm, &format!("file drop {serial}: {what}"));
            }
            Msg::DragOut { serial, uris } => {
                // Only an answer to this window's open probe, once, and only while the policy
                // lets files out; the list is read after that. A repeat for a drag under way is
                // ignored; any other answer is refused.
                let active = serial != 0 && c.windows.values().any(|v| v.ivars().out.get() == serial);
                // The answer to an open probe is consumed now, whatever comes of it.
                let view = c.windows.values().find(|v| serial != 0 && !active && v.ivars().probe.get() == serial).cloned();
                if let Some(v) = &view {
                    v.ivars().probe.set(0);
                }
                let allowed = view.as_ref().is_some_and(|v| v.ivars().out.get() == 0)
                    && crate::integrations::for_vm(&c.vm).is_some_and(|s| s.file_drag.from_vm());
                let paths = if allowed { crate::filedrag::parse_uri_list(&uris) } else { Vec::new() };
                match view {
                    Some(v) if allowed && !paths.is_empty() => drag_out = Some((v, serial, paths)),
                    _ if serial != 0 && !active => {
                        let _ = c.tx.send(Out::new(DRAG_OUT_END).u32(serial).done());
                    }
                    _ => (),
                }
            }
            Msg::Caps(caps) => c.caps = caps,
            Msg::Gone => unreachable!(),
        }
    });
    if let Some((view, serial, paths)) = drag_out {
        view.drag_out(serial, paths);
    }
    closing.into_iter().for_each(dispose);
    // Never call back into STATE under its mutable borrow.
    if let Some(vm)=became_ready {
        MANAGER.with(|slot| if let Some(m)=slot.get() { mac_apps::ready(m,&vm); });
    }
}

// ------------------------------------------------------------------ file drag

/// A new file drag serial (drops and probes share the sequence).
/// Random and never 0 (no probe), so serials of DeskVM and of Mac apps' own processes, which
/// share one guest connection, do not collide.
fn next_serial() -> u32 {
    loop {
        let s = unsafe { libc::arc4random() };
        if s != 0 {
            return s;
        }
    }
}

/// The VM's guest helper capabilities (CAN_*); 0 when it is not connected.
fn conn_caps(vm: &str) -> u32 {
    STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(vm).and_then(|id| s.conns.get(id)).map(|c| c.caps).unwrap_or(0)
    })
}

/// Files dragged from the Mac may be dropped into the VM now.
pub(crate) fn drop_allowed(vm: &str) -> bool {
    conn_caps(vm) & CAN_DROP != 0 && crate::integrations::for_vm(vm).is_some_and(|s| s.file_drag.to_vm())
}

/// The files and folders of a drag (Finder's file reference URLs resolved to paths).
pub(crate) fn dragged_files(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let pb = info.draggingPasteboard();
    let Some(items) = pb.pasteboardItems() else { return Vec::new() };
    let ft = unsafe { objc2_app_kit::NSPasteboardTypeFileURL };
    items
        .iter()
        .filter_map(|it| {
            let s = it.stringForType(ft)?;
            let url = NSURL::URLWithString(&s)?.filePathURL()?;
            Some(PathBuf::from(url.path()?.to_string()))
        })
        .collect()
}

/// Copy `files` into the VM and drop them at a point: window `id`'s content-local points, or
/// for id 0 fractions of the guest screen (Desktop mode). The copy runs on its own thread.
pub(crate) fn drop_files(vm: &str, id: u32, x: f64, y: f64, files: Vec<PathBuf>) {
    if !drop_allowed(vm) {
        vm_log_name(vm, "file drop refused: dragging files into this VM is off, or its helper cannot take a drop");
        return;
    }
    if files.len() > crate::filedrag::MAX_FILES {
        vm_log_name(vm, &format!("file drop refused: more than {} items at once", crate::filedrag::MAX_FILES));
        return;
    }
    let tx = STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(vm).and_then(|c| s.conns.get(c)).map(|c| c.tx.clone())
    });
    let (Some(tx), Ok(cfg)) = (tx, Config::load(vm)) else { return };
    let serial = next_serial();
    vm_log(&cfg, &format!("file drop {serial}: copying {} item(s) into the VM", files.len()));
    // The policy is read again right before the copy and before the drop: it can change while
    // a drag hovers or a copy runs.
    let allowed = |cfg: &Config| crate::integrations::for_vm(&cfg.name).is_some_and(|s| s.file_drag.to_vm());
    std::thread::spawn(move || {
        if !allowed(&cfg) {
            return vm_log(&cfg, &format!("file drop {serial}: refused, dragging files into this VM was turned off"));
        }
        match crate::filedrag::copy_into_guest(&cfg, &files) {
            Ok((dir, _)) if !allowed(&cfg) => {
                vm_log(&cfg, &format!("file drop {serial}: copied to {dir} but not dropped, dragging files into this VM was turned off"))
            }
            Ok((dir, uris)) => {
                vm_log(&cfg, &format!("file drop {serial}: copied to {dir}"));
                let _ = tx.send(Out::new(DROP_FILES).u32(serial).u32(id).f64(x).f64(y).str(&uris).done());
            }
            Err(e) => vm_log(&cfg, &format!("file drop {serial}: not copied: {e}")),
        }
    });
}

pub(crate) struct PromiseIvars {
    vm: String,
    /// The guest path this promise copies.
    path: String,
}

define_class!(
    /// One guest file or folder dragged to the Mac: it is copied out of the VM when (and where)
    /// it is dropped.
    #[unsafe(super(NSObject))]
    #[name = "DeskVMFilePromise"]
    #[ivars = PromiseIvars]
    pub(crate) struct FilePromise;

    unsafe impl NSObjectProtocol for FilePromise {}

    unsafe impl NSFilePromiseProviderDelegate for FilePromise {
        #[unsafe(method(filePromiseProvider:fileNameForType:))]
        fn file_name(&self, _p: &NSFilePromiseProvider, _t: &NSString) -> *mut NSString {
            Retained::autorelease_return(ns(&crate::filedrag::mac_name(&self.ivars().path).unwrap_or_else(|| "file".into())))
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(&self, _p: &NSFilePromiseProvider, url: &NSURL, done: &block2::Block<dyn Fn(*mut NSError)>) {
            let (vm, path) = (&self.ivars().vm, &self.ivars().path);
            let r = (|| {
                if !crate::integrations::for_vm(vm).is_some_and(|s| s.file_drag.from_vm()) {
                    return Err("dragging files out of this VM was turned off".to_string());
                }
                let dest = PathBuf::from(url.path().ok_or("no destination")?.to_string());
                let cfg = Config::load(vm)?;
                crate::filedrag::copy_from_guest(&cfg, path, &dest)
            })();
            match r {
                Ok(()) => done.call((std::ptr::null_mut(),)),
                Err(e) => {
                    vm_log_name(vm, &format!("file drag to the Mac: {path}: {e}"));
                    // NSFileWriteUnknownError
                    let err = unsafe { NSError::errorWithDomain_code_userInfo(objc2_foundation::NSCocoaErrorDomain, 512, None) };
                    done.call((Retained::as_ptr(&err) as *mut NSError,));
                }
            }
        }

        /// Copies run off the main thread (they wait for SSH).
        #[unsafe(method(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _p: &NSFilePromiseProvider) -> *mut NSOperationQueue {
            Retained::autorelease_return(NSOperationQueue::new())
        }
    }
);

impl FilePromise {
    fn new(vm: &str, path: &str) -> Retained<Self> {
        let this = Self::alloc().set_ivars(PromiseIvars { vm: vm.to_string(), path: path.to_string() });
        unsafe { msg_send![super(this), init] }
    }
}

/// Close a window for good and break the view ↔ window cycle.
fn dispose(v: Retained<AppView>) {
    v.ivars().closed.set(true);
    let w = v.window();
    w.close();
    w.setDelegate(None);
    w.setContentView(None);
}

thread_local! {
    /// Each VM's current guest cursor, shown while the pointer is over one of its windows.
    static CURSORS: RefCell<HashMap<String, Retained<NSCursor>>> = RefCell::new(HashMap::new());
}

/// An NSCursor from the guest's pixels. Guest pixels are `scale` per point (the scale we gave
/// the guest in our Hello), so a 48 px cursor from a 2x guest is a 24 pt cursor here.
fn cursor_image(w: u32, h: u32, hot: (i32, i32), bgra: &[u8], scale: u32) -> Retained<NSCursor> {
    use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace};
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let s = scale.max(1) as f64;
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (w * 4) as isize,
            32,
        )
        .expect("bitmap");
        let dst = std::slice::from_raw_parts_mut(rep.bitmapData(), w * h * 4);
        if bgra.len() >= w * h * 4 {
            for (d, px) in dst.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
                d.copy_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        } else {
            dst.fill(0); // hidden: a clear cursor
        }
        let size = NSSize::new(w as f64 / s, h as f64 / s);
        rep.setSize(size);
        let img = NSImage::initWithSize(NSImage::alloc(), size);
        img.addRepresentation(&rep);
        NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &img, NSPoint::new(hot.0 as f64 / s, hot.1 as f64 / s))
    }
}

/// Test hook: the VM's current guest cursor as a PNG at `path`, with its size and hot spot.
pub(crate) fn cursor_snap(vm: &str, path: &std::path::Path) -> String {
    if let Some(s) = mac_apps::cursor(vm, path) { return s; }
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    let Some(c) = CURSORS.with(|m| m.borrow().get(vm).cloned()) else {
        return format!("{vm}: no guest cursor yet\n");
    };
    let img = c.image();
    let hot = c.hotSpot();
    let size = img.size();
    let Some(tiff) = img.TIFFRepresentation() else { return "could not draw the cursor\n".into() };
    let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else { return "could not draw the cursor\n".into() };
    let props = objc2_foundation::NSDictionary::new();
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) };
    let ok = png.is_some_and(|d| d.writeToFile_atomically(&objc2_foundation::NSString::from_str(&path.to_string_lossy()), true));
    format!(
        "{}: {}x{} pt ({}x{} px), hot {},{}\n",
        if ok { path.display().to_string() } else { "could not write".into() },
        size.width, size.height, rep.pixelsWide(), rep.pixelsHigh(), hot.x, hot.y
    )
}

fn set_cursor(shape: u32) {
    let c = match shape {
        1 => NSCursor::IBeamCursor(),
        2 => NSCursor::pointingHandCursor(),
        5 => NSCursor::columnResizeCursor(),
        6 => NSCursor::rowResizeCursor(),
        _ => NSCursor::arrowCursor(),
    };
    c.set();
}

/// Listen for the guest's compositor. Called once the VM has started or resumed.
pub(crate) fn listen(vm: &VZVirtualMachine, name: &str, mtm: MainThreadMarker) {
    let devices = unsafe { vm.socketDevices() };
    let Some(dev) = devices.firstObject() else { return };
    let Ok(dev) = dev.downcast::<VZVirtioSocketDevice>() else { return };
    let delegate = Listener::new(name, mtm);
    let listener = unsafe { VZVirtioSocketListener::new() };
    unsafe {
        listener.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        dev.setSocketListener_forPort(&listener, PORT);
    }
    STATE.with(|s| s.borrow_mut().listeners.insert(name.to_string(), (listener, delegate)));
}

/// The VM stopped: close its app windows.
pub(crate) fn vm_stopped(name: &str) {
    let mut closing = Vec::new();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.listeners.remove(name);
        if let Some(id) = s.by_vm.remove(name) {
            mac_apps::disconnect(id);
            if let Some(c) = s.conns.remove(&id) {
                closing.extend(c.windows.into_values());
            }
        }
    });
    closing.into_iter().for_each(dispose);
}

/// `app NAME COMMAND…`: start a program in the guest's seamless compositor.
pub(crate) fn launch(name: &str, command: &str) -> String {
    if command.trim().is_empty() {
        return "usage: app NAME COMMAND…\n".into();
    }
    if ops::guest_screen_locked(name) {
        return format!("{name}: the desktop is locked. Show Desktop and unlock it first.\n");
    }
    STATE.with(|s| {
        let s = s.borrow();
        match s.by_vm.get(name).and_then(|id| s.conns.get(id)) {
            Some(c) => {
                let _ = c.tx.send(Out::new(LAUNCH).str(command).done());
                format!("launched in {name}: {command}\n")
            }
            None if s.listeners.contains_key(name) => {
                format!("{name}: guest apps are not connected yet (deskvm-apps not running in the guest)\n")
            }
            None => format!("{name} is not running\n"),
        }
    })
}

/// `apps NAME`: the guest app windows open on the Mac.
pub(crate) fn list(name: &str) -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(c) = s.by_vm.get(name).and_then(|id| s.conns.get(id)) else {
            return format!("{name}: not connected\n");
        };
        let (count, rows) = mac_apps::rows(name);
        let mut out = format!("{name}: connected, {} window(s)\n{rows}", c.windows.len() + count);
        for (id, v) in &c.windows {
            let w = v.window();
            let f = w.contentRectForFrameRect(w.frame());
            out += &format!(
                "{id}\t{}x{}+{}+{}\t{}{}\t{}\n",
                f.size.width as i32,
                f.size.height as i32,
                f.origin.x as i32,
                f.origin.y as i32,
                w.title(),
                if w.isKeyWindow() { "\t(key)" } else if w.isMiniaturized() { "\t(minimized)" } else { "" },
                v.surface_info()
            );
            if v.ivars().own_titlebar.get() {
                out.pop();
                out += "\t(own title bar)\n";
            }
        }
        out
    })
}

fn accept(vm: String, socket: Retained<VZVirtioSocketConnection>) -> bool {
    let fd = unsafe { socket.fileDescriptor() };
    if fd < 0 {
        return false;
    }
    let (r, w) = unsafe { (libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0), libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0)) };
    if r < 0 || w < 0 {
        for fd in [r, w].into_iter().filter(|f| *f >= 0) {
            unsafe { libc::close(fd); }
        }
        return false;
    }
    let (rf, wf) = unsafe { (std::fs::File::from_raw_fd(r), std::fs::File::from_raw_fd(w)) };
    let (tx, rx) = mpsc::channel();
    let scale = NSScreen_main_scale();
    let _ = tx.send(Out::new(HOST_HELLO).u32(VERSION).u32(scale).done());
    let mut old = Vec::new();
    let mut router = mac_apps::Router::new(&vm, scale, tx.clone());
    let tx_for_reader = tx.clone();
    let id = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.next += 1;
        let id = s.next;
        CURSORS.with(|m| m.borrow_mut().remove(&vm));
        // A new connection replaces the VM's old one (the guest restarted its compositor).
        if let Some(prev) = s.by_vm.insert(vm.clone(), id) {
            mac_apps::disconnect(prev);
            if let Some(c) = s.conns.remove(&prev) {
                old.extend(c.windows.into_values());
            }
        }
        s.conns.insert(id, Conn { vm, tx, _socket: Some(socket), windows: BTreeMap::new(), version: 1, scale, caps: 0 });
        id
    });
    old.into_iter().for_each(dispose);
    std::thread::spawn(move || writer(wf, rx));
    router.connect(id);
    let guest = tx_for_reader;
    std::thread::spawn(move || reader(id, rf, Some(router), Some(guest)));
    true
}

#[allow(non_snake_case)]
fn NSScreen_main_scale() -> u32 {
    let mtm = MainThreadMarker::new().expect("main thread");
    objc2_app_kit::NSScreen::mainScreen(mtm).map(|s| s.backingScaleFactor().round() as u32).unwrap_or(2).max(1)
}

// ------------------------------------------------------------------ the vsock listener

pub(crate) struct ListenerIvars {
    vm: String,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMAppsListener"]
    #[ivars = ListenerIvars]
    pub(crate) struct Listener;

    unsafe impl NSObjectProtocol for Listener {}

    unsafe impl VZVirtioSocketListenerDelegate for Listener {
        #[unsafe(method(listener:shouldAcceptNewConnection:fromSocketDevice:))]
        fn should_accept(
            &self,
            _l: &VZVirtioSocketListener,
            connection: &VZVirtioSocketConnection,
            _d: &VZVirtioSocketDevice,
        ) -> bool {
            accept(self.ivars().vm.clone(), connection.retain())
        }
    }
);

impl Listener {
    fn new(vm: &str, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ListenerIvars { vm: vm.to_string() });
        unsafe { msg_send![super(this), init] }
    }
}

// ------------------------------------------------------------------ one app window

pub(crate) struct AppIvars {
    vm: String,
    id: u32,
    tx: mpsc::Sender<Vec<u8>>,
    window: OnceCell<Retained<NSWindow>>,
    /// Keys we sent as pressed (evdev codes), released again when focus leaves.
    pressed: RefCell<HashSet<u32>>,
    /// Device-dependent modifier bits last seen, to tell which modifier changed.
    mods: Cell<usize>,
    primary_click: Cell<bool>,
    /// The guest closed this window (or the connection went): don't ask it again.
    closed: Cell<bool>,
    /// Last size sent in a Configure, to skip repeats.
    size: Cell<(i32, i32)>,
    /// Configures sent (the guest echoes its count in WindowSize; an older count is stale).
    cfgs: Cell<u32>,
    /// The app draws its own title bar and the Mac window hides its own.
    own_titlebar: Cell<bool>,
    /// The app asked to move the window (DRAG_WANTED, started by the next mouse drag) or the
    /// Mac is moving it (DRAGGING, until the button comes up).
    drag: Cell<u8>,
    /// The guest has our left button down (pressed in this view, not yet released).
    left_down: Cell<bool>,
    /// The title bar is being shown or hidden (the content size passes through other values).
    restyling: Cell<bool>,
    /// File drag. The drop being dragged over us is allowed (decided when it entered).
    drop_ok: Cell<bool>,
    /// The left button went down here and the VM may give files to the Mac.
    drag_out_ok: Cell<bool>,
    /// The DRAG_PROBE waiting for the guest's answer (0: none), whether this press sent one
    /// already, and the drag event to start a Mac drag from.
    probe: Cell<u32>,
    probed: Cell<bool>,
    last_drag: RefCell<Option<Retained<NSEvent>>>,
    /// The Mac drag of guest files in progress (its probe serial; 0: none) and its promises.
    out: Cell<u32>,
    promises: RefCell<Vec<Retained<FilePromise>>>,
}

const DRAG_WANTED: u8 = 1;
const DRAGGING: u8 = 2;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMAppView"]
    #[ivars = AppIvars]
    pub(crate) struct AppView;

    unsafe impl NSObjectProtocol for AppView {}

    unsafe impl NSWindowDelegate for AppView {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _w: &NSWindow) -> objc2::runtime::Bool {
            if self.ivars().closed.get() {
                return objc2::runtime::Bool::YES;
            }
            // The app decides (it may ask to save); the window goes when the guest says so.
            self.send(Out::new(CLOSE_REQUEST).u32(self.ivars().id));
            objc2::runtime::Bool::NO
        }

        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            self.configure();
        }

        /// Leaving full screen restores the style from before it: apply the current one (the
        /// app may have switched its title bar meanwhile; the buttons come back otherwise).
        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full_screen(&self, _n: &NSNotification) {
            titlebar_hidden(self.window(), self.ivars().own_titlebar.get());
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn did_become_key(&self, _n: &NSNotification) {
            if !mac_apps::is_presenter() { clipboard::tick(); }
            mac_apps::remember(self.ivars().id);
            self.mods_reset();
            self.send(Out::new(FOCUS).u32(self.ivars().id).u32(1));
        }

        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _n: &NSNotification) {
            self.release_all();
            self.send(Out::new(FOCUS).u32(self.ivars().id).u32(0));
        }
    }

    unsafe impl NSDraggingSource for AppView {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_mask(&self, _s: &NSDraggingSession, _c: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn source_ended(&self, _s: &NSDraggingSession, _at: NSPoint, _op: NSDragOperation) {
            self.drag_out_ended();
        }
    }

    impl AppView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        /// The guest gets every click, also under a hidden title bar (an app's own title bar
        /// and tabs are there); the Mac moves the window only when the app asks (`want_drag`).
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            self.key(e, true);
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, e: &NSEvent) {
            self.key(e, false);
        }

        /// ⌘ and ⌃ combinations arrive here before the menu sees them; they go to the guest.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> objc2::runtime::Bool {
            let me = self as *const Self as *const u8;
            let key = self.window().isKeyWindow()
                && self.window().firstResponder().is_some_and(|r| Retained::as_ptr(&r) as *const u8 == me);
            // ⌘` cycles Mac windows.
            if !key || e.keyCode() == 0x32 {
                return objc2::runtime::Bool::NO;
            }
            if mac_apps::native_shortcut(e) {
                return objc2::runtime::Bool::NO;
            }
            self.key(e, true);
            objc2::runtime::Bool::YES
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, e: &NSEvent) {
            self.modifiers(e.modifierFlags().0);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            // The window hands us moves over its title bar too (acceptsMouseMovedEvents). Sent
            // on, the guest sees the pointer just above its window and shows a resize cursor
            // there, which we would then put over the Mac title bar.
            // No button is down: a drag the Mac took over has ended.
            self.ivars().drag.set(0);
            if self.over_content(e) {
                self.pointer(e);
            }
        }

        /// Entering shows the guest's cursor at once, not on the first move.
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, e: &NSEvent) {
            self.pointer(e);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            match self.ivars().drag.get() {
                DRAG_WANTED => {
                    // The app is moving its window: macOS moves the Mac one (screens, Spaces,
                    // tiling), and the guest gets the button back so its move ends.
                    self.ivars().drag.set(DRAGGING);
                    self.ivars().left_down.set(false);
                    self.window().performWindowDragWithEvent(e);
                    self.button(e, 0x110, false);
                }
                DRAGGING => {}
                _ => {
                    self.pointer(e);
                    self.probe_drag_out(e);
                }
            }
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, e: &NSEvent) {
            self.pointer(e);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, e: &NSEvent) {
            self.pointer(e);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.send(Out::new(POINTER_LEAVE).u32(self.ivars().id));
            // Leave the guest's cursor behind (an I-beam would otherwise stay over the desktop).
            if CURSORS.with(|m| m.borrow().contains_key(&self.ivars().vm)) {
                NSCursor::arrowCursor().set();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            // Laptop trackpads have no middle button. Wayland PRIMARY stays inside the guest.
            let primary = e.modifierFlags().contains(NSEventModifierFlags::Function)
                && personal::get(&self.ivars().vm).is_ok_and(|t| t.id() == "firefox");
            self.ivars().primary_click.set(primary);
            self.ivars().drag.set(0);
            self.ivars().left_down.set(!primary);
            self.ivars().probe.set(0);
            self.ivars().probed.set(false);
            self.ivars().drag_out_ok.set(!primary && self.can_drag_out());
            self.button(e, if primary { 0x112 } else { 0x110 }, true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            self.ivars().probe.set(0);
            self.ivars().probed.set(false);
            self.ivars().last_drag.replace(None);
            let primary = self.ivars().primary_click.replace(false);
            self.ivars().left_down.set(false);
            if self.ivars().drag.replace(0) == DRAGGING {
                return; // the guest had its button back when the Mac took the drag
            }
            self.button(e, if primary { 0x112 } else { 0x110 }, false);
        }

        // ---- files dropped from the Mac (NSDraggingDestination) ----

        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let ok = drop_allowed(&self.ivars().vm);
            self.ivars().drop_ok.set(ok);
            if ok { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if self.ivars().drop_ok.get() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> objc2::runtime::Bool {
            let files = dragged_files(info);
            if !drop_allowed(&self.ivars().vm) || files.is_empty() || files.len() > crate::filedrag::MAX_FILES {
                return objc2::runtime::Bool::NO;
            }
            let p = self.convertPoint_fromView(info.draggingLocation(), None);
            drop_files(&self.ivars().vm, self.ivars().id, p.x, p.y, files);
            objc2::runtime::Bool::YES
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, e: &NSEvent) {
            self.button(e, 0x111, true);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, e: &NSEvent) {
            self.button(e, 0x111, false);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, e: &NSEvent) {
            self.button(e, 0x112, true);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, e: &NSEvent) {
            self.button(e, 0x112, false);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            self.pointer(e);
            let (mut dx, mut dy) = (e.scrollingDeltaX(), e.scrollingDeltaY());
            let precise = e.hasPreciseScrollingDeltas();
            if !precise {
                // A mouse wheel reports lines.
                dx *= 10.0;
                dy *= 10.0;
            }
            // A trackpad gesture's phases (NSEventPhase bits) tell the guest when the fingers
            // land and lift and when the Mac's momentum runs, so it can scroll apps the way a
            // touchpad does; those events can have no motion.
            let (phase, momentum) = (e.phase().0 as u32, e.momentumPhase().0 as u32);
            if dx != 0.0 || dy != 0.0 || (precise && (phase | momentum) != 0) {
                // Mac deltas are positive when content moves down/right; the wire is the opposite.
                self.send(
                    Out::new(SCROLL)
                        .u32(self.ivars().id)
                        .f64(-dx)
                        .f64(-dy)
                        .u32(phase)
                        .u32(momentum)
                        .u32(precise as u32),
                );
            }
        }
    }
);

/// Hide the Mac title bar (the app draws its own): the content fills the window, and the
/// title and buttons go. The window stays titled, so it keeps its rounded corners, shadow,
/// edge resizing, the Dock's minimize and full screen.
fn titlebar_hidden(w: &NSWindow, hidden: bool) {
    let mut mask = w.styleMask();
    mask.set(NSWindowStyleMask::FullSizeContentView, hidden);
    w.setStyleMask(mask);
    w.setTitlebarAppearsTransparent(hidden);
    w.setTitleVisibility(if hidden { NSWindowTitleVisibility::Hidden } else { NSWindowTitleVisibility::Visible });
    for b in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
        if let Some(button) = w.standardWindowButton(b) {
            button.setHidden(hidden);
        }
    }
}

impl AppView {
    fn new(vm: &str, id: u32, tx: mpsc::Sender<Vec<u8>>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AppIvars {
            vm: vm.to_string(),
            id,
            tx,
            window: OnceCell::new(),
            pressed: RefCell::new(HashSet::new()),
            mods: Cell::new(0),
            primary_click: Cell::new(false),
            closed: Cell::new(false),
            size: Cell::new((0, 0)),
            cfgs: Cell::new(0),
            own_titlebar: Cell::new(false),
            drag: Cell::new(0),
            left_down: Cell::new(false),
            restyling: Cell::new(false),
            drop_ok: Cell::new(false),
            drag_out_ok: Cell::new(false),
            probe: Cell::new(0),
            probed: Cell::new(false),
            last_drag: RefCell::new(None),
            out: Cell::new(0),
            promises: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn window(&self) -> &NSWindow {
        self.ivars().window.get().expect("window")
    }

    fn send(&self, m: Out) {
        let _ = self.ivars().tx.send(m.done());
    }

    #[allow(clippy::too_many_arguments)]
    fn open(&self, w: i32, h: i32, title: &str, app_id: &str, nth: usize, parent: Option<&NSWindow>, at: (i32, i32), kind: u32, flags: u32) {
        let mtm = self.mtm();
        let popup = parent.is_some() && kind == 2;
        // Apps that leave the size to the compositor (Firefox asks for ~300×300) get a usable
        // default; configure() below tells the guest when the Mac size differs from the app's.
        let asked = (w, h);
        let (w, h) = if parent.is_some() {
            (w.max(1) as f64, h.max(1) as f64)
        } else if (title == "Craterline" || app_id == "craterline") && (w > 960 || h > 600) {
            // SDL can open a scaled window larger than the guest work area, where
            // the compositor cannot deliver input to its bottom edge.
            (960.0, 600.0)
        } else if w < 480 && h < 360 {
            let vis = objc2_app_kit::NSScreen::mainScreen(mtm).map(|s| s.visibleFrame().size).unwrap_or(NSSize::new(1440.0, 900.0));
            ((vis.width * 0.75).min(1280.0), (vis.height * 0.8).min(860.0))
        } else {
            (w.clamp(200, 4000) as f64, h.clamp(150, 3000) as f64)
        };
        let style = if popup {
            NSWindowStyleMask::Borderless
        } else {
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable
        };
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let label = if title.is_empty() { app_id } else { title };
        window.setTitle(&ns(&personal::title(&self.ivars().vm, label)));
        window.setContentView(Some(self));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        window.setAcceptsMouseMovedEvents(true);
        if !popup && flags & OWN_TITLEBAR != 0 {
            self.ivars().own_titlebar.set(true);
            titlebar_hidden(&window, true);
            window.setContentSize(NSSize::new(w, h));
        }
        if let Some(p) = parent {
            // Menus, tooltips and dialogs ride on their parent window.
            unsafe { p.addChildWindow_ordered(&window, NSWindowOrderingMode::Above) };
        } else {
            window.center();
        }
        if parent.is_none() && nth > 0 {
            let f = window.frame();
            window.setFrameTopLeftPoint(NSPoint::new(f.origin.x + 28.0 * nth as f64, f.origin.y + f.size.height - 28.0 * nth as f64));
        }
        self.setWantsLayer(true);
        unsafe {
            let layer: *mut AnyObject = msg_send![self, layer];
            if let Some(layer) = layer.as_ref() {
                // The guest buffer can be 1× on a Retina Mac, or smaller while a resize settles.
                // Each frame represents the whole client, so map it to the whole content view.
                let gravity = ns("resize");
                let _: () = msg_send![layer, setContentsGravity: &*gravity];
                let _: () = msg_send![layer, setContentsScale: window.backingScaleFactor()];
            }
        }
        let opts = NSTrackingAreaOptions::from_bits_retain(0x01 | 0x02 | 0x80 | 0x200);
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                opts,
                Some(self),
                None,
            )
        };
        self.addTrackingArea(&area);
        // Files from Finder (also in a Mac app's own process: DeskVM checks what it forwards).
        self.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { objc2_app_kit::NSPasteboardTypeFileURL }]));
        let _ = self.ivars().window.set(window.clone());
        self.ivars().size.set(asked);
        if parent.is_some() {
            self.place(at);
        } else {
            self.configure();
        }
        window.makeFirstResponder(Some(self));
        if popup {
            // A menu must not take focus from its parent: keys keep going to the guest's
            // focused window, which routes them to the menu.
            window.orderFront(None);
            return;
        }
        window.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(mtm).activate();
        if personal::clipboard_allowed(&self.ivars().vm) {
            vm_log_name(&self.ivars().vm, &format!("app window {}: {label}", self.ivars().id));
        }
    }

    /// The app switched its own title bar on or off: show or hide the Mac one, keeping the
    /// content (the guest window) where and as big as it is.
    fn set_own_titlebar(&self, on: bool) {
        let Some(w) = self.ivars().window.get() else { return };
        // Popups are borderless (that mask is 0, so test for the title bar instead).
        if !w.styleMask().contains(NSWindowStyleMask::Titled) || self.ivars().own_titlebar.replace(on) == on {
            return;
        }
        let before = w.contentRectForFrameRect(w.frame());
        // Changing the mask resizes the content for a moment: no Configure for that size.
        self.ivars().restyling.set(true);
        titlebar_hidden(w, on);
        w.setFrame_display(w.frameRectForContentRect(before), true);
        self.ivars().restyling.set(false);
        self.configure();
    }

    /// The app started moving its window: the Mac takes over at the next drag of the left
    /// button (a click that already ended does nothing).
    fn want_drag(&self) -> bool {
        if self.ivars().left_down.get() && self.ivars().drag.get() == 0 {
            self.ivars().drag.set(DRAG_WANTED);
            return true;
        }
        false
    }

    /// Put a child window at (x, y) points from its parent's content top-left.
    fn place(&self, at: (i32, i32)) {
        let Some(w) = self.ivars().window.get() else { return };
        let Some(p) = w.parentWindow() else { return };
        let pc = p.contentRectForFrameRect(p.frame());
        let mine = w.contentRectForFrameRect(w.frame());
        let top = pc.origin.y + pc.size.height - at.1 as f64;
        let content = NSRect::new(NSPoint::new(pc.origin.x + at.0 as f64, top - mine.size.height), mine.size);
        w.setFrame_display(w.frameRectForContentRect(content), true);
    }

    /// Test hook: the picture this window shows, as a PNG (half size: points, not pixels).
    fn surface_png(&self, path: &std::path::Path) -> String {
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSDeviceRGBColorSpace};
        unsafe {
            let layer: *mut AnyObject = msg_send![self, layer];
            let Some(layer) = layer.as_ref() else { return "no layer\n".into() };
            let cur: *const IOSurfaceRef = msg_send![layer, contents];
            let Some(sf) = cur.as_ref() else { return "no surface\n".into() };
            sf.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
            let (w, h, stride) = (sf.width(), sf.height(), sf.bytes_per_row());
            let (ow, oh) = (w / 2, h / 2);
            let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), ow as isize, oh as isize, 8, 4, true, false, NSDeviceRGBColorSpace, (ow * 4) as isize, 32,
            );
            let Some(rep) = rep else {
                sf.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                return "no bitmap\n".into();
            };
            let base = sf.base_address().as_ptr() as *const u8;
            let dst = std::slice::from_raw_parts_mut(rep.bitmapData(), ow * oh * 4);
            for y in 0..oh {
                for x in 0..ow {
                    let p = base.add(y * 2 * stride + x * 2 * 4);
                    let d = &mut dst[(y * ow + x) * 4..][..4];
                    d.copy_from_slice(&[*p.add(2), *p.add(1), *p, *p.add(3)]);
                }
            }
            sf.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
            let props = objc2_foundation::NSDictionary::new();
            let png = rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props);
            let ok = png.is_some_and(|d| d.writeToFile_atomically(&objc2_foundation::NSString::from_str(&path.to_string_lossy()), true));
            if ok { format!("{} ({ow}x{oh})\n", path.display()) } else { "could not write\n".into() }
        }
    }

    /// "surface WxH px, N% non-black" for `apps` (checks that frames arrive without a screen).
    fn surface_info(&self) -> String {
        unsafe {
            let layer: *mut AnyObject = msg_send![self, layer];
            let Some(layer) = layer.as_ref() else { return "no layer".into() };
            let cur: *const IOSurfaceRef = msg_send![layer, contents];
            let Some(sf) = cur.as_ref() else { return "no surface".into() };
            sf.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
            let (w, h, stride) = (sf.width(), sf.height(), sf.bytes_per_row());
            let base = sf.base_address().as_ptr() as *const u8;
            let (mut lit, mut total) = (0usize, 0usize);
            for y in (0..h).step_by(8) {
                for x in (0..w).step_by(8) {
                    let p = base.add(y * stride + x * 4);
                    total += 1;
                    if *p > 16 || *p.add(1) > 16 || *p.add(2) > 16 {
                        lit += 1;
                    }
                }
            }
            sf.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
            format!("surface {w}x{h} px, {}% non-black", lit * 100 / total.max(1))
        }
    }

    fn show_surface(&self, surface: &IOSurfaceRef) {
        unsafe {
            let layer: *mut AnyObject = msg_send![self, layer];
            let Some(layer) = layer.as_ref() else { return };
            let _: () = msg_send![layer, setContentsScale: self.window().backingScaleFactor()];
            let obj = surface as *const IOSurfaceRef as *const AnyObject;
            let _: () = msg_send![layer, setContents: obj];
        }
    }

    /// Tell the guest the content size after a Mac resize.
    fn configure(&self) {
        let Some(w) = self.ivars().window.get() else { return };
        if self.ivars().restyling.get() {
            return;
        }
        let r = w.contentRectForFrameRect(w.frame());
        let size = (r.size.width.round() as i32, r.size.height.round() as i32);
        if size != self.ivars().size.replace(size) {
            self.ivars().cfgs.set(self.ivars().cfgs.get() + 1);
            self.send(Out::new(CONFIGURE).u32(self.ivars().id).i32(size.0).i32(size.1));
        }
    }

    /// Take the size the guest window has (it changed by itself or did not follow our Configure),
    /// keeping the content's top-left corner where it is, as the guest does.
    fn follow(&self, size: (i32, i32), cfgs: u32) {
        let Some(w) = self.ivars().window.get() else { return };
        if cfgs != self.ivars().cfgs.get() || w.inLiveResize() || size.0 < 1 || size.1 < 1 {
            return; // a Configure the guest has not seen yet, or the user is dragging
        }
        if size == self.ivars().size.get() {
            return;
        }
        self.ivars().size.set(size);
        let cur = w.contentRectForFrameRect(w.frame());
        let top = cur.origin.y + cur.size.height;
        let (cw, ch) = (size.0 as f64, size.1 as f64);
        let content = NSRect::new(NSPoint::new(cur.origin.x, top - ch), NSSize::new(cw, ch));
        let mut f = w.frameRectForContentRect(content);
        // Grown past the screen's edge (below the Dock, off the right side): move it back in.
        if let Some(vis) = w.screen().map(|s| s.visibleFrame()) {
            if f.origin.y < vis.origin.y {
                // Bottom on the Dock's edge; a window taller than the screen keeps its title bar.
                f.origin.y = if f.size.height <= vis.size.height { vis.origin.y } else { vis.origin.y + vis.size.height - f.size.height };
            }
            if f.origin.x + f.size.width > vis.origin.x + vis.size.width {
                f.origin.x = (vis.origin.x + vis.size.width - f.size.width).max(vis.origin.x);
            }
        }
        w.setFrame_display(f, true);
        vm_log_name(&self.ivars().vm, &format!("app window {}: guest size {}x{}", self.ivars().id, size.0, size.1));
    }

    /// The mouse is over this window's content now.
    fn mouse_inside(&self) -> bool {
        let Some(w) = self.ivars().window.get() else { return false };
        let r = w.contentRectForFrameRect(w.frame());
        let p = NSEvent::mouseLocation();
        w.isVisible() && p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
    }

    /// The event is over this view, not the window's title bar.
    fn over_content(&self, e: &NSEvent) -> bool {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let b = self.bounds();
        p.x >= 0.0 && p.y >= 0.0 && p.x < b.size.width && p.y < b.size.height
    }

    fn pointer(&self, e: &NSEvent) {
        // Mouse and scroll events carry the true modifiers too (a stuck Ctrl makes scrolling zoom).
        if self.window().isKeyWindow() {
            self.sync_mods(e.modifierFlags());
        }
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        if let Some(c) = CURSORS.with(|m| m.borrow().get(&self.ivars().vm).cloned()) {
            c.set();
        }
        self.send(Out::new(POINTER_MOVE).u32(self.ivars().id).f64(p.x).f64(p.y));
    }

    fn button(&self, e: &NSEvent, code: u32, pressed: bool) {
        self.pointer(e);
        self.send(Out::new(BUTTON).u32(self.ivars().id).u32(code).u32(pressed as u32));
    }

    /// The VM may hand files to the Mac from this window.
    fn can_drag_out(&self) -> bool {
        let vm = &self.ivars().vm;
        conn_caps(vm) & CAN_DRAG_OUT != 0 && crate::integrations::for_vm(vm).is_some_and(|s| s.file_drag.from_vm())
    }

    /// The pointer left the window with the button held: a guest drag of files may be under way.
    fn probe_drag_out(&self, e: &NSEvent) {
        if !self.ivars().drag_out_ok.get() || self.ivars().out.get() != 0 {
            return;
        }
        self.ivars().last_drag.replace(Some(e.retain()));
        // One probe per press.
        if self.ivars().probed.get() || self.over_content(e) {
            return;
        }
        let serial = next_serial();
        self.ivars().probe.set(serial);
        self.ivars().probed.set(true);
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        self.send(Out::new(DRAG_PROBE).u32(serial).u32(self.ivars().id).f64(p.x).f64(p.y));
    }

    /// The guest took a drag of files for us: start the Mac drag with file promises.
    fn drag_out(&self, serial: u32, paths: Vec<String>) {
        let ivars = self.ivars();
        let event = ivars.last_drag.borrow().clone();
        // The button is up already (or the drag never came from here): let the guest drag go.
        let (Some(event), true) = (event, NSEvent::pressedMouseButtons() & 1 != 0) else {
            self.send(Out::new(DRAG_OUT_END).u32(serial));
            return;
        };
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        let icon = NSImage::imageNamed(&ns("NSMultipleDocuments"));
        let mut items = Vec::new();
        let mut promises = Vec::new();
        for (i, path) in paths.into_iter().enumerate().take(256) {
            let promise = FilePromise::new(&ivars.vm, &path);
            let provider = NSFilePromiseProvider::initWithFileType_delegate(
                NSFilePromiseProvider::alloc(),
                &ns("public.data"),
                ProtocolObject::from_ref(&*promise),
            );
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), ProtocolObject::from_ref(&*provider));
            let off = 4.0 * i.min(8) as f64;
            let frame = NSRect::new(NSPoint::new(at.x - 16.0 + off, at.y - 16.0 + off), NSSize::new(32.0, 32.0));
            unsafe { item.setDraggingFrame_contents(frame, icon.as_deref().map(|i| &**i as &AnyObject)) };
            items.push(item);
            promises.push(promise);
        }
        // Kept for the window's life: a provider holds its delegate weakly, and a drop may still
        // be copying when the next drag starts.
        ivars.promises.borrow_mut().extend(promises);
        ivars.out.set(serial);
        let items = NSArray::from_retained_slice(&items);
        let session = self.beginDraggingSessionWithItems_event_source(&items, &event, ProtocolObject::from_ref(self));
        session.setAnimatesToStartingPositionsOnCancelOrFail(false);
        vm_log_name(&ivars.vm, &format!("app window {}: dragging {} files to the Mac", ivars.id, items.count()));
    }

    /// The Mac drag of guest files ended (dropped or not): cancel the guest's drag and release
    /// the button the guest still holds (the Mac drag took the mouse-up).
    fn drag_out_ended(&self) {
        let serial = self.ivars().out.replace(0);
        if serial == 0 {
            return;
        }
        self.ivars().probe.set(0);
        self.ivars().last_drag.replace(None);
        self.send(Out::new(DRAG_OUT_END).u32(serial));
        let code = if self.ivars().primary_click.replace(false) { 0x112 } else { 0x110 };
        self.send(Out::new(BUTTON).u32(self.ivars().id).u32(code).u32(0));
    }

    fn send_key(&self, code: u32, pressed: bool) {
        self.send(Out::new(KEY).u32(self.ivars().id).u32(code).u32(pressed as u32));
    }

    fn key(&self, e: &NSEvent, down: bool) {
        self.sync_mods(e.modifierFlags());
        if down && e.modifierFlags().contains(NSEventModifierFlags::Command) {
            if !mac_apps::is_presenter() { clipboard::tick(); }
        }
        let Some(code) = evdev_key(e.keyCode()) else { return };
        if down {
            // The guest repeats keys itself.
            if e.isARepeat() {
                return;
            }
            self.send_key(code, true);
            // macOS sends no key-up for a key pressed while ⌘ is held: release it right away.
            if e.modifierFlags().contains(NSEventModifierFlags::Command) {
                self.send_key(code, false);
            } else {
                self.ivars().pressed.borrow_mut().insert(code);
            }
        } else if self.ivars().pressed.borrow_mut().remove(&code) {
            self.send_key(code, false);
        }
    }

    /// Modifier keys, from the device-dependent bits so left and right are told apart.
    /// ⌘ is Ctrl in the guest and ⌃ is Meta (Super).
    fn modifiers(&self, flags: usize) {
        let old = self.ivars().mods.replace(flags);
        for (code, pressed) in crate::keyboard::modifier_changes(old, flags) {
            self.send_key(code, pressed);
        }
    }

    /// Every key event carries the true modifier state: release any modifier the guest still
    /// holds that is up now (a missed flagsChanged would leave ⌘ = Ctrl stuck, and typing turns
    /// into shortcuts), and press one that is down but was never sent.
    fn sync_mods(&self, f: NSEventModifierFlags) {
        let old = self.ivars().mods.get();
        let m = crate::keyboard::sync_modifiers(old, f);
        if m != old {
            // Should be rare: log it, it points at a missed flagsChanged somewhere.
            vm_log_name(&self.ivars().vm, &format!("app window {}: modifiers resynced {old:#x} → {m:#x}", self.ivars().id));
            self.modifiers(m);
        }
    }

    /// When this window gains focus, press the modifiers already held (they went down elsewhere,
    /// e.g. ⌘ during ⌘-Tab), so the guest's state matches the keyboard.
    fn mods_reset(&self) {
        let now = NSEvent::modifierFlags_class().0;
        self.ivars().mods.set(now & (1 << 16));
        self.modifiers(now);
    }

    fn release_all(&self) {
        let keys: Vec<u32> = self.ivars().pressed.borrow_mut().drain().collect();
        for k in keys {
            self.send_key(k, false);
        }
        let mods = self.ivars().mods.get();
        self.modifiers(mods & (1 << 16));
    }
}

fn vm_log_name(vm: &str, msg: &str) {
    if let Ok(cfg) = Config::load(vm) {
        vm_log(&cfg, msg);
    }
}

/// Mac virtual key code → Linux evdev key code. ⌘/⌃ are mapped in `modifiers`, not here.
pub(crate) fn evdev_key(kc: u16) -> Option<u32> {
    Some(match kc {
        0x00 => 30, 0x01 => 31, 0x02 => 32, 0x03 => 33, 0x04 => 35, 0x05 => 34, 0x06 => 44,
        0x07 => 45, 0x08 => 46, 0x09 => 47, 0x0A => 86, 0x0B => 48, 0x0C => 16, 0x0D => 17,
        0x0E => 18, 0x0F => 19, 0x10 => 21, 0x11 => 20, 0x12 => 2, 0x13 => 3, 0x14 => 4,
        0x15 => 5, 0x16 => 7, 0x17 => 6, 0x18 => 13, 0x19 => 10, 0x1A => 8, 0x1B => 12,
        0x1C => 9, 0x1D => 11, 0x1E => 27, 0x1F => 24, 0x20 => 22, 0x21 => 26, 0x22 => 23,
        0x23 => 25, 0x24 => 28, 0x25 => 38, 0x26 => 36, 0x27 => 40, 0x28 => 37, 0x29 => 39,
        0x2A => 43, 0x2B => 51, 0x2C => 53, 0x2D => 49, 0x2E => 50, 0x2F => 52, 0x30 => 15,
        0x31 => 57, 0x32 => 41, 0x33 => 14, 0x35 => 1,
        0x40 => 187, 0x41 => 83, 0x43 => 55, 0x45 => 78, 0x47 => 69, 0x48 => 115, 0x49 => 114,
        0x4A => 113, 0x4B => 98, 0x4C => 96, 0x4E => 74, 0x4F => 188, 0x50 => 189, 0x51 => 117,
        0x52 => 82, 0x53 => 79, 0x54 => 80, 0x55 => 81, 0x56 => 75, 0x57 => 76, 0x58 => 77,
        0x59 => 71, 0x5A => 190, 0x5B => 72, 0x5C => 73, 0x5D => 124, 0x5E => 89, 0x5F => 121,
        0x60 => 63, 0x61 => 64, 0x62 => 65, 0x63 => 61, 0x64 => 66, 0x65 => 67, 0x66 => 94,
        0x67 => 87, 0x68 => 92, 0x69 => 183, 0x6A => 186, 0x6B => 184, 0x6D => 68, 0x6E => 127,
        0x6F => 88, 0x71 => 185, 0x72 => 110, 0x73 => 102, 0x74 => 104, 0x75 => 111, 0x76 => 62,
        0x77 => 107, 0x78 => 60, 0x79 => 109, 0x7A => 59, 0x7B => 105, 0x7C => 106, 0x7D => 108,
        0x7E => 103,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_frames_length_and_type() {
        let m = Out::new(CONFIGURE).u32(7).i32(800).i32(-1).done();
        assert_eq!(u32::from_le_bytes(m[..4].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(m[4..6].try_into().unwrap()), CONFIGURE);
        assert_eq!(&m[8..12], &7u32.to_le_bytes());
        assert_eq!(&m[16..20], &(-1i32).to_le_bytes());
        let l = Out::new(LAUNCH).str("firefox").done();
        assert_eq!(u32::from_le_bytes(l[..4].try_into().unwrap()) as usize, l.len() - 4);
        assert_eq!(&l[12..], b"firefox");
    }

    #[test]
    fn in_reads_strings_and_runs_short_safely() {
        let mut b = Vec::new();
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&5u32.to_le_bytes());
        b.extend_from_slice(b"hello");
        let mut r = In(&b);
        assert_eq!(r.u32(), 3);
        assert_eq!(r.str(), "hello");
        assert_eq!(r.u32(), 0);
        assert_eq!(r.str(), "");
    }

    #[test]
    fn letters_and_arrows_map() {
        assert_eq!(evdev_key(0x00), Some(30)); // A
        assert_eq!(evdev_key(0x08), Some(46)); // C
        assert_eq!(evdev_key(0x24), Some(28)); // Return
        assert_eq!(evdev_key(0x7E), Some(103)); // Up
        assert_eq!(evdev_key(0x37), None); // ⌘ goes through modifiers
    }
}

// ------------------------------------------------------------------ Apps menu and Apps mode

/// Programs installed in each VM (name, command), read from the guest's .desktop files.
static INSTALLED: LazyLock<Mutex<HashMap<String, (Instant, Vec<(String, String)>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static LOADING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

const LIST_APPS: &str = r#"for f in /usr/share/applications/*.desktop /usr/local/share/applications/*.desktop \
  /var/lib/flatpak/exports/share/applications/*.desktop "$HOME"/.local/share/applications/*.desktop; do
  [ -f "$f" ] || continue
  awk -F= -v desktop="$(basename "$f")" '
    /^\[/ { main = ($0 == "[Desktop Entry]"); next }
    !main { next }
    $1 == "Name" && name == "" { name = substr($0, 6) }
    $1 == "Exec" && cmd == "" { cmd = substr($0, 6) }
    $1 == "Icon" { icon = substr($0, 6) }
    $1 == "StartupWMClass" { class = substr($0, 16) }
    $1 == "Type" { type = $2 }
    ($1 == "NoDisplay" || $1 == "Hidden" || $1 == "Terminal") && $2 == "true" { hide = 1 }
    END { if (type == "Application" && !hide && name != "" && cmd != "") print name "\t" cmd "\t" desktop "\t" icon "\t" class }' "$f"
done
"#;

/// Drop the `%u`-style field codes from a .desktop Exec line.
fn strip_field_codes(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|w| !(w.len() == 2 && w.starts_with('%')))
        .map(|w| w.replace("%%", "%"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_installed(text: &str) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut apps: Vec<(String, String)> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(n, e)| (n.trim().to_string(), strip_field_codes(e.split('\t').next().unwrap_or(e))))
        .filter(|(n, e)| !n.is_empty() && !e.is_empty() && seen.insert(n.to_lowercase()))
        .collect();
    apps.sort_by_key(|(n, _)| n.to_lowercase());
    apps
}

/// Read the guest's installed programs in the background (at most every 60 s).
fn refresh_installed(name: &str) {
    let fresh = INSTALLED.lock().unwrap().get(name).map(|(t, _)| t.elapsed() < Duration::from_secs(60)).unwrap_or(false);
    if fresh || !LOADING.lock().unwrap().insert(name.to_string()) {
        return;
    }
    let name = name.to_string();
    std::thread::spawn(move || {
        if let Ok(cfg) = Config::load(&name) {
            if let Ok(out) = ops::ssh_run(&cfg, LIST_APPS, Duration::from_secs(15)) {
                mac_apps::catalog(&name, &out);
                INSTALLED.lock().unwrap().insert(name.clone(), (Instant::now(), parse_installed(&out)));
            }
        }
        LOADING.lock().unwrap().remove(&name);
    });
}

/// The guest's compositor is connected: Apps mode and launching work.
pub(crate) fn connected(name: &str) -> bool {
    STATE.with(|s| s.borrow().by_vm.contains_key(name))
}

pub(crate) fn ready_for_quick_launch(name: &str) -> bool {
    STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(name).and_then(|id| s.conns.get(id)).is_some_and(|c| c.version >= 2)
    })
}

/// Test hook: move the guest pointer to (x, y) points in app window `id`, as a mouse move would.
pub(crate) fn test_pointer(name: &str, id: u32, x: f64, y: f64) -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(c) = s.by_vm.get(name).and_then(|i| s.conns.get(i)) else { return format!("{name}: not connected\n") };
        if !c.windows.contains_key(&id) && !mac_apps::has(name, id) {
            return format!("{name}: no app window {id}\n");
        }
        let _ = c.tx.send(Out::new(POINTER_MOVE).u32(id).f64(x).f64(y).done());
        format!("{name}: pointer to {x},{y} in window {id}\n")
    })
}

/// Test hook: click (press + release) `button` (evdev code: 0x110 left, 0x111 right) at (x, y)
/// points in app window `id`.
pub(crate) fn test_input(name: &str, id: u32, x: f64, y: f64, code: u32) -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(c) = s.by_vm.get(name).and_then(|i| s.conns.get(i)) else { return format!("{name}: not connected\n") };
        if !c.windows.contains_key(&id) && !mac_apps::has(name, id) {
            return format!("{name}: no app window {id}\n");
        }
        let _ = c.tx.send(Out::new(POINTER_MOVE).u32(id).f64(x).f64(y).done());
        let _ = c.tx.send(Out::new(BUTTON).u32(id).u32(code).u32(1).done());
        let _ = c.tx.send(Out::new(BUTTON).u32(id).u32(code).u32(0).done());
        format!("{name}: button {code:#x} at {x},{y} in window {id}\n")
    })
}

/// Test hook: a two-finger trackpad swipe over app window `id` at (x, y), as the Mac sends it at
/// 120 events a second: Began, Changed with a speed ramp moving `dy` points in all (positive =
/// content moves up, the wire's sign), Ended, then with `momentum` the Mac's glide (Began,
/// Changed decaying 6% a frame, Ended).
pub(crate) fn test_scroll(name: &str, id: u32, x: f64, y: f64, dy: f64, momentum: bool) -> String {
    let tx = STATE.with(|s| {
        let s = s.borrow();
        let c = s.by_vm.get(name).and_then(|i| s.conns.get(i))?;
        (c.windows.contains_key(&id) || mac_apps::has(name, id)).then(|| c.tx.clone())
    });
    let Some(tx) = tx else { return format!("{name}: not connected or no app window {id}\n") };
    const BEGAN: u32 = 1;
    const CHANGED: u32 = 4;
    const ENDED: u32 = 8;
    let ramp: Vec<f64> = (1..=20).map(|i| i.min(8) as f64).collect();
    let unit = dy / ramp.iter().sum::<f64>();
    let mut events: Vec<(f64, u32, u32)> = ramp.iter().enumerate().map(|(i, r)| (r * unit, if i == 0 { BEGAN } else { CHANGED }, 0)).collect();
    events.push((0.0, ENDED, 0));
    let mut glide = 0.0;
    if momentum {
        let mut v = 8.0 * unit;
        let mut first = true;
        while v.abs() > 0.5 {
            v *= 0.94;
            glide += v;
            events.push((v, 0, if first { BEGAN } else { CHANGED }));
            first = false;
        }
        events.push((0.0, 0, ENDED));
    }
    let n = events.len();
    let _ = tx.send(Out::new(POINTER_MOVE).u32(id).f64(x).f64(y).done());
    std::thread::spawn(move || {
        for (d, phase, mom) in events {
            std::thread::sleep(std::time::Duration::from_micros(8333));
            let _ = tx.send(Out::new(SCROLL).u32(id).f64(0.0).f64(d).u32(phase).u32(mom).u32(1).done());
        }
    });
    format!("{name}: scroll {dy:.0} + glide {glide:.0} points in {n} events in window {id}\n")
}

/// Test hook: a key chord in app window `id`: press the evdev codes in order, release in reverse.
pub(crate) fn test_keys(name: &str, id: u32, codes: &[u32]) -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(c) = s.by_vm.get(name).and_then(|i| s.conns.get(i)) else { return format!("{name}: not connected\n") };
        for &k in codes {
            let _ = c.tx.send(Out::new(KEY).u32(id).u32(k).u32(1).done());
        }
        for &k in codes.iter().rev() {
            let _ = c.tx.send(Out::new(KEY).u32(id).u32(k).u32(0).done());
        }
        format!("{name}: keys {codes:?} in window {id}\n")
    })
}

/// Test hook: resize app window `id` to w × h points of content, as dragging its edge would.
/// Test hook (DESKVM_UI_TEST): drop Mac files on window `id` (0: the Desktop window) at x, y,
/// in the process that shows the window, the same path as a drop from Finder.
pub(crate) fn test_drop(name: &str, id: u32, x: f64, y: f64, files: Vec<PathBuf>) -> String {
    if !crate::ui_test_hooks() {
        return "UI test hooks are off (start DeskVM with DESKVM_UI_TEST=1)\n".into();
    }
    if let Some(out) = mac_apps::drop_on(name, id, x, y, &files) {
        return out;
    }
    if files.is_empty() || !drop_allowed(name) {
        return format!("no drop: {}\n", if files.is_empty() { "no files" } else { "file drag into this VM is off, or its helper cannot take drops" });
    }
    drop_files(name, id, x, y, files);
    format!("ok{}\n", if mac_apps::is_presenter() { " (Mac app process)" } else { "" })
}

pub(crate) fn test_resize(name: &str, id: u32, w: f64, h: f64) -> String {
    if let Some(out) = mac_apps::resize(name, id, w, h) { return out; }
    let v = STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(name).and_then(|i| s.conns.get(i)).and_then(|c| c.windows.get(&id).cloned())
    });
    let Some(v) = v else { return format!("{name}: no app window {id}\n") };
    v.window().setContentSize(NSSize::new(w, h));
    format!("{name}: window {id} resized to {w}x{h}\n")
}

/// Test hook: a left-button drag in app window `id` from (x, y) points (content top-left) by
/// (dx, dy): press, ten moves 50 ms apart, release. The events go through the window like a
/// person's (hit-testing, our handlers), without the window server.
pub(crate) fn test_drag(name: &str, id: u32, x: f64, y: f64, dx: f64, dy: f64) -> String {
    let v = STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(name).and_then(|i| s.conns.get(i)).and_then(|c| c.windows.get(&id).cloned())
    });
    let Some(v) = v else { return format!("{name}: no app window {id} in this process\n") };
    for step in 0..=12u32 {
        let v = v.clone();
        let fire = RcBlock::new(move |_t: NonNull<NSTimer>| {
            let w = v.window();
            let k = f64::from(step.min(10)) / 10.0;
            let at = v.convertPoint_toView(NSPoint::new(x + dx * k, y + dy * k), None);
            let kind = match step {
                0 => objc2_app_kit::NSEventType::LeftMouseDown,
                12 => objc2_app_kit::NSEventType::LeftMouseUp,
                _ => objc2_app_kit::NSEventType::LeftMouseDragged,
            };
            let ts = objc2_foundation::NSProcessInfo::processInfo().systemUptime();
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, at, NSEventModifierFlags::empty(), ts, w.windowNumber(), None, 0, 1, if step == 12 { 0.0 } else { 1.0 },
            );
            if let Some(e) = e {
                w.sendEvent(&e);
            }
        });
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.05 * f64::from(step) + 0.01, false, &fire) };
    }
    format!("{name}: dragging window {id} from {x},{y} by {dx},{dy}\n")
}

/// Test hook: app window `id`'s picture as a PNG at `path`.
pub(crate) fn test_png(name: &str, id: u32, path: &std::path::Path) -> String {
    if let Some(out) = mac_apps::png(name, id, path) { return out; }
    let v = STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(name).and_then(|i| s.conns.get(i)).and_then(|c| c.windows.get(&id).cloned())
    });
    match v {
        Some(v) => v.surface_png(path),
        None => format!("{name}: no app window {id}\n"),
    }
}

/// Test hook: ask the guest to close app window `id`, as the Mac close button does.
pub(crate) fn test_close(name: &str, id: u32) -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(c) = s.by_vm.get(name).and_then(|i| s.conns.get(i)) else { return format!("{name}: not connected\n") };
        let _ = c.tx.send(Out::new(CLOSE_REQUEST).u32(id).done());
        format!("{name}: close asked for window {id}\n")
    })
}

/// Bring the VM's newest app window forward and give it focus (the progress window's Show).
fn front_newest(name: &str, mtm: MainThreadMarker) {
    if mac_apps::front(name, None) { return; }
    let view = STATE.with(|s| {
        let s = s.borrow();
        let c = s.by_vm.get(name).and_then(|id| s.conns.get(id))?;
        c.windows.iter().max_by_key(|(id, _)| **id).map(|(_, v)| v.clone())
    });
    if let Some(v) = view {
        let w = v.window();
        if w.isMiniaturized() {
            w.deminiaturize(None);
        }
        w.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(mtm).activate();
    }
}

fn window_count(name: &str) -> usize {
    mac_apps::count(name) + STATE.with(|s| {
        let s = s.borrow();
        s.by_vm.get(name).and_then(|id| s.conns.get(id)).map(|c| c.windows.len()).unwrap_or(0)
    })
}

/// The VM whose app window is the key window, if any.
fn key_app_vm(mtm: MainThreadMarker) -> Option<String> {
    if let Some(vm) = mac_apps::active_vm() { return Some(vm); }
    let key = NSApplication::sharedApplication(mtm).keyWindow()?;
    STATE.with(|s| {
        s.borrow().conns.values().find_map(|c| {
            c.windows.values().any(|v| std::ptr::eq(v.window(), &*key)).then(|| c.vm.clone())
        })
    })
}

#[derive(Clone)]
enum Action {
    NewPersonal(bool),
    PersonalHub,
    OpenPersonal(String),
    SaveTemplate(String),
    MacApp(String, String),
    IdleSuspend(String),
    Launch(String, String),
    /// From the status menu: open a VM's program as its own Mac window (Apps mode).
    OpenApp(String, String, String),
    Quick(debian::App, Option<String>),
    Mode(String, bool),
    Refresh(String),
    Start(String),
    Stop(String),
    Show(String),
    Library,
    Suspend(String),
    Restart(String),
    ForceStop(String),
    /// Select the VM in the library and bring it forward.
    Reveal(String),
    Quit,
    Login,
    InstallCli,
    DebianImage,
    Autostart(String),
    /// A pending policy request: the owner answers in a dialog (src/policy.rs).
    PolicyRequest(String),
}

thread_local! {
    static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    static MENU: OnceCell<Retained<AppsMenu>> = const { OnceCell::new() };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMAppsMenu"]
    pub(crate) struct AppsMenu;

    unsafe impl NSObjectProtocol for AppsMenu {}

    unsafe impl NSMenuDelegate for AppsMenu {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            if menu.title().to_string() == STATUS_MENU {
                self.fill_quick(menu);
            } else {
                self.fill(menu);
            }
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, menu: &NSMenu) {
            if menu.title().to_string() == STATUS_MENU {
                status_panel::record_open();
            }
        }
    }

    impl AppsMenu {
        #[unsafe(method(workspaceInboxAction:))]
        fn workspace_inbox_action(&self, item: &NSMenuItem) {
            let Some(value) = item.representedObject().and_then(|v| v.downcast::<NSString>().ok()) else {return};
            if let Ok(entry) = serde_json::from_str(&value.to_string()) {
                MANAGER.with(|m| { if let Some(manager) = m.get() {manager.open_attention(entry);} });
            }
        }

        #[unsafe(method(appsAction:))]
        fn apps_action(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) else { return };
            let tag = item.tag();
            let action = ACTIONS.with(|a| a.borrow().get(tag as usize).cloned());
            if let Some(action) = action {
                perform_action(action, self.mtm());
            }
        }
    }
);

fn perform_action(action: Action, mtm: MainThreadMarker) {
    // Opening a program: take focus now, while the click allows it. macOS refuses an app that
    // asks seconds later, when the window arrives and the user is still in another app.
    if matches!(action, Action::Launch(..) | Action::OpenApp(..) | Action::Quick(..)) {
        NSApplication::sharedApplication(mtm).activate();
    }
    match action {
        Action::PolicyRequest(id) => crate::policy::ask_owner(&id, mtm),
        Action::OpenPersonal(vm) => mac_apps::reopen(&vm, mtm),
        Action::SaveTemplate(vm) => mac_apps::save_template_dialog(&vm, mtm),
        Action::NewPersonal(import) => mac_apps::personal_dialog(import, mtm),
        Action::PersonalHub => MANAGER.with(|m| { if let Some(m) = m.get() { m.show_personal_hub(); } }),
        Action::MacApp(vm, id) => mac_apps::add(&vm, &id),
        Action::IdleSuspend(vm) => mac_apps::idle_toggle(&vm),
        Action::Launch(vm, cmd) => {
            if !mac_apps::focus_command(&vm, &cmd) { launch(&vm, &mac_apps::menu_command(&vm, &cmd)); }
        }
        Action::OpenApp(vm, name, cmd) => {
            if mac_apps::focus_command(&vm, &cmd) { return; }
            recent::add(&vm, &name, &cmd);
            set_mode_inner(&vm, true, mtm, false);
            launch(&vm, &mac_apps::menu_command(&vm, &cmd));
            status_panel::expect_window(&vm, &name);
        }
        Action::Quick(app, vm) => MANAGER.with(|m| {
            if let Some(m) = m.get() {
                m.open_quick_app_from_menu(app, vm.as_deref());
            }
        }),
        Action::Mode(vm, on) => set_mode(&vm, on, mtm),
        Action::Refresh(vm) => {
            INSTALLED.lock().unwrap().remove(&vm);
            refresh_installed(&vm);
        }
        Action::Start(vm) => {
            MANAGER.with(|m| {
                if let Some(m) = m.get() {
                    m.start_vm(&vm);
                }
            });
        }
        Action::Stop(vm) => {
            let w = MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(&vm).cloned()));
            if let Some(w) = w {
                w.request_stop();
            }
        }
        Action::Show(vm) => {
            if !connected(&vm) && Config::load(&vm).is_ok_and(|cfg| cfg.distro == "debian") {
                MANAGER.with(|m| {
                    if let Some(m) = m.get() {
                        m.open_quick_app_from_menu(debian::App::Desktop, Some(&vm));
                    }
                });
                return;
            }
            let w = MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(&vm).cloned()));
            if let Some(w) = w {
                if w.apps_mode() {
                    set_mode(&vm, false, mtm);
                } else {
                    w.window().makeKeyAndOrderFront(None);
                    NSApplication::sharedApplication(mtm).activate();
                }
            }
        }
        Action::Login => {
            if let Err(e) = login::set(!login::enabled()) {
                let alert = NSAlert::new(mtm);
                alert.setMessageText(&ns("Could not change Open at login"));
                alert.setInformativeText(&ns(&e));
                alert.runModal();
            }
        }
        Action::DebianImage => {
            use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseDirectories(false);
            panel.setCanChooseFiles(true);
            panel.setAllowsMultipleSelection(false);
            panel.setMessage(Some(&ns("Choose a DeskVM Debian image from GitHub. Use base for commands or desktop for browser and personal workspaces. DeskVM checks the release digest before installing.")));
            panel.setPrompt(Some(&ns("Verify & Install")));
            if panel.runModal() == NSModalResponseOK
                && let Some(path) = panel.URL().and_then(|url| url.path())
            {
                let path = std::path::PathBuf::from(path.to_string());
                std::thread::spawn(move || {
                    let result = debian::import_image(&path);
                    DispatchQueue::main().exec_async(move || {
                        let alert = NSAlert::new(MainThreadMarker::new().unwrap());
                        let (title, message) = match result {
                            Ok(value) => ("Debian image ready", format!("Verified {}. You can retry the workspace now.", value["file"].as_str().unwrap_or_default())),
                            Err(reason) => ("Could not install Debian", reason),
                        };
                        alert.setMessageText(&ns(title));
                        alert.setInformativeText(&ns(&message));
                        alert.runModal();
                    });
                });
            }
        }
        Action::InstallCli => {
            let alert = NSAlert::new(mtm);
            match cli::install() {
                Ok(message) => {
                    alert.setMessageText(&ns("Terminal command installed"));
                    alert.setInformativeText(&ns(&message));
                    alert.addButtonWithTitle(&ns("Done"));
                    alert.addButtonWithTitle(&ns("Copy skill install command"));
                    if alert.runModal() == 1001 {
                        let board = objc2_app_kit::NSPasteboard::generalPasteboard();
                        board.clearContents();
                        board.setString_forType(&ns("deskvm skill install --global"), unsafe { objc2_app_kit::NSPasteboardTypeString });
                    }
                }
                Err(error) => {
                    alert.setMessageText(&ns("Could not install the Terminal command"));
                    alert.setInformativeText(&ns(&error));
                    alert.runModal();
                }
            }
        }
        Action::Autostart(vm) => {
            let on = Config::load(&vm).map(|c| c.autostart).unwrap_or(false);
            let _ = login::set_autostart(&vm, !on);
        }
        Action::Suspend(vm) => {
            let w = MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(&vm).cloned()));
            if let Some(w) = w {
                match w.suspend_blocker() {
                    None => w.suspend(),
                    Some(why) => {
                        let alert = NSAlert::new(mtm);
                        alert.setMessageText(&ns(&format!("Cannot suspend {vm}")));
                        alert.setInformativeText(&ns(&why));
                        alert.runModal();
                    }
                }
            }
        }
        Action::Restart(vm) => MANAGER.with(|m| {
            if let Some(m) = m.get() {
                m.restart_vm(&vm);
            }
        }),
        Action::ForceStop(vm) => {
            let w = MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(&vm).cloned()));
            if let Some(w) = w {
                w.force_stop();
            }
        }
        Action::Reveal(vm) => MANAGER.with(|m| {
            if let Some(m) = m.get() {
                m.show_vm(&vm);
            }
        }),
        Action::Quit => {
            // On the next run-loop turn, not inside a main-queue block: terminate's wait-for-VMs
            // loop needs the main queue free (see the control socket's "quit").
            let app = NSApplication::sharedApplication(mtm);
            let _: () = unsafe {
                msg_send![&*app, performSelector: sel!(terminate:), withObject: std::ptr::null::<AnyObject>(), afterDelay: 0.0f64]
            };
        }
        Action::Library => {
            MANAGER.with(|m| {
                if let Some(m) = m.get() {
                    m.show_library();
                }
            });
        }
    }
}

impl AppsMenu {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }

    fn item(&self, menu: &NSMenu, title: &str, action: Option<Action>) -> Retained<NSMenuItem> {
        let mtm = self.mtm();
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(title),
                action.as_ref().map(|_| sel!(appsAction:)),
                &ns(""),
            )
        };
        if let Some(a) = action {
            let tag = ACTIONS.with(|v| {
                let mut v = v.borrow_mut();
                v.push(a);
                v.len() - 1
            });
            item.setTag(tag as isize);
            unsafe { item.setTarget(Some(self)) };
        } else {
            item.setEnabled(false);
        }
        menu.addItem(&item);
        item
    }

    /// Rebuild the menu: per running VM, the mode switch and its installed programs.
    fn fill(&self, menu: &NSMenu) {
        let mtm = self.mtm();
        menu.removeAllItems();
        menu.setAutoenablesItems(false);
        ACTIONS.with(|a| a.borrow_mut().clear());
        self.item(menu, "Workspaces…", Some(Action::PersonalHub));
        let quick = self.item(menu, "Quick Launch", None);
        quick.setEnabled(true);
        let shortcuts = NSMenu::new(mtm);
        shortcuts.setAutoenablesItems(false);
        for (app, _) in debian::App::SHORTCUTS {
            self.item(&shortcuts, app.name(), Some(Action::Quick(app, None)));
        }
        quick.setSubmenu(Some(&shortcuts));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        // Every VM: running ones with their mode and programs, stopped ones with Start.
        let running: HashMap<String, bool> = MANAGER.with(|m| {
            let Some(m) = m.get() else { return HashMap::new() };
            m.ivars()
                .running
                .borrow()
                .iter()
                .filter(|(_, w)| !is_down(w.raw_state()))
                .map(|(n, w)| (n.clone(), w.apps_mode()))
                .collect()
        });
        let all = list_vms();
        if all.is_empty() {
            self.item(menu, "No VMs yet", None);
        }
        for (i, vm) in all.iter().enumerate() {
            if i > 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            let Some(&apps_mode) = running.get(vm) else {
                self.item(menu, &format!("○ {vm} — stopped"), None);
                self.item(menu, "Start", Some(Action::Start(vm.clone())));
                self.autostart_item(menu, vm);
                continue;
            };
            let supports_apps = Config::load(vm).is_ok_and(|cfg| cfg.supports_apps());
            let up = supports_apps && connected(vm);
            let base_ready = !up && ops::guest_info(vm).is_some_and(|guest| guest.debian_base && guest.error.is_none());
            let mode = if apps_mode { "Apps mode" } else if base_ready { "Console" } else { "Desktop mode" };
            self.item(menu, &format!("● {vm} — {mode}"), None);
            self.item(menu, if apps_mode { "Show Desktop   ⌃⌘C" } else { "Show Desktop" }, Some(if apps_mode {
                Action::Mode(vm.clone(), false)
            } else {
                Action::Show(vm.clone())
            }));
            if supports_apps && !apps_mode {
                if up {
                    self.item(menu, "Switch to Apps mode   ⌃⌘C", Some(Action::Mode(vm.clone(), true)));
                } else if !base_ready {
                    self.item(menu, "Apps mode: waiting for the guest helper", None);
                }
            }
            self.item(menu, "Shut down", Some(Action::Stop(vm.clone())));
            self.autostart_item(menu, vm);
            if !up {
                continue;
            }
            refresh_installed(vm);
            let open = self.item(menu, "Open app", None);
            open.setEnabled(true);
            let sub = NSMenu::new(mtm);
            sub.setAutoenablesItems(false);
            match INSTALLED.lock().unwrap().get(vm).map(|(_, a)| a.clone()) {
                Some(apps) if !apps.is_empty() => {
                    for (name, cmd) in apps {
                        self.item(&sub, &name, Some(Action::Launch(vm.clone(), cmd)));
                    }
                }
                Some(_) => {
                    self.item(&sub, "No programs found", None);
                }
                None => {
                    self.item(&sub, "Loading…", None);
                }
            }
            sub.addItem(&NSMenuItem::separatorItem(mtm));
            self.item(&sub, "Refresh the list", Some(Action::Refresh(vm.clone())));
            open.setSubmenu(Some(&sub));
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let login_item = self.item(menu, "Open deskvm at login", Some(Action::Login));
        login_item.setState(if login::enabled() { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
        self.item(menu, "Install Debian Image…", Some(Action::DebianImage));
        self.item(menu, "Install Terminal Command", Some(Action::InstallCli));
        self.item(menu, "Open deskvm…", Some(Action::Library));
    }

    /// The status-item menu: everything that opens an app in one or two clicks. Debian Quick
    /// Launch, then every VM: running ones with their recent programs inline and all programs one
    /// level down, stopped ones with Start.
    /// The status item's menu, rebuilt each time it opens. Programs come first (Quick Launch, then
    /// each VM's recent programs and the rest under All Apps); each VM's lifecycle sits one level
    /// down under Controls so it never pushes the programs apart.
    fn fill_quick(&self, menu: &NSMenu) {
        let mtm = self.mtm();
        menu.removeAllItems();
        menu.setAutoenablesItems(false);
        ACTIONS.with(|a| a.borrow_mut().clear());
        let symbol = |item: &NSMenuItem, name: &str| {
            if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name), None) {
                item.setImage(Some(&image));
            }
        };
        let requests = crate::sandbox::sessions::attention_items().unwrap_or_default();
        let policy_requests = crate::policy::pending();
        if !requests.is_empty() || !policy_requests.is_empty() {
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&ns("Needs attention"),mtm));
        }
        for r in &policy_requests {
            let item = self.item(menu, &crate::policy::menu_label(r), Some(Action::PolicyRequest(r.id.clone())));
            item.setToolTip(Some(&ns(&r.reason)));
            symbol(&item, "hand.raised");
        }
        if !requests.is_empty() {
            for entry in &requests {
                let item = self.item(menu,&entry.label(),None);
                // Keep the originating ticket with this item through menu rebuilds.
                let value = ns(&serde_json::to_string(entry).unwrap());
                unsafe {
                    item.setRepresentedObject(Some(&value));
                    item.setTarget(Some(self));
                    item.setAction(Some(sel!(workspaceInboxAction:)));
                }
                item.setEnabled(true);
            }
        }
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&ns("Personal Workspaces"), mtm));
        symbol(&self.item(menu, "Manage Workspaces…", Some(Action::PersonalHub)), "rectangle.grid.2x2");
        for vm in list_vms() {
            if let Some(t) = Config::load(&vm).ok().and_then(|c| c.personal) {
                let item = self.item(menu, &mac_apps::personal_label(&vm, &t), Some(Action::OpenPersonal(vm.clone())));
                item.setToolTip(Some(&ns(&format!("Open {} in {vm}", t.label))));
                symbol(&item, if t.id() == "firefox" { "globe" } else { "terminal" });
            }
        }
        symbol(&self.item(menu, "New Dedicated Browser…", Some(Action::NewPersonal(false))), "macwindow.badge.plus");
        symbol(&self.item(menu, "Open Profile File…", Some(Action::NewPersonal(true))), "doc.badge.plus");
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&ns("Quick Launch"), mtm));
        if let Some(progress) = quick_progress() {
            let item = self.item(menu, &library::capitalize(&progress), None);
            symbol(&item, "arrow.down.circle");
        }
        for (app, icon) in debian::App::SHORTCUTS {
            let item = self.item(menu, app.name(), Some(Action::Quick(app, None)));
            symbol(&item, icon);
        }
        let (running, suspendable) = MANAGER.with(|m| {
            let Some(m) = m.get() else { return Default::default() };
            let running = m.ivars().running.borrow();
            let up: HashMap<String, bool> = running.iter().filter(|(_, w)| !is_down(w.raw_state()))
                .map(|(n, w)| (n.clone(), w.apps_mode())).collect();
            let blockers: HashMap<String, Option<String>> = running.iter().filter(|(n, _)| up.contains_key(*n))
                .map(|(n, w)| (n.clone(), w.suspend_blocker())).collect();
            (up, blockers)
        });
        let states: HashMap<String, String> = MANAGER.with(|m| {
            let Some(m) = m.get() else { return HashMap::new() };
            list_vms().into_iter().map(|n| { let s = m.state_text(&n); (n, s) }).collect()
        });
        let mut all = list_vms();
        // Running VMs first: their programs are what this menu is for.
        all.sort_by_key(|vm| !running.contains_key(vm));
        for vm in &all {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let state = states.get(vm).map(String::as_str).unwrap_or("stopped");
            let Some(&apps_mode) = running.get(vm) else {
                menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&ns(&format!("{vm} · {}", library::capitalize(state))), mtm));
                let resume = state == "suspended";
                let start = self.item(menu, if resume { "Resume" } else { "Start" }, Some(Action::Start(vm.clone())));
                symbol(&start, "play.fill");
                mac_apps::menu(self, menu, vm, false);
                let controls = self.item(menu, "Controls", None);
                controls.setEnabled(true);
                symbol(&controls, "gearshape");
                let sub = NSMenu::new(mtm);
                sub.setAutoenablesItems(false);
                self.autostart_item(&sub, vm);
                self.item(&sub, "Show in Library", Some(Action::Reveal(vm.clone())));
                controls.setSubmenu(Some(&sub));
                continue;
            };
            let supports_apps = Config::load(vm).is_ok_and(|cfg| cfg.supports_apps());
            let up = supports_apps && connected(vm);
            let base_ready = !up && ops::guest_info(vm).is_some_and(|guest| guest.debian_base && guest.error.is_none());
            let mode = if ops::guest_screen_locked(vm) { "Locked" } else if apps_mode { "Apps mode" } else if base_ready { "Console" } else { "Desktop" };
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(&ns(&format!("{vm} · {mode}")), mtm));
            if supports_apps && !up && !base_ready {
                let item = self.item(menu, "Starting…", None);
                symbol(&item, "hourglass");
            } else if up {
                refresh_installed(vm);
                let installed = INSTALLED.lock().unwrap().get(vm).map(|(_, a)| a.clone());
                for (name, cmd) in recent::list(vm).into_iter().take(6) {
                    self.item(menu, &name, Some(Action::OpenApp(vm.clone(), name.clone(), cmd)));
                }
                let more = self.item(menu, "All Apps", None);
                more.setEnabled(true);
                symbol(&more, "square.grid.2x2");
                let sub = NSMenu::new(mtm);
                sub.setAutoenablesItems(false);
                match installed {
                    Some(apps) if !apps.is_empty() => {
                        for (name, cmd) in apps {
                            self.item(&sub, &name, Some(Action::OpenApp(vm.clone(), name.clone(), cmd)));
                        }
                    }
                    Some(_) => {
                        self.item(&sub, "No programs found", None);
                    }
                    None => {
                        self.item(&sub, "Loading… (open the menu again)", None);
                    }
                }
                more.setSubmenu(Some(&sub));
            }
            mac_apps::menu(self, menu, vm, up);
            let controls = self.item(menu, "Controls", None);
            controls.setEnabled(true);
            symbol(&controls, "gearshape");
            let sub = NSMenu::new(mtm);
            sub.setAutoenablesItems(false);
            if supports_apps {
                let toggle = self.item(&sub, "Apps Mode", connected(vm).then(|| Action::Mode(vm.clone(), !apps_mode)));
                toggle.setState(if apps_mode { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
                toggle.setToolTip(Some(&ns("Each program in its own Mac window. ⌃⌘C switches from any DeskVM window.")));
            }
            if !apps_mode {
                self.item(&sub, "Show Desktop", Some(Action::Show(vm.clone())));
            }
            sub.addItem(&NSMenuItem::separatorItem(mtm));
            let blocker = suspendable.get(vm).cloned().flatten();
            let suspend = self.item(&sub, "Suspend", blocker.is_none().then(|| Action::Suspend(vm.clone())));
            if let Some(why) = blocker {
                suspend.setToolTip(Some(&ns(&library::capitalize(&why))));
            }
            self.item(&sub, "Restart", Some(Action::Restart(vm.clone())));
            self.item(&sub, "Shut Down", Some(Action::Stop(vm.clone())));
            // Hold ⌥ to swap Shut Down for Force Stop, as in the Apple menu.
            let force = self.item(&sub, "Force Stop", Some(Action::ForceStop(vm.clone())));
            force.setKeyEquivalentModifierMask(objc2_app_kit::NSEventModifierFlags::Option);
            force.setAlternate(true);
            sub.addItem(&NSMenuItem::separatorItem(mtm));
            self.autostart_item(&sub, vm);
            self.item(&sub, "Show in Library", Some(Action::Reveal(vm.clone())));
            controls.setSubmenu(Some(&sub));
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        self.item(menu, "Open Library", Some(Action::Library));
        let quit = self.item(menu, "Quit DeskVM", Some(Action::Quit));
        quit.setKeyEquivalent(&ns("q"));
    }

    fn autostart_item(&self, menu: &NSMenu, vm: &str) {
        let on = Config::load(vm).map(|c| c.autostart).unwrap_or(false);
        let item = self.item(menu, "Start When DeskVM Opens", Some(Action::Autostart(vm.to_string())));
        item.setState(if on { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
    }
}

/// Title of the status item's menu (its delegate fills it with `fill_quick`).
pub(crate) const STATUS_MENU: &str = "DeskVM Quick";

/// Programs opened from the status menu per VM, newest first (`~/vms/.recent-apps`).
mod recent {
    use std::path::PathBuf;

    fn file() -> PathBuf {
        crate::vms_root().join(".recent-apps")
    }

    fn read() -> Vec<(String, String, String)> {
        std::fs::read_to_string(file())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(3, '\t');
                Some((p.next()?.to_string(), p.next()?.to_string(), p.next()?.to_string()))
            })
            .collect()
    }

    pub(super) fn list(vm: &str) -> Vec<(String, String)> {
        read().into_iter().filter(|(v, _, _)| v == vm).map(|(_, n, c)| (n, c)).collect()
    }

    pub(super) fn add(vm: &str, name: &str, cmd: &str) {
        let mut all = read();
        all.retain(|(v, n, _)| !(v == vm && n == name));
        all.insert(0, (vm.to_string(), name.to_string(), cmd.to_string()));
        // At most 8 per VM.
        let mut seen: std::collections::HashMap<String, usize> = Default::default();
        all.retain(|(v, _, _)| {
            let n = seen.entry(v.clone()).or_default();
            *n += 1;
            *n <= 8
        });
        let text: String = all.iter().map(|(v, n, c)| format!("{v}\t{n}\t{c}\n")).collect();
        let _ = std::fs::write(file(), text);
    }
}

/// Install the application's VMs menu.
pub(crate) fn install_menus(bar: &NSMenu, mtm: MainThreadMarker) {
    let target = AppsMenu::new(mtm);
    let top = NSMenuItem::new(mtm);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("VMs"));
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    top.setSubmenu(Some(&menu));
    bar.addItem(&top);
    let _ = MENU.with(|stored| stored.set(target));
}

pub(crate) fn install_status_item(mtm: MainThreadMarker) {
    MENU.with(|stored| {
        if let Some(target) = stored.get() {
            status_panel::install(mtm, target);
        }
    });
}

pub(crate) fn update_workspace_attention(count: usize, notify: bool) {
    status_panel::workspace_attention(count, notify);
}
pub(crate) fn refresh_status_panel() {
    status_panel::refresh();
}

/// Leave Apps mode and show the VM's desktop window.
pub(crate) fn show_desktop(vm: &str, mtm: MainThreadMarker) {
    set_mode(vm, false, mtm);
}

pub(crate) fn hide_quick_progress() {
    status_panel::hide_progress();
}

pub(crate) fn show_status_panel() -> String {
    if status_panel::open() { "opened the DeskVM menu\n" } else { "menu bar item unavailable\n" }.into()
}

thread_local! {
    /// VMs resumed from a save made in Apps mode, waiting for their helper to reconnect.
    static RESUME_APPS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub(crate) fn resume_in_apps_mode(vm: &str) {
    RESUME_APPS.with(|r| r.borrow_mut().insert(vm.to_string()));
}

/// From the library tick: put resumed VMs back in Apps mode once they reconnect (and forget
/// ones that stopped).
pub(crate) fn resume_pending(mtm: MainThreadMarker) {
    let ready: Vec<String> = RESUME_APPS.with(|r| {
        let mut r = r.borrow_mut();
        let up = |vm: &String| MANAGER.with(|m| m.get().is_some_and(|m| m.is_up(vm)));
        r.retain(|vm| up(vm));
        let ready: Vec<String> = r.iter().filter(|vm| connected(vm)).cloned().collect();
        for vm in &ready {
            r.remove(vm);
        }
        ready
    });
    for vm in ready {
        set_mode_inner(&vm, true, mtm, false);
    }
}

/// What Quick Launch is doing right now ("downloading Debian: 37% of 1.2 GB"), while it is.
pub(crate) fn quick_progress() -> Option<String> {
    let vm = MANAGER.with(|m| m.get().and_then(|m| m.quick_launch_vm()))?;
    let preparing = PREPARING.lock().unwrap().get(&vm).cloned();
    let app_progress = || MANAGER.with(|m| m.get().and_then(|m| m.quick_app_progress()));
    Some(preparing.or_else(app_progress).unwrap_or_else(|| format!("starting {vm}")))
}

pub(crate) fn test_status_panel(kind: &str, title: &str) -> String {
    if kind == "inspect" {
        return status_panel::diagnostics();
    }
    if status_panel::test_action(kind, title) { "ok\n" } else { "panel control unavailable\n" }.into()
}

/// Switch a VM between Desktop mode (its window shown) and Apps mode (window hidden, programs
/// as their own Mac windows).
pub(crate) fn set_mode(vm: &str, apps_mode: bool, mtm: MainThreadMarker) {
    set_mode_inner(vm, apps_mode, mtm, true);
}

pub(crate) fn quick_launch(vm: &str, app: debian::App, mtm: MainThreadMarker) {
    if let Some(command) = app.command() {
        if mac_apps::front(vm, Some(app.id())) { hide_quick_progress(); return; }
        set_mode_inner(vm, true, mtm, false);
        launch(vm, &personal::launch_command(vm, app.id(), command));
        status_panel::expect_window(vm, app.name());
    } else if app == debian::App::Desktop {
        show_desktop(vm, mtm);
        hide_quick_progress();
    }
}

fn set_mode_inner(vm: &str, apps_mode: bool, mtm: MainThreadMarker, show_menu_when_empty: bool) {
    let win = MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(vm).cloned()));
    let Some(win) = win else { return };
    if apps_mode && !win.supports_apps() {
        return;
    }
    if apps_mode && ops::guest_screen_locked(vm) {
        show_desktop(vm, mtm);
        return;
    }
    if apps_mode && !connected(vm) {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&ns("Apps mode is not available yet"));
        alert.setInformativeText(&ns(&format!(
            "The deskvm-apps helper is not running in {vm}. Programs will open as Mac windows once it connects."
        )));
        alert.runModal();
        return;
    }
    win.set_apps_mode(apps_mode);
    STATE.with(|s| {
        let s = s.borrow();
        if let Some(c) = s.by_vm.get(vm).and_then(|id| s.conns.get(id)) {
            if c.version >= 2 {
                let _ = c.tx.send(Out::new(SET_MODE).u32(apps_mode as u32).done());
            }
        }
    });
    if apps_mode && show_menu_when_empty {
        // KDE's windows arrive in a moment; if none do, open the menu so the next step is clear.
        let vm = vm.to_string();
        let check = RcBlock::new(move |_t: NonNull<NSTimer>| {
            if window_count(&vm) == 0 && vm_apps_mode(&vm) {
                status_panel::open();
            }
        });
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.5, false, &check) };
    }
}

/// ⌃⌘C: from the desktop window → Apps mode; from an app window → back to the desktop.
pub(crate) fn toggle_front(mtm: MainThreadMarker) -> bool {
    if let Some(vm) = key_app_vm(mtm) {
        set_mode(&vm, false, mtm);
        return true;
    }
    let key = NSApplication::sharedApplication(mtm).keyWindow();
    let front = MANAGER.with(|m| {
        let m = m.get()?;
        let running = m.ivars().running.borrow();
        running
            .iter()
            .find(|(_, w)| w.supports_apps() && key.as_deref().map(|k| std::ptr::eq(k, w.window())).unwrap_or(false))
            .map(|(n, w)| (n.clone(), w.apps_mode()))
    });
    match front {
        Some((vm, on)) => {
            set_mode(&vm, !on, mtm);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    fn installed_apps_parse_sort_dedupe_and_drop_field_codes() {
        let out = "Firefox\tfirefox %u\nfoot\tfoot\nfirefox\tfirefox --new\nKonsole\tkonsole %%x %F\nbad line\n";
        let apps = parse_installed(out);
        assert_eq!(
            apps,
            vec![
                ("Firefox".to_string(), "firefox".to_string()),
                ("foot".to_string(), "foot".to_string()),
                ("Konsole".to_string(), "konsole %x".to_string()),
            ]
        );
    }
}

/// Is this VM in Apps mode (its desktop window hidden)?
fn vm_apps_mode(vm: &str) -> bool {
    MANAGER.with(|m| m.get().and_then(|m| m.ivars().running.borrow().get(vm).map(|w| w.apps_mode())).unwrap_or(false))
}

/// Text clipboard between the Mac and the guests (protocol v2 guests, both modes).
pub(crate) mod clipboard {
    use super::*;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    /// Larger texts are not sent (a frame-sized copy every time would stall the link).
    const MAX: usize = 4 << 20;

    thread_local! {
        /// The pasteboard change count last seen (or last written by us from a guest).
        static SEEN: Cell<isize> = const { Cell::new(-1) };
    }

    pub(crate) fn current() -> Option<String> {
        let pb = NSPasteboard::generalPasteboard();
        SEEN.with(|s| s.set(pb.changeCount()));
        let text = unsafe { pb.stringForType(NSPasteboardTypeString) }?.to_string();
        (!text.is_empty() && text.len() <= MAX).then_some(text)
    }

    /// Whether the Mac pasteboard holds exactly `token` (control command `clipcheck`; tests
    /// guest → Mac without reading the pasteboard out, and without marking it seen).
    pub(crate) fn holds(token: &str) -> bool {
        let pb = NSPasteboard::generalPasteboard();
        unsafe { pb.stringForType(NSPasteboardTypeString) }.is_some_and(|t| t.to_string() == token)
    }

    /// A guest copied text: put it on the Mac pasteboard (and don't send it back).
    pub(crate) fn set_from_guest(text: &str) {
        if text.len() > MAX {
            return;
        }
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        unsafe { pb.setString_forType(&ns(text), NSPasteboardTypeString) };
        SEEN.with(|s| s.set(pb.changeCount()));
    }

    /// The Mac pasteboard changed since we last looked: send its text to every guest.
    pub(crate) fn tick() {
        let count = NSPasteboard::generalPasteboard().changeCount();
        if SEEN.with(|s| s.get()) == count {
            return;
        }
        STATE.with(|s| {
            let state = s.borrow();
            let mut recipients = state.conns.values().filter(|c| c.version >= 2 && crate::integrations::clipboard_to_vm(&c.vm)).peekable();
            if recipients.peek().is_none() {
                SEEN.with(|s| s.set(count));
                return;
            }
            let Some(text) = current() else { return };
            for c in recipients {
                let _ = c.tx.send(Out::new(CLIPBOARD_TO_GUEST).str(&text).done());
            }
        });
    }
}

/// The menu-bar menu as text (control command `menu`), so it can be checked without a screen.
pub(crate) fn dump_menu(mtm: MainThreadMarker) -> String {
    dump_menu_of(mtm, false)
}

/// The status item's menu as text (control command `quickmenu`).
pub(crate) fn dump_quick_menu(mtm: MainThreadMarker) -> String {
    let hud = status_panel::progress_text().map(|t| format!("[progress window] {t}\n")).unwrap_or_default();
    hud + &dump_menu_of(mtm, true)
}

/// The library button offers the full status menu even when macOS hides its menu bar item.
pub(crate) fn open_quick_menu(anchor: &NSButton) {
    let Some(target) = MENU.with(|stored| stored.get().cloned()) else { return };
    let menu = NSMenu::new(anchor.mtm());
    target.fill_quick(&menu);
    menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, 0.0), Some(anchor));
}

fn dump_menu_of(mtm: MainThreadMarker, quick: bool) -> String {
    let Some(target) = MENU.with(|m| m.get().cloned()) else {
        return "no menu\n".into();
    };
    let menu = NSMenu::new(mtm);
    if quick {
        target.fill_quick(&menu);
    } else {
        target.fill(&menu);
    }
    fn walk(menu: &NSMenu, depth: usize, out: &mut String) {
        for i in 0..menu.numberOfItems() {
            let Some(item) = menu.itemAtIndex(i) else { continue };
            if item.isSeparatorItem() {
                out.push_str(&format!("{}---\n", "  ".repeat(depth)));
                continue;
            }
            let mut state = if item.isEnabled() { "" } else { "  (disabled)" }.to_string();
            if item.state() == objc2_app_kit::NSControlStateValueOn {
                state.push_str("  ✓");
            }
            out.push_str(&format!("{}{}{state}\n", "  ".repeat(depth), item.title()));
            if let Some(sub) = item.submenu() {
                walk(&sub, depth + 1, out);
            }
        }
    }
    let mut out = String::new();
    walk(&menu, 0, &mut out);
    out
}

/// `appstats`: frames per second over the last interval (call twice, N seconds apart).
pub(crate) fn stats_text() -> String {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    let secs = LAST.lock().unwrap().replace(now).map(|t| (now - t).as_secs_f64()).unwrap_or(1.0).max(0.001);
    let [rx, shown, bytes, us, skipped] = take_stats();
    let gpu = crate::virgl::stats_text(secs);
    format!(
        "{:.1} s: received {:.1}/s, shown {:.1}/s, skipped {skipped}, {:.1} MB/s, write {:.2} ms/frame\n{gpu}",
        secs,
        rx as f64 / secs,
        shown as f64 / secs,
        bytes as f64 / secs / 1e6,
        if rx > 0 { us as f64 / rx as f64 / 1000.0 } else { 0.0 }
    )
}
