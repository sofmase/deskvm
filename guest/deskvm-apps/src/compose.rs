//! Software compositing of one window (toplevel surface tree + popups) into a BGRA8
//! premultiplied image at buffer scale, with damage tracking.

use std::collections::HashMap;

use smithay::{
    backend::renderer::utils::{Buffer, CommitCounter, RendererSurfaceStateUserData},
    desktop::{PopupManager, Window},
    reexports::wayland_server::{
        backend::ObjectId,
        protocol::{wl_shm, wl_surface::WlSurface},
        Resource,
    },
    utils::{Logical, Point},
    wayland::{
        compositor::{with_surface_tree_upward, TraversalAction},
        shm,
    },
};

/// A rectangle in window pixels.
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

/// One surface to draw, in drawing order (bottom first).
pub struct Layer {
    pub surface: WlSurface,
    pub key: ObjectId,
    /// Where it lands, in window pixels.
    pub rect: R,
    pub buffer: Buffer,
    /// Source rectangle in buffer pixels.
    pub src: [f64; 4],
    pub commit: CommitCounter,
    /// Damage since `commit` lookup, in buffer pixels (filled by `collect`).
    pub damage: Vec<[i32; 4]>,
}

/// Collect the surfaces of a window: the toplevel tree, then its popups (each with its tree),
/// placed relative to the window geometry's top-left, scaled to pixels.
pub fn collect(window: &Window, scale: i32, seen: &HashMap<ObjectId, CommitCounter>) -> Vec<Layer> {
    let mut out = Vec::new();
    let Some(top) = window.toplevel() else { return out };
    let top = top.wl_surface().clone();
    let geo = window.geometry();
    let origin = Point::<i32, Logical>::from((-geo.loc.x, -geo.loc.y));
    collect_tree(&top, origin, scale, seen, &mut out);
    // popups_for_surface yields front-to-back; draw back-to-front.
    let popups: Vec<_> = PopupManager::popups_for_surface(&top).collect();
    for (popup, loc) in popups.into_iter().rev() {
        let o = loc - popup.geometry().loc;
        collect_tree(popup.wl_surface(), o, scale, seen, &mut out);
    }
    out
}

fn collect_tree(
    surface: &WlSurface,
    origin: Point<i32, Logical>,
    scale: i32,
    seen: &HashMap<ObjectId, CommitCounter>,
    out: &mut Vec<Layer>,
) {
    with_surface_tree_upward(
        surface,
        origin,
        |_, states, loc| {
            let data = states.data_map.get::<RendererSurfaceStateUserData>();
            match data.and_then(|d| d.lock().unwrap().view()) {
                Some(view) => TraversalAction::DoChildren(*loc + view.offset),
                None => TraversalAction::SkipChildren,
            }
        },
        |surf, states, loc| {
            let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else { return };
            let data = data.lock().unwrap();
            let (Some(view), Some(buffer)) = (data.view(), data.buffer()) else { return };
            let loc = *loc + view.offset;
            let bs = data.buffer_scale().max(1) as f64;
            let rect = R::new(loc.x * scale, loc.y * scale, view.dst.w * scale, view.dst.h * scale);
            if rect.empty() {
                return;
            }
            let key = surf.id();
            let commit = data.current_commit();
            let damage = match seen.get(&key) {
                Some(c) => data.damage_since(Some(*c)).iter().map(|r| [r.loc.x, r.loc.y, r.size.w, r.size.h]).collect(),
                None => Vec::new(),
            };
            out.push(Layer {
                surface: surf.clone(),
                key,
                rect,
                buffer: buffer.clone(),
                src: [view.src.loc.x * bs, view.src.loc.y * bs, view.src.size.w * bs, view.src.size.h * bs],
                commit,
                damage,
            });
        },
        |_, _, _| true,
    );
}

impl Layer {
    /// Map a buffer-pixel rectangle to window pixels (rounded outwards), clipped to the layer.
    pub fn buffer_to_window(&self, b: [i32; 4]) -> R {
        let [sx, sy, sw, sh] = self.src;
        if sw <= 0.0 || sh <= 0.0 {
            return R::default();
        }
        let fx = self.rect.w as f64 / sw;
        let fy = self.rect.h as f64 / sh;
        let x0 = (self.rect.x as f64 + (b[0] as f64 - sx) * fx).floor() as i32;
        let y0 = (self.rect.y as f64 + (b[1] as f64 - sy) * fy).floor() as i32;
        let x1 = (self.rect.x as f64 + ((b[0] + b[2]) as f64 - sx) * fx).ceil() as i32;
        let y1 = (self.rect.y as f64 + ((b[1] + b[3]) as f64 - sy) * fy).ceil() as i32;
        R::new(x0, y0, x1 - x0, y1 - y0).intersect(&self.rect)
    }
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
                    // Merge when it does not waste much (or the rects overlap).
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

/// Draw `layers` into `img` (w x h pixels, BGRA premultiplied) inside `region` only.
pub fn paint(img: &mut [u8], w: i32, _h: i32, region: R, layers: &[Layer]) {
    // Clear the region.
    for y in region.y..region.y + region.h {
        let off = ((y * w + region.x) * 4) as usize;
        img[off..off + (region.w * 4) as usize].fill(0);
    }
    let mut first = true;
    for l in layers {
        let clip = region.intersect(&l.rect);
        if clip.empty() {
            continue;
        }
        let copy = first; // over a cleared area, "over" is a copy
        first = false;
        let _ = shm::with_buffer_contents(&l.buffer, |ptr, len, data| {
            let opaque = match data.format {
                wl_shm::Format::Argb8888 => false,
                wl_shm::Format::Xrgb8888 => true,
                _ => return,
            };
            let pool = unsafe { std::slice::from_raw_parts(ptr, len) };
            let (bw, bh, stride, base) = (data.width, data.height, data.stride as usize, data.offset as usize);
            if bw <= 0 || bh <= 0 || base + stride * (bh as usize - 1) + bw as usize * 4 > len {
                return;
            }
            let [sx, sy, sw, sh] = l.src;
            let one_to_one = (sw - l.rect.w as f64).abs() < 1e-6
                && (sh - l.rect.h as f64).abs() < 1e-6
                && sx.fract() == 0.0
                && sy.fract() == 0.0;
            let fx = sw / l.rect.w as f64;
            let fy = sh / l.rect.h as f64;
            // Precompute source columns for the scaled path.
            let cols: Vec<usize> = if one_to_one {
                Vec::new()
            } else {
                (clip.x..clip.x + clip.w)
                    .map(|x| {
                        let bx = (sx + ((x - l.rect.x) as f64 + 0.5) * fx).floor() as i32;
                        bx.clamp(0, bw - 1) as usize
                    })
                    .collect()
            };
            for y in clip.y..clip.y + clip.h {
                let by = if one_to_one {
                    sy as i32 + (y - l.rect.y)
                } else {
                    (sy + ((y - l.rect.y) as f64 + 0.5) * fy).floor() as i32
                };
                let by = by.clamp(0, bh - 1) as usize;
                let srow = &pool[base + by * stride..base + by * stride + bw as usize * 4];
                let doff = ((y * w + clip.x) * 4) as usize;
                let drow = &mut img[doff..doff + (clip.w * 4) as usize];
                if one_to_one {
                    let bx0 = sx as i32 + (clip.x - l.rect.x);
                    if bx0 < 0 || bx0 + clip.w > bw {
                        continue;
                    }
                    let s = &srow[(bx0 * 4) as usize..((bx0 + clip.w) * 4) as usize];
                    row_op(drow, s, opaque, copy);
                } else {
                    for (i, bx) in cols.iter().enumerate() {
                        let s = &srow[bx * 4..bx * 4 + 4];
                        row_op(&mut drow[i * 4..i * 4 + 4], s, opaque, copy);
                    }
                }
            }
        });
    }
}

#[inline]
fn row_op(d: &mut [u8], s: &[u8], opaque: bool, copy: bool) {
    if copy || opaque {
        d.copy_from_slice(s);
        if opaque {
            for px in d.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        return;
    }
    for (dp, sp) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
        let a = sp[3] as u32;
        if a == 255 {
            dp.copy_from_slice(sp);
        } else if a != 0 {
            let ia = 255 - a;
            for c in 0..4 {
                dp[c] = (sp[c] as u32 + (dp[c] as u32 * ia + 127) / 255).min(255) as u8;
            }
        } else if sp[0] | sp[1] | sp[2] != 0 {
            // premultiplied additive light (a == 0, color != 0)
            for c in 0..3 {
                dp[c] = (sp[c] as u32 + dp[c] as u32).min(255) as u8;
            }
        }
    }
}

/// Append the pixels of `r` from `img` (row-tight) to `out`.
pub fn extract(img: &[u8], w: i32, r: R, out: &mut Vec<u8>) {
    for y in r.y..r.y + r.h {
        let off = ((y * w + r.x) * 4) as usize;
        out.extend_from_slice(&img[off..off + (r.w * 4) as usize]);
    }
}

/// The smallest rectangle inside `r` whose pixels in `img` differ from `old` (the packed
/// previous contents of `r`), or None when nothing changed. Apps often damage whole tiles
/// (Firefox: 512-pixel tiles) for a blinking caret; this keeps Frames small.
pub fn shrink(old: &[u8], img: &[u8], w: i32, r: R) -> Option<R> {
    let rw = (r.w * 4) as usize;
    let row = |y: i32| {
        let off = ((y * w + r.x) * 4) as usize;
        (&img[off..off + rw], &old[(y - r.y) as usize * rw..(y - r.y + 1) as usize * rw])
    };
    let mut y0 = None;
    let mut y1 = r.y;
    let (mut x0, mut x1) = (usize::MAX, 0usize);
    for y in r.y..r.y + r.h {
        let (a, b) = row(y);
        if a == b {
            continue;
        }
        y0.get_or_insert(y);
        y1 = y + 1;
        let first = a.chunks_exact(4).zip(b.chunks_exact(4)).position(|(p, q)| p != q).unwrap();
        let last = a.chunks_exact(4).zip(b.chunks_exact(4)).rposition(|(p, q)| p != q).unwrap();
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
    }
    let y0 = y0?;
    Some(R::new(r.x + x0 as i32, y0, (x1 - x0) as i32, y1 - y0))
}

/// Packed copy of the pixels of `r`.
pub fn copy_rect(img: &[u8], w: i32, r: R) -> Vec<u8> {
    let mut v = Vec::with_capacity((r.area() * 4) as usize);
    extract(img, w, r, &mut v);
    v
}
