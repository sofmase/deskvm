//! deskvm-apps: a headless Wayland compositor for deskvm "seamless apps".
//!
//! Every xdg_toplevel becomes one window on the Mac. Surfaces are composited in software and
//! sent to the host as damaged rectangles over vsock (wire protocol v1, docs/SEAMLESS-APPS.md).

mod compose;
mod proto;
mod transport;

use std::{
    collections::HashMap,
    ffi::OsString,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, CommitCounter, RendererSurfaceStateUserData},
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_kde_decoration,
    delegate_output, delegate_seat, delegate_shm, delegate_viewporter, delegate_xdg_decoration,
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind, PopupManager,
        PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    },
    input::{
        keyboard::{FilterResult, Keycode, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, Focus, MotionEvent},
        Seat, SeatHandler, SeatState,
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            channel::{self, Channel},
            generic::Generic,
            timer::{TimeoutAction, Timer},
            EventLoop, Interest, LoopHandle, Mode, PostAction,
        },
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1, shell::server::xdg_toplevel},
        wayland_protocols_misc::server_decoration::server::{
            org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
            org_kde_kwin_server_decoration_manager::Mode as KdeDefaultMode,
        },
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason, ObjectId},
            protocol::{wl_buffer, wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Client, Display, DisplayHandle, Resource, WEnum,
        },
    },
    utils::{Rectangle, Serial, Transform, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, send_surface_state, with_states, with_surface_tree_downward,
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            TraversalAction,
        },
        cursor_shape::CursorShapeManagerState,
        output::{OutputHandler, OutputManagerState},
        selection::{
            data_device::{
                set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
                ServerDndGrabHandler,
            },
            SelectionHandler,
        },
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            xdg::{
                decoration::{XdgDecorationHandler, XdgDecorationState},
                PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler, XdgShellState,
                XdgToplevelSurfaceData,
            },
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};

use compose::R;
use transport::{Event as HostEvent, Out, Target};

/// Most damage rectangles per Frame; more are merged into one bounding box.
const MAX_RECTS: usize = 16;

struct ClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// One toplevel = one Mac window.
struct Win {
    id: u32,
    window: Window,
    /// WindowNew sent on the current connection.
    announced: bool,
    /// A Frame is queued or being written; frame callbacks wait for it.
    in_flight: bool,
    /// Something in the window's surface tree committed since the last compose.
    dirty: bool,
    /// Next Frame must cover the whole buffer.
    full_next: bool,
    buf_w: i32,
    buf_h: i32,
    image: Vec<u8>,
    layout: Vec<(ObjectId, R)>,
    seen: HashMap<ObjectId, CommitCounter>,
    hints: Option<[i32; 4]>,
    title: String,
    /// Frame callbacks to send without a Frame (the commit changed nothing visible).
    cb_pending: bool,
}

impl Win {
    fn toplevel(&self) -> &ToplevelSurface {
        self.window.toplevel().unwrap()
    }
    fn surface(&self) -> &WlSurface {
        self.toplevel().wl_surface()
    }
}

struct Stats {
    frames: u64,
    bytes: u64,
    last_print: Instant,
}

pub struct State {
    start: Instant,
    dh: DisplayHandle,
    handle: LoopHandle<'static, State>,
    socket_name: OsString,

    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    #[allow(dead_code)]
    output_manager_state: OutputManagerState,
    seat_state: SeatState<State>,
    data_device_state: DataDeviceState,
    #[allow(dead_code)]
    xdg_decoration_state: XdgDecorationState,
    kde_decoration_state: KdeDecorationState,
    #[allow(dead_code)]
    viewporter_state: ViewporterState,
    #[allow(dead_code)]
    cursor_shape_state: CursorShapeManagerState,
    popups: PopupManager,
    seat: Seat<State>,
    output: Output,

    scale: i32,
    wins: Vec<Win>,
    next_id: u32,
    host: Option<(u64, mpsc::Sender<Out>)>,
    hello: bool,
    cursor: u32,
    cb_timer_armed: bool,
    stats: Stats,
    verbose: bool,
    /// Keys the host holds down (evdev codes), to drop unbalanced presses/releases.
    keys_down: std::collections::HashSet<u32>,
}

impl State {
    fn now_ms(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn send(&mut self, bytes: Vec<u8>, frame_of: Option<u32>) -> bool {
        if let Some((_, tx)) = &self.host {
            if tx.send(Out { bytes, frame_of }).is_ok() {
                return true;
            }
            self.host = None;
        }
        false
    }

    fn win_idx_by_surface(&self, s: &WlSurface) -> Option<usize> {
        self.wins.iter().position(|w| w.surface() == s)
    }

    fn win_idx(&self, id: u32) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    fn is_mapped(s: &WlSurface) -> bool {
        with_states(s, |st| {
            st.data_map
                .get::<RendererSurfaceStateUserData>()
                .map(|d| d.lock().unwrap().buffer().is_some())
                .unwrap_or(false)
        })
    }

    fn title_app_id(s: &WlSurface) -> (String, String) {
        with_states(s, |st| {
            let d = st.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap();
            (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default())
        })
    }

    fn size_hints(s: &WlSurface) -> [i32; 4] {
        with_states(s, |st| {
            let mut c = st.cached_state.get::<SurfaceCachedState>();
            let c = c.current();
            [c.min_size.w, c.min_size.h, c.max_size.w, c.max_size.h]
        })
    }

    /// Send WindowNew/WindowClose/SizeHints as the toplevel maps, unmaps or changes hints.
    fn update_window(&mut self, idx: usize) {
        let connected = self.host.is_some() && self.hello;
        let mapped = Self::is_mapped(self.wins[idx].surface());
        let id = self.wins[idx].id;
        if mapped && !self.wins[idx].announced && connected {
            let geo = self.wins[idx].window.geometry();
            let (title, app_id) = Self::title_app_id(self.wins[idx].surface());
            if self.verbose {
                eprintln!("deskvm-apps: WindowNew {id} {}x{} {title:?} {app_id:?}", geo.size.w, geo.size.h);
            }
            self.send(proto::window_new(id, geo.size.w, geo.size.h, &title, &app_id), None);
            let w = &mut self.wins[idx];
            w.announced = true;
            w.title = title;
            w.hints = None;
            w.full_next = true;
            w.dirty = true;
            w.in_flight = false;
            w.layout.clear();
            w.seen.clear();
        } else if !mapped && self.wins[idx].announced {
            self.wins[idx].announced = false;
            self.send(proto::window_close(id), None);
        }
        if self.wins[idx].announced {
            let h = Self::size_hints(self.wins[idx].surface());
            if self.wins[idx].hints != Some(h) {
                self.wins[idx].hints = Some(h);
                self.send(proto::size_hints(id, h), None);
            }
        }
    }

    /// Every surface of a window: toplevel tree and popup trees.
    fn window_surfaces(w: &Win) -> Vec<WlSurface> {
        let mut v = Vec::new();
        let mut add = |s: &WlSurface| {
            with_surface_tree_downward(
                s,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |s, _, _| v.push(s.clone()),
                |_, _, _| true,
            );
        };
        add(w.surface());
        for (p, _) in PopupManager::popups_for_surface(w.surface()) {
            add(p.wl_surface());
        }
        v
    }

    fn send_callbacks(&self, idx: usize) {
        let t = self.now_ms();
        for s in Self::window_surfaces(&self.wins[idx]) {
            with_states(&s, |st| {
                let mut a = st.cached_state.get::<SurfaceAttributes>();
                for cb in a.current().frame_callbacks.drain(..) {
                    cb.done(t);
                }
            });
        }
    }

    /// Make sure every drawn surface knows our output (and so the scale) once.
    fn enter_output(&self, s: &WlSurface) {
        let fresh = with_states(s, |st| {
            send_surface_state(s, st, self.scale, Transform::Normal);
            st.data_map.insert_if_missing(|| EnteredOutput(std::cell::Cell::new(false)));
            !st.data_map.get::<EnteredOutput>().unwrap().0.replace(true)
        });
        if fresh {
            self.output.enter(s);
        }
    }

    /// Compose and send every window that changed and is not waiting on a Frame write.
    fn flush_windows(&mut self) {
        if self.host.is_none() || !self.hello {
            return;
        }
        for idx in 0..self.wins.len() {
            let w = &self.wins[idx];
            if w.announced && w.dirty && !w.in_flight {
                self.compose_and_send(idx);
            }
        }
    }

    fn compose_and_send(&mut self, idx: usize) {
        let scale = self.scale;
        let t0 = Instant::now();
        let w = &mut self.wins[idx];
        w.dirty = false;
        let geo = w.window.geometry();
        let (bw, bh) = (geo.size.w * scale, geo.size.h * scale);
        if bw <= 0 || bh <= 0 {
            return;
        }
        let layers = compose::collect(&w.window, scale, &w.seen);
        let mut damage: Vec<R> = Vec::new();
        let full = R::new(0, 0, bw, bh);
        let new_layout: Vec<(ObjectId, R)> = layers.iter().map(|l| (l.key.clone(), l.rect)).collect();
        let full_frame = w.full_next || bw != w.buf_w || bh != w.buf_h;
        if full_frame || bw != w.buf_w || bh != w.buf_h {
            w.full_next = false;
            w.buf_w = bw;
            w.buf_h = bh;
            w.image = vec![0u8; (bw * bh * 4) as usize];
            damage.push(full);
        } else {
            // Layout changes: surfaces moved, appeared, disappeared or were resized.
            if new_layout != w.layout {
                let old: HashMap<&ObjectId, R> = w.layout.iter().map(|(k, r)| (k, *r)).collect();
                let new: HashMap<&ObjectId, R> = new_layout.iter().map(|(k, r)| (k, *r)).collect();
                for (k, r) in &old {
                    if new.get(k) != Some(r) {
                        damage.push(*r);
                    }
                }
                for (k, r) in &new {
                    if old.get(k) != Some(r) {
                        damage.push(*r);
                    }
                }
                // Restacked without moving: redraw everything above the bottom surface.
                if damage.is_empty() {
                    for (_, r) in new_layout.iter().skip(1) {
                        damage.push(*r);
                    }
                }
            }
            for l in &layers {
                if !w.seen.contains_key(&l.key) {
                    damage.push(l.rect);
                } else {
                    for b in &l.damage {
                        damage.push(l.buffer_to_window(*b));
                    }
                }
            }
        }
        w.layout = new_layout;
        w.seen = layers.iter().map(|l| (l.key.clone(), l.commit)).collect();
        let damage: Vec<R> = damage.into_iter().map(|r| r.intersect(&full)).filter(|r| !r.empty()).collect();
        let damage = compose::simplify(damage, MAX_RECTS);
        if damage.is_empty() {
            w.cb_pending = true;
            self.arm_cb_timer();
            return;
        }
        // Paint the damage; unless this is a full frame, send only what really changed.
        let mut rects = Vec::with_capacity(damage.len());
        for r in &damage {
            if full_frame {
                compose::paint(&mut w.image, bw, bh, *r, &layers);
                rects.push(*r);
            } else {
                let old = compose::copy_rect(&w.image, bw, *r);
                compose::paint(&mut w.image, bw, bh, *r, &layers);
                if let Some(t) = compose::shrink(&old, &w.image, bw, *r) {
                    rects.push(t);
                }
            }
        }
        let id = w.id;
        if rects.is_empty() {
            w.cb_pending = true;
            self.arm_cb_timer();
            return;
        }
        let damage = rects;
        let total: i64 = damage.iter().map(|r| r.area()).sum();
        let mut msg = proto::Msg::with_capacity(proto::T_FRAME, 16 + damage.len() * 16 + (total * 4) as usize)
            .u32(id)
            .u32(bw as u32)
            .u32(bh as u32)
            .u32(damage.len() as u32);
        for r in &damage {
            msg = msg.u32(r.x as u32).u32(r.y as u32).u32(r.w as u32).u32(r.h as u32);
            compose::extract(&w.image, bw, *r, &mut msg.0);
        }
        let bytes = msg.finish();
        let n = bytes.len();
        w.in_flight = true;
        w.cb_pending = false;
        let surfaces: Vec<WlSurface> = layers.iter().map(|l| l.surface.clone()).collect();
        drop(layers);
        for s in &surfaces {
            self.enter_output(s);
        }
        if self.verbose {
            eprintln!(
                "deskvm-apps: Frame {id} {bw}x{bh} rects={} {:?} bytes={n} compose={:.1}ms",
                damage.len(),
                damage.iter().take(4).map(|r| (r.x, r.y, r.w, r.h)).collect::<Vec<_>>(),
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.stats.frames += 1;
        self.stats.bytes += n as u64;
        if !self.send(bytes, Some(id)) {
            self.wins[idx].in_flight = false;
        }
    }

    fn arm_cb_timer(&mut self) {
        if self.cb_timer_armed {
            return;
        }
        self.cb_timer_armed = true;
        let _ = self.handle.insert_source(Timer::from_duration(Duration::from_millis(16)), |_, _, st| {
            st.cb_timer_armed = false;
            for idx in 0..st.wins.len() {
                if st.wins[idx].cb_pending && !st.wins[idx].in_flight {
                    st.wins[idx].cb_pending = false;
                    st.send_callbacks(idx);
                }
            }
            TimeoutAction::Drop
        });
    }

    fn on_host(&mut self, ev: HostEvent) {
        match ev {
            HostEvent::Connected { gen, tx } => {
                self.host = Some((gen, tx));
                self.hello = false;
                self.cursor = u32::MAX;
                for w in &mut self.wins {
                    w.announced = false;
                    w.in_flight = false;
                }
            }
            HostEvent::Disconnected { gen } => {
                if self.host.as_ref().map(|h| h.0) == Some(gen) {
                    self.host = None;
                    self.hello = false;
                }
                // The host is gone: let go of every key it held, or a modifier stays stuck.
                let held: Vec<u32> = self.keys_down.drain().collect();
                if let Some(kb) = self.seat.get_keyboard() {
                    for code in held {
                        let t = self.now_ms();
                        kb.input::<(), _>(
                            self,
                            Keycode::new(code + 8),
                            smithay::backend::input::KeyState::Released,
                            SERIAL_COUNTER.next_serial(),
                            t,
                            |_, _, _| FilterResult::Forward,
                        );
                    }
                }
                for w in &mut self.wins {
                    w.announced = false;
                    w.in_flight = false;
                }
            }
            HostEvent::FrameWritten { gen, id } => {
                if self.host.as_ref().map(|h| h.0) != Some(gen) {
                    return;
                }
                if let Some(idx) = self.win_idx(id) {
                    self.wins[idx].in_flight = false;
                    self.send_callbacks(idx);
                }
                if self.verbose && self.stats.last_print.elapsed() > Duration::from_secs(10) {
                    eprintln!("deskvm-apps: {} frames, {} bytes in the last 10 s", self.stats.frames, self.stats.bytes);
                    self.stats = Stats { frames: 0, bytes: 0, last_print: Instant::now() };
                }
            }
            HostEvent::Msg(m) => self.on_msg(m),
        }
    }

    fn on_msg(&mut self, m: proto::HostMsg) {
        use proto::HostMsg::*;
        if self.verbose && !matches!(m, PointerMove { .. }) {
            eprintln!("deskvm-apps: host {m:?}");
        }
        match m {
            Hello { version, scale } => {
                if version != proto::VERSION {
                    eprintln!("deskvm-apps: host protocol version {version}, ours {}", proto::VERSION);
                }
                let scale = scale.clamp(1, 4) as i32;
                if scale != self.scale {
                    self.scale = scale;
                    self.output.change_current_state(None, None, Some(Scale::Integer(scale)), None);
                    for w in &self.wins {
                        for s in Self::window_surfaces(w) {
                            with_states(&s, |st| send_surface_state(&s, st, scale, Transform::Normal));
                        }
                    }
                }
                self.hello = true;
                for idx in 0..self.wins.len() {
                    self.update_window(idx);
                }
            }
            Configure { id, w, h } => {
                if let Some(idx) = self.win_idx(id) {
                    let tl = self.wins[idx].toplevel().clone();
                    tl.with_pending_state(|s| s.size = Some((w.max(1), h.max(1)).into()));
                    if tl.is_initial_configure_sent() {
                        tl.send_pending_configure();
                    }
                }
            }
            CloseRequest { id } => {
                if let Some(idx) = self.win_idx(id) {
                    self.wins[idx].toplevel().send_close();
                }
            }
            Focus { id, focused } => {
                let Some(idx) = self.win_idx(id) else { return };
                let surface = self.wins[idx].surface().clone();
                let kb = self.seat.get_keyboard().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                if focused {
                    kb.set_focus(self, Some(surface), serial);
                } else {
                    if kb.current_focus().as_ref() == Some(&surface) {
                        kb.set_focus(self, None, serial);
                    }
                    let popups: Vec<_> = PopupManager::popups_for_surface(&surface).collect();
                    for (p, _) in popups {
                        let _ = PopupManager::dismiss_popup(&surface, &p);
                    }
                }
                self.wins[idx].window.set_activated(focused);
                if self.wins[idx].toplevel().is_initial_configure_sent() {
                    self.wins[idx].toplevel().send_pending_configure();
                }
            }
            Key { id, code, pressed } => {
                // A repeated press or a release of a key that is not down would unbalance xkb's
                // modifier state (a stuck Ctrl turns typing into shortcuts): drop them.
                if pressed && !self.keys_down.insert(code) || !pressed && !self.keys_down.remove(&code) {
                    return;
                }
                let kb = self.seat.get_keyboard().unwrap();
                if kb.current_focus().is_none() {
                    if let Some(idx) = self.win_idx(id) {
                        let s = self.wins[idx].surface().clone();
                        kb.set_focus(self, Some(s), SERIAL_COUNTER.next_serial());
                    }
                }
                let state = if pressed {
                    smithay::backend::input::KeyState::Pressed
                } else {
                    smithay::backend::input::KeyState::Released
                };
                let t = self.now_ms();
                kb.input::<(), _>(
                    self,
                    Keycode::new(code + 8),
                    state,
                    SERIAL_COUNTER.next_serial(),
                    t,
                    |_, _, _| FilterResult::Forward,
                );
            }
            PointerMove { id, x, y } => {
                let Some(idx) = self.win_idx(id) else { return };
                let geo = self.wins[idx].window.geometry();
                let p = (x + geo.loc.x as f64, y + geo.loc.y as f64);
                let under = self.wins[idx]
                    .window
                    .surface_under(p, WindowSurfaceType::ALL)
                    .map(|(s, loc)| (s, (loc - geo.loc).to_f64()));
                let ptr = self.seat.get_pointer().unwrap();
                let t = self.now_ms();
                ptr.motion(
                    self,
                    under,
                    &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: t },
                );
                ptr.frame(self);
            }
            Button { id: _, button, pressed } => {
                let ptr = self.seat.get_pointer().unwrap();
                let t = self.now_ms();
                let state = if pressed {
                    smithay::backend::input::ButtonState::Pressed
                } else {
                    smithay::backend::input::ButtonState::Released
                };
                ptr.button(self, &ButtonEvent { button, state, serial: SERIAL_COUNTER.next_serial(), time: t });
                ptr.frame(self);
            }
            Scroll { id: _, dx, dy } => {
                use smithay::backend::input::{Axis, AxisSource};
                let ptr = self.seat.get_pointer().unwrap();
                let mut f = AxisFrame::new(self.now_ms()).source(AxisSource::Continuous);
                if dx != 0.0 {
                    f = f.value(Axis::Horizontal, dx);
                }
                if dy != 0.0 {
                    f = f.value(Axis::Vertical, dy);
                }
                ptr.axis(self, f);
                ptr.frame(self);
            }
            PointerLeave { id: _ } => {
                let ptr = self.seat.get_pointer().unwrap();
                let loc = ptr.current_location();
                let t = self.now_ms();
                ptr.motion(self, None, &MotionEvent { location: loc, serial: SERIAL_COUNTER.next_serial(), time: t });
                ptr.frame(self);
            }
            Launch { command } => self.launch(&command),
            Unknown { ty } => eprintln!("deskvm-apps: unknown host message type {ty}"),
        }
    }

    fn launch(&mut self, command: &str) {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c")
            .arg(command)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env_remove("WAYLAND_SOCKET")
            .env("MOZ_ENABLE_WAYLAND", "1")
            .env("GDK_BACKEND", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .stdin(std::process::Stdio::null());
        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id();
                eprintln!("deskvm-apps: launched pid {pid}: {command}");
                // Reap the child (sh); it exits when the command does.
                std::thread::spawn(move || {
                    let st = child.wait();
                    eprintln!("deskvm-apps: pid {pid} exited: {st:?}");
                });
            }
            Err(e) => eprintln!("deskvm-apps: launch {command:?}: {e}"),
        }
    }

    /// Keep popups inside the window's content (stage 1 draws them clipped to it).
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let Some(idx) = self.win_idx_by_surface(&root) else { return };
        let geo = self.wins[idx].window.geometry();
        let mut target = Rectangle::from_size(geo.size);
        target.loc -= get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|s| {
            s.geometry = s.positioner.get_unconstrained_geometry(target);
        });
    }
}

/// Marker: wl_surface.enter for our output was sent.
struct EnteredOutput(std::cell::Cell<bool>);

// ---- Wayland protocol handlers ----

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);

        if let Some(idx) = self.win_idx_by_surface(surface) {
            let tl = self.wins[idx].toplevel().clone();
            if !tl.is_initial_configure_sent() {
                tl.send_configure();
            }
        }
        if let Some(PopupKind::Xdg(xdg)) = self.popups.find_popup(surface) {
            if !xdg.is_initial_configure_sent() {
                let _ = xdg.send_configure();
            }
        }
        if is_sync_subsurface(surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(p) = get_parent(&root) {
            root = p;
        }
        let top = match self.popups.find_popup(&root) {
            Some(p) => find_popup_root_surface(&p).ok(),
            None => Some(root.clone()),
        };
        let Some(top) = top else { return };
        if let Some(idx) = self.win_idx_by_surface(&top) {
            self.wins[idx].window.on_commit();
            self.wins[idx].dirty = true;
            if root == top {
                self.update_window(idx);
            }
        }
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Tiled: no shadows or rounded corners from client-side decorations.
        surface.with_pending_state(|s| {
            s.states.set(xdg_toplevel::State::TiledLeft);
            s.states.set(xdg_toplevel::State::TiledRight);
            s.states.set(xdg_toplevel::State::TiledTop);
            s.states.set(xdg_toplevel::State::TiledBottom);
        });
        let id = self.next_id;
        self.next_id += 1;
        if self.verbose {
            eprintln!("deskvm-apps: new toplevel {id}");
        }
        self.wins.push(Win {
            id,
            window: Window::new_wayland_window(surface),
            announced: false,
            in_flight: false,
            dirty: false,
            full_next: true,
            buf_w: 0,
            buf_h: 0,
            image: Vec::new(),
            layout: Vec::new(),
            seen: HashMap::new(),
            hints: None,
            title: String::new(),
            cb_pending: false,
        });
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.win_idx_by_surface(surface.wl_surface()) {
            let w = self.wins.remove(idx);
            if self.verbose {
                eprintln!("deskvm-apps: toplevel {} destroyed", w.id);
            }
            if w.announced {
                self.send(proto::window_close(w.id), None);
            }
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        for w in &mut self.wins {
            if w.announced {
                w.dirty = true;
            }
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| {
            s.geometry = positioner.get_geometry();
            s.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<State>::from_resource(&seat) else { return };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        if self.win_idx_by_surface(&root).is_none() {
            return;
        }
        let Ok(mut grab) = self.popups.grab_popup::<State>(root, kind, &seat, serial) else { return };
        if let Some(kb) = seat.get_keyboard() {
            if kb.is_grabbed() && !(kb.has_grab(serial) || kb.has_grab(grab.previous_serial().unwrap_or(serial))) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            kb.set_focus(self, grab.current_grab(), serial);
            kb.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(ptr) = seat.get_pointer() {
            if ptr.is_grabbed()
                && !(ptr.has_grab(serial) || ptr.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            ptr.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self.win_idx_by_surface(surface.wl_surface()) {
            let (title, _) = Self::title_app_id(surface.wl_surface());
            if self.wins[idx].announced && self.wins[idx].title != title {
                let id = self.wins[idx].id;
                self.wins[idx].title = title.clone();
                self.send(proto::window_title(id, &title), None);
            }
        }
    }

    // Moving and resizing are the Mac's job; maximize/fullscreen requests are ignored in stage 1.
    fn move_request(&mut self, _surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}
    fn resize_request(
        &mut self,
        _surface: ToplevelSurface,
        _seat: wl_seat::WlSeat,
        _serial: Serial,
        _edges: xdg_toplevel::ResizeEdge,
    ) {
    }
    fn maximize_request(&mut self, _surface: ToplevelSurface) {}
    fn fullscreen_request(&mut self, _surface: ToplevelSurface, _output: Option<WlOutput>) {}
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(zxdg_toplevel_decoration_v1::Mode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: zxdg_toplevel_decoration_v1::Mode) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_decoration_state
    }
    fn new_decoration(&mut self, _surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration) {
        decoration.mode(KdeMode::Server);
    }
    fn request_mode(&mut self, _surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration, _mode: WEnum<KdeMode>) {
        decoration.mode(KdeMode::Server);
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<State> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        let shape = match image {
            CursorImageStatus::Hidden => 4,
            CursorImageStatus::Named(icon) => match icon {
                CursorIcon::Text | CursorIcon::VerticalText => 1,
                CursorIcon::Pointer => 2,
                CursorIcon::Wait | CursorIcon::Progress => 3,
                CursorIcon::EwResize | CursorIcon::ColResize | CursorIcon::EResize | CursorIcon::WResize => 5,
                CursorIcon::NsResize | CursorIcon::RowResize | CursorIcon::NResize | CursorIcon::SResize => 6,
                _ => 0,
            },
            CursorImageStatus::Surface(_) => 0,
        };
        if shape != self.cursor && self.hello {
            self.cursor = shape;
            self.send(proto::cursor(shape), None);
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client);
    }
}

impl SelectionHandler for State {
    type SelectionUserData = ();
}

impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
impl ClientDndGrabHandler for State {}
impl ServerDndGrabHandler for State {}
impl OutputHandler for State {}
impl smithay::wayland::tablet_manager::TabletSeatHandler for State {}

delegate_compositor!(State);
delegate_shm!(State);
delegate_xdg_shell!(State);
delegate_xdg_decoration!(State);
delegate_kde_decoration!(State);
delegate_seat!(State);
delegate_data_device!(State);
delegate_output!(State);
delegate_viewporter!(State);
delegate_cursor_shape!(State);

// ---- main ----

fn usage() -> ! {
    eprintln!(
        "usage: deskvm-apps [--tcp HOST:PORT | --vsock-port PORT] [--socket-name NAME] [--verbose]\n\
         Headless Wayland compositor for deskvm seamless apps. Connects to the host on vsock\n\
         CID 2 port 7100 by default and retries every 2 s."
    );
    std::process::exit(2)
}

fn main() {
    let mut target = Target::Vsock { cid: 2, port: 7100 };
    let mut socket_name = String::from("deskvm-apps-0");
    let mut verbose = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--tcp" => target = Target::Tcp(args.next().unwrap_or_else(|| usage())),
            "--vsock-port" => {
                let port = args.next().and_then(|p| p.parse().ok()).unwrap_or_else(|| usage());
                target = Target::Vsock { cid: 2, port };
            }
            "--socket-name" => socket_name = args.next().unwrap_or_else(|| usage()),
            "--verbose" | "-v" => verbose = true,
            _ => usage(),
        }
    }

    let mut event_loop: EventLoop<'static, State> = EventLoop::try_new().expect("event loop");
    let display: Display<State> = Display::new().expect("wayland display");
    let dh = display.handle();

    let compositor_state = CompositorState::new::<State>(&dh);
    let xdg_shell_state = XdgShellState::new_with_capabilities::<State>(&dh, []);
    let shm_state = ShmState::new::<State>(&dh, vec![]);
    let output_manager_state = OutputManagerState::new_with_xdg_output::<State>(&dh);
    let mut seat_state = SeatState::new();
    let data_device_state = DataDeviceState::new::<State>(&dh);
    let xdg_decoration_state = XdgDecorationState::new::<State>(&dh);
    let kde_decoration_state = KdeDecorationState::new::<State>(&dh, KdeDefaultMode::Server);
    let viewporter_state = ViewporterState::new::<State>(&dh);
    let cursor_shape_state = CursorShapeManagerState::new::<State>(&dh);

    let mut seat: Seat<State> = seat_state.new_wl_seat(&dh, "seat0");
    seat.add_keyboard(XkbConfig { layout: "us", ..Default::default() }, 400, 30)
        .expect("xkb keymap");
    seat.add_pointer();

    let scale = 2;
    let output = Output::new(
        "deskvm".into(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "deskvm".into(), model: "Mac".into() },
    );
    let _global = output.create_global::<State>(&dh);
    let mode = OutputMode { size: (3840, 2400).into(), refresh: 60_000 };
    output.change_current_state(Some(mode), Some(Transform::Normal), Some(Scale::Integer(scale)), Some((0, 0).into()));
    output.set_preferred(mode);

    let socket = ListeningSocketSource::with_name(&socket_name).unwrap_or_else(|e| {
        eprintln!("deskvm-apps: cannot create Wayland socket {socket_name}: {e}");
        std::process::exit(1)
    });
    let handle = event_loop.handle();
    handle
        .insert_source(socket, |stream, _, st: &mut State| {
            if let Err(e) = st.dh.insert_client(stream, Arc::new(ClientState { compositor_state: Default::default() })) {
                eprintln!("deskvm-apps: insert client: {e}");
            }
        })
        .expect("socket source");
    handle
        .insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, st: &mut State| {
            // Safety: the display is not dropped while the source lives.
            unsafe {
                display.get_mut().dispatch_clients(st).unwrap();
            }
            Ok(PostAction::Continue)
        })
        .expect("display source");

    let (tx, rx): (channel::Sender<HostEvent>, Channel<HostEvent>) = channel::channel();
    handle
        .insert_source(rx, |ev, _, st: &mut State| {
            if let channel::Event::Msg(ev) = ev {
                st.on_host(ev);
            }
        })
        .expect("host channel");
    transport::spawn(target, tx);

    eprintln!("deskvm-apps: WAYLAND_DISPLAY={socket_name}");
    let mut state = State {
        start: Instant::now(),
        dh: dh.clone(),
        handle: handle.clone(),
        socket_name: socket_name.into(),
        compositor_state,
        xdg_shell_state,
        shm_state,
        output_manager_state,
        seat_state,
        data_device_state,
        xdg_decoration_state,
        kde_decoration_state,
        viewporter_state,
        cursor_shape_state,
        popups: PopupManager::default(),
        seat,
        output,
        scale,
        wins: Vec::new(),
        next_id: 1,
        host: None,
        hello: false,
        cursor: u32::MAX,
        cb_timer_armed: false,
        stats: Stats { frames: 0, bytes: 0, last_print: Instant::now() },
        verbose,
        keys_down: Default::default(),
    };

    let mut last_cleanup = Instant::now();
    event_loop
        .run(None, &mut state, |st| {
            st.flush_windows();
            if last_cleanup.elapsed() > Duration::from_secs(5) {
                st.popups.cleanup();
                last_cleanup = Instant::now();
            }
            let _ = st.dh.flush_clients();
        })
        .expect("event loop");
}
