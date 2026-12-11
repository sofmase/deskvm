"""Destructible terrain held as a numpy mask plus a colour array."""
import math

import numpy as np
import pygame

from .config import W, H, HUD_H, STYLES

KEY = (255, 0, 255)
KEY_ARR = np.array(KEY, np.uint8)


def value_noise(w, step, rng):
    n = int(w // step) + 3
    knots = rng.random(n) * 2 - 1
    x = np.arange(w) / step
    i = x.astype(int)
    f = x - i
    f = (1 - np.cos(f * math.pi)) / 2
    return knots[i] * (1 - f) + knots[i + 1] * f


def gen_heights(style, w, h, rng):
    x = np.arange(w, dtype=float)
    vn = lambda s: value_noise(w, s, rng)
    if style == "Meadow":
        y = h * 0.64 + 80 * vn(320) + 36 * vn(120) + 7 * vn(34)
    elif style == "Rust Canyon":
        y = h * 0.50 + 46 * vn(300) + 6 * vn(30)
        for _ in range(int(rng.integers(2, 4))):
            c = rng.uniform(160, w - 160)
            width = rng.uniform(55, 110)
            depth = rng.uniform(150, 240)
            d = np.abs(x - c) / width
            y += depth * np.clip(1 - d, 0, 1) ** 0.55
        # terraced ledges
        y = 0.55 * y + 0.45 * (np.round(y / 22) * 22)
    elif style == "Spires":
        y = np.full(w, h * 0.86) + 18 * vn(200) + 4 * vn(25)
        for _ in range(int(rng.integers(4, 7))):
            c = rng.uniform(80, w - 80)
            width = rng.uniform(28, 64)
            hgt = rng.uniform(170, 360)
            y -= hgt * np.exp(-((x - c) / width) ** 2)
    elif style == "Mesa":
        levels = [0.42, 0.52, 0.62, 0.72, 0.80]
        y = np.zeros(w)
        pos = 0
        prev = h * rng.choice(levels)
        while pos < w:
            seg = int(rng.integers(150, 270))
            lvl = h * rng.choice(levels)
            ramp = int(rng.integers(18, 40))
            t = np.clip((np.arange(seg) / ramp), 0, 1)
            t = t * t * (3 - 2 * t)
            y[pos:pos + seg] = (prev + (lvl - prev) * t)[: max(0, min(seg, w - pos))]
            prev = lvl
            pos += seg
        y += 4 * vn(40)
    elif style == "Glass Basin":
        u = x / max(1, w - 1)
        rim = np.clip((np.abs(u - 0.5) - 0.17) / 0.32, 0, 1)
        rim = rim * rim * (3 - 2 * rim)
        y = h * (0.83 - 0.39 * rim) - 46 * np.exp(-((u - 0.50) / 0.11) ** 2)
        y += 20 * vn(w * 0.28) + 4 * vn(w * 0.025)
    elif style == "Twin Summits":
        u = x / max(1, w - 1)
        y = h * 0.82 + 22 * vn(w * 0.24)
        for c in (0.31, 0.69):
            center = c + rng.uniform(-0.04, 0.04)
            width = rng.uniform(0.09, 0.14)
            y -= h * rng.uniform(0.34, 0.43) * np.clip(1 - np.abs(u - center) / width, 0, 1) ** 0.75
        y += 9 * vn(w * 0.043)
    elif style == "Tidal Steps":
        u = x / max(1, w - 1)
        if rng.random() < 0.5:
            u = 1 - u
        y = np.full(w, h * 0.58)
        for center, step in ((0.15, 0.14), (0.34, 0.08), (0.56, -0.19), (0.75, -0.13), (0.88, 0.09)):
            t = np.clip((u - center) / 0.055 + 0.5, 0, 1)
            y += h * step * t * t * (3 - 2 * t)
        y += 7 * vn(w * 0.11)
    else:  # Frost Dunes
        period = rng.uniform(170, 250)
        ph = x / period * 2 * math.pi + rng.uniform(0, 6)
        y = h * 0.66 + 52 * np.sin(ph + 0.6 * np.sin(ph)) + 34 * vn(300) + 4 * vn(28)
    return np.clip(y, HUD_H + 150, h - 40).astype(int)


class Terrain:
    def __init__(self, style, rng, w=W, h=H, light=1.0):
        self.w, self.h = w, h
        self.style = style
        self.pal = STYLES[style]
        self.rng = rng
        heights = gen_heights(style, w, h, rng)
        ys = np.arange(h)
        self.solid = ys[None, :] >= heights[:, None]
        pal = self.pal
        wob = (np.sin(np.arange(w) * 0.011 + rng.uniform(0, 6)) * 12
               + np.sin(np.arange(w) * 0.047 + rng.uniform(0, 6)) * 4)
        band = ((ys[None, :] + wob[:, None]) // pal["band"]).astype(int) % len(pal["strata"])
        strata = np.array(pal["strata"], np.int16)
        col = strata[band]
        col += rng.integers(-7, 8, (w, h, 1), dtype=np.int16)
        self.light = light
        if light != 1.0:
            col = (col * light).astype(np.int16)
        self.base = np.clip(col, 0, 255).astype(np.uint8)
        depth = ys[None, :] - heights[:, None]
        c1 = (np.array(pal["crust"], float) * light).astype(np.int16)
        c2 = (np.array(pal["crust2"], float) * light).astype(np.int16)
        col[(depth >= 0) & (depth < 3)] = c1
        col[(depth >= 3) & (depth < 8)] = c2
        self.color = np.clip(col, 0, 255).astype(np.uint8)
        self.surf = pygame.Surface((w, h), 0, 32)
        self.surf.set_colorkey(KEY)
        self.falling = set()
        self.fall_speed = 1.0
        self.dirty = None
        self.rebuild(0, w)

    # ------------------------------------------------------------ queries
    def is_solid(self, x, y):
        xi, yi = int(x), int(y)
        if xi < 0 or xi >= self.w or yi >= self.h:
            return False
        if yi < 0:
            return False
        return bool(self.solid[xi, yi])

    def surface_y(self, x, y_from=0):
        xi = min(max(int(x), 0), self.w - 1)
        y0 = max(0, int(y_from))
        if y0 >= self.h:
            return self.h
        c = self.solid[xi, y0:]
        i = int(c.argmax())
        return y0 + i if c[i] else self.h

    # ------------------------------------------------------------ editing
    def _mark(self, x0, x1):
        if x1 <= x0:
            return
        if self.dirty is None:
            self.dirty = [x0, x1]
        else:
            self.dirty[0] = min(self.dirty[0], x0)
            self.dirty[1] = max(self.dirty[1], x1)
        self.falling.update(range(x0, x1))

    def _box(self, cx, cy, r):
        x0 = max(0, int(cx - r - 5))
        x1 = min(self.w, int(cx + r + 6))
        y0 = max(0, int(cy - r - 5))
        y1 = min(self.h, int(cy + r + 6))
        return x0, x1, y0, y1

    def carve(self, cx, cy, r, scorch=True):
        x0, x1, y0, y1 = self._box(cx, cy, r)
        if x0 >= x1 or y0 >= y1:
            return 0
        xs = (np.arange(x0, x1) - cx)[:, None]
        ys = (np.arange(y0, y1) - cy)[None, :]
        d2 = xs * xs + ys * ys
        sub = self.solid[x0:x1, y0:y1]
        inside = d2 <= r * r
        removed = int(np.count_nonzero(sub & inside))
        sub[inside] = False
        if scorch:
            ring = (d2 <= (r + 4) ** 2) & sub
            csub = self.color[x0:x1, y0:y1]
            csub[ring] = (csub[ring] * 0.6).astype(np.uint8)
        self._mark(x0, x1)
        return removed

    def carve_line(self, ax, ay, bx, by, r):
        dist = math.hypot(bx - ax, by - ay)
        n = max(1, int(dist / max(1.0, r * 0.7)))
        for i in range(n + 1):
            t = i / n
            self.carve(ax + (bx - ax) * t, ay + (by - ay) * t, r, scorch=False)

    def add_dirt(self, cx, cy, r):
        x0, x1, y0, y1 = self._box(cx, cy, r)
        if x0 >= x1 or y0 >= y1:
            return
        xs = (np.arange(x0, x1) - cx)[:, None]
        ys = (np.arange(y0, y1) - cy)[None, :]
        inside = (xs * xs + ys * ys) <= r * r
        sub = self.solid[x0:x1, y0:y1]
        new = inside & ~sub
        sub[new] = True
        csub = self.color[x0:x1, y0:y1]
        base = (np.array(self.pal["loose"], float) * self.light).astype(np.int16)
        n = int(np.count_nonzero(new))
        if n:
            noise = self.rng.integers(-10, 11, (n, 1), dtype=np.int16)
            csub[new] = np.clip(base + noise, 0, 255).astype(np.uint8)
        self._mark(x0, x1)

    def flatten(self, x, half=15):
        xi = min(max(int(x), 0), self.w - 1)
        ty = self.surface_y(xi)
        ty = min(ty, self.h - 20)
        c1 = (np.array(self.pal["crust"], float) * self.light).astype(np.uint8)
        c2 = (np.array(self.pal["crust2"], float) * self.light).astype(np.uint8)
        for c in range(max(0, xi - half), min(self.w, xi + half + 1)):
            self.solid[c, :ty] = False
            self.solid[c, ty:] = True
            self.color[c, ty:] = self.base[c, ty:]
            self.color[c, ty:ty + 3] = c1
            self.color[c, ty + 3:ty + 8] = c2
        self._mark(max(0, xi - half), min(self.w, xi + half + 1))
        self.falling.clear()
        return ty

    def sample_color(self, x, y):
        xi = min(max(int(x), 0), self.w - 1)
        yi = min(max(int(y), 0), self.h - 1)
        return tuple(int(v) for v in self.color[xi, yi])

    # ------------------------------------------------------------ physics
    def step_fall(self):
        """Advance loose dirt one frame. Returns True while anything moves."""
        if not self.falling:
            self.fall_speed = 1.0
            return False
        self.fall_speed = min(self.fall_speed + 0.5, 14.0)
        smax = int(self.fall_speed)
        done = []
        lo, hi = self.w, 0
        for x in self.falling:
            c = self.solid[x]
            top = int(c.argmax())
            if not c[top]:
                done.append(x)
                continue
            hole = self.h - 1 - int(c[::-1].argmin())
            if hole <= top or c[hole]:
                done.append(x)
                continue
            last = hole - 1 - int(c[top:hole][::-1].argmax())
            s = min(smax, hole - last)
            c[top + s:hole + 1] = c[top:hole + 1 - s].copy()
            c[top:top + s] = False
            col = self.color[x]
            col[top + s:hole + 1] = col[top:hole + 1 - s].copy()
            lo = min(lo, x)
            hi = max(hi, x + 1)
        for x in done:
            self.falling.discard(x)
        if hi > lo:
            if self.dirty is None:
                self.dirty = [lo, hi]
            else:
                self.dirty[0] = min(self.dirty[0], lo)
                self.dirty[1] = max(self.dirty[1], hi)
        return bool(self.falling)

    # ------------------------------------------------------------ drawing
    def rebuild(self, x0, x1):
        arr = pygame.surfarray.pixels3d(self.surf)
        arr[x0:x1] = np.where(self.solid[x0:x1, :, None], self.color[x0:x1], KEY_ARR)
        del arr

    def flush(self):
        """Redraw dirty columns; returns the (x0, x1) range redrawn or None."""
        if self.dirty is None:
            return None
        x0, x1 = self.dirty
        self.dirty = None
        self.rebuild(x0, x1)
        return x0, x1


TOD_SKY = {
    "day": ((40, 91, 168), (91, 162, 206), (208, 219, 206)),
    "dusk": ((25, 27, 70), (153, 70, 109), (254, 164, 99)),
    "night": ((9, 12, 36), (29, 36, 82), (75, 77, 127)),
}
DITHER = np.array([[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]]) / 16


def sky_colors(style, tod):
    """Time of day defines the sky. Each field shifts the local palette."""
    palette = np.array(STYLES[style]["sky"], dtype=float)
    daylight = np.array(TOD_SKY[tod], dtype=float)
    return daylight * 0.82 + palette * 0.18


def ridge_detail(arr, edge, color, style, rng):
    """Small silhouettes on the far skyline. Never alter the playable terrain."""
    w, h = arr.shape[:2]
    if style in ("Meadow", "Frost Dunes", "Twin Summits"):
        for x in range(3, w - 3, 3):
            if rng.random() < .35:
                continue
            y = int(edge[x])
            tree = int(rng.integers(3, 12))
            for level in range(3):
                top = y - tree + level * tree // 3
                arr[x-level:x+level+1, max(0, top):y+2] = color
    elif style in ("Rust Canyon", "Mesa", "Spires"):
        for _ in range(9):
            x = int(rng.integers(w))
            width = int(rng.integers(2, 9))
            top = max(0, int(edge[x]) - int(rng.integers(6, 24)))
            arr[x:x+width, top:h] = color
            arr[x:x+1, top:round(edge[x])] = color * 1.14
            arr[max(0, x-2):x+width+2, top+6:h] = color


def make_background(style, rng, w=W, h=H, sun=True, tod="dusk"):
    """Render the distant landscape on a coarse grid, leaving the playable terrain sharp."""
    pixel = 4
    sw, sh = (w + pixel - 1) // pixel, (h + pixel - 1) // pixel
    xs, ys = np.arange(sw), np.arange(sh)
    top, mid, bottom = sky_colors(style, tod)
    bands = 26
    band = ys[None, :] / max(1, sh - 1) * bands
    shade = np.minimum(bands, (band + DITHER[xs[:, None] % 4, ys[None, :] % 4]).astype(int)) / bands
    t = shade[..., None]
    arr = np.where(t < 0.51, top + (mid - top) * t / 0.51,
                   mid + (bottom - mid) * (t - 0.51) / 0.49).astype(np.uint8)

    pal = STYLES[style]
    if pal["stars"] or tod == "night":
        n = 160 if tod != "day" else 0
        sx = rng.integers(0, w, n) // pixel
        sy = rng.integers(HUD_H, int(h * 0.45), n) // pixel
        light = rng.uniform(0.35, 1.0, n)[:, None]
        if tod == "night":
            arr[sx, sy] = arr[sx, sy] * (1 - light) + np.array([228, 228, 205]) * light

    sxp = int(rng.uniform(w * 0.15, w * 0.85)) // pixel
    syp = int(rng.uniform(h * 0.22, h * 0.38)) // pixel
    if sun:
        if tod == "night":
            color, radius = (206, 210, 231), max(3, sh // 17)
        elif tod == "dusk":
            syp += sh // 3
            color, radius = (255, 204, 130), max(3, sh // 7)
        else:
            color, radius = (252, 234, 187), max(3, sh // 13)
        dx, dy = xs[:, None] - sxp, ys[None, :] - syp
        distance = dx * dx + dy * dy
        disk = distance <= radius * radius
        edge_glow = (distance <= (radius + 3) ** 2) & ~disk
        arr[edge_glow] = arr[edge_glow] * 0.76 + np.array(color) * 0.24
        if tod == "night":
            disk &= (dx - radius // 2) ** 2 + (dy + radius // 4) ** 2 > radius * radius
        arr[disk] = color
        if tod == "dusk":
            stripes = disk & (dy > radius // 4) & ((dy % 5) < 2)
            arr[stripes] = np.array(color) * 0.76 + bottom * 0.24

    # The battle uses rng again after drawing the sky. Cosmetic detail must not
    # advance it (in particular when peers run different versions).
    art = np.random.default_rng(31 * sxp + syp)
    if tod != "night":
        for _ in range(10):
            x, y = int(art.integers(sw)), int(art.integers(sh // 6, sh // 2))
            for i in range(4):
                start = x + int(art.integers(-8, 9))
                stripe = arr[max(0, start):max(0, start+int(art.integers(5, 25))), y+i:y+i+1]
                stripe[:] = stripe * .79 + bottom * .21
    for layer, (base, amp, step) in enumerate(((0.54, 76, 260), (0.66, 64, 150))):
        color = pal["ridge"][layer]
        # Keep the terrain RNG's draws stable for clients using the earlier renderer.
        ridge = h * base + amp * value_noise(w, step, rng) + amp * 0.3 * value_noise(w, step / 4, rng)
        boundary = np.floor(ridge[::pixel] / pixel)
        mask = ys[None, :] >= boundary[:, None]
        factor = {"day": 0.91, "night": 0.43}.get(tod, 0.73)
        ink = np.asarray(color) * factor + bottom * 0.14
        arr[mask] = ink
        if layer == 0 and h >= 400:
            ridge_detail(arr, boundary, ink, style, art)
    return pygame.transform.scale(pygame.surfarray.make_surface(arr), (w, h))


def make_space_background(rng, w=W, h=H):
    """Airless sky for the moon cheat: black, dense stars, a blue planet."""
    surf = pygame.Surface((w, h), 0, 32)
    surf.fill((2, 2, 8))
    arr = pygame.surfarray.pixels3d(surf)
    n = 420
    sx = rng.integers(0, w, n)
    sy = rng.integers(0, h, n)
    b = rng.uniform(60, 255, n).astype(np.uint8)
    arr[sx, sy] = b[:, None]
    del arr
    px, py = int(w * 0.78), int(h * 0.26)
    pygame.draw.circle(surf, (40, 90, 170), (px, py), 64)
    pygame.draw.circle(surf, (70, 140, 90), (px - 18, py - 10), 22)
    pygame.draw.circle(surf, (70, 140, 90), (px + 20, py + 18), 16)
    pygame.draw.circle(surf, (230, 240, 255), (px + 26, py - 30), 12)
    pygame.draw.circle(surf, (120, 170, 255), (px, py), 66, 2)
    return surf
