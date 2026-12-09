"""Fonts, cached text, buttons and small drawing helpers."""
from functools import lru_cache
import os

import pygame

from .config import (FONT_REG, FONT_BOLD, FONT_SERIF, INK, INK_DIM, PANEL, PANEL_HI,
                     EDGE, ACCENT, ACCENT_DK)

_fonts = {}


def font(size, bold=False, serif=False):
    key = (size, bold, serif)
    f = _fonts.get(key)
    if f is None:
        path = FONT_SERIF if serif else (FONT_BOLD if bold else FONT_REG)
        found = bool(path) and os.path.exists(path)
        try:
            f = pygame.font.Font(path if found else None, size)
        except Exception:
            f = pygame.font.Font(None, size)
        if not found and bold:
            f.set_bold(True)
        _fonts[key] = f
    return f


@lru_cache(maxsize=900)
def render(s, size=16, color=INK, bold=False, serif=False):
    return font(size, bold, serif).render(s, True, color)


@lru_cache(maxsize=512)
def fit_text(s, size, width, bold=False, serif=False):
    """Keep a one-line label in its field, shrinking before shortening it."""
    smallest = min(size, max(12, size - 4))
    while size > smallest and font(size, bold, serif).size(s)[0] > width:
        size -= 1
    f = font(size, bold, serif)
    if f.size(s)[0] <= width:
        return s, size
    if f.size("…")[0] > width:
        return "", size
    while f.size(s + "…")[0] > width:
        s = s[:-1]
    return s + "…", size


def text(dst, s, pos, size=16, color=INK, bold=False, anchor="topleft", shadow=False, serif=False,
         max_width=None):
    if max_width is not None:
        s, size = fit_text(s, size, max_width - int(shadow), bold, serif)
    surf = render(s, size, color, bold, serif)
    r = surf.get_rect(**{anchor: pos})
    if shadow:
        sh = render(s, size, (8, 8, 14), bold, serif)
        dst.blit(sh, (r.x + 1, r.y + 2))
    dst.blit(surf, r)
    return r


def wrap(s, size, width, bold=False):
    f = font(size, bold)
    words, lines, cur = s.split(), [], ""
    for w in words:
        t = (cur + " " + w).strip()
        if f.size(t)[0] <= width:
            cur = t
        else:
            if cur:
                lines.append(cur)
            cur = w
    if cur:
        lines.append(cur)
    return lines


def panel(dst, rect, fill=PANEL, edge=EDGE, radius=10, width=1):
    pygame.draw.rect(dst, fill, rect, border_radius=radius)
    if edge:
        pygame.draw.rect(dst, edge, rect, width, border_radius=radius)


def arrow(dst, center, color, direction):
    x, y = center
    dx = 5 * direction
    pygame.draw.polygon(dst, color, [(x + dx, y), (x - dx, y - 5), (x - dx, y + 5)])


def lerp_col(a, b, t):
    t = max(0.0, min(1.0, t))
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))


def shade(c, f):
    return tuple(max(0, min(255, int(v * f))) for v in c)


class Button:
    def __init__(self, rect, label, bid=None, primary=False, size=18, enabled=True):
        self.rect = pygame.Rect(rect)
        self.label = label
        self.id = bid if bid is not None else label
        self.primary = primary
        self.size = size
        self.enabled = enabled
        self.focus = False

    def hit(self, pos):
        return self.enabled and self.rect.collidepoint(pos)

    def draw(self, dst, mouse=None):
        hover = self.enabled and mouse is not None and self.rect.collidepoint(mouse)
        if not self.enabled:
            fill, edge, ink = (30, 32, 44), (56, 60, 78), (96, 100, 116)
        elif self.primary:
            fill = ACCENT if (hover or self.focus) else ACCENT_DK
            edge, ink = (255, 222, 160), (24, 16, 8)
        else:
            fill = PANEL_HI if not (hover or self.focus) else (58, 66, 96)
            edge = ACCENT if self.focus else EDGE
            ink = INK
        pygame.draw.rect(dst, fill, self.rect, border_radius=8)
        pygame.draw.rect(dst, edge, self.rect, 2 if self.focus else 1, border_radius=8)
        text(dst, self.label, self.rect.center, self.size, ink, bold=True, anchor="center",
             max_width=self.rect.w - 16)


def dim_overlay(size, alpha=160):
    s = pygame.Surface(size, pygame.SRCALPHA)
    s.fill((6, 8, 16, alpha))
    return s


def draw_tank_icon(dst, x, y, color, scale=1.0, angle=55):
    """Small standalone tank picture (setup screen, shop, icon)."""
    import math
    s = scale
    tread = pygame.Rect(0, 0, int(28 * s), int(7 * s))
    tread.midbottom = (x, y)
    pygame.draw.rect(dst, (38, 38, 46), tread, border_radius=int(3 * s))
    for i in range(4):
        pygame.draw.circle(dst, (92, 94, 104), (int(x - 10 * s + i * 6.6 * s), int(y - 3.5 * s)), max(1, int(2 * s)))
    hull = [(x - 12 * s, y - 6 * s), (x + 12 * s, y - 6 * s), (x + 8 * s, y - 12 * s), (x - 8 * s, y - 12 * s)]
    pygame.draw.polygon(dst, color, hull)
    pygame.draw.line(dst, shade(color, 1.35), (x - 8 * s, y - 12 * s), (x + 8 * s, y - 12 * s), max(1, int(2 * s)))
    a = math.radians(angle)
    px, py = x, y - 12 * s
    pygame.draw.line(dst, (210, 212, 220), (px, py), (px + math.cos(a) * 16 * s, py - math.sin(a) * 16 * s), max(2, int(3 * s)))
    pygame.draw.circle(dst, shade(color, 0.8), (int(px), int(py)), max(2, int(5 * s)))
