//! PipeWire thread: one input stream per mirrored window (the node KWin's screencast gave us).
//! Buffers are shared memory (no GPU in the VM); the newest one is copied into the window's
//! `Store` and the main loop is told the window is dirty.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use pipewire as pw;
use pw::spa;
use pw::{properties::properties, spa::pod::Pod};

use crate::frame::Store;
use crate::Ev;

pub enum Cmd {
    Connect { id: u32, node: u32, store: Arc<Mutex<Store>> },
    Disconnect { id: u32 },
    /// Pause (false) or resume (true) a window's stream.
    Active { id: u32, on: bool },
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
}

type Streams = Rc<RefCell<HashMap<u32, (pw::stream::Stream, pw::stream::StreamListener<Ud>)>>>;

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
                let _recv = rx.attach(mainloop.loop_(), move |cmd| match cmd {
                    Cmd::Connect { id, node, store } => {
                        st.borrow_mut().remove(&id);
                        match connect(&core, id, node, store, ev2.clone(), verbose) {
                            Ok(s) => {
                                st.borrow_mut().insert(id, s);
                            }
                            Err(e) => {
                                let _ = ev2.send(Ev::StreamGone { id, why: format!("PipeWire: {e}") });
                            }
                        }
                    }
                    Cmd::Active { id, on } => {
                        if let Some((s, _)) = st.borrow().get(&id) {
                            if let Err(e) = s.set_active(on) {
                                eprintln!("deskvm-coherence: stream {id}: set_active({on}): {e}");
                            }
                        }
                    }
                    Cmd::Disconnect { id } => {
                        if let Some((s, l)) = st.borrow_mut().remove(&id) {
                            let _ = s.disconnect();
                            drop(l);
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
) -> Result<(pw::stream::Stream, pw::stream::StreamListener<Ud>), pw::Error> {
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
    let ud = Ud { id, store, ev, size: (0, 0), bgra: true, opaque: false, verbose };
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
                eprintln!("deskvm-coherence: stream {}: format {f:?} {}x{}", ud.id, ud.size.0, ud.size.1);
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
    let values: Vec<u8> =
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(obj))
            .map_err(|_| pw::Error::CreationFailed)?
            .0
            .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or(pw::Error::CreationFailed)?];
    stream.connect(
        spa::utils::Direction::Input,
        Some(node),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    Ok((stream, listener))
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
