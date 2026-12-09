//! Per-window pixel store and Frame encoding with damage diffing.
//!
//! The capture side (PipeWire thread) writes the newest window image into `cur`. The main loop
//! encodes a Frame when the previous one for that window has been written to the host: it
//! compares `cur` with `sent` (what the host has) and sends only the boxes that changed. Apps
//! often repaint whole tiles for a blinking caret (Firefox: 512-px tiles); the diff keeps that
//! to a few hundred bytes. KWin also re-renders the whole window for small changes, so the diff
//! is what keeps traffic low here.

use crate::proto;

/// A rectangle in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl R {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        R { x, y, w, h }
    }
    pub fn empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn intersect(&self, o: &R) -> R {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        R::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
    pub fn union(&self, o: &R) -> R {
        if self.empty() {
            return *o;
        }
        if o.empty() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        R::new(x0, y0, x1 - x0, y1 - y0)
    }
    fn touches(&self, o: &R) -> bool {
        self.x <= o.x + o.w && o.x <= self.x + self.w && self.y <= o.y + o.h && o.y <= self.y + self.h
    }
    pub fn area(&self) -> i64 {
        self.w as i64 * self.h as i64
    }
}

/// Where the window's content sits in the captured buffer (KWin may capture the frame with
/// its decoration, or the buffer with shadows). Logical points; `scale` = pixels per point.
#[derive(Clone, Copy, Debug, Default)]
pub struct Geo {
    pub client: [i32; 4],
    pub frame: [i32; 4],
    pub buffer: [i32; 4],
    /// Unions of the client, frame and buffer rects of the popups on this window (menus are
    /// drawn into their window's stream, which then grows to hold them); w = 0: none.
    pub kids: [[i32; 4]; 3],
}

fn union(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    if b[2] <= 0 || b[3] <= 0 {
        return a;
    }
    if a[2] <= 0 || a[3] <= 0 {
        return b;
    }
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

impl Geo {
    /// Add a popup's rects to `kids`.
    pub fn add_kid(&mut self, client: [i32; 4], frame: [i32; 4], buffer: [i32; 4]) {
        for (k, r) in self.kids.iter_mut().zip([client, frame, buffer]) {
            *k = union(*k, r);
        }
    }
}

#[derive(Default)]
pub struct Store {
    /// Size of `cur` in pixels (the window content).
    pub w: i32,
    pub h: i32,
    pub cur: Vec<u8>,
    /// What the host has (same size as `cur` unless `full`).
    sent: Vec<u8>,
    /// The next Frame must cover the whole buffer.
    pub full: bool,
    /// `cur` changed since the last encode.
    pub fresh: bool,
    pub geo: Geo,
    /// Pixels per point, from HostHello (KDE runs at the same scale).
    pub scale: i32,
    /// Pictures come from window screenshots (shot.rs); the stream only signals changes.
    pub hires: bool,
    pub frames_in: u64,
    /// Rectangles of the last encoded Frame (for logs).
    pub last_rects: Vec<R>,
}

const MAX_RECTS: usize = 16;
/// Unchanged rows that still join two changed bands into one rectangle.
const ROW_GAP: i32 = 16;

impl Store {
    pub fn new(scale: i32) -> Self {
        Store { full: true, scale, ..Default::default() }
    }

    /// The part of a `bw` x `bh` captured buffer that is the window's content, in buffer pixels.
    pub fn crop(&self, bw: i32, bh: i32) -> R {
        let all = R::new(0, 0, bw, bh);
        let c = self.geo.client;
        if c[2] <= 0 || c[3] <= 0 {
            return all;
        }
        let mut scales = vec![self.scale.max(1)];
        for s in 1..=3 {
            if !scales.contains(&s) {
                scales.push(s);
            }
        }
        for s in &scales {
            for o in [self.geo.client, self.geo.frame, self.geo.buffer] {
                if o[2] > 0 && o[2] * s == bw && o[3] * s == bh {
                    return R::new((c[0] - o[0]) * s, (c[1] - o[1]) * s, c[2] * s, c[3] * s).intersect(&all);
                }
            }
        }
        // The stream holds the window and its open menus: find the window inside it.
        for s in &scales {
            for o in [self.geo.client, self.geo.frame, self.geo.buffer] {
                for k in self.geo.kids {
                    let u = union(o, k);
                    if k[2] > 0 && u[2] * s == bw && u[3] * s == bh {
                        return R::new((c[0] - u[0]) * s, (c[1] - u[1]) * s, c[2] * s, c[3] * s).intersect(&all);
                    }
                }
            }
        }
        all
    }

    /// Copy the newest captured image (rows of `stride` bytes) into `cur`, cropped to `crop`.
    /// `bgra`: source byte order is B,G,R,A (else R,G,B,A); `opaque`: the alpha byte is padding.
    pub fn put(&mut self, src: &[u8], stride: usize, crop: R, bgra: bool, opaque: bool) {
        let (w, h) = (crop.w, crop.h);
        if w <= 0 || h <= 0 {
            return;
        }
        if w != self.w || h != self.h {
            self.w = w;
            self.h = h;
            self.cur = vec![0; (w * h * 4) as usize];
            self.sent = Vec::new();
            self.full = true;
        }
        let rw = (w * 4) as usize;
        for y in 0..h as usize {
            let so = (crop.y as usize + y) * stride + crop.x as usize * 4;
            let Some(s) = src.get(so..so + rw) else { break };
            let d = &mut self.cur[y * rw..(y + 1) * rw];
            if bgra && !opaque {
                d.copy_from_slice(s);
            } else {
                for (dp, sp) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                    if bgra {
                        dp[0] = sp[0];
                        dp[1] = sp[1];
                        dp[2] = sp[2];
                    } else {
                        dp[0] = sp[2];
                        dp[1] = sp[1];
                        dp[2] = sp[0];
                    }
                    dp[3] = if opaque { 255 } else { sp[3] };
                }
            }
        }
        self.fresh = true;
        self.frames_in += 1;
    }

    /// The Frame message for what changed since the last one, or None when nothing did.
    pub fn encode(&mut self, id: u32) -> Option<Vec<u8>> {
        if !self.fresh || self.cur.is_empty() {
            return None;
        }
        self.fresh = false;
        let (w, h) = (self.w, self.h);
        let rects = if self.full || self.sent.len() != self.cur.len() {
            self.full = false;
            self.sent = self.cur.clone();
            vec![R::new(0, 0, w, h)]
        } else {
            let rects = simplify(diff(&self.cur, &self.sent, w, h), MAX_RECTS);
            for r in &rects {
                for y in r.y..r.y + r.h {
                    let o = ((y * w + r.x) * 4) as usize;
                    let n = (r.w * 4) as usize;
                    self.sent[o..o + n].copy_from_slice(&self.cur[o..o + n]);
                }
            }
            rects
        };
        if rects.is_empty() {
            return None;
        }
        self.last_rects = rects.clone();
        let total: i64 = rects.iter().map(|r| r.area()).sum();
        let mut msg = proto::Msg::with_capacity(proto::T_FRAME, 16 + rects.len() * 16 + (total * 4) as usize)
            .u32(id)
            .u32(w as u32)
            .u32(h as u32)
            .u32(rects.len() as u32);
        for r in &rects {
            msg = msg.u32(r.x as u32).u32(r.y as u32).u32(r.w as u32).u32(r.h as u32);
            for y in r.y..r.y + r.h {
                let o = ((y * w + r.x) * 4) as usize;
                msg.0.extend_from_slice(&self.cur[o..o + (r.w * 4) as usize]);
            }
        }
        Some(msg.finish())
    }
}

/// Boxes around the changed pixels: bands of changed rows (joined across small gaps), each
/// narrowed to its changed columns.
pub fn diff(cur: &[u8], old: &[u8], w: i32, h: i32) -> Vec<R> {
    let rw = (w * 4) as usize;
    let row = |y: i32| (&cur[y as usize * rw..(y as usize + 1) * rw], &old[y as usize * rw..(y as usize + 1) * rw]);
    let mut out = Vec::new();
    let mut y = 0;
    while y < h {
        let (a, b) = row(y);
        if a == b {
            y += 1;
            continue;
        }
        let y0 = y;
        let mut last = y;
        let (mut x0, mut x1) = (usize::MAX, 0usize);
        while y < h && y - last <= ROW_GAP {
            let (a, b) = row(y);
            if a != b {
                last = y;
                x0 = x0.min(first_diff(a, b) / 4);
                x1 = x1.max(last_diff(a, b) / 4 + 1);
            }
            y += 1;
        }
        out.push(R::new(x0 as i32, y0, (x1 - x0) as i32, last + 1 - y0));
        y = last + 1;
    }
    out
}

/// Index of the first differing byte (the slices differ). Compares 64-byte blocks first
/// (memcmp), then bytes.
fn first_diff(a: &[u8], b: &[u8]) -> usize {
    let mut i = 0;
    while i + 64 <= a.len() && a[i..i + 64] == b[i..i + 64] {
        i += 64;
    }
    i + a[i..].iter().zip(&b[i..]).position(|(p, q)| p != q).unwrap_or(0)
}

/// Index of the last differing byte (the slices differ).
fn last_diff(a: &[u8], b: &[u8]) -> usize {
    let mut j = a.len();
    while j >= 64 && a[j - 64..j] == b[j - 64..j] {
        j -= 64;
    }
    a[..j].iter().zip(&b[..j]).rposition(|(p, q)| p != q).unwrap_or(0)
}

/// Merge a damage list into a few rectangles: union touching ones; past `max`, one bounding box.
pub fn simplify(mut rects: Vec<R>, max: usize) -> Vec<R> {
    rects.retain(|r| !r.empty());
    loop {
        let mut merged = false;
        'outer: for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                if rects[i].touches(&rects[j]) {
                    let u = rects[i].union(&rects[j]);
                    let waste = u.area() - rects[i].area() - rects[j].area();
                    if waste <= u.area() / 4 || rects[i].intersect(&rects[j]).area() > 0 {
                        rects[i] = u;
                        rects.swap_remove(j);
                        merged = true;
                        break 'outer;
                    }
                }
            }
        }
        if !merged {
            break;
        }
    }
    if rects.len() > max {
        let mut b = R::default();
        for r in &rects {
            b = b.union(r);
        }
        return vec![b];
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_finds_two_boxes() {
        let (w, h) = (100, 100);
        let old = vec![0u8; (w * h * 4) as usize];
        let mut cur = old.clone();
        for (x, y) in [(5, 5), (7, 6), (50, 80)] {
            cur[((y * w + x) * 4) as usize] = 1;
        }
        let r = simplify(diff(&cur, &old, w, h), 16);
        assert_eq!(r, vec![R::new(5, 5, 3, 2), R::new(50, 80, 1, 1)]);
    }

    #[test]
    fn encode_full_then_delta() {
        let mut s = Store::new(1);
        let img = vec![9u8; 4 * 4 * 4];
        s.put(&img, 16, R::new(0, 0, 4, 4), true, false);
        let m = s.encode(1).unwrap();
        assert_eq!(m.len(), 8 + 16 + 16 + 64);
        assert!(s.encode(1).is_none());
        let mut img2 = img.clone();
        img2[4 * 5] = 0;
        s.put(&img2, 16, R::new(0, 0, 4, 4), true, false);
        let m = s.encode(1).unwrap();
        assert_eq!(m.len(), 8 + 16 + 16 + 4);
    }
}
