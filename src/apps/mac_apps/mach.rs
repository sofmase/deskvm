//! Hands window pictures to a Mac app's own process as IOSurface Mach ports, so a picture the
//! GPU drew is shown there without copying its pixels.
//!
//! DeskVM checks in a random bootstrap name and gives it to each presenter it starts. The
//! presenter sends a hello to that name carrying a send right to a port of its own; DeskVM keys
//! the right by the sender's process id from the kernel's audit trailer, and only ever sends to
//! the process ids of presenters it started. Each picture then goes to the presenter as a port
//! for the IOSurface plus the window id.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::ptr::NonNull;
use std::sync::{LazyLock, Mutex, OnceLock};

use super::Surface;

type Port = u32;

const MOVE_SEND: u32 = 17;
const COPY_SEND: u32 = 19;
const MAKE_SEND: u32 = 20;
const COMPLEX: u32 = 0x8000_0000;
const SEND_MSG: i32 = 1;
const RCV_MSG: i32 = 2;
const SEND_TIMEOUT: i32 = 0x10;
/// MACH_RCV_TRAILER_TYPE(FORMAT_0) | MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT).
const RCV_AUDIT: i32 = 3 << 24;
const RIGHT_RECEIVE: u32 = 1;
const RCV_TOO_LARGE: i32 = 0x1000_4004;
const RCV_INTERRUPTED: i32 = 0x1000_4005;
const SEND_INVALID_DEST: i32 = 0x1000_0003;
const SEND_TIMED_OUT: i32 = 0x1000_0004;
const SEND_INTERRUPTED: i32 = 0x1000_0007;
const HELLO: i32 = 0x4456_4d48;
const PICTURE: i32 = 0x4456_4d50;

#[repr(C)]
#[derive(Default)]
struct Header {
    bits: u32,
    size: u32,
    remote: Port,
    local: Port,
    voucher: Port,
    id: i32,
}

/// A picture: one port descriptor (name, pad, then pad:16 disposition:8 type:8) and the window.
#[repr(C)]
#[derive(Default)]
struct Picture {
    h: Header,
    count: u32,
    port: Port,
    pad: u32,
    kind: u32,
    window: u32,
}

/// Room for a picture and the audit trailer after it.
#[repr(C)]
struct Received {
    h: Header,
    rest: [u32; 40],
}

unsafe extern "C" {
    static bootstrap_port: Port;
    static mach_task_self_: Port;
    fn bootstrap_check_in(bp: Port, name: *const c_char, out: *mut Port) -> i32;
    fn bootstrap_look_up(bp: Port, name: *const c_char, out: *mut Port) -> i32;
    fn mach_msg(msg: *mut Header, option: i32, send: u32, rcv: u32, name: Port, timeout: u32, notify: Port) -> i32;
    fn mach_port_allocate(task: Port, right: u32, out: *mut Port) -> i32;
    fn mach_port_deallocate(task: Port, name: Port) -> i32;
    fn mach_port_mod_refs(task: Port, name: Port, right: u32, delta: i32) -> i32;
    fn mach_msg_destroy(msg: *mut Header);
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreateMachPort(s: *const c_void) -> Port;
    fn IOSurfaceLookupFromMachPort(p: Port) -> *mut c_void;
}

fn release(port: Port) {
    unsafe { mach_port_deallocate(mach_task_self_, port) };
}

/// Waits for the next message on `port`; None when the port is gone.
fn receive(port: Port, options: i32) -> Option<Received> {
    loop {
        let mut m = Received { h: Header::default(), rest: [0; 40] };
        let size = std::mem::size_of::<Received>() as u32;
        match unsafe { mach_msg(&mut m.h, RCV_MSG | options, 0, size, port, 0, 0) } {
            0 => return Some(m),
            RCV_TOO_LARGE | RCV_INTERRUPTED => continue,
            _ => return None,
        }
    }
}

/// Each presenter's port, by process id.
static PRESENTERS: LazyLock<Mutex<HashMap<i32, Port>>> = LazyLock::new(Default::default);

/// The bootstrap name presenters say hello on; None when the rendezvous is unavailable, and
/// presenters then get pixels over their socket as before.
pub(super) fn service() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut random = [0u8; 16];
        unsafe { libc::arc4random_buf(random.as_mut_ptr().cast(), random.len()) };
        let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let name = format!("io.github.sofmase.deskvm.surfaces.{hex}");
        let c = CString::new(name.clone()).ok()?;
        let mut port = 0;
        if unsafe { bootstrap_check_in(bootstrap_port, c.as_ptr(), &mut port) } != 0 {
            return None;
        }
        std::thread::spawn(move || {
            while let Some(mut m) = receive(port, RCV_AUDIT) {
                // The audit trailer follows the message; the sender's pid is its audit token's val[5].
                let trailer = (m.h.size as usize).saturating_sub(std::mem::size_of::<Header>()) / 4;
                let pid = m.rest.get(trailer + 10).copied().unwrap_or(0) as i32;
                if m.h.id == HELLO && m.h.bits & COMPLEX == 0 && m.h.remote != 0 && pid > 0 {
                    if let Some(old) = PRESENTERS.lock().unwrap().insert(pid, m.h.remote) {
                        release(old);
                    }
                } else {
                    unsafe { mach_msg_destroy(&mut m.h) };
                }
            }
        });
        Some(name)
    })
    .as_deref()
}

/// Hands presenter `pid` the picture of window `id`. False when that presenter has no port or
/// did not take the picture within 50 ms, so the caller sends the pixels instead.
pub(super) fn send(pid: i32, id: u32, surface: &Surface) -> bool {
    let Some(dest) = PRESENTERS.lock().unwrap().get(&pid).copied() else { return false };
    let port = unsafe { IOSurfaceCreateMachPort(crate::apps::surface_ptr(surface)) };
    if port == 0 {
        return false;
    }
    let mut m = Picture {
        h: Header { bits: COPY_SEND | COMPLEX, size: std::mem::size_of::<Picture>() as u32, remote: dest, id: PICTURE, ..Default::default() },
        count: 1,
        port,
        pad: 0,
        kind: MOVE_SEND << 16,
        window: id,
    };
    let kr = unsafe { mach_msg(&mut m.h, SEND_MSG | SEND_TIMEOUT, m.h.size, 0, 0, 50, 0) };
    match kr {
        0 => return true,
        // The kernel gave the message back with its rights (maybe under new names): destroy it,
        // which releases the surface's port and the extra reference to the destination.
        SEND_TIMED_OUT | SEND_INTERRUPTED => unsafe { mach_msg_destroy(&mut m.h) },
        // Refused before anything was copied in: the surface's port is still ours as named.
        _ => release(port),
    }
    if kr == SEND_INVALID_DEST {
        if let Some(old) = PRESENTERS.lock().unwrap().remove(&pid) {
            release(old);
        }
    }
    false
}

/// Forgets a presenter that ended.
pub(super) fn forget(pid: i32) {
    if let Some(old) = PRESENTERS.lock().unwrap().remove(&pid) {
        release(old);
    }
}

/// In a presenter: says hello to DeskVM's `service` and calls `show` with each picture it sends,
/// on a thread of its own. False when DeskVM cannot be reached; pixels then come over the socket.
pub(super) fn pictures(service: &str, show: impl Fn(u32, Surface) + Send + 'static) -> bool {
    let Ok(name) = CString::new(service) else { return false };
    let (mut server, mut mine) = (0, 0);
    unsafe {
        if bootstrap_look_up(bootstrap_port, name.as_ptr(), &mut server) != 0 {
            return false;
        }
        if mach_port_allocate(mach_task_self_, RIGHT_RECEIVE, &mut mine) != 0 {
            release(server);
            return false;
        }
        let mut hello = Header {
            bits: COPY_SEND | MAKE_SEND << 8,
            size: std::mem::size_of::<Header>() as u32,
            remote: server,
            local: mine,
            id: HELLO,
            ..Default::default()
        };
        let kr = mach_msg(&mut hello, SEND_MSG | SEND_TIMEOUT, hello.size, 0, 0, 1000, 0);
        if kr != 0 {
            if kr == SEND_TIMED_OUT || kr == SEND_INTERRUPTED {
                // Given back: drops the copied server right and the send right made from `mine`.
                mach_msg_destroy(&mut hello);
            }
            release(server);
            mach_port_mod_refs(mach_task_self_, mine, RIGHT_RECEIVE, -1);
            return false;
        }
        release(server);
    }
    std::thread::spawn(move || {
        crate::apps::interactive();
        while let Some(mut m) = receive(mine, 0) {
            // Exactly one port descriptor (type 0) and the window id.
            let (count, port, kind, window) = (m.rest[0], m.rest[1], m.rest[3], m.rest[4]);
            if m.h.id != PICTURE || m.h.bits & COMPLEX == 0 || count != 1 || kind >> 24 != 0 {
                unsafe { mach_msg_destroy(&mut m.h) };
                continue;
            }
            let surface = unsafe { IOSurfaceLookupFromMachPort(port) };
            release(port);
            if let Some(s) = NonNull::new(surface) {
                // IOSurfaceLookupFromMachPort returns a +1 reference.
                show(window, Surface(unsafe { objc2_core_foundation::CFRetained::from_raw(s.cast()) }));
            }
        }
    });
    true
}
