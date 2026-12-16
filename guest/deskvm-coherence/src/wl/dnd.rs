//! File drag between the Mac and the guest (Wayland side).
//!
//! **Drop (Mac → guest).** The host copied the files into the guest and asks for a drop at a
//! point. We map a small transparent overlay (wlr layer shell) next to the point, move KWin's
//! pointer onto it with fake input and press the button there. That press gives us a serial on
//! our own surface, so we may start a Wayland drag (text/uri-list) from it. The pointer then
//! moves to the point and the button is released: the client under the point receives an
//! ordinary drop and reads the URI list from our data source, exactly as if the files had been
//! dragged inside Linux. We never press anywhere but on our own overlay; if the pointer does
//! not reach it, the drop is given up without a click.
//!
//! **Drag out (guest → Mac).** When the host's pointer leaves a window with the button held, a
//! guest drag may be in progress. We map a transparent full-screen overlay and nudge the pointer
//! so the compositor offers the drag to us. If it carries text/uri-list we read the list and
//! report it; the host starts its own drag with those files. When the host's drag ends we
//! refuse the offer, so the guest drag is cancelled: the Linux app never sees a move.

use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_callback::{self, WlCallback},
    wl_compositor::{self, WlCompositor},
    wl_data_device::{self, WlDataDevice},
    wl_data_device_manager::{self, DndAction, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_data_source::{self, WlDataSource},
    wl_pointer::{self, WlPointer},
    wl_region::{self, WlRegion},
    wl_shm::{self, WlShm},
    wl_shm_pool::{self, WlShmPool},
    wl_surface::{self, WlSurface},
};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

use super::{OfferData, State};
use crate::Ev;

const URI_LIST: &str = "text/uri-list";
/// Linux BTN_LEFT.
const BTN_LEFT: u32 = 0x110;
/// The drop overlay's size and its distance from the drop point (logical pixels).
const DOT: i32 = 8;
const GAP: i32 = 16;
/// Largest URI list we take from a guest drag.
const MAX_URIS: u64 = 1 << 20;

/// What file drag needs from the compositor.
pub(super) struct Globals {
    pub compositor: WlCompositor,
    pub shm: WlShm,
    pub layers: ZwlrLayerShellV1,
    pub manager: WlDataDeviceManager,
    pub device: WlDataDevice,
}

/// A transparent layer-shell surface on top of everything.
pub(super) struct Overlay {
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    buffer: Option<WlBuffer>,
}

impl Overlay {
    /// `place`: None = the whole screen; Some((x, y)) = a DOT×DOT square with its top-left there.
    fn new(g: &Globals, qh: &QueueHandle<State>, place: Option<(i32, i32)>) -> Overlay {
        let surface = g.compositor.create_surface(qh, ());
        let layer = g.layers.get_layer_surface(&surface, None, zwlr_layer_shell_v1::Layer::Overlay, "deskvm-drag".into(), qh, ());
        match place {
            None => {
                layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
                layer.set_size(0, 0);
            }
            Some((x, y)) => {
                layer.set_anchor(Anchor::Top | Anchor::Left);
                layer.set_size(DOT as u32, DOT as u32);
                layer.set_margin(y, 0, 0, x);
            }
        }
        // Ignore panels' exclusive zones: margins count from the screen's edge.
        layer.set_exclusive_zone(-1);
        surface.commit();
        Overlay { surface, layer, buffer: None }
    }

    fn is(&self, s: &WlSurface) -> bool {
        self.surface.id() == s.id()
    }

    fn destroy(self) {
        self.layer.destroy();
        self.surface.destroy();
        if let Some(b) = self.buffer {
            b.destroy();
        }
    }
}

/// A fully transparent ARGB buffer (a fresh memfd reads as zeros).
fn clear_buffer(shm: &WlShm, qh: &QueueHandle<State>, w: i32, h: i32) -> Option<WlBuffer> {
    let size = w.checked_mul(h)?.checked_mul(4)?;
    let fd = unsafe { libc::memfd_create(c"deskvm-drag".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::ftruncate(std::os::fd::AsRawFd::as_raw_fd(&fd), size as libc::off_t) } < 0 {
        return None;
    }
    let pool = shm.create_pool(fd.as_fd(), size, qh, ());
    let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    Some(b)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// Waiting for the overlay's configure and first frame.
    Map,
    /// Drop: the pointer is moving onto the overlay; press when it enters.
    Enter,
    /// Drop: pressed; start the drag when the press arrives.
    Press,
    /// Drop: dragging to the point; release at the deadline.
    Drag,
    /// Drop: released; waiting for the result. Catch: waiting for a drag to enter.
    Wait,
    /// Catch: holding the guest drag while the host drags its files.
    Held,
    /// Catch: refused; waiting for the drag to leave.
    Ending,
}

pub(super) enum Kind {
    Drop { uris: Arc<String>, press: (f64, f64), src: Option<WlDataSource>, performed: bool },
    Catch { offer: Option<(WlDataOffer, u32)> },
}

pub(super) struct Op {
    serial: u32,
    point: (f64, f64),
    overlay: Option<Overlay>,
    stage: Stage,
    until: Instant,
    kind: Kind,
    /// The pointer is on our overlay (it may be there already when the overlay maps).
    on_overlay: bool,
}

impl State {
    /// Mac → guest: drop the files in `uris` (a text/uri-list) at the global point.
    pub(super) fn drop_files(&mut self, serial: u32, x: f64, y: f64, uris: String, screen: (i32, i32), qh: &QueueHandle<State>) {
        let fail = |st: &mut State| {
            let _ = st.ev.send(Ev::DropDone { serial, status: crate::proto::DROP_FAILED });
        };
        if self.op.is_some() || self.fake.is_none() || self.pointer.is_none() {
            return fail(self);
        }
        let Some(g) = &self.dnd else { return fail(self) };
        // The overlay sits beside the point (down-right, or up-left near the screen's far edges)
        // so that, once the drag has started, the point itself is over the target window.
        let (px, py) = (x.round() as i32, y.round() as i32);
        let fits = |v: i32, max: i32| max <= 0 || v + GAP + DOT < max;
        let ox = if fits(px, screen.0) { px + GAP } else { (px - GAP - DOT).max(0) };
        let oy = if fits(py, screen.1) { py + GAP } else { (py - GAP - DOT).max(0) };
        let overlay = Overlay::new(g, qh, Some((ox, oy)));
        let press = (ox as f64 + DOT as f64 / 2.0, oy as f64 + DOT as f64 / 2.0);
        self.op = Some(Op {
            serial,
            point: (x, y),
            overlay: Some(overlay),
            stage: Stage::Map,
            until: Instant::now() + Duration::from_secs(2),
            kind: Kind::Drop { uris: Arc::new(uris), press, src: None, performed: false },
            on_overlay: false,
        });
    }

    /// Guest → Mac: take the guest drag under the pointer (at the global point), if any.
    pub(super) fn catch_drag(&mut self, serial: u32, x: f64, y: f64, qh: &QueueHandle<State>) {
        if self.op.is_some() || self.fake.is_none() {
            return;
        }
        let Some(g) = &self.dnd else { return };
        let overlay = Overlay::new(g, qh, None);
        self.op = Some(Op {
            serial,
            point: (x, y),
            overlay: Some(overlay),
            stage: Stage::Map,
            until: Instant::now() + Duration::from_secs(1),
            kind: Kind::Catch { offer: None },
            on_overlay: false,
        });
    }

    /// The host's drag ended: refuse the guest drag so that it is cancelled.
    pub(super) fn end_catch(&mut self, serial: u32) {
        let Some(op) = self.op.as_mut() else { return };
        if op.serial != serial {
            return;
        }
        if let Kind::Catch { offer } = &op.kind {
            if let Some((o, enter)) = offer {
                o.accept(*enter, None);
                if o.version() >= 3 {
                    o.set_actions(DndAction::empty(), DndAction::empty());
                }
            }
            op.stage = Stage::Ending;
            op.until = Instant::now() + Duration::from_secs(2);
        }
    }

    fn motion(&self, x: f64, y: f64) {
        if let Some(f) = &self.fake {
            f.pointer_motion_absolute(x, y);
        }
    }

    fn left(&self, pressed: bool) {
        if let Some(f) = &self.fake {
            f.button(BTN_LEFT, pressed as u32);
        }
    }

    /// Finish the operation: tell the main thread (drops) and remove our objects.
    fn finish(&mut self, status: Option<u32>) {
        let Some(mut op) = self.op.take() else { return };
        match &mut op.kind {
            Kind::Drop { src, .. } => {
                if let Some(s) = src.take() {
                    s.destroy();
                }
            }
            Kind::Catch { offer } => {
                if let Some((o, _)) = offer.take() {
                    o.destroy();
                }
            }
        }
        if let Some(o) = op.overlay.take() {
            o.destroy();
        }
        if let (Some(status), Kind::Drop { .. }) = (status, &op.kind) {
            let _ = self.ev.send(Ev::DropDone { serial: op.serial, status });
        }
        let _ = self.conn.flush();
    }

    /// Deadlines (the Wayland loop polls more often while an operation runs).
    pub(super) fn dnd_tick(&mut self) {
        let Some(op) = self.op.as_ref() else { return };
        if Instant::now() < op.until {
            return;
        }
        let (serial, stage) = (op.serial, op.stage);
        let drop_performed = match &op.kind {
            Kind::Drop { performed, .. } => Some(*performed),
            Kind::Catch { .. } => None,
        };
        use crate::proto::{DROP_FAILED, DROP_FOLDER, DROP_TAKEN};
        match (stage, drop_performed) {
            (Stage::Drag, Some(_)) => {
                if let Some(op) = self.op.as_mut() {
                    op.stage = Stage::Wait;
                    op.until = Instant::now() + Duration::from_secs(5);
                }
                self.left(false);
            }
            (Stage::Press, Some(_)) => {
                // Our press never arrived: release it, nothing was dragged.
                self.left(false);
                eprintln!("deskvm-coherence: drop: no press on the overlay");
                self.finish(Some(DROP_FAILED));
            }
            (Stage::Wait, Some(performed)) => self.finish(Some(if performed { DROP_TAKEN } else { DROP_FOLDER })),
            (stage, Some(_)) => {
                eprintln!("deskvm-coherence: drop: timed out ({stage:?})");
                self.finish(Some(DROP_FAILED));
            }
            // The host never ended its drag (connection lost?): let the guest drag go.
            (Stage::Held, None) => self.end_catch(serial),
            (_, None) => self.finish(None),
        }
    }

    pub(super) fn dnd_active(&self) -> bool {
        self.op.is_some()
    }

    fn on_configure(&mut self, layer: &ZwlrLayerSurfaceV1, serial: u32, w: u32, h: u32, qh: &QueueHandle<State>) {
        layer.ack_configure(serial);
        let first = self.op.as_ref().and_then(|o| o.overlay.as_ref()).is_some_and(|o| o.layer.id() == layer.id() && o.buffer.is_none());
        if !first {
            return;
        }
        let (w, h) = (w.max(1) as i32, h.max(1) as i32);
        let Some(g) = &self.dnd else { return };
        let Some(buffer) = clear_buffer(&g.shm, qh, w, h) else {
            eprintln!("deskvm-coherence: drag overlay: no buffer");
            return self.finish(Some(crate::proto::DROP_FAILED));
        };
        let Some(ov) = self.op.as_mut().and_then(|o| o.overlay.as_mut()) else { return };
        ov.surface.attach(Some(&buffer), 0, 0);
        ov.surface.damage(0, 0, w, h);
        ov.surface.frame(qh, ());
        ov.surface.commit();
        ov.buffer = Some(buffer);
    }

    /// The overlay is on screen.
    fn on_mapped(&mut self) {
        let Some(op) = self.op.as_mut() else { return };
        if op.stage != Stage::Map {
            return;
        }
        match &op.kind {
            Kind::Drop { press, .. } => {
                let p = *press;
                op.until = Instant::now() + Duration::from_millis(600);
                if op.on_overlay {
                    op.stage = Stage::Press;
                    self.left(true);
                } else {
                    op.stage = Stage::Enter;
                    self.motion(p.0, p.1);
                }
            }
            Kind::Catch { .. } => {
                let p = op.point;
                op.stage = Stage::Wait;
                op.until = Instant::now() + Duration::from_millis(500);
                // A move makes the compositor look for a drag target again: our overlay.
                self.motion(p.0 + 1.0, p.1);
                self.motion(p.0, p.1);
            }
        }
    }

    fn on_pointer(&mut self, e: wl_pointer::Event, qh: &QueueHandle<State>) {
        match e {
            wl_pointer::Event::Leave { surface, .. } => {
                if let Some(op) = self.op.as_mut() {
                    if op.overlay.as_ref().is_some_and(|o| o.is(&surface)) {
                        op.on_overlay = false;
                    }
                }
            }
            wl_pointer::Event::Enter { surface, .. } => {
                let Some(op) = self.op.as_mut() else { return };
                let ours = op.overlay.as_ref().is_some_and(|o| o.is(&surface));
                op.on_overlay = ours;
                if ours && op.stage == Stage::Enter && matches!(op.kind, Kind::Drop { .. }) {
                    op.stage = Stage::Press;
                    op.until = Instant::now() + Duration::from_millis(600);
                    self.left(true);
                }
            }
            wl_pointer::Event::Button { serial, button, state, .. } => {
                if button != BTN_LEFT || state != WEnum::Value(wl_pointer::ButtonState::Pressed) {
                    return;
                }
                let Some(g) = &self.dnd else { return };
                let Some(op) = self.op.as_mut() else { return };
                if op.stage != Stage::Press {
                    return;
                }
                let Kind::Drop { uris: _, src, .. } = &mut op.kind else { return };
                let Some(ov) = op.overlay.as_ref() else { return };
                let s = g.manager.create_data_source(qh, ());
                s.offer(URI_LIST.into());
                if s.version() >= 3 {
                    s.set_actions(DndAction::Copy);
                }
                g.device.start_drag(Some(&s), &ov.surface, None, serial);
                *src = Some(s);
                // Out of the way: the drag must not find our own overlay under the point.
                let region = g.compositor.create_region(qh, ());
                ov.surface.set_input_region(Some(&region));
                ov.surface.commit();
                region.destroy();
                op.stage = Stage::Drag;
                op.until = Instant::now() + Duration::from_millis(150);
                let p = op.point;
                self.motion(p.0 + 1.0, p.1 + 1.0);
                self.motion(p.0, p.1);
            }
            _ => {}
        }
    }

    fn on_source(&mut self, src: &WlDataSource, e: wl_data_source::Event) {
        let Some(op) = self.op.as_mut() else {
            if matches!(e, wl_data_source::Event::Cancelled) {
                src.destroy();
            }
            return;
        };
        let Kind::Drop { uris, src: ours, performed, .. } = &mut op.kind else { return };
        if ours.as_ref().is_none_or(|s| s.id() != src.id()) {
            if matches!(e, wl_data_source::Event::Cancelled) {
                src.destroy();
            }
            return;
        }
        match e {
            wl_data_source::Event::Send { fd, .. } => {
                let text = uris.clone();
                std::thread::spawn(move || {
                    use std::io::Write;
                    let _ = std::fs::File::from(fd).write_all(text.as_bytes());
                });
            }
            wl_data_source::Event::DndDropPerformed => *performed = true,
            wl_data_source::Event::DndFinished => self.finish(Some(crate::proto::DROP_TAKEN)),
            wl_data_source::Event::Cancelled => {
                // Version 1-2 sources learn of a finished drop only by being replaced.
                let status = if *performed && src.version() < 3 { crate::proto::DROP_TAKEN } else { crate::proto::DROP_FOLDER };
                self.finish(Some(status));
            }
            _ => {}
        }
    }

    fn on_device(&mut self, e: wl_data_device::Event) {
        match e {
            wl_data_device::Event::Enter { serial: enter, surface, id: Some(offer), .. } => {
                let Some(op) = self.op.as_mut() else { return offer.destroy() };
                let ours = op.overlay.as_ref().is_some_and(|o| o.is(&surface));
                let Kind::Catch { offer: held } = &mut op.kind else { return offer.destroy() };
                if !ours || op.stage != Stage::Wait || held.is_some() {
                    return offer.destroy();
                }
                let mimes = offer.data::<OfferData>().map(|d| d.0.lock().unwrap().clone()).unwrap_or_default();
                if !mimes.iter().any(|m| m == URI_LIST) {
                    // Not files: leave the drag to Linux.
                    offer.accept(enter, None);
                    offer.destroy();
                    op.stage = Stage::Ending;
                    op.until = Instant::now();
                    return;
                }
                offer.accept(enter, Some(URI_LIST.into()));
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                let mut fds = [0; 2];
                if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
                    return offer.destroy();
                }
                let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
                offer.receive(URI_LIST.into(), w.as_fd());
                let _ = self.conn.flush();
                drop(w);
                let serial = op.serial;
                *held = Some((offer, enter));
                op.stage = Stage::Held;
                op.until = Instant::now() + Duration::from_secs(600);
                let ev = self.ev.clone();
                std::thread::spawn(move || {
                    use std::io::Read;
                    let mut buf = Vec::new();
                    let _ = std::fs::File::from(r).take(MAX_URIS).read_to_end(&mut buf);
                    if let Ok(text) = String::from_utf8(buf) {
                        let _ = ev.send(Ev::DragOut { serial, uris: text });
                    }
                });
            }
            wl_data_device::Event::Enter { id: None, .. } => {}
            wl_data_device::Event::Leave | wl_data_device::Event::Drop => {
                let catching = self.op.as_ref().is_some_and(|op| matches!(op.kind, Kind::Catch { offer: Some(_) }));
                if catching {
                    self.finish(None);
                }
            }
            wl_data_device::Event::Selection { id: Some(o) } => o.destroy(),
            _ => {}
        }
    }
}

// ---- Dispatch ----

macro_rules! ignore {
    ($($t:ty => $e:ty),* $(,)?) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: $e, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore!(
    WlCompositor => wl_compositor::Event,
    WlShm => wl_shm::Event,
    WlShmPool => wl_shm_pool::Event,
    WlBuffer => wl_buffer::Event,
    WlSurface => wl_surface::Event,
    WlRegion => wl_region::Event,
    ZwlrLayerShellV1 => zwlr_layer_shell_v1::Event,
    WlDataDeviceManager => wl_data_device_manager::Event,
);

impl Dispatch<WlCallback, ()> for State {
    fn event(st: &mut Self, _: &WlCallback, e: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = e {
            st.on_mapped();
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(st: &mut Self, l: &ZwlrLayerSurfaceV1, e: zwlr_layer_surface_v1::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match e {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => st.on_configure(l, serial, width, height, qh),
            zwlr_layer_surface_v1::Event::Closed => {
                let ours = st.op.as_ref().and_then(|o| o.overlay.as_ref()).is_some_and(|o| o.layer.id() == l.id());
                if ours {
                    st.finish(Some(crate::proto::DROP_FAILED));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(st: &mut Self, _: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        st.on_pointer(e, qh);
    }
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(st: &mut Self, s: &WlDataSource, e: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        st.on_source(s, e);
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(st: &mut Self, _: &WlDataDevice, e: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        st.on_device(e);
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, OfferData::default()),
    ]);
}

impl Dispatch<WlDataOffer, OfferData> for State {
    fn event(_: &mut Self, _: &WlDataOffer, e: wl_data_offer::Event, d: &OfferData, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = e {
            d.0.lock().unwrap().push(mime_type);
        }
    }
}
