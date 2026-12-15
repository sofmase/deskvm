//! PipeWire thread: one input stream per mirrored window (the node KWin's screencast gave us).
//! With the VM's virgl GPU, KWin renders each window into a GPU buffer (DMA-BUF): only the
//! buffer's host resource id goes to the Mac, which shows that texture without a copy, and the
//! buffer stays ours until the host is done with it. Otherwise buffers are shared memory: the
//! newest one is copied into the window's `Store` and the main loop is told the window is dirty.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use pipewire as pw;
use pw::spa;
use pw::{properties::properties, spa::pod::Pod};

use crate::frame::{Store, R};
use crate::gpu::{self, Gpu};
use crate::Ev;

pub enum Cmd {
    /// `gpu`: the host can show GPU buffers (protocol 3).
    Connect { id: u32, node: u32, store: Arc<Mutex<Store>>, gpu: bool },
    Disconnect { id: u32 },
    /// Pause (false) or resume (true) a window's stream.
    Active { id: u32, on: bool },
    /// The host has shown the window's GPU buffer `serial`: give it back to KWin and send the
    /// next one. An answer for a buffer this stream no longer holds out is ignored.
    Released { id: u32, serial: u32 },
}

/// A window picture in a GPU buffer, for the host.
pub struct GpuFrame {
    pub id: u32,
    pub res: u32,
    pub size: (i32, i32),
    /// The window's content inside the buffer (pixels).
    pub crop: R,
    pub opaque: bool,
    /// Numbers the buffers sent for this window; the host's answer names it.
    pub serial: u32,
}

/// GPU buffers kept from KWin while the host uses them.
#[derive(Default)]
struct Held {
    /// Sent to the host (with its serial), until it answers.
    shown: Option<(*mut pw::sys::pw_buffer, u32)>,
    /// The last serial used; kept across new formats so a late answer never matches.
    serial: u32,
    /// The newest picture that came meanwhile.
    next: Option<(*mut pw::sys::pw_buffer, GpuFrame)>,
    /// Pictures from KWin, sent to the host, and replaced by a newer one before they could go
    /// (logged with --verbose every 5 s).
    counts: [u32; 3],
    since: Option<std::time::Instant>,
}

#[derive(Clone)]
pub struct Pw {
    tx: pw::channel::Sender<Cmd>,
}

impl Pw {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Ud {
    id: u32,
    store: Arc<Mutex<Store>>,
    ev: Sender<Ev>,
    size: (i32, i32),
    bgra: bool,
    opaque: bool,
    verbose: bool,
    gpu: Option<Rc<Gpu>>,
    /// The negotiated buffers are GPU buffers.
    dmabuf: bool,
    /// Host resource id of each GPU buffer (by pw_buffer).
    res: HashMap<usize, u32>,
    held: Rc<RefCell<Held>>,
}

type Streams = Rc<RefCell<HashMap<u32, (pw::stream::Stream, pw::stream::StreamListener<Ud>, Rc<RefCell<Held>>)>>>;

/// The DMA-BUF of a buffer's first plane.
unsafe fn dmabuf_fd(b: *mut pw::sys::pw_buffer) -> Option<i32> {
    let buf = (*b).buffer;
    if buf.is_null() || (*buf).n_datas == 0 || (*buf).datas.is_null() {
        return None;
    }
    let d = &*(*buf).datas;
    (d.type_ == spa::sys::SPA_DATA_DmaBuf && d.fd >= 0).then_some(d.fd as i32)
}

pub fn start(ev: Sender<Ev>, verbose: bool) -> Result<Pw, String> {
    let (tx, rx) = pw::channel::channel::<Cmd>();
    let (rtx, rrx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("pipewire".into())
        .spawn(move || {
            pw::init();
            let r = (|| -> Result<(), pw::Error> {
                let mainloop = pw::main_loop::MainLoop::new(None)?;
                let context = pw::context::Context::new(&mainloop)?;
                let core = context.connect(None)?;
                let streams: Streams = Rc::new(RefCell::new(HashMap::new()));
                let ml = mainloop.clone();
                let _core_listener = core
                    .add_listener_local()
                    .error(move |id, seq, res, msg| {
                        eprintln!("deskvm-coherence: PipeWire error id={id} seq={seq} res={res}: {msg}");
                        if id == 0 {
                            ml.quit();
                        }
                    })
                    .register();
                let st = streams.clone();
                let ev2 = ev.clone();
                let gpu = Gpu::open().map(Rc::new);
                if verbose {
                    eprintln!("deskvm-coherence: virgl GPU {}", if gpu.is_some() { "found: windows stream as GPU buffers" } else { "not found" });
                }
                let _recv = rx.attach(mainloop.loop_(), move |cmd| match cmd {
                    Cmd::Connect { id, node, store, gpu: host_gpu } => {
                        st.borrow_mut().remove(&id);
                        let g = if host_gpu { gpu.clone() } else { None };
                        match connect(&core, id, node, store, ev2.clone(), verbose, g) {
                            Ok(s) => {
                                st.borrow_mut().insert(id, s);
                            }
                            Err(e) => {
                                let _ = ev2.send(Ev::StreamGone { id, why: format!("PipeWire: {e}") });
                            }
                        }
                    }
                    Cmd::Active { id, on } => {
                        if let Some((s, _, _)) = st.borrow().get(&id) {
                            if let Err(e) = s.set_active(on) {
                                eprintln!("deskvm-coherence: stream {id}: set_active({on}): {e}");
                            }
                        }
                    }
                    Cmd::Disconnect { id } => {
                        if let Some((s, l, _)) = st.borrow_mut().remove(&id) {
                            let _ = s.disconnect();
                            drop(l);
                        }
                    }
                    Cmd::Released { id, serial } => {
                        if let Some((s, _, held)) = st.borrow().get(&id) {
                            let mut h = held.borrow_mut();
                            if h.shown.is_none_or(|(_, out)| out != serial) {
                                return;
                            }
                            if let Some((b, _)) = h.shown.take() {
                                unsafe { s.queue_raw_buffer(b) };
                            }
                            if let Some((b, mut f)) = h.next.take() {
                                if let Some(fd) = unsafe { dmabuf_fd(b) } {
                                    gpu::wait_written(fd, 100);
                                }
                                h.counts[1] += 1;
                                h.serial = h.serial.wrapping_add(1);
                                f.serial = h.serial;
                                h.shown = Some((b, f.serial));
                                let _ = ev2.send(Ev::GpuFrame(f));
                            }
                        }
                    }
                });
                let _ = rtx.send(Ok(()));
                mainloop.run();
                Ok(())
            })();
            match r {
                Err(e) => {
                    let _ = rtx.send(Err(e.to_string()));
                }
                Ok(()) => {
                    let _ = ev.send(Ev::Fatal("PipeWire connection lost".into()));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    rrx.recv().map_err(|e| e.to_string())??;
    Ok(Pw { tx })
}

fn connect(
    core: &pw::core::Core,
    id: u32,
    node: u32,
    store: Arc<Mutex<Store>>,
    ev: Sender<Ev>,
    verbose: bool,
    gpu: Option<Rc<Gpu>>,
) -> Result<(pw::stream::Stream, pw::stream::StreamListener<Ud>, Rc<RefCell<Held>>), pw::Error> {
    let stream = pw::stream::Stream::new(
        core,
        &format!("deskvm-coherence-{id}"),
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    // Plasma 5.27 at 2x: the pictures come from screenshots (shot.rs); the stream is kept for the
    // cursor only, so KWin may render the window into it at most once a second.
    let slow = store.lock().unwrap().hires;
    let held = Rc::new(RefCell::new(Held::default()));
    // Plasma 5.27's 2x pictures come from screenshots; keep its streams on shared memory.
    let gpu = if slow { None } else { gpu };
    let offer_gpu = gpu.is_some();
    let ud = Ud { id, store, ev, size: (0, 0), bgra: true, opaque: false, verbose, gpu, dmabuf: false, res: HashMap::new(), held: held.clone() };
    let listener = stream
        .add_local_listener_with_user_data(ud)
        .state_changed(|_, ud, old, new| {
            if ud.verbose {
                eprintln!("deskvm-coherence: stream {}: {old:?} -> {new:?}", ud.id);
            }
            match new {
                pw::stream::StreamState::Error(e) => {
                    let _ = ud.ev.send(Ev::StreamGone { id: ud.id, why: format!("PipeWire stream error: {e}") });
                }
                // The producer node went away (KWin 5.27 does that on every window resize).
                pw::stream::StreamState::Unconnected if matches!(old, pw::stream::StreamState::Paused | pw::stream::StreamState::Streaming) => {
                    let _ = ud.ev.send(Ev::StreamGone { id: ud.id, why: "PipeWire node gone".into() });
                }
                _ => {}
            }
        })
        .param_changed(|stream, ud, pid, param| {
            let Some(param) = param else { return };
            if pid != spa::param::ParamType::Format.as_raw() {
                return;
            }
            // Ask for the cursor as metadata (the stream is in pointer mode "metadata").
            if let Some(meta) = cursor_meta_param() {
                if let Some(pod) = Pod::from_bytes(&meta) {
                    let _ = stream.update_params(&mut [pod]);
                }
            }
            let mut info = spa::param::video::VideoInfoRaw::default();
            if info.parse(param).is_err() {
                return;
            }
            // A new format means new buffers: forget the old ones (PipeWire takes them back).
            ud.res.clear();
            {
                let mut h = ud.held.borrow_mut();
                *h = Held { serial: h.serial, ..Held::default() };
            }
            ud.dmabuf = ud.gpu.is_some() && has_modifier(param);
            let f = info.format();
            use spa::param::video::VideoFormat as F;
            ud.bgra = matches!(f, F::BGRA | F::BGRx);
            ud.opaque = matches!(f, F::BGRx | F::RGBx);
            let size = (info.size().width as i32, info.size().height as i32);
            // A new size on a running stream: KWin 5.27 renegotiated after a resize.
            if ud.size != (0, 0) && size != ud.size {
                let _ = ud.ev.send(Ev::Renegotiated { id: ud.id });
            }
            ud.size = size;
            if ud.verbose {
                eprintln!("deskvm-coherence: stream {}: format {f:?} {}x{}{}", ud.id, ud.size.0, ud.size.1, if ud.dmabuf { " (GPU buffers)" } else { "" });
            }
        })
        .remove_buffer(|_, ud, b| {
            ud.res.remove(&(b as usize));
            let mut h = ud.held.borrow_mut();
            if h.shown.is_some_and(|(s, _)| s == b) {
                h.shown = None;
            }
            if h.next.as_ref().is_some_and(|n| n.0 == b) {
                h.next = None;
            }
        })
        .process(|stream, ud| unsafe {
            // Only the newest buffer matters; give older ones straight back.
            let mut raw: *mut pw::sys::pw_buffer = std::ptr::null_mut();
            loop {
                let b = stream.dequeue_raw_buffer();
                if b.is_null() {
                    break;
                }
                // The cursor rides on every buffer, so read it before an older one goes back.
                if !(*b).buffer.is_null() {
                    read_cursor(&*(*b).buffer, &ud.ev);
                }
                if !raw.is_null() {
                    stream.queue_raw_buffer(raw);
                }
                raw = b;
            }
            if raw.is_null() {
                return;
            }
            if ud.dmabuf {
                gpu_frame(stream, ud, raw);
                return;
            }
            let buf = (*raw).buffer;
            if !buf.is_null() && (*buf).n_datas > 0 && !(*buf).datas.is_null() {
                let d = &*(*buf).datas;
                let ch = &*d.chunk;
                let (bw, bh) = ud.size;
                if !d.data.is_null()
                    && ch.size > 0
                    && ch.flags & spa::sys::SPA_CHUNK_FLAG_CORRUPTED as i32 == 0
                    && bw > 0
                    && bh > 0
                {
                    let stride = if ch.stride > 0 { ch.stride as usize } else { bw as usize * 4 };
                    let off = (ch.offset as usize).min(d.maxsize as usize);
                    let len = (ch.size as usize).min(d.maxsize as usize - off);
                    let src = std::slice::from_raw_parts((d.data as *const u8).add(off), len);
                    if len >= stride * (bh as usize - 1) + bw as usize * 4 {
                        let mut s = ud.store.lock().unwrap();
                        if s.hires {
                            drop(s);
                            stream.queue_raw_buffer(raw);
                            return;
                        }
                        let crop = s.crop(bw, bh);
                        s.put(src, stride, crop, ud.bgra, ud.opaque);
                        drop(s);
                        let _ = ud.ev.send(Ev::Dirty(ud.id));
                    }
                }
            }
            stream.queue_raw_buffer(raw);
        })
        .register()?;

    use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    let mut obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRA,
            VideoFormat::BGRA,
            VideoFormat::BGRx,
            VideoFormat::RGBA,
            VideoFormat::RGBx
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle { width: 1280, height: 800 },
            spa::utils::Rectangle { width: 1, height: 1 },
            spa::utils::Rectangle { width: 16384, height: 16384 }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 60, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 1000, denom: 1 }
        ),
    );
    if slow {
        obj.properties.push(spa::pod::Property {
            key: FormatProperties::VideoMaxFramerate.as_raw(),
            flags: spa::pod::PropertyFlags::empty(),
            value: spa::pod::Value::Fraction(spa::utils::Fraction { num: 1, denom: 1 }),
        });
    }
    let ser = |o: spa::pod::Object| -> Result<Vec<u8>, pw::Error> {
        Ok(spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(o))
            .map_err(|_| pw::Error::CreationFailed)?
            .0
            .into_inner())
    };
    // GPU buffers first (linear, or whatever KWin picks), shared memory as the fallback.
    let mut blobs = Vec::new();
    if offer_gpu {
        let mut g = obj.clone();
        g.properties.push(spa::pod::Property {
            key: FormatProperties::VideoModifier.as_raw(),
            // SPA_POD_PROP_FLAG_MANDATORY | SPA_POD_PROP_FLAG_DONT_FIXATE (the crate gates the latter).
            flags: spa::pod::PropertyFlags::from_bits_retain(1 << 3 | 1 << 4),
            value: spa::pod::Value::Choice(spa::pod::ChoiceValue::Long(spa::utils::Choice(
                spa::utils::ChoiceFlags::empty(),
                spa::utils::ChoiceEnum::Enum { default: DRM_FORMAT_MOD_LINEAR, alternatives: vec![DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_INVALID] },
            ))),
        });
        blobs.push(ser(g)?);
    }
    blobs.push(ser(obj)?);
    let mut params: Vec<&Pod> = blobs.iter().map(|b| Pod::from_bytes(b).ok_or(pw::Error::CreationFailed)).collect::<Result<_, _>>()?;
    stream.connect(
        spa::utils::Direction::Input,
        Some(node),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    Ok((stream, listener, held))
}

/// The negotiated format carries a DRM modifier: the buffers are DMA-BUFs.
fn has_modifier(param: &Pod) -> bool {
    use spa::pod::deserialize::PodDeserializer;
    let Ok((_, spa::pod::Value::Object(o))) = PodDeserializer::deserialize_any_from(param.as_bytes()) else { return false };
    o.properties.iter().any(|p| p.key == spa::param::format::FormatProperties::VideoModifier.as_raw())
}

const DRM_FORMAT_MOD_LINEAR: i64 = 0;
const DRM_FORMAT_MOD_INVALID: i64 = 0x00ff_ffff_ffff_ffff;

/// The newest GPU buffer `raw` (already dequeued): send it to the host now if none is out,
/// else keep it as the next one (handing back the one it replaces).
unsafe fn gpu_frame(stream: &pw::stream::StreamRef, ud: &mut Ud, raw: *mut pw::sys::pw_buffer) {
    let back = |b| stream.queue_raw_buffer(b);
    let (Some(fd), Some(gpu)) = (dmabuf_fd(raw), ud.gpu.clone()) else { return back(raw) };
    let buf = (*raw).buffer;
    let ch = &*(*(*buf).datas).chunk;
    if ch.flags & spa::sys::SPA_CHUNK_FLAG_CORRUPTED as i32 != 0 || ud.size.0 <= 0 || ud.size.1 <= 0 {
        return back(raw);
    }
    // Only found resources are remembered: a failed lookup is tried again with the next picture.
    let res = match ud.res.get(&(raw as usize)) {
        Some(&r) => r,
        None => {
            let r = gpu.resource(fd).unwrap_or(0);
            if r != 0 {
                ud.res.insert(raw as usize, r);
            }
            r
        }
    };
    if res == 0 {
        if ud.verbose {
            eprintln!("deskvm-coherence: stream {}: no host resource for a GPU buffer", ud.id);
        }
        return back(raw);
    }
    let crop = ud.store.lock().unwrap().crop(ud.size.0, ud.size.1);
    let mut f = GpuFrame { id: ud.id, res, size: ud.size, crop, opaque: ud.opaque, serial: 0 };
    let mut h = ud.held.borrow_mut();
    h.counts[0] += 1;
    if h.shown.is_none() {
        gpu::wait_written(fd, 100);
        h.counts[1] += 1;
        h.serial = h.serial.wrapping_add(1);
        f.serial = h.serial;
        h.shown = Some((raw, f.serial));
        let _ = ud.ev.send(Ev::GpuFrame(f));
    } else if let Some((old, _)) = h.next.replace((raw, f)) {
        h.counts[2] += 1;
        back(old);
    }
    if ud.verbose {
        let now = std::time::Instant::now();
        let since = *h.since.get_or_insert(now);
        if now - since >= std::time::Duration::from_secs(5) {
            let s = (now - since).as_secs_f32();
            let [got, sent, replaced] = std::mem::take(&mut h.counts);
            eprintln!(
                "deskvm-coherence: stream {}: {:.1}/s from KWin, {:.1}/s sent, {:.1}/s replaced while one was out",
                ud.id,
                got as f32 / s,
                sent as f32 / s,
                replaced as f32 / s
            );
            h.since = Some(now);
        }
    }
}

/// Largest cursor bitmap we take (KWin sends the cursor at the output's scale; 2x of a large
/// cursor theme is well under this).
const CURSOR_MAX: usize = 256;

/// The SPA_PARAM_Meta asking for SPA_META_Cursor with room for a CURSOR_MAX bitmap.
fn cursor_meta_param() -> Option<Vec<u8>> {
    let size = std::mem::size_of::<spa::sys::spa_meta_cursor>()
        + std::mem::size_of::<spa::sys::spa_meta_bitmap>()
        + CURSOR_MAX * CURSOR_MAX * 4;
    let obj = spa::pod::Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
        id: spa::sys::SPA_PARAM_Meta,
        properties: vec![
            spa::pod::Property {
                key: spa::sys::SPA_PARAM_META_type,
                flags: spa::pod::PropertyFlags::empty(),
                value: spa::pod::Value::Id(spa::utils::Id(spa::sys::SPA_META_Cursor)),
            },
            spa::pod::Property {
                key: spa::sys::SPA_PARAM_META_size,
                flags: spa::pod::PropertyFlags::empty(),
                value: spa::pod::Value::Int(size as i32),
            },
        ],
    };
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(obj))
        .ok()
        .map(|r| r.0.into_inner())
}

/// A new cursor image in this buffer's metadata, if there is one: sent as Ev::Cursor in BGRA.
/// Position-only updates (no bitmap) and id 0 ("no new cursor data") are skipped.
unsafe fn read_cursor(buf: &spa::sys::spa_buffer, ev: &Sender<Ev>) {
    if buf.metas.is_null() {
        return;
    }
    for i in 0..buf.n_metas as usize {
        let m = &*buf.metas.add(i);
        if m.type_ != spa::sys::SPA_META_Cursor || m.data.is_null() {
            continue;
        }
        if (m.size as usize) < std::mem::size_of::<spa::sys::spa_meta_cursor>() {
            return;
        }
        let c = &*(m.data as *const spa::sys::spa_meta_cursor);
        if c.id == 0 || c.bitmap_offset == 0 {
            return;
        }
        let off = c.bitmap_offset as usize;
        if off + std::mem::size_of::<spa::sys::spa_meta_bitmap>() > m.size as usize {
            return;
        }
        let bm = &*((m.data as *const u8).add(off) as *const spa::sys::spa_meta_bitmap);
        let (w, h) = (bm.size.width as usize, bm.size.height as usize);
        if w == 0 || h == 0 {
            let _ = ev.send(Ev::Cursor { w: 0, h: 0, hot: (0, 0), bgra: Vec::new() });
            return;
        }
        let stride = if bm.stride > 0 { bm.stride as usize } else { w * 4 };
        let start = off + bm.offset as usize;
        if w > CURSOR_MAX || h > CURSOR_MAX || start + stride * (h - 1) + w * 4 > m.size as usize {
            return;
        }
        let rgba = matches!(bm.format, spa::sys::SPA_VIDEO_FORMAT_RGBA | spa::sys::SPA_VIDEO_FORMAT_RGBx);
        let opaque = matches!(bm.format, spa::sys::SPA_VIDEO_FORMAT_RGBx | spa::sys::SPA_VIDEO_FORMAT_BGRx);
        let base = (m.data as *const u8).add(start);
        let mut out = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let row = std::slice::from_raw_parts(base.add(y * stride), w * 4);
            for px in row.chunks_exact(4) {
                let (r, g, b) = if rgba { (px[0], px[1], px[2]) } else { (px[2], px[1], px[0]) };
                out.extend_from_slice(&[b, g, r, if opaque { 255 } else { px[3] }]);
            }
        }
        let _ = ev.send(Ev::Cursor { w: w as u32, h: h as u32, hot: (c.hotspot.x, c.hotspot.y), bgra: out });
        return;
    }
}
