//! Window pictures at the display's scale through KWin's ScreenShot2 D-Bus interface.
//!
//! Plasma 5.27 renders window streams at 1x (one pixel per point), which is blurry on a Retina
//! Mac. There the stream only tells us that a window changed; this thread then asks KWin for a
//! window screenshot at native resolution (`CaptureWindow`, `native-resolution`) and puts it in
//! the window's `Store`. Requests for the same window coalesce while a capture runs. Plasma 6
//! streams at the display's scale and does not use this.

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::zvariant::{Fd, OwnedValue, Value};

use crate::frame::Store;
use crate::Ev;

pub struct Req {
    pub id: u32,
    pub uuid: String,
    pub store: Arc<Mutex<Store>>,
    /// For a managed stream, discard this capture if PipeWire supplied a newer frame.
    pub stream_generation: Option<u64>,
    /// Answers the KWin script's `Damage` call once the picture is taken.
    pub done: Option<async_channel::Sender<()>>,
}

/// At most this many pictures per second per window (each costs KWin a 2x render).
const MAX_FPS: u64 = 30;

#[derive(Clone)]
pub struct Shot {
    tx: Sender<Req>,
}

impl Shot {
    pub fn request(&self, r: Req) {
        let _ = self.tx.send(r);
    }
}

pub fn start(ev: Sender<Ev>) -> Shot {
    let (tx, rx) = mpsc::channel::<Req>();
    let _ = std::thread::Builder::new().name("screenshot".into()).spawn(move || run(rx, ev));
    Shot { tx }
}

fn run(rx: Receiver<Req>, ev: Sender<Ev>) {
    let conn = match zbus::blocking::connection::Builder::session().and_then(|b| b.method_timeout(Duration::from_secs(3)).build()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("deskvm-coherence: screenshots: {e}");
            return;
        }
    };
    let mut last: HashMap<u32, Instant> = HashMap::new();
    let gap = Duration::from_millis(1000 / MAX_FPS);
    while let Ok(first) = rx.recv() {
        // Newest request per window; everything queued meanwhile is covered by one capture.
        let mut todo: Vec<(Req, Vec<async_channel::Sender<()>>)> = Vec::new();
        let mut seen: HashMap<u32, usize> = HashMap::new();
        for mut r in std::iter::once(first).chain(rx.try_iter()) {
            let done = r.done.take();
            let i = *seen.entry(r.id).or_insert_with(|| {
                todo.push((Req { id: r.id, uuid: String::new(), store: r.store.clone(), stream_generation: None, done: None }, Vec::new()));
                todo.len() - 1
            });
            todo[i].1.extend(done);
            todo[i].0 = r;
        }
        for (r, dones) in todo {
            // Frame-rate cap while a window keeps changing (scrolling, video).
            if let Some(t) = last.get(&r.id) {
                let since = t.elapsed();
                if since < gap {
                    std::thread::sleep(gap - since);
                }
            }
            last.insert(r.id, Instant::now());
            let res = capture(&conn, &r.uuid);
            match res {
                Ok((w, h, stride, data)) => {
                    let mut s = r.store.lock().unwrap();
                    if s.hires || r.stream_generation == Some(s.frames_in) {
                        let crop = s.crop(w, h);
                        s.put(&data, stride, crop, true, false);
                        drop(s);
                        let _ = ev.send(Ev::Dirty(r.id));
                    }
                }
                Err(_) if r.stream_generation.is_some() => {
                    let _ = ev.send(Ev::RefreshStream(r.id));
                }
                Err(e) if !["NoAuthorized", "UnknownMethod", "UnknownObject", "ServiceUnknown", "UnknownInterface"].iter().any(|k| e.contains(k)) => {
                    // The window went away meanwhile, or KWin was slow: the next change retries.
                    eprintln!("deskvm-coherence: window {} screenshot: {e}", r.id);
                }
                Err(e) => {
                    // Not authorized, or no such effect: use the stream's own (1x) pictures.
                    eprintln!("deskvm-coherence: window {} screenshot failed ({e}); using the 1x stream", r.id);
                    r.store.lock().unwrap().hires = false;
                    let _ = ev.send(Ev::HiresOff(r.id));
                }
            }
            for d in dones {
                let _ = d.try_send(());
            }
        }
    }
}

/// One window screenshot: (width, height, stride, pixels as B,G,R,A rows).
fn capture(conn: &zbus::blocking::Connection, uuid: &str) -> Result<(i32, i32, usize, Vec<u8>), String> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let (rd, wr) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("native-resolution", Value::from(true));
    opts.insert("include-decoration", Value::from(false));
    opts.insert("include-cursor", Value::from(false));
    let reply = conn
        .call_method(
            Some("org.kde.KWin"),
            "/org/kde/KWin/ScreenShot2",
            Some("org.kde.KWin.ScreenShot2"),
            "CaptureWindow",
            &(uuid, opts, Fd::from(wr.as_fd())),
        )
        .map_err(|e| e.to_string())?;
    drop(wr);
    let map: HashMap<String, OwnedValue> = reply.body().deserialize().map_err(|e| e.to_string())?;
    let get = |k: &str| map.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    let (w, h, stride, format) = (get("width"), get("height"), get("stride") as usize, get("format"));
    // QImage::Format_RGB32 (4), ARGB32 (5), ARGB32_Premultiplied (6): B,G,R,A in memory.
    if w == 0 || h == 0 || stride < w as usize * 4 || !(4..=6).contains(&format) {
        return Err(format!("unexpected image {w}x{h} stride {stride} format {format}"));
    }
    let mut data = vec![0u8; stride * h as usize];
    std::fs::File::from(rd).read_exact(&mut data).map_err(|e| e.to_string())?;
    Ok((w as i32, h as i32, stride, data))
}
