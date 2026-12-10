"""Presentation and input for the in-battle weapon picker."""
import math
from functools import lru_cache

import pygame

from . import ui
from .config import (ACCENT, BAD, EDGE, GOOD, HIDDEN_WEAPONS, INK, INK_DIM, PANEL, PANEL_HI, W,
                     WEAPON_BY_KEY, WEAPON_KEYS)

WEAPON_ROLES = {
    "pebble": ("Standard shell", (237, 223, 186)),
    "boulder": ("Heavy shell", (246, 173, 103)),
    "thunderhead": ("Wide blast", (253, 147, 83)),
    "scatterseed": ("Cluster", (250, 200, 80)),
    "tumbler": ("Ground roll", (233, 188, 100)),
    "skipper": ("Ricochet", (120, 220, 255)),
    "burrower": ("Terrain cut", (202, 206, 235)),
    "mudslinger": ("Terrain build", (207, 161, 103)),
    "needle": ("Direct beam", (255, 132, 152)),
    "kite": ("Steerable", (120, 230, 200)),
    "cinderflow": ("Lingering fire", (255, 142, 75)),
    "blink": ("Reposition", (171, 188, 255)),
    "comet": ("Vertical dive", (152, 208, 255)),
    "echo": ("Delayed second blast", (242, 154, 223)),
    "faultline": ("Terrain trench", (249, 188, 110)),
    "ward": ("Team shielding", (131, 241, 196)),
    "sunburst": ("Siege blast", (255, 177, 90)),
    "pinwheel": ("Impact cluster", (240, 141, 180)),
    "rampart": ("Build cover", (211, 180, 117)),
    "starfall": ("Massive blast", (255, 216, 118)),
}


def weapon_color(key):
    return WEAPON_ROLES[key][1]


def ammo_label(player, key):
    count = player.count(key)
    return "Unlimited" if count == "∞" else "Ammo " + count


def draw_glyph(dst, key, cx, cy, s=1.0):
    """Little hand-drawn picture for each weapon or item."""
    w = WEAPON_BY_KEY.get(key)
    kind = w[5] if w else key
    c = (int(cx), int(cy))
    if key == "starfall":
        for i in range(5):
            a = -math.pi / 2 + i * 2 * math.pi / 5
            b = a + math.pi / 5
            pygame.draw.polygon(dst, (255, 220, 110), [c, (cx + math.cos(a) * 20 * s, cy + math.sin(a) * 20 * s),
                                                       (cx + math.cos(b) * 8 * s, cy + math.sin(b) * 8 * s)])
            pygame.draw.polygon(dst, (255, 220, 110), [c, (cx + math.cos(a) * 20 * s, cy + math.sin(a) * 20 * s),
                                                       (cx + math.cos(a - math.pi / 5) * 8 * s,
                                                        cy + math.sin(a - math.pi / 5) * 8 * s)])
    elif key in ("comet", "echo", "faultline", "ward"):
        col = weapon_color(key)
        if key == "comet":
            for dx, top, bottom in ((-10, -12, 6), (0, -21, 8), (10, -12, 6)):
                pygame.draw.line(dst, ui.shade(col, 0.68), (cx + dx*s, cy + top*s),
                                 (cx + dx*s, cy + bottom*s), max(1, round(3*s)))
            pygame.draw.polygon(dst, col, [(cx-10*s, cy+4*s), (cx+10*s, cy+4*s), (cx, cy+17*s)])
            pygame.draw.circle(dst, INK, (cx, cy+5*s), max(1, round(3*s)))
        elif key == "echo":
            for r, tone in ((20, 0.60), (14, 0.80), (8, 1.0)):
                pygame.draw.circle(dst, ui.shade(col, tone), c, round(r*s), max(1, round(2*s)))
            pygame.draw.circle(dst, INK, c, max(1, round(3*s)))
        elif key == "faultline":
            points = [(-21, -10), (-8, -10), (-3, 8), (4, 13), (10, -10), (21, -10)]
            pygame.draw.lines(dst, col, False, [(cx+x*s, cy+y*s) for x,y in points], max(1, round(3*s)))
            for dx, dy in [(-14, 1), (15, 2), (-10, 8), (16, 10)]:
                pygame.draw.circle(dst, ui.shade(col, 0.64), (cx+dx*s, cy+dy*s), max(1, round(2*s)))
        else:
            points = [(0, -20), (17, -12), (15, 7), (0, 19), (-15, 7), (-17, -12)]
            shield = [(cx+x*s, cy+y*s) for x,y in points]
            pygame.draw.polygon(dst, ui.shade(col, 0.30), shield)
            pygame.draw.polygon(dst, col, shield, max(1, round(2*s)))
            pygame.draw.line(dst, INK, (cx-6*s, cy), (cx+6*s, cy), max(1, round(2*s)))
            pygame.draw.line(dst, INK, (cx, cy-6*s), (cx, cy+6*s), max(1, round(2*s)))
    elif key == "sunburst":
        col = weapon_color(key)
        pygame.draw.ellipse(dst, col, (cx - 23*s, cy + 3*s, 46*s, 15*s), max(1, round(2*s)))
        pygame.draw.circle(dst, ui.shade(col, 0.65), (cx, cy - 3*s), round(13*s))
        pygame.draw.circle(dst, col, (cx, cy - 5*s), round(9*s))
        pygame.draw.circle(dst, INK, (cx - 2*s, cy - 7*s), round(4*s))
    elif key == "pinwheel":
        col = weapon_color(key)
        for i in range(4):
            a = i * math.pi / 2 + math.pi / 4
            point = (cx + math.cos(a)*19*s, cy + math.sin(a)*19*s)
            pygame.draw.line(dst, ui.shade(col, 0.62), c, point, max(1, round(3*s)))
            pygame.draw.circle(dst, col, point, round(4*s))
        pygame.draw.circle(dst, INK, c, round(4*s))
    elif key == "rampart":
        col = weapon_color(key)
        for i in range(3):
            width = (40 - 8*i) * s
            pygame.draw.rect(dst, ui.shade(col, 0.62 + i*0.18),
                             (cx - width/2, cy + (9 - i*10)*s, width, 8*s), border_radius=max(1, round(2*s)))
    elif kind == "shell":
        r = {"pebble": 7, "boulder": 11, "thunderhead": 16}.get(key, 9)
        pygame.draw.circle(dst, (30, 30, 34), c, int(r * s) + 2)
        pygame.draw.circle(dst, (236, 228, 204), c, int(r * s))
        pygame.draw.circle(dst, (255, 255, 255), (c[0] - int(r * s * 0.35), c[1] - int(r * s * 0.35)), max(1, int(r * s * 0.3)))
        if key == "thunderhead":
            for i in range(8):
                a = i * math.pi / 4
                pygame.draw.line(dst, ACCENT, (cx + math.cos(a) * 19 * s, cy + math.sin(a) * 19 * s),
                                 (cx + math.cos(a) * 25 * s, cy + math.sin(a) * 25 * s), 3)
    elif kind == "cluster":
        for i in range(5):
            a = -math.pi / 2 + (i - 2) * 0.55
            pygame.draw.circle(dst, (250, 200, 80), (int(cx + math.cos(a) * 15 * s), int(cy + 8 + math.sin(a) * 15 * s)), int(5 * s))
        pygame.draw.circle(dst, (120, 70, 20), (int(cx), int(cy + 8)), int(4 * s))
    elif kind == "roller":
        pygame.draw.circle(dst, (70, 70, 76), (int(cx + 4), int(cy)), int(11 * s))
        pygame.draw.line(dst, (230, 200, 90), (cx + 4 - 8 * s, cy), (cx + 4 + 8 * s, cy), 3)
        pygame.draw.line(dst, (230, 200, 90), (cx + 4, cy - 8 * s), (cx + 4, cy + 8 * s), 3)
        for i in range(3):
            pygame.draw.line(dst, INK_DIM, (cx - 22 * s, cy - 6 + i * 6), (cx - 12 * s, cy - 6 + i * 6), 2)
        pygame.draw.line(dst, (140, 110, 70), (cx - 24 * s, cy + 12 * s), (cx + 24 * s, cy + 12 * s), 3)
    elif kind == "bouncer":
        pts = [(cx - 22 * s + i * 4 * s, cy + 10 * s - abs(math.sin(i * 0.5)) * 18 * s) for i in range(12)]
        pygame.draw.lines(dst, (120, 220, 255), False, pts, 2)
        pygame.draw.circle(dst, (255, 255, 255), (int(pts[-1][0]), int(pts[-1][1])), int(4 * s))
    elif kind == "digger":
        pygame.draw.polygon(dst, (200, 200, 214), [(cx + 16 * s, cy + 14 * s), (cx - 6 * s, cy - 6 * s), (cx + 4 * s, cy - 14 * s)])
        for i in range(3):
            pygame.draw.line(dst, (110, 110, 124), (cx - 2 * s + i * 5 * s, cy - 8 * s + i * 7 * s), (cx + 6 * s + i * 4 * s, cy - 13 * s + i * 7 * s), 2)
        pygame.draw.circle(dst, (140, 100, 60), (int(cx - 12 * s), int(cy + 10 * s)), int(5 * s))
    elif kind == "dirt":
        pygame.draw.circle(dst, (138, 98, 60), c, int(15 * s))
        pygame.draw.circle(dst, (110, 76, 46), (int(cx + 5 * s), int(cy + 4 * s)), int(7 * s))
        pygame.draw.circle(dst, (160, 120, 80), (int(cx - 5 * s), int(cy - 5 * s)), int(4 * s))
    elif kind == "beam":
        pygame.draw.line(dst, (255, 120, 120), (cx - 24 * s, cy + 12 * s), (cx + 24 * s, cy - 12 * s), 7)
        pygame.draw.line(dst, (255, 255, 255), (cx - 24 * s, cy + 12 * s), (cx + 24 * s, cy - 12 * s), 2)
    elif kind == "guided":
        pts = [(cx - 22 * s + i * 4 * s, cy + 12 * s - math.sin(i * 0.35) * 22 * s) for i in range(11)]
        pygame.draw.lines(dst, (120, 230, 200), False, pts, 2)
        tip = pts[-1]
        pygame.draw.polygon(dst, (120, 230, 200), [(tip[0] + 6 * s, tip[1] + 2 * s), (tip[0] - 4 * s, tip[1] - 5 * s),
                                                   (tip[0] - 3 * s, tip[1] + 6 * s)])
    elif kind == "fire":
        for dx, r in ((-12, 6), (0, 9), (12, 6)):
            pygame.draw.circle(dst, (220, 70, 20), (int(cx + dx * s), int(cy + 6 * s)), int(r * s))
            pygame.draw.circle(dst, (255, 200, 80), (int(cx + dx * s), int(cy + 4 * s)), int(r * s * 0.55))
        pygame.draw.line(dst, (110, 80, 60), (cx - 24 * s, cy + 14 * s), (cx + 24 * s, cy + 14 * s), 3)
    elif kind == "teleport":
        for r, col in ((18, (90, 120, 190)), (12, (150, 190, 255)), (6, (240, 248, 255))):
            pygame.draw.circle(dst, col, c, int(r * s), 2 if r > 6 else 0)
    elif kind == "shield":
        pygame.draw.circle(dst, (170, 235, 255), c, int(18 * s), 3)
        pygame.draw.circle(dst, (100, 150, 190), c, int(13 * s), 1)
        ui.draw_tank_icon(dst, cx, cy + 9 * s, (150, 150, 160), 0.7 * s)
    elif kind == "chute":
        pygame.draw.polygon(dst, (240, 240, 240), [(cx - 18 * s, cy - 2 * s), (cx, cy - 18 * s), (cx + 18 * s, cy - 2 * s)])
        for sx in (-17, 0, 17):
            pygame.draw.line(dst, (200, 200, 200), (cx + sx * s, cy - 2 * s), (cx, cy + 12 * s), 1)
        pygame.draw.rect(dst, (150, 150, 160), (cx - 6 * s, cy + 10 * s, 12 * s, 7 * s))
    elif kind == "repair":
        pygame.draw.rect(dst, (240, 240, 240), (cx - 15 * s, cy - 12 * s, 30 * s, 24 * s), border_radius=5)
        pygame.draw.rect(dst, (220, 70, 70), (cx - 3 * s, cy - 9 * s, 6 * s, 18 * s))
        pygame.draw.rect(dst, (220, 70, 70), (cx - 9 * s, cy - 3 * s, 18 * s, 6 * s))
    elif kind == "lodestone":
        pygame.draw.arc(dst, (200, 70, 70), (cx - 14 * s, cy - 16 * s, 28 * s, 28 * s), 0, math.pi, int(7 * s))
        pygame.draw.rect(dst, (200, 70, 70), (cx - 14 * s, cy - 3 * s, 7 * s, 12 * s))
        pygame.draw.rect(dst, (200, 70, 70), (cx + 7 * s, cy - 3 * s, 7 * s, 12 * s))
        pygame.draw.rect(dst, (230, 230, 240), (cx - 14 * s, cy + 7 * s, 7 * s, 5 * s))
        pygame.draw.rect(dst, (230, 230, 240), (cx + 7 * s, cy + 7 * s, 7 * s, 5 * s))


@lru_cache(maxsize=80)
def weapon_badge(key, size):
    surface = pygame.Surface((size, size), pygame.SRCALPHA)
    color = weapon_color(key)
    ui.panel(surface, surface.get_rect(), ui.shade(color, 0.17), ui.shade(color, 0.46), max(4, size // 6))
    draw_glyph(surface, key, size // 2, size // 2, size / 55)
    return surface


class Arsenal:
    COLS = 4
    TILE_W, TILE_H, GAP = 154, 58, 8
    PAD = 16

    def __init__(self, tank):
        player = tank.player
        self.keys = [k for k in WEAPON_KEYS if k == tank.weapon or
                     (k in player.inv and (k not in HIDDEN_WEAPONS or player.inv[k] > 0))]
        self.focus = self.keys.index(tank.weapon)
        rows = math.ceil(len(self.keys) / self.COLS)
        width = self.TILE_W * self.COLS + self.GAP * (self.COLS - 1) + 2 * self.PAD
        self.rect = pygame.Rect(W - 14 - width, 121, width, 160 + rows * (self.TILE_H + self.GAP))
        self.close = pygame.Rect(self.rect.right - 50, self.rect.top + 12, 34, 28)
        self.cards = [self.card(i) for i in range(len(self.keys))]

    def card(self, i):
        row, col = divmod(i, self.COLS)
        return pygame.Rect(self.rect.x + self.PAD + col * (self.TILE_W + self.GAP),
                           self.rect.y + 59 + row * (self.TILE_H + self.GAP), self.TILE_W, self.TILE_H)

    def handle(self, event, battle):
        """Return true when the picker should close."""
        if event.type == pygame.KEYDOWN:
            k = event.key
            if k in (pygame.K_ESCAPE, pygame.K_e):
                return True
            if k in (pygame.K_RETURN, pygame.K_KP_ENTER):
                return self.equip(battle)
            offsets = {pygame.K_LEFT: -1, pygame.K_RIGHT: 1, pygame.K_UP: -self.COLS,
                       pygame.K_DOWN: self.COLS, pygame.K_TAB: -1 if event.mod & pygame.KMOD_SHIFT else 1}
            if k in offsets:
                self.focus = (self.focus + offsets[k]) % len(self.keys)
        elif event.type in (pygame.MOUSEMOTION, pygame.MOUSEBUTTONDOWN):
            click = event.type == pygame.MOUSEBUTTONDOWN and event.button == 1
            if click and (self.close.collidepoint(event.pos) or not self.rect.collidepoint(event.pos)):
                return True
            for i, rect in enumerate(self.cards):
                if rect.collidepoint(event.pos):
                    self.focus = i
                    return click and self.equip(battle)
        return False

    def equip(self, battle):
        key = self.keys[self.focus]
        if not battle.cur.player.has(key):
            return False
        battle.set_weapon(key)
        battle.play("click", 0.65)
        return True

    def draw(self, dst, tank, mouse):
        r = self.rect
        p = tank.player
        ui.panel(dst, r.move(3, 5), (10, 13, 23), None, 14)
        ui.panel(dst, r, PANEL, EDGE, 14, 2)
        ui.text(dst, "Arsenal", (r.x + self.PAD, r.y + 12), 27, INK, serif=True)
        ui.text(dst, "Arrows to browse  ·  Enter to equip", (r.right - 61, r.y + 25),
                13, INK_DIM, anchor="midright")
        ui.Button(self.close, "×", size=20).draw(dst, mouse)

        for i, key in enumerate(self.keys):
            box = self.cards[i]
            col = weapon_color(key)
            selected = key == tank.weapon
            ready = p.has(key)
            focus = i == self.focus
            ui.panel(dst, box, PANEL_HI if focus else (29, 34, 50),
                     col if focus or selected else (52, 61, 83), 9, 2 if focus else 1)
            dst.blit(weapon_badge(key, 33), (box.x + 7, box.y + 12))
            ui.text(dst, WEAPON_BY_KEY[key][1], (box.x + 46, box.y + 10), 14,
                    INK if ready else INK_DIM, bold=True, max_width=box.w - 52)
            label = "Equipped" if selected else (ammo_label(p, key) if ready else "At depot")
            ui.text(dst, label, (box.x + 46, box.y + 32), 12, col if ready else INK_DIM,
                    max_width=box.w - 52)

        key = self.keys[self.focus]
        w = WEAPON_BY_KEY[key]
        role, col = WEAPON_ROLES[key]
        detail = pygame.Rect(r.x + self.PAD, self.cards[-1].bottom + 12, r.w - 2 * self.PAD, 77)
        ui.panel(dst, detail, (14, 18, 30), ui.shade(col, 0.56), 9)
        dst.blit(weapon_badge(key, 49), (detail.x + 11, detail.y + 14))
        ui.text(dst, w[1], (detail.x + 72, detail.y + 10), 18, INK, bold=True)
        ready = p.has(key)
        status = ammo_label(p, key) if ready else "Buy between rounds"
        ui.text(dst, status, (detail.right - 12, detail.y + 14), 13, GOOD if ready else BAD,
                bold=True, anchor="topright")
        ui.text(dst, role, (detail.x + 72, detail.y + 33), 12, col, bold=True)
        ui.text(dst, w[2], (detail.x + 72, detail.y + 52), 14, INK, max_width=detail.w - 84)


