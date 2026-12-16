//! Wayland client thread: KWin's window screencast (zkde_screencast_unstable_v1), fake input
//! (org_kde_kwin_fake_input) and the clipboard (data control: `ext_data_control_v1` on Plasma 6,
//! `zwlr_data_control_v1` on Plasma 5.27; same protocol under two names).
//!
//! KWin offers the first two only to clients whose executable matches the `Exec` of a
//! `.desktop` file listing them in `X-KDE-Wayland-Interfaces` (see deskvm-coherence.desktop).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};

mod wlr_dc {
    pub use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1 as device, zwlr_data_control_manager_v1 as manager,
        zwlr_data_control_offer_v1 as offer, zwlr_data_control_source_v1 as source,
    };
}
mod ext_dc {
    pub use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
        ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
    };
}

use crate::Ev;

mod dnd;

#[allow(non_upper_case_globals, non_camel_case_types, clippy::all, dead_code, unused_imports)]
pub mod screencast {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("/usr/share/plasma-wayland-protocols/zkde-screencast-unstable-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("/usr/share/plasma-wayland-protocols/zkde-screencast-unstable-v1.xml");
}

#[allow(non_upper_case_globals, non_camel_case_types, clippy::all, dead_code, unused_imports)]
pub mod fakeinput {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("/usr/share/plasma-wayland-protocols/fake-input.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("/usr/share/plasma-wayland-protocols/fake-input.xml");
}

use fakeinput::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;
use screencast::zkde_screencast_stream_unstable_v1::{self, ZkdeScreencastStreamUnstableV1};
use screencast::zkde_screencast_unstable_v1::ZkdeScreencastUnstableV1;

pub enum Cmd {
    Barrier(crate::workspace::Barrier),
    Stream { id: u32, uuid: String },
    Unstream { id: u32 },
    Motion { x: f64, y: f64 },
    Button { button: u32, pressed: bool },
    /// axis 0 = vertical, 1 = horizontal (wl_pointer.axis units).
    Axis { axis: u32, value: f64 },
    Key { code: u32, pressed: bool },
    SetClipboard(String),
    /// Drop the files of a text/uri-list at a global point; `screen` is the screen's size.
    Drop { serial: u32, x: f64, y: f64, uris: String, screen: (i32, i32) },
    /// Take the guest drag under the pointer (global point), if it carries files.
    Catch { serial: u32, x: f64, y: f64 },
    CatchEnd { serial: u32 },
}

/// Handle to the Wayland thread: commands plus an eventfd that wakes its poll loop.
#[derive(Clone)]
pub struct Wl {
    tx: Sender<Cmd>,
    wake: Arc<OwnedFd>,
}

impl Wl {
    pub fn send(&self, c: Cmd) {
        if self.tx.send(c).is_ok() {
            let one = 1u64.to_ne_bytes();
            unsafe {
                libc::write(self.wake.as_raw_fd(), one.as_ptr() as *const libc::c_void, 8);
            }
        }
    }
}

/// What the compositor gave us.
pub struct Caps {
    pub screencast: bool,
    pub fake_input: bool,
    pub data_control: &'static str,
    /// File drag both ways (layer shell, data device, shm and fake input are all there).
    pub file_drag: bool,
}

pub fn start(ev: Sender<Ev>, clipboard: bool) -> Result<(Wl, Caps), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("Wayland: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
    let qh = queue.handle();
    // Capped by the XML we were built with (Plasma 5.27 ships older protocol files). Version 6
    // of the screencast replaces `created(node)` with an object serial: stay at 5.
    let sc_max = ZkdeScreencastUnstableV1::interface().version.min(5);
    let fi_max = OrgKdeKwinFakeInput::interface().version.min(6);
    let screencast: Option<ZkdeScreencastUnstableV1> = globals.bind(&qh, 1..=sc_max, ()).ok();
    let fake: Option<OrgKdeKwinFakeInput> = globals.bind(&qh, 4..=fi_max, ()).ok();
    let seat: Option<WlSeat> = globals.bind(&qh, 1..=8, ()).ok();
    let ext: Option<ext_dc::manager::ExtDataControlManagerV1> = clipboard.then(||globals.bind(&qh, 1..=1, ()).ok()).flatten();
    let wlr: Option<wlr_dc::manager::ZwlrDataControlManagerV1> =
        if clipboard && ext.is_none() { globals.bind(&qh, 1..=2, ()).ok() } else { None };
    if let Some(f) = &fake {
        f.authenticate("deskvm-coherence".into(), "Mac keyboard and mouse for deskvm Apps mode".into());
    }
    // File drag: a regular data device plus a transparent overlay to press on (dnd.rs).
    let dnd = (|| {
        let compositor = globals.bind(&qh, 1..=4, ()).ok()?;
        let shm = globals.bind(&qh, 1..=1, ()).ok()?;
        let layers = globals.bind(&qh, 1..=4, ()).ok()?;
        let manager: wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager = globals.bind(&qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat.as_ref()?, &qh, ());
        Some(dnd::Globals { compositor, shm, layers, manager, device })
    })()
    .filter(|_| fake.is_some() && clipboard);
    let clip = match (ext, wlr, &seat) {
        (Some(m), _, Some(s)) => Some(Clip::Ext { dev: m.get_data_device(s, &qh, ()), mgr: m, src: None }),
        (_, Some(m), Some(s)) => Some(Clip::Wlr { dev: m.get_data_device(s, &qh, ()), mgr: m, src: None }),
        _ => None,
    };
    let caps = Caps {
        screencast: screencast.is_some(),
        fake_input: fake.is_some(),
        data_control: match &clip {
            Some(Clip::Ext { .. }) => "ext_data_control_v1",
            Some(Clip::Wlr { .. }) => "zwlr_data_control_v1",
            None => "none",
        },
        file_drag: dnd.is_some(),
    };
    let (tx, rx) = mpsc::channel();
    let wake = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if wake < 0 {
        return Err(format!("eventfd: {}", std::io::Error::last_os_error()));
    }
    let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(wake) });
    let mut st = State {
        ev,
        conn: conn.clone(),
        screencast,
        fake,
        clip,
        streams: HashMap::new(),
        clip_text: Arc::new(String::new()),
        last_axis: 0,
        dnd,
        pointer: None,
        op: None,
    };
    let wake2 = wake.clone();
    std::thread::Builder::new()
        .name("wayland".into())
        .spawn(move || {
            if let Err(e) = run(&conn, &mut queue, &mut st, rx, wake2.as_raw_fd()) {
                eprintln!("deskvm-coherence: Wayland connection lost: {e}");
                let _ = st.ev.send(Ev::Fatal(format!("Wayland: {e}")));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((Wl { tx, wake }, caps))
}

fn run(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    st: &mut State,
    rx: Receiver<Cmd>,
    wake: RawFd,
) -> Result<(), String> {
    let qh = queue.handle();
    loop {
        queue.dispatch_pending(st).map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;
        let Some(guard) = queue.prepare_read() else { continue };
        let wfd = guard.connection_fd().as_raw_fd();
        let mut fds = [
            libc::pollfd { fd: wfd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake, events: libc::POLLIN, revents: 0 },
        ];
        // A file drag in progress has deadlines.
        let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, if st.dnd_active() { 20 } else { -1 }) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.to_string());
        }
        if fds[0].revents != 0 {
            match guard.read() {
                Ok(_) => {}
                // Spurious wakeup (another reader took the events): not an error.
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
        } else {
            drop(guard);
        }
        if fds[1].revents != 0 {
            let mut b = [0u8; 8];
            unsafe {
                libc::read(wake, b.as_mut_ptr() as *mut libc::c_void, 8);
            }
        }
        st.dnd_tick();
        while let Ok(c) = rx.try_recv() {
            if let Cmd::Barrier(barrier) = c {
                queue.roundtrip(st).map_err(|e|e.to_string())?;
                let _ = st.ev.send(Ev::WorkspaceSynced(barrier));
            } else {
                st.command(c, &qh);
            }
        }
    }
}

struct State {
    ev: Sender<Ev>,
    conn: Connection,
    screencast: Option<ZkdeScreencastUnstableV1>,
    fake: Option<OrgKdeKwinFakeInput>,
    clip: Option<Clip>,
    streams: HashMap<u32, ZkdeScreencastStreamUnstableV1>,
    clip_text: Arc<String>,
    last_axis: u32,
    /// File drag (None: the compositor lacks something it needs, or this is a workspace).
    dnd: Option<dnd::Globals>,
    pointer: Option<wayland_client::protocol::wl_pointer::WlPointer>,
    /// The file drop or drag catch in progress.
    op: Option<dnd::Op>,
}

/// Text MIME types, best first.
const TEXT_MIMES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"];

impl State {
    fn command(&mut self, c: Cmd, qh: &QueueHandle<State>) {
        if std::env::var_os("DESKVM_COH_DEBUG").is_some() {
            match &c {
                Cmd::Key { code, pressed } => eprintln!("wl: key {code} {pressed}"),
                Cmd::Motion { x, y } => eprintln!("wl: motion {x} {y}"),
                Cmd::Button { button, pressed } => eprintln!("wl: button {button} {pressed}"),
                Cmd::Axis { axis, value } => eprintln!("wl: axis {axis} {value}"),
                _ => {}
            }
        }
        match c {
            Cmd::Barrier(_) => unreachable!("barriers are handled by the Wayland queue"),
            Cmd::Stream { id, uuid } => {
                let Some(sc) = &self.screencast else {
                    let _ = self.ev.send(Ev::StreamGone { id, why: "no screencast protocol".into() });
                    return;
                };
                if let Some(old) = self.streams.remove(&id) {
                    old.close();
                }
                // pointer: 4 = metadata: the cursor image rides along as buffer metadata, and the
                // Mac shows it as its own cursor (I-beam, hand, resize arrows, app cursors).
                let s = sc.stream_window(uuid, 4, qh, id);
                self.streams.insert(id, s);
            }
            Cmd::Unstream { id } => {
                if let Some(s) = self.streams.remove(&id) {
                    s.close();
                }
            }
            Cmd::Motion { x, y } => {
                if let Some(f) = &self.fake {
                    f.pointer_motion_absolute(x, y);
                }
            }
            Cmd::Button { button, pressed } => {
                if let Some(f) = &self.fake {
                    f.button(button, if pressed { 1 } else { 0 });
                }
            }
            Cmd::Axis { axis, value } => {
                if let Some(f) = &self.fake {
                    f.axis(axis, value);
                    self.last_axis = axis;
                }
            }
            Cmd::Key { code, pressed } => {
                if let Some(f) = &self.fake {
                    f.keyboard_key(code, if pressed { 1 } else { 0 });
                }
            }
            Cmd::Drop { serial, x, y, uris, screen } => self.drop_files(serial, x, y, uris, screen, qh),
            Cmd::Catch { serial, x, y } => self.catch_drag(serial, x, y, qh),
            Cmd::CatchEnd { serial } => self.end_catch(serial),
            Cmd::SetClipboard(text) => {
                self.clip_text = Arc::new(text);
                match &mut self.clip {
                    Some(Clip::Ext { mgr, dev, src }) => {
                        let s = mgr.create_data_source(qh, ());
                        for mime in TEXT_MIMES {
                            s.offer(mime.into());
                        }
                        dev.set_selection(Some(&s));
                        if let Some(old) = src.replace(s) {
                            old.destroy();
                        }
                    }
                    Some(Clip::Wlr { mgr, dev, src }) => {
                        let s = mgr.create_data_source(qh, ());
                        for mime in TEXT_MIMES {
                            s.offer(mime.into());
                        }
                        dev.set_selection(Some(&s));
                        if let Some(old) = src.replace(s) {
                            old.destroy();
                        }
                    }
                    None => {}
                }
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlSeat, ()> for State {
    fn event(st: &mut Self, seat: &WlSeat, e: wayland_client::protocol::wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        use wayland_client::protocol::wl_seat::{Capability, Event};
        // File drag presses on its own overlay and needs the press's serial from our pointer.
        if let Event::Capabilities { capabilities: wayland_client::WEnum::Value(c) } = e {
            if st.dnd.is_some() && st.pointer.is_none() && c.contains(Capability::Pointer) {
                st.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}
impl Dispatch<ZkdeScreencastUnstableV1, ()> for State {
    fn event(_: &mut Self, _: &ZkdeScreencastUnstableV1, _: screencast::zkde_screencast_unstable_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<OrgKdeKwinFakeInput, ()> for State {
    fn event(_: &mut Self, _: &OrgKdeKwinFakeInput, _: fakeinput::org_kde_kwin_fake_input::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZkdeScreencastStreamUnstableV1, u32> for State {
    fn event(st: &mut Self, s: &ZkdeScreencastStreamUnstableV1, e: zkde_screencast_stream_unstable_v1::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let id = *id;
        let ours = st.streams.get(&id).map(|x| x.id() == s.id()).unwrap_or(false);
        // Plasma 5.27's protocol has no other events: `_` is unreachable there.
        #[allow(unreachable_patterns)]
        match e {
            zkde_screencast_stream_unstable_v1::Event::Created { node } => {
                if ours {
                    let _ = st.ev.send(Ev::StreamNode { id, node });
                }
            }
            zkde_screencast_stream_unstable_v1::Event::Failed { error } => {
                if ours {
                    st.streams.remove(&id);
                    let _ = st.ev.send(Ev::StreamGone { id, why: error });
                }
            }
            zkde_screencast_stream_unstable_v1::Event::Closed => {
                if ours {
                    st.streams.remove(&id);
                    let _ = st.ev.send(Ev::StreamGone { id, why: "closed by KWin".into() });
                }
            }
            _ => {}
        }
    }
}

enum Clip {
    Ext {
        mgr: ext_dc::manager::ExtDataControlManagerV1,
        dev: ext_dc::device::ExtDataControlDeviceV1,
        /// Our source while we own the selection.
        src: Option<ext_dc::source::ExtDataControlSourceV1>,
    },
    Wlr {
        mgr: wlr_dc::manager::ZwlrDataControlManagerV1,
        dev: wlr_dc::device::ZwlrDataControlDeviceV1,
        src: Option<wlr_dc::source::ZwlrDataControlSourceV1>,
    },
}

/// MIME types an offer announced.
#[derive(Default)]
pub struct OfferData(Mutex<Vec<String>>);

/// Read a selection offer's text in a thread (the owner may be us: our source answers on this
/// thread) and report it to the main loop.
fn read_offer(st: &State, mimes: &[String], receive: impl FnOnce(&str, std::os::fd::BorrowedFd)) -> bool {
    let Some(mime) = TEXT_MIMES.iter().find(|m| mimes.iter().any(|x| x == *m)) else { return false };
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return false;
    }
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    receive(mime, w.as_fd());
    let _ = st.conn.flush();
    drop(w);
    let ev = st.ev.clone();
    std::thread::spawn(move || {
        let mut f = std::fs::File::from(r);
        let mut buf = Vec::new();
        let _ = (&mut f).take(16 << 20).read_to_end(&mut buf);
        if let Ok(text) = String::from_utf8(buf) {
            let _ = ev.send(Ev::GuestClipboard(text));
        }
    });
    true
}

/// The data-control Dispatch impls, once per protocol name.
macro_rules! data_control {
    ($m:ident, $Variant:ident, $Mgr:ident, $Dev:ident, $Offer:ident, $Src:ident) => {
        impl Dispatch<$m::manager::$Mgr, ()> for State {
            fn event(_: &mut Self, _: &$m::manager::$Mgr, _: $m::manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<$m::device::$Dev, ()> for State {
            fn event(st: &mut Self, _: &$m::device::$Dev, e: $m::device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                match e {
                    $m::device::Event::Selection { id: Some(offer) } => {
                        let mimes = offer.data::<OfferData>().map(|d| d.0.lock().unwrap().clone()).unwrap_or_default();
                        read_offer(st, &mimes, |mime, fd| offer.receive(mime.to_string(), fd));
                        offer.destroy();
                    }
                    $m::device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    $m::device::Event::Finished => {
                        eprintln!("deskvm-coherence: clipboard device finished");
                        st.clip = None;
                    }
                    _ => {}
                }
            }

            event_created_child!(State, $m::device::$Dev, [
                $m::device::EVT_DATA_OFFER_OPCODE => ($m::offer::$Offer, OfferData::default()),
            ]);
        }

        impl Dispatch<$m::offer::$Offer, OfferData> for State {
            fn event(_: &mut Self, _: &$m::offer::$Offer, e: $m::offer::Event, d: &OfferData, _: &Connection, _: &QueueHandle<Self>) {
                if let $m::offer::Event::Offer { mime_type } = e {
                    d.0.lock().unwrap().push(mime_type);
                }
            }
        }

        impl Dispatch<$m::source::$Src, ()> for State {
            fn event(st: &mut Self, src: &$m::source::$Src, e: $m::source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                match e {
                    $m::source::Event::Send { mime_type: _, fd } => {
                        let text = st.clip_text.clone();
                        std::thread::spawn(move || {
                            let mut f = std::fs::File::from(fd);
                            let _ = f.write_all(text.as_bytes());
                        });
                    }
                    $m::source::Event::Cancelled => {
                        if let Some(Clip::$Variant { src: cur, .. }) = &mut st.clip {
                            if cur.as_ref().map(|s| s.id() == src.id()).unwrap_or(false) {
                                *cur = None;
                            }
                        }
                        src.destroy();
                    }
                    _ => {}
                }
            }
        }
    };
}

data_control!(ext_dc, Ext, ExtDataControlManagerV1, ExtDataControlDeviceV1, ExtDataControlOfferV1, ExtDataControlSourceV1);
data_control!(wlr_dc, Wlr, ZwlrDataControlManagerV1, ZwlrDataControlDeviceV1, ZwlrDataControlOfferV1, ZwlrDataControlSourceV1);
