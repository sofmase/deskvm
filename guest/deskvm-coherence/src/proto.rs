//! Wire protocol v3 (docs/SEAMLESS-APPS.md): `u32 len`, `u16 type`, `u16 reserved`, payload.
//! Little-endian; `str` = `u32 byte length` + UTF-8.

use std::io::{self, Read};

/// 3: the host shows GPU buffers (GpuFrame, GpuDone). 4: file drag (DropFiles, DragProbe,
/// DragOutEnd; DropResult, DragOut) and a capability word in Hello.
pub const VERSION: u32 = 4;

/// Hello capabilities (version 4).
pub const CAN_DROP: u32 = 1;
pub const CAN_DRAG_OUT: u32 = 2;

// Guest -> host
pub const T_HELLO: u16 = 1;
pub const T_WINDOW_NEW: u16 = 2;
pub const T_WINDOW_TITLE: u16 = 3;
pub const T_FRAME: u16 = 4;
pub const T_WINDOW_CLOSE: u16 = 5;
pub const T_SIZE_HINTS: u16 = 6;
pub const T_WINDOW_MOVE: u16 = 8;
pub const T_CLIPBOARD: u16 = 9;
pub const T_CURSOR_IMAGE: u16 = 10;
pub const T_WINDOW_SIZE: u16 = 11;
pub const T_WINDOW_MINIMIZE: u16 = 12;
pub const T_WORKSPACE_REPLY: u16 = 13;
pub const T_GPU_FRAME: u16 = 14;
pub const T_WINDOW_DECOR: u16 = 15;
pub const T_WINDOW_DRAG: u16 = 16;
pub const T_WINDOW_ZOOM: u16 = 17;

/// WindowNew and WindowDecor flags: the app draws its own title bar (client-side decoration),
/// so the host hides its own.
pub const FLAG_OWN_TITLEBAR: u32 = 1;

pub const T_DROP_RESULT: u16 = 18;
pub const T_DRAG_OUT: u16 = 19;

/// DropResult status: an app took the files; nobody did (the files' folder was opened); failed.
pub const DROP_TAKEN: u32 = 0;
pub const DROP_FOLDER: u32 = 1;
pub const DROP_FAILED: u32 = 2;

/// WindowNew kinds.
pub const KIND_NORMAL: u32 = 0;
pub const KIND_DIALOG: u32 = 1;
pub const KIND_POPUP: u32 = 2;

/// A message from the host.
#[derive(Debug, Clone)]
pub enum HostMsg {
    Workspace(super::workspace::Request),
    Hello { version: u32, scale: u32 },
    Configure { id: u32, w: i32, h: i32 },
    CloseRequest { id: u32 },
    Focus { id: u32, focused: bool },
    Key { id: u32, code: u32, pressed: bool },
    PointerMove { id: u32, x: f64, y: f64 },
    Button { id: u32, button: u32, pressed: bool },
    /// `phase` and `momentum` are the Mac event's NSEventPhase bits and `precise` says the
    /// deltas are points from a trackpad (or Magic Mouse), not wheel lines; hosts before
    /// these fields send none (all zero).
    Scroll { id: u32, dx: f64, dy: f64, phase: u32, momentum: u32, precise: bool },
    Launch { command: String },
    PointerLeave { id: u32 },
    /// The host has shown the window's last GpuFrame.
    GpuDone { id: u32, serial: u32 },
    SetMode { apps: bool },
    Clipboard { text: String },
    /// Files the host copied into the guest (`uris`: a text/uri-list) were dropped at a point:
    /// `id` != 0: window-local logical coordinates; `id` == 0: fractions of the screen.
    DropFiles { serial: u32, id: u32, x: f64, y: f64, uris: String },
    /// The host's pointer left window `id` (0: the desktop) with the button held: take a guest
    /// drag that is in progress, if any (same coordinates as DropFiles).
    DragProbe { serial: u32, id: u32, x: f64, y: f64 },
    /// The host's drag for DragOut `serial` ended: refuse the guest drag so it is cancelled.
    DragOutEnd { serial: u32 },
    Unknown { ty: u16 },
}

/// Largest message we accept from the host (clipboard text included).
const MAX_IN: u32 = 64 << 20;

pub fn read_msg(r: &mut impl Read) -> io::Result<HostMsg> {
    let mut hdr = [0u8; 4];
    r.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr);
    if !(4..=MAX_IN).contains(&len) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("bad message length {len}")));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    let ty = u16::from_le_bytes([buf[0], buf[1]]);
    let mut p = Cursor { b: &buf[4..], at: 0 };
    let bad = || io::Error::new(io::ErrorKind::InvalidData, format!("short payload for type {ty}"));
    let m = match ty {
        100 => HostMsg::Hello { version: p.u32().ok_or_else(bad)?, scale: p.u32().ok_or_else(bad)? },
        101 => HostMsg::Configure {
            id: p.u32().ok_or_else(bad)?,
            w: p.i32().ok_or_else(bad)?,
            h: p.i32().ok_or_else(bad)?,
        },
        102 => HostMsg::CloseRequest { id: p.u32().ok_or_else(bad)? },
        103 => HostMsg::Focus { id: p.u32().ok_or_else(bad)?, focused: p.u32().ok_or_else(bad)? != 0 },
        104 => HostMsg::Key {
            id: p.u32().ok_or_else(bad)?,
            code: p.u32().ok_or_else(bad)?,
            pressed: p.u32().ok_or_else(bad)? != 0,
        },
        105 => HostMsg::PointerMove {
            id: p.u32().ok_or_else(bad)?,
            x: p.f64().ok_or_else(bad)?,
            y: p.f64().ok_or_else(bad)?,
        },
        106 => HostMsg::Button {
            id: p.u32().ok_or_else(bad)?,
            button: p.u32().ok_or_else(bad)?,
            pressed: p.u32().ok_or_else(bad)? != 0,
        },
        107 => HostMsg::Scroll {
            id: p.u32().ok_or_else(bad)?,
            dx: p.f64().ok_or_else(bad)?,
            dy: p.f64().ok_or_else(bad)?,
            phase: p.u32().unwrap_or(0),
            momentum: p.u32().unwrap_or(0),
            precise: p.u32().unwrap_or(0) & 1 != 0,
        },
        108 => HostMsg::Launch { command: p.str().ok_or_else(bad)? },
        109 => HostMsg::PointerLeave { id: p.u32().ok_or_else(bad)? },
        110 => HostMsg::SetMode { apps: p.u32().ok_or_else(bad)? != 0 },
        111 => HostMsg::Clipboard { text: p.str().ok_or_else(bad)? },
        113 => HostMsg::GpuDone { id: p.u32().ok_or_else(bad)?, serial: p.u32().ok_or_else(bad)? },
        114 => HostMsg::DropFiles {
            serial: p.u32().ok_or_else(bad)?,
            id: p.u32().ok_or_else(bad)?,
            x: p.f64().ok_or_else(bad)?,
            y: p.f64().ok_or_else(bad)?,
            uris: p.str().ok_or_else(bad)?,
        },
        115 => HostMsg::DragProbe {
            serial: p.u32().ok_or_else(bad)?,
            id: p.u32().ok_or_else(bad)?,
            x: p.f64().ok_or_else(bad)?,
            y: p.f64().ok_or_else(bad)?,
        },
        116 => HostMsg::DragOutEnd { serial: p.u32().ok_or_else(bad)? },
        112 if p.b.len() <= 4096 => HostMsg::Workspace(serde_json::from_slice(p.b).map_err(|_| bad())?),
        _ => HostMsg::Unknown { ty },
    };
    Ok(m)
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let s = self.b.get(self.at..self.at + N)?;
        self.at += N;
        s.try_into().ok()
    }
    fn u32(&mut self) -> Option<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> Option<i32> {
        self.take::<4>().map(i32::from_le_bytes)
    }
    fn f64(&mut self) -> Option<f64> {
        self.take::<8>().map(f64::from_le_bytes)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let s = self.b.get(self.at..self.at + n)?;
        self.at += n;
        Some(String::from_utf8_lossy(s).into_owned())
    }
}

/// Builds one outgoing message; `finish` fills in the length.
pub struct Msg(pub Vec<u8>);

impl Msg {
    pub fn new(ty: u16) -> Self {
        Self::with_capacity(ty, 64)
    }
    pub fn with_capacity(ty: u16, cap: usize) -> Self {
        let mut v = Vec::with_capacity(cap + 8);
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(&ty.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        Msg(v)
    }
    pub fn u32(mut self, x: u32) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    pub fn i32(mut self, x: i32) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    pub fn str(mut self, s: &str) -> Self {
        self.0.extend_from_slice(&(s.len() as u32).to_le_bytes());
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    pub fn finish(mut self) -> Vec<u8> {
        let len = (self.0.len() - 4) as u32;
        self.0[0..4].copy_from_slice(&len.to_le_bytes());
        self.0
    }
}

/// `caps`: CAN_DROP | CAN_DRAG_OUT when the compositor offers what file drag needs.
pub fn hello(caps: u32) -> Vec<u8> {
    Msg::new(T_HELLO).u32(VERSION).u32(caps).finish()
}
pub fn drop_result(serial: u32, status: u32) -> Vec<u8> {
    Msg::new(T_DROP_RESULT).u32(serial).u32(status).finish()
}
/// A guest drag carrying files left its window: `uris` is its text/uri-list.
pub fn drag_out(serial: u32, uris: &str) -> Vec<u8> {
    Msg::with_capacity(T_DRAG_OUT, uris.len() + 8).u32(serial).str(uris).finish()
}
#[allow(clippy::too_many_arguments)]
pub fn window_new(id: u32, w: i32, h: i32, title: &str, app_id: &str, parent: u32, x: i32, y: i32, kind: u32, flags: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_NEW)
        .u32(id)
        .i32(w)
        .i32(h)
        .str(title)
        .str(app_id)
        .u32(parent)
        .i32(x)
        .i32(y)
        .u32(kind)
        .u32(flags)
        .finish()
}
/// The window's flags changed after WindowNew (an app switched its own title bar on or off).
pub fn window_decor(id: u32, flags: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_DECOR).u32(id).u32(flags).finish()
}
/// The app started moving its window (dragging its own title bar): the host drags the Mac window.
pub fn window_drag(id: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_DRAG).u32(id).finish()
}
/// The app maximized a window that has its own title bar: the host zooms the Mac window.
pub fn window_zoom(id: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_ZOOM).u32(id).finish()
}
pub fn window_move(id: u32, x: i32, y: i32) -> Vec<u8> {
    Msg::new(T_WINDOW_MOVE).u32(id).i32(x).i32(y).finish()
}
/// The window's content size changed on its own (or did not follow a Configure): `cfgs` is how
/// many Configures for it the guest had seen, so the host can drop a report it has overtaken.
pub fn window_size(id: u32, w: i32, h: i32, cfgs: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_SIZE).u32(id).i32(w).i32(h).u32(cfgs).finish()
}
/// The app minimized its window (e.g. its own title-bar button): the host minimizes its window.
pub fn window_minimize(id: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_MINIMIZE).u32(id).finish()
}
pub fn window_title(id: u32, title: &str) -> Vec<u8> {
    Msg::new(T_WINDOW_TITLE).u32(id).str(title).finish()
}
pub fn window_close(id: u32) -> Vec<u8> {
    Msg::new(T_WINDOW_CLOSE).u32(id).finish()
}
pub fn size_hints(id: u32, h: [i32; 4]) -> Vec<u8> {
    Msg::new(T_SIZE_HINTS).u32(id).i32(h[0]).i32(h[1]).i32(h[2]).i32(h[3]).finish()
}
/// The pointer's image over a window: pixels BGRA8 premultiplied, rows tight; w = 0: none.
pub fn cursor_image(w: u32, h: u32, hot_x: i32, hot_y: i32, bgra: &[u8]) -> Vec<u8> {
    let mut m = Msg::with_capacity(T_CURSOR_IMAGE, 16 + bgra.len()).u32(w).u32(h).i32(hot_x).i32(hot_y);
    m.0.extend_from_slice(bgra);
    m.finish()
}
/// The window's picture is the host's GPU resource `res` (`size` pixels; the window's content
/// at `crop`); flags bit 0: opaque (ignore alpha). The host's GpuDone echoes `serial`.
pub fn gpu_frame(id: u32, res: u32, size: (i32, i32), crop: [i32; 4], opaque: bool, serial: u32) -> Vec<u8> {
    let mut m = Msg::with_capacity(T_GPU_FRAME, 40).u32(id).u32(res).i32(size.0).i32(size.1);
    for v in crop {
        m = m.i32(v);
    }
    m.u32(opaque as u32).u32(serial).finish()
}
pub fn clipboard(text: &str) -> Vec<u8> {
    Msg::with_capacity(T_CLIPBOARD, text.len() + 4).str(text).finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(ty: u16, body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 4) as u32).to_le_bytes().to_vec();
        v.extend_from_slice(&ty.to_le_bytes());
        v.extend_from_slice(&[0, 0]);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn file_drag_messages_decode() {
        let mut b = Vec::new();
        b.extend_from_slice(&7u32.to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&12.5f64.to_le_bytes());
        b.extend_from_slice(&40.0f64.to_le_bytes());
        let uris = "file:///home/u/Downloads/DeskVM/x/a%20b.txt\r\n";
        b.extend_from_slice(&(uris.len() as u32).to_le_bytes());
        b.extend_from_slice(uris.as_bytes());
        match read_msg(&mut &host(114, &b)[..]).unwrap() {
            HostMsg::DropFiles { serial: 7, id: 3, x, y, uris: u } => assert_eq!((x, y, u.as_str()), (12.5, 40.0, uris)),
            m => panic!("{m:?}"),
        }
        match read_msg(&mut &host(115, &b[..24])[..]).unwrap() {
            HostMsg::DragProbe { serial: 7, id: 3, x, y } => assert_eq!((x, y), (12.5, 40.0)),
            m => panic!("{m:?}"),
        }
        assert!(matches!(read_msg(&mut &host(116, &9u32.to_le_bytes())[..]).unwrap(), HostMsg::DragOutEnd { serial: 9 }));
        // A short payload is an error, not a guess.
        assert!(read_msg(&mut &host(114, &b[..20])[..]).is_err());
    }

    #[test]
    fn hello_and_replies_encode() {
        let h = hello(CAN_DROP | CAN_DRAG_OUT);
        assert_eq!(&h[..4], &12u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([h[4], h[5]]), T_HELLO);
        assert_eq!(&h[8..], &[4, 0, 0, 0, 3, 0, 0, 0]);
        let d = drag_out(5, "file:///a\r\n");
        assert_eq!(u16::from_le_bytes([d[4], d[5]]), T_DRAG_OUT);
        assert_eq!(&d[8..12], &5u32.to_le_bytes());
        assert_eq!(&d[16..], b"file:///a\r\n");
        assert_eq!(&drop_result(2, DROP_FOLDER)[8..], &[2, 0, 0, 0, 1, 0, 0, 0]);
    }
}
