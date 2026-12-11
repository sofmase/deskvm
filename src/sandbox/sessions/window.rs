//! The library consumes the managed Apps Mode stream from one VM. Only the
//! authenticated broker can submit input. A successful write to the stream
//! still requires a matching compositor acknowledgment.
use super::*;
use std::io::{Cursor, Read};
use std::sync::{Condvar, mpsc};
pub(super) mod transport;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Input {
    Click { x: f64, y: f64 },
    Key { code: u32, pressed: bool },
}
#[derive(Default)]
struct Picture {
    window: u32,
    title: String,
    logical: (u32, u32),
    pixels: (usize, usize),
    bgra: Vec<u8>,
    sequence: u64,
    seen_full: bool,
    closed: bool,
}
#[derive(Default)]
struct State {
    picture: Picture,
    hello: bool,
    error: Option<String>,
    pending: HashMap<u64, mpsc::Sender<Value>>,
    next: u64,
}
pub(super) struct Link {
    writer: Mutex<UnixStream>,
    state: Mutex<State>,
    changed: Condvar,
}

fn packet(out: &mut UnixStream, kind: u16, body: &[u8]) -> Result<()> {
    out.write_all(&((4 + body.len()) as u32).to_le_bytes())
        .and_then(|_| out.write_all(&kind.to_le_bytes()))
        .and_then(|_| out.write_all(&[0, 0]))
        .and_then(|_| out.write_all(body))
        .map_err(|e| e.to_string())
}
fn number(c: &mut Cursor<&[u8]>) -> Result<u32> {
    let mut buf = [0; 4];
    c.read_exact(&mut buf).map_err(|_| "Short window frame.")?;
    Ok(u32::from_le_bytes(buf))
}
fn string(c: &mut Cursor<&[u8]>) -> Result<String> {
    let n = number(c)? as usize;
    if n > 8192 {
        return Err("Window text exceeds its limit.".into());
    }
    let mut bytes = vec![0; n];
    c.read_exact(&mut bytes).map_err(|_| "Short window text.")?;
    String::from_utf8(bytes).map_err(|_| "Invalid window text.".into())
}
impl Picture {
    fn frame(&mut self, c: &mut Cursor<&[u8]>) -> Result<()> {
        let (w, h, n) = (
            number(c)? as usize,
            number(c)? as usize,
            number(c)? as usize,
        );
        if w == 0 || h == 0 || w > 2048 || h > 2048 || n > 65536 {
            return Err("Unsupported window frame.".into());
        }
        if self.pixels != (w, h) {
            self.bgra = vec![0; w * h * 4];
            self.pixels = (w, h);
            self.seen_full = false;
        }
        // The bridge sends one full rect after a surface is created or resized.
        for _ in 0..n {
            let (x, y, rw, rh) = (
                number(c)? as usize,
                number(c)? as usize,
                number(c)? as usize,
                number(c)? as usize,
            );
            if rw == 0 || rh == 0 || x + rw > w || y + rh > h {
                return Err("Window damage outside the surface.".into());
            }
            for row in y..y + rh {
                let offset = (row * w + x) * 4;
                c.read_exact(&mut self.bgra[offset..offset + rw * 4])
                    .map_err(|_| "Short window damage.")?;
            }
            if x == 0 && y == 0 && rw == w && rh == h {
                self.seen_full = true;
            }
        }
        if c.position() as usize != c.get_ref().len() {
            return Err("Unexpected window frame data.".into());
        }
        self.sequence += 1;
        Ok(())
    }
}
impl Link {
    pub(super) fn new(stream: UnixStream) -> Result<Arc<Self>> {
        let mut read = stream.try_clone().map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        let link = Arc::new(Self {
            writer: Mutex::new(stream),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        let client = link.clone();
        thread::spawn(move || {
            let error = client.read(&mut read).err();
            let mut s = client.state.lock().unwrap();
            s.error = error;
            s.picture.closed = true;
            s.pending.clear();
            client.changed.notify_all();
        });
        Ok(link)
    }
    fn read(&self, wire: &mut UnixStream) -> Result<()> {
        loop {
            let mut header = [0; 8];
            wire.read_exact(&mut header).map_err(|e| e.to_string())?;
            let n = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
            if !(4..=18 * 1024 * 1024).contains(&n) {
                return Err("Invalid graphical frame size.".into());
            }
            let kind = u16::from_le_bytes([header[4], header[5]]);
            let mut data = vec![0; n - 4];
            wire.read_exact(&mut data).map_err(|e| e.to_string())?;
            let mut c = Cursor::new(data.as_slice());
            if kind == 1 {
                self.state.lock().unwrap().hello = true;
                if number(&mut c)? != 2 {
                    return Err("Unsupported Apps Mode protocol.".into());
                }
                let mut writer = self.writer.lock().unwrap();
                packet(&mut writer, 100, &[2, 0, 0, 0, 1, 0, 0, 0])?;
                packet(&mut writer, 110, &1u32.to_le_bytes())?;
                continue;
            }
            let mut state = self.state.lock().unwrap();
            if kind == 13 {
                let reply: Value = serde_json::from_str(&string(&mut c)?)
                    .map_err(|_| "Invalid workspace acknowledgment.")?;
                if let Some(sender) = reply["request"]
                    .as_u64()
                    .and_then(|id| state.pending.remove(&id))
                {
                    let _ = sender.send(reply);
                }
                continue;
            }
            let p = &mut state.picture;
            match kind {
                2 if p.window == 0 => {
                    let id = number(&mut c)?;
                    let w = number(&mut c)?;
                    let h = number(&mut c)?;
                    let title = string(&mut c)?;
                    let app = string(&mut c)?;
                    let parent = number(&mut c)?;
                    let _x = number(&mut c)?;
                    let _y = number(&mut c)?;
                    let class = number(&mut c)?;
                    if id != 0
                        && parent == 0
                        && class == 0
                        && matches!(
                            app.to_ascii_lowercase().as_str(),
                            "firefox" | "firefox-esr" | "org.mozilla.firefox"
                        )
                    {
                        p.window = id;
                        p.title = title;
                        p.logical = (w, h);
                    }
                }
                3 if number(&mut c)? == p.window => {
                    p.title = string(&mut c)?;
                    p.sequence += 1;
                }
                4 if number(&mut c)? == p.window && p.window != 0 => p.frame(&mut c)?,
                5 if number(&mut c)? == p.window => {
                    p.closed = true;
                }
                11 if number(&mut c)? == p.window => {
                    p.logical = (number(&mut c)?, number(&mut c)?);
                }
                _ => {}
            }
            self.changed.notify_all();
        }
    }
    pub(super) fn start(&self, version: i64, owner: &str) -> Result<()> {
        let (s, _) = self
            .changed
            .wait_timeout_while(self.state.lock().unwrap(), Duration::from_secs(70), |s| {
                !s.picture.seen_full && !s.picture.closed
            })
            .unwrap();
        if !s.picture.seen_full || s.picture.closed {
            return Err(format!(
                "Firefox did not present a usable guest window (bridge {}, surface {}, frames {}, {}).",
                s.hello,
                s.picture.window,
                s.picture.sequence,
                s.error.as_deref().unwrap_or("timed out")
            ));
        }
        drop(s);
        self.fence(version, owner)
    }
    pub(super) fn observe(&self, after: Option<u64>, image: bool) -> Result<Value> {
        let s = self.state.lock().unwrap();
        let p = &s.picture;
        if p.closed || !p.seen_full {
            return Err("Guest window unavailable.".into());
        }
        let mut value = json!({"window":p.window,"title":p.title,"width":p.logical.0,"height":p.logical.1,"sequence":p.sequence});
        if image && after != Some(p.sequence) {
            let (w, h, data) = (p.pixels.0, p.pixels.1, p.bgra.clone());
            drop(s);
            value["png"] = json!(crate::ops::base64_encode(&png(w, h, &data)?).replace('\n', ""));
        }
        Ok(value)
    }
    pub(super) fn validate(&self, window: u32, input: &Input) -> Result<()> {
        let s = self.state.lock().unwrap();
        let p = &s.picture;
        if p.closed || p.window != window || window == 0 {
            return Err("Window closed or changed.".into());
        }
        let valid = match *input {
            Input::Click { x, y } => {
                x >= 0.0 && y >= 0.0 && x < f64::from(p.logical.0) && y < f64::from(p.logical.1)
            }
            Input::Key { code, .. } => (1..=0x2ff).contains(&code),
        };
        if !valid {
            return Err("Input is outside this window.".into());
        }
        Ok(())
    }
    pub(super) fn fence(&self, version: i64, owner: &str) -> Result<()> {
        self.submit(version, owner, None, None).map(|_| ())
    }
    pub(super) fn input(
        &self,
        version: i64,
        owner: &str,
        window: u32,
        input: &Input,
    ) -> Result<Value> {
        self.submit(version, owner, Some(window), Some(input))
    }
    fn submit(
        &self,
        version: i64,
        owner: &str,
        window: Option<u32>,
        input: Option<&Input>,
    ) -> Result<Value> {
        let (tx, rx) = mpsc::channel();
        let mut writer = self.writer.lock().unwrap();
        let (request, id) = {
            let mut s = self.state.lock().unwrap();
            let id = s.picture.window;
            if s.picture.closed || id == 0 || window.is_some_and(|w| w != id) {
                return Err("Window closed or the target changed.".into());
            }
            s.next += 1;
            let req = s.next;
            s.pending.insert(req, tx);
            (req, id)
        };
        let lease = json!({"epoch":version,"controller":owner,"window":id});
        let mut body = json!({"action":if input.is_some(){"input"}else{"fence"},"request":request,"lease":lease});
        if let Some(event) = input {
            body["event"] = json!(event);
        }
        let sent = packet(
            &mut writer,
            112,
            &serde_json::to_vec(&body).map_err(|e| e.to_string())?,
        );
        drop(writer);
        let reply = sent.and_then(|_| {
            rx.recv_timeout(Duration::from_secs(3))
                .map_err(|_| "Guest input endpoint did not acknowledge the operation.".to_string())
        });
        self.state.lock().unwrap().pending.remove(&request);
        let reply = reply?;
        let expected = if input.is_some() {
            "delivered"
        } else {
            "fenced"
        };
        if reply["lease"] == lease
            && input.is_some()
            && matches!(
                reply["status"].as_str(),
                Some("stale_or_busy" | "window_unavailable" | "superseded")
            )
        {
            return Ok(reply);
        }
        if reply["lease"] != lease || reply["status"] != expected {
            return Err(format!("Guest window operation: {}", reply["status"]));
        }
        Ok(reply)
    }
}
fn png(w: usize, h: usize, bgra: &[u8]) -> Result<Vec<u8>> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        crc.update(body);
        out.extend_from_slice(&crc.finalize().to_be_bytes());
    }
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut row = vec![0; w * 3 + 1];
    for src in bgra.chunks_exact(w * 4) {
        for (dst, pixel) in row[1..].chunks_exact_mut(3).zip(src.chunks_exact(4)) {
            dst.copy_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        packed.write_all(&row).map_err(|e| e.to_string())?;
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&(w as u32).to_be_bytes());
    header.extend_from_slice(&(h as u32).to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(
        &mut out,
        b"IDAT",
        &packed.finish().map_err(|e| e.to_string())?,
    );
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}
