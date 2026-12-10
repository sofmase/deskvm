"""Screens: title, options, hall of fame, setup, battle, shop, standings, pause menu."""
from collections import deque
import math
import time

import numpy as np
import pygame

from .config import (W, H, HUD_H, INK, INK_DIM, PANEL, PANEL_HI, EDGE, ACCENT, ACCENT_DK, GOOD, BAD,
                     PLAYER_COLORS, PALETTE, KINDS, WEAPON_KEYS, WEAPON_BY_KEY, ITEMS, ITEM_BY_KEY,
                     STYLES, STYLE_NAMES, TANK_MAX_HP, SHIELD_HP, MAX_WIND, SURVIVOR_BONUS, HIDDEN_WEAPONS,
                     TEAM_NAMES, TEAM_COLORS, AIM_HELP, TIMES)
from .arsenal import Arsenal, WEAPON_ROLES, draw_glyph, weapon_badge, weapon_color
from .battle import Battle, Match, PracticeBattle
from .terrain import gen_heights, make_background
from . import ai, ui, store, net, online
from .cheats import CHEATS

CONTROLS = [
    ("← / →", "turn the barrel (steer a Kite in flight)"),
    ("↑ / ↓", "power  (PgUp/PgDn ±10, Ctrl ×5)"),
    ("Space", "fire  (or right-click, or FIRE)"),
    ("E · Tab · 1–0", "open arsenal · cycle · quick slots"),
    ("Drag", "left-drag on the field to aim"),
    ("V", "show or hide the latest shot trail"),
    ("F2", "review recent shots"),
    ("B / H / K", "shield / patch kit / lodestone"),
    ("`", "cheat console"),
    ("M · F11", "mute · fullscreen"),
    ("Esc", "this menu"),
]
TEAM_OPTIONS = [0, 2, 3]
FIELD_NOTES = {
    "Random": "A new landscape every round.",
    "Meadow": "Rolling green hills.",
    "Rust Canyon": "Terraced red rock split by deep gorges.",
    "Spires": "Needle peaks over a low plain.",
    "Mesa": "Flat-topped tables and sudden drops.",
    "Frost Dunes": "Long icy swells, often snowing.",
    "Glass Basin": "High rims overlook a deep, open bowl.",
    "Twin Summits": "Two high barriers with a clear valley between.",
    "Tidal Steps": "Wide shelves descend to the middle of the coast.",
}


def money(v):
    return "${:,}".format(int(v))


def driver_label(p):
    if p.dropped:
        return "Left · " + KINDS[p.kind]
    if p.away:
        return "Away · " + KINDS[p.kind]
    if p.remote:
        return "Online"
    if p.is_ai:
        return KINDS[p.kind]
    return "You" if p.peer else "Human"


def stepper(dst, mouse, rows, row, focus, label, value, y, x=90, w=470):
    """One labelled ◀ value ▶ row; registers click targets in rows."""
    r = pygame.Rect(x, y, w, 54)
    ui.panel(dst, r, PANEL_HI if focus else PANEL, ACCENT if focus else EDGE, 10, 2 if focus else 1)
    mb = pygame.Rect(r.right - min(258, r.w * 3 // 5), r.y + 9, 36, 36)
    pb = pygame.Rect(r.right - 48, r.y + 9, 36, 36)
    field = pygame.Rect(mb.right + 6, r.y + 9, pb.left - mb.right - 12, 36)
    ui.text(dst, label, (r.x + 20, r.centery), 17, INK_DIM, bold=True, anchor="midleft",
            max_width=mb.left - r.x - 36)
    pygame.draw.rect(dst, (18, 21, 33), field, border_radius=7)
    for bb, direction in ((mb, -1), (pb, 1)):
        hov = bb.collidepoint(mouse)
        pygame.draw.rect(dst, (66, 74, 104) if hov else (46, 52, 74), bb, border_radius=7)
        ui.arrow(dst, bb.center, INK, direction)
    ui.text(dst, value, field.center, 18, INK, bold=True, anchor="center", max_width=field.w - 8)
    rows.append((("adj", row, -1), mb))
    rows.append((("adj", row, 1), pb))
    rows.append((("adj", row, 1), pygame.Rect(mb.right, r.y, pb.left - mb.right, r.h)))


# ====================================================================== pause
class PauseMenu:
    def __init__(self, app):
        self.app = app
        self.focus = 0
        self.buttons = [
            ui.Button((0, 0, 300, 50), "Resume", "resume", primary=True),
            ui.Button((0, 0, 300, 50), "New Game", "new"),
            ui.Button((0, 0, 300, 50), "Main Menu", "title"),
            ui.Button((0, 0, 300, 50), "Quit", "quit"),
            ui.Button((0, 0, 300, 44), "", "cheats", size=15),
        ]
        self.show_cheats = app.cheats_seen
        self.dim = ui.dim_overlay((W, H), 170)

    def handle(self, e):
        n = len(self.buttons)
        if e.type == pygame.KEYDOWN:
            if e.key == pygame.K_ESCAPE:
                return "resume"
            if e.key == pygame.K_UP:
                self.focus = (self.focus - 1) % n
            elif e.key in (pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % n
            elif e.key in (pygame.K_RETURN, pygame.K_SPACE, pygame.K_KP_ENTER):
                return self.act(self.buttons[self.focus].id)
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for b in self.buttons:
                if b.hit(e.pos):
                    return self.act(b.id)
        elif e.type == pygame.MOUSEMOTION:
            for i, b in enumerate(self.buttons):
                if b.rect.collidepoint(e.pos):
                    self.focus = i
        return None

    def act(self, bid):
        if bid == "cheats":
            self.show_cheats = not self.show_cheats
            self.app.sound.play("click")
            return None
        return bid

    def draw(self, dst):
        dst.blit(self.dim, (0, 0))
        r = pygame.Rect(0, 0, 980, 540)
        r.center = (W // 2, H // 2 + 20)
        ui.panel(dst, r, PANEL, ACCENT_DK, 14, 2)
        ui.text(dst, "Paused", (r.x + 40, r.y + 26), 38, INK, serif=True)
        self.buttons[4].label = "Hide cheats" if self.show_cheats else "Cheats…"
        for i, b in enumerate(self.buttons):
            b.rect.x = r.x + 40
            b.rect.y = r.y + 100 + i * 62 + (14 if i == 4 else 0)
            b.focus = i == self.focus
            b.draw(dst, self.app.mouse)
        cx = r.x + 380
        if self.show_cheats:
            ui.text(dst, "CHEATS", (cx, r.y + 36), 13, ACCENT, bold=True)
            ui.text(dst, "type a code during play, or open the console with `", (cx + 70, r.y + 37), 13, INK_DIM)
            for i, (code, title, desc) in enumerate(CHEATS):
                y = r.y + 64 + i * 33
                ui.text(dst, code, (cx, y), 16, (255, 214, 130), bold=True)
                ui.text(dst, desc, (cx + 120, y + 1), 14, INK)
            if self.app.cheats_used_hint():
                ui.text(dst, "Cheated rounds are marked on the standings.", (cx, r.bottom - 34), 13, INK_DIM)
        else:
            ui.text(dst, "CONTROLS", (cx, r.y + 36), 13, ACCENT, bold=True)
            for i, (k, v) in enumerate(CONTROLS):
                y = r.y + 70 + i * 44
                ui.text(dst, k, (cx, y), 16, INK, bold=True)
                ui.text(dst, v, (cx + 120, y + 1), 15, INK_DIM)


# ====================================================================== title
class TitleScene:
    def __init__(self, app):
        self.app = app
        self.t = 0.0
        self.focus = 0
        self.buttons = [
            ui.Button((0, 0, 340, 54), "New Game", "new", primary=True, size=20),
            ui.Button((0, 0, 340, 48), "Quick Duel  (you vs CPU)", "quick"),
            ui.Button((0, 0, 340, 48), "Play Online", "online"),
            ui.Button((0, 0, 340, 48), "Hall of Fame", "hall"),
            ui.Button((0, 0, 340, 48), "Options", "options"),
            ui.Button((0, 0, 340, 48), "Target Range  (test weapons)", "practice"),
            ui.Button((0, 0, 340, 48), "Quit", "quit"),
        ]
        self.demo = None

    def new_demo(self):
        self.demo_seed = int(time.time() * 1000) % 100000 if not self.app.selftest else 4242
        specs = [(PLAYER_COLORS[i][1], PLAYER_COLORS[i][0], 2 + (i % 2)) for i in range(3)]
        m = Match(specs, 1, "Random")
        for p in m.players:
            p.inv.update({"boulder": 9, "scatterseed": 3, "tumbler": 3, "skipper": 3, "cinderflow": 2})
        style = STYLE_NAMES[self.demo_seed % len(STYLE_NAMES)]
        tod = TIMES[self.demo_seed % 3]
        self.demo = Battle(m, style, self.demo_seed, sound=None, tod=tod,
                           weather="snow" if style == "Frost Dunes" else None)
        self.demo_ai = None
        self.demo_dec = None
        self.demo_rng = np.random.default_rng(self.demo_seed)

    def update(self, dt):
        self.t += dt
        if self.demo is None:
            self.new_demo()
        b = self.demo
        b.update(dt)
        if b.phase == "over":
            if b.over_t > 2.5:
                self.new_demo()
            return
        if b.phase != "aim":
            return
        t = b.cur
        if self.demo_dec is None:
            if self.demo_ai is None:
                self.demo_ai = ai.plan(b, t, self.demo_rng)
            try:
                for _ in range(6):
                    r = next(self.demo_ai)
                    if r is not None:
                        self.demo_dec = r
                        self.demo_ai = None
                        self.demo_wait = 0.9
                        if t.player.has(r["weapon"]):
                            t.weapon = r["weapon"]
                        break
            except StopIteration:
                self.demo_ai = None
        else:
            d = self.demo_dec
            t.angle += max(-80 * dt, min(80 * dt, d["angle"] - t.angle))
            t.power += max(-60 * dt, min(60 * dt, d["power"] - t.power))
            self.demo_wait -= dt
            if self.demo_wait <= 0 and abs(t.angle - d["angle"]) < 0.5 and abs(t.power - d["power"]) < 0.5:
                b.fire()
                self.demo_dec = None

    def handle(self, e):
        if e.type == pygame.KEYDOWN:
            if e.key == pygame.K_UP:
                self.focus = (self.focus - 1) % len(self.buttons)
            elif e.key in (pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % len(self.buttons)
            elif e.key in (pygame.K_RETURN, pygame.K_SPACE, pygame.K_KP_ENTER):
                self.act(self.buttons[self.focus].id)
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for b in self.buttons:
                if b.hit(e.pos):
                    self.act(b.id)
        elif e.type == pygame.MOUSEMOTION:
            for i, b in enumerate(self.buttons):
                if b.rect.collidepoint(e.pos):
                    self.focus = i

    def act(self, bid):
        self.app.sound.play("click")
        if bid == "new":
            self.app.goto(SetupScene(self.app))
        elif bid == "quick":
            lvl = self.app.settings["cpu_level"]
            self.app.start_match([(PLAYER_COLORS[0][1], PLAYER_COLORS[0][0], 0),
                                  (PLAYER_COLORS[1][1], PLAYER_COLORS[1][0], lvl)], 5, "Random",
                                 aim_help=self.app.settings["aim_help"])
        elif bid == "online":
            self.app.goto(OnlineScene(self.app))
        elif bid == "hall":
            self.app.goto(HallScene(self.app))
        elif bid == "options":
            self.app.goto(OptionsScene(self.app))
        elif bid == "practice":
            self.app.goto(PracticeScene(self.app))
        elif bid == "quit":
            self.app.running = False

    def draw(self, dst):
        if self.demo is None:
            dst.fill((34, 42, 62))
        else:
            self.demo.draw(dst)
        plate = pygame.Rect(70, 96, 600, 646)
        ui.panel(dst, plate, (16, 18, 30), (120, 96, 60), 16, 2)
        logo = self.app.logo
        dst.blit(logo, logo.get_rect(midtop=(plate.centerx, plate.y + 30)))
        ui.text(dst, "artillery on shifting ground", (plate.centerx, plate.y + 140), 18, (230, 196, 150),
                anchor="midtop", serif=True)
        pygame.draw.line(dst, (120, 96, 60), (plate.x + 60, plate.y + 182), (plate.right - 60, plate.y + 182), 1)
        y = plate.y + 194
        for i, b in enumerate(self.buttons):
            b.rect.centerx = plate.centerx
            b.rect.y = y
            y += b.rect.h + 8
            b.focus = i == self.focus
            b.draw(dst, self.app.mouse)
        mute_shortcut = "M unmute" if self.app.sound.muted else "M mute"
        ui.text(dst, "2–6 crews · teams · hot-seat, CPU or online · F11 fullscreen · " + mute_shortcut,
                (plate.centerx, plate.bottom - 30), 14, INK_DIM, anchor="center")
        if self.demo is not None:
            ui.text(dst, "demo battle", (W - 16, H - 12), 13, (250, 240, 220), anchor="bottomright", shadow=True)


def make_logo():
    """The word mark, rendered once: letters on a gradient with a crater notch."""
    f = ui.font(64, serif=True)
    word = "CRATERLINE"
    spacing = 4
    widths = [f.size(ch)[0] for ch in word]
    tw = sum(widths) + spacing * (len(word) - 1)
    th = f.get_height()
    surf = pygame.Surface((tw + 12, th + 30), pygame.SRCALPHA)
    mask_s = pygame.Surface((tw + 12, th + 30), pygame.SRCALPHA)
    x = 6
    for ch, cw in zip(word, widths):
        mask_s.blit(f.render(ch, True, (255, 255, 255)), (x, 6))
        x += cw + spacing
    grad = pygame.Surface(mask_s.get_size(), pygame.SRCALPHA)
    gh = grad.get_height()
    for y in range(gh):
        c = ui.lerp_col((255, 226, 150), (226, 96, 44), y / gh)
        pygame.draw.line(grad, (*c, 255), (0, y), (grad.get_width(), y))
    shadow = mask_s.copy()
    shadow.fill((20, 8, 4, 255), special_flags=pygame.BLEND_RGBA_MULT)
    grad.blit(mask_s, (0, 0), special_flags=pygame.BLEND_RGBA_MULT)
    surf.blit(shadow, (3, 5))
    surf.blit(grad, (0, 0))
    y0 = th + 14
    pts = []
    for i in range(0, tw + 1, 6):
        u = i / tw
        dip = 9 * math.exp(-((u - 0.62) / 0.05) ** 2)
        pts.append((6 + i, y0 + dip + 2 * math.sin(u * 18)))
    pygame.draw.lines(surf, (226, 140, 70), False, pts, 3)
    return surf


# ====================================================================== options
class OptionsScene:
    ROWS = ["Sound volume", "New CPU seats", "Aim help", "Weather", "Screen shake", "Blast effects"]

    def __init__(self, app):
        self.app = app
        self.focus = 0
        self.rows = []
        self.bg = make_background("Frost Dunes", np.random.default_rng(5), sun=False, tod="night")
        self.dim = ui.dim_overlay((W, H), 130)

    def value(self, i):
        s = self.app.settings
        volume = "%d%%" % s["volume"]
        if self.app.sound.muted or not s["volume"]:
            volume += " (muted)"
        return [volume, KINDS[s["cpu_level"]],
                AIM_HELP[s["aim_help"]], "On" if s["weather"] else "Off", "On" if s["shake"] else "Off",
                "Reduced" if s["reduced_blasts"] else "Full"][i]

    def adjust(self, i, d):
        s = self.app.settings
        if i == 0:
            s["volume"] = max(0, min(100, s["volume"] + 10 * d))
            self.app.sound.set_volume(s["volume"] / 100)
        elif i == 1:
            s["cpu_level"] = (s["cpu_level"] - 1 + d) % 3 + 1
            kinds = self.app.setup["kinds"]
            for j in range(len(kinds)):
                if kinds[j] > 0:
                    kinds[j] = s["cpu_level"]
        elif i == 2:
            s["aim_help"] = (s["aim_help"] + d) % 3
        elif i == 3:
            s["weather"] = not s["weather"]
        elif i == 4:
            s["shake"] = not s["shake"]
        elif i == 5:
            s["reduced_blasts"] = not s["reduced_blasts"]
        store.save_settings(s)
        self.app.sound.play("click")

    def handle(self, e):
        n = len(self.ROWS) + 1
        if e.type == pygame.KEYDOWN:
            if e.key == pygame.K_ESCAPE:
                self.app.goto(TitleScene(self.app))
            elif e.key == pygame.K_UP:
                self.focus = (self.focus - 1) % n
            elif e.key in (pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % n
            elif e.key == pygame.K_LEFT and self.focus < n - 1:
                self.adjust(self.focus, -1)
            elif e.key == pygame.K_RIGHT and self.focus < n - 1:
                self.adjust(self.focus, 1)
            elif e.key in (pygame.K_RETURN, pygame.K_SPACE):
                if self.focus == n - 1:
                    self.app.goto(TitleScene(self.app))
                else:
                    self.adjust(self.focus, 1)
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for bid, rect in self.rows:
                if rect.collidepoint(e.pos):
                    if bid[0] == "adj":
                        self.focus = bid[1]
                        self.adjust(bid[1], bid[2])
                    else:
                        self.app.goto(TitleScene(self.app))
                    break

    def update(self, dt):
        pass

    def draw(self, dst):
        self.rows = []
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        ui.text(dst, "Options", (W // 2 - 270, 70), 44, INK, serif=True)
        ui.text(dst, "Saved to ~/.config/craterline", (W // 2 - 268, 132), 15, INK_DIM)
        for i, label in enumerate(self.ROWS):
            stepper(dst, self.app.mouse, self.rows, i, self.focus == i, label, self.value(i), 180 + i * 70,
                    x=W // 2 - 270, w=540)
        notes = ["", "Difficulty given to CPU seats in New Game and Quick Duel.",
                 "Shows the start of each shot's arc (Full shows all of it).",
                 "Rain and snow on some fields.", "", "Reduced softens Sunburst's impact flash and shockwave."]
        if self.focus < len(notes) and notes[self.focus]:
            ui.text(dst, notes[self.focus], (W // 2, 190 + len(self.ROWS) * 70), 15, INK_DIM, anchor="midtop")
        bb = ui.Button((W // 2 - 120, H - 130, 240, 56), "Back", "back", primary=True)
        bb.focus = self.focus == len(self.ROWS)
        bb.draw(dst, self.app.mouse)
        self.rows.append((("back",), bb.rect))


# ====================================================================== hall of fame
class HallScene:
    def __init__(self, app, highlight=None):
        self.app = app
        self.scores = store.load_scores()
        self.highlight = highlight or []
        self.bg = make_background("Mesa", np.random.default_rng(8), sun=False, tod="dusk")
        self.dim = ui.dim_overlay((W, H), 150)
        self.back = ui.Button((W // 2 - 120, H - 100, 240, 56), "Back", "back", primary=True)

    def handle(self, e):
        if e.type == pygame.KEYDOWN and e.key in (pygame.K_ESCAPE, pygame.K_RETURN, pygame.K_SPACE):
            self.app.goto(TitleScene(self.app))
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1 and self.back.hit(e.pos):
            self.app.goto(TitleScene(self.app))

    def update(self, dt):
        pass

    def draw(self, dst):
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        ui.text(dst, "Hall of Fame", (W // 2, 44), 46, INK, anchor="midtop", serif=True)
        ui.text(dst, "Score = 500 per round won + 150 per kill + damage dealt", (W // 2, 108), 15, INK_DIM,
                anchor="midtop")
        r = pygame.Rect(0, 0, 980, 80 + 46 * max(1, len(self.scores)))
        r.midtop = (W // 2, 146)
        ui.panel(dst, r, PANEL, EDGE, 14)
        cols = [("#", 26, "topleft"), ("CREW", 70, "topleft"), ("SCORE", 420, "topright"), ("WINS", 510, "topright"),
                ("KILLS", 600, "topright"), ("DAMAGE", 710, "topright"), ("DATE", 760, "topleft")]
        for label, x, an in cols:
            ui.text(dst, label, (r.x + x, r.y + 20), 13, ACCENT, bold=True, anchor=an)
        if not self.scores:
            ui.text(dst, "No matches finished yet. Go win one.", (r.centerx, r.y + 70), 18, INK_DIM, anchor="center")
        for i, e in enumerate(self.scores):
            y = r.y + 54 + i * 46
            if e in self.highlight:
                dst.fill((50, 44, 28), (r.x + 10, y - 6, r.w - 20, 40))
            ui.text(dst, str(i + 1), (r.x + 26, y), 19, INK, bold=True)
            ui.text(dst, e.get("name", "?"), (r.x + 70, y), 19, INK, bold=True, max_width=250)
            for key, x in (("score", 420), ("wins", 510), ("kills", 600), ("damage", 710)):
                ui.text(dst, "{:,}".format(int(e.get(key, 0))), (r.x + x, y), 19,
                        ACCENT if key == "score" else INK, bold=key == "score", anchor="topright")
            ui.text(dst, e.get("date", ""), (r.x + 760, y + 2), 15, INK_DIM)
            if e.get("cheats"):
                ui.text(dst, "cheats", (r.right - 20, y + 2), 13, BAD, bold=True, anchor="topright")
        self.back.draw(dst, self.app.mouse)


# ====================================================================== setup
class SetupScene:
    TOP_ROWS = 6   # players, rounds, ground, teams, aim help, screen edges

    def __init__(self, app):
        self.app = app
        self.cfg = app.setup
        self.focus = 0
        self.editing = None
        self.dim = ui.dim_overlay((W, H), 140)
        self.bg = make_background("Meadow", np.random.default_rng(3), sun=False)
        self.rows = []
        self.preview_style = None
        self.preview = None

    @property
    def text_active(self):
        return self.editing is not None

    def nrows(self):
        return self.TOP_ROWS + self.cfg["n"] + 1

    def recolor(self, i):
        c = self.cfg
        used = {c["colors"][j] for j in range(c["n"]) if j != i}
        k = c["colors"][i]
        for _ in range(len(PALETTE)):
            k = (k + 1) % len(PALETTE)
            if k not in used:
                break
        c["colors"][i] = k
        self.app.sound.play("click")

    def adjust(self, row, d):
        c = self.cfg
        if row == 0:
            c["n"] = max(2, min(6, c["n"] + d))
        elif row == 1:
            c["rounds"] = max(0, c["rounds"] + d)
        elif row == 2:
            c["style"] = (c["style"] + d) % (len(STYLE_NAMES) + 1)
        elif row == 3:
            i = TEAM_OPTIONS.index(c["teams"]) if c["teams"] in TEAM_OPTIONS else 0
            c["teams"] = TEAM_OPTIONS[(i + d) % len(TEAM_OPTIONS)]
        elif row == 4:
            c["aim"] = (c["aim"] + d) % len(AIM_HELP)
        elif row == 5:
            c["wrap"] = not c["wrap"]
        elif self.TOP_ROWS <= row < self.TOP_ROWS + c["n"]:
            i = row - self.TOP_ROWS
            c["kinds"][i] = (c["kinds"][i] + d) % len(KINDS)
        self.app.sound.play("click")
        self.focus = min(self.focus, self.nrows() - 1)

    def start(self):
        c = self.cfg
        specs = [(c["names"][i], PALETTE[c["colors"][i]][0], c["kinds"][i]) for i in range(c["n"])]
        style = "Random" if c["style"] == 0 else STYLE_NAMES[c["style"] - 1]
        self.app.settings["setup"] = c
        store.save_settings(self.app.settings)
        self.app.sound.play("click")
        self.app.start_match(specs, c["rounds"], style, teams=c["teams"] if c["n"] > c["teams"] else 0,
                             aim_help=c["aim"], wrap_edges=c["wrap"])

    def finish_rename(self):
        if self.editing is None:
            return
        i = self.editing
        if not self.cfg["names"][i].strip():
            self.cfg["names"][i] = PALETTE[self.cfg["colors"][i]][1]
        self.editing = None

    def handle(self, e):
        if self.editing is not None and e.type == pygame.KEYDOWN:
            names = self.cfg["names"]
            if e.key in (pygame.K_RETURN, pygame.K_KP_ENTER, pygame.K_ESCAPE, pygame.K_TAB):
                self.finish_rename()
            elif e.key == pygame.K_BACKSPACE:
                names[self.editing] = names[self.editing][:-1]
            elif e.unicode and e.unicode.isprintable() and len(names[self.editing]) < 12:
                names[self.editing] += e.unicode
            return
        if e.type == pygame.KEYDOWN:
            if e.key == pygame.K_ESCAPE:
                self.app.goto(TitleScene(self.app))
            elif e.key == pygame.K_UP:
                self.focus = (self.focus - 1) % self.nrows()
            elif e.key in (pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % self.nrows()
            elif e.key == pygame.K_LEFT:
                self.adjust(self.focus, -1)
            elif e.key == pygame.K_RIGHT:
                self.adjust(self.focus, 1)
            elif e.key == pygame.K_F2 and self.TOP_ROWS <= self.focus < self.nrows() - 1:
                self.editing = self.focus - self.TOP_ROWS
            elif e.key == pygame.K_F3 and self.TOP_ROWS <= self.focus < self.nrows() - 1:
                self.recolor(self.focus - self.TOP_ROWS)
            elif e.key in (pygame.K_RETURN, pygame.K_KP_ENTER):
                self.start()
            elif e.key == pygame.K_SPACE:
                if self.focus == self.nrows() - 1:
                    self.start()
                else:
                    self.adjust(self.focus, 1)
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            self.finish_rename()
            for bid, rect in self.rows:
                if rect.collidepoint(e.pos):
                    kind = bid[0]
                    if kind == "adj":
                        self.focus = bid[1]
                        self.adjust(bid[1], bid[2])
                    elif kind == "name":
                        self.editing = bid[1]
                        self.focus = self.TOP_ROWS + bid[1]
                    elif kind == "color":
                        self.recolor(bid[1])
                    elif kind == "start":
                        self.start()
                    elif kind == "back":
                        self.app.goto(TitleScene(self.app))
                    break

    def update(self, dt):
        pass

    def draw_field_preview(self, dst, style):
        panel = pygame.Rect(90, 466, 470, 214)
        ui.panel(dst, panel, PANEL, EDGE, 10)
        ui.text(dst, "SAMPLE FIELD" if style == "Random" else "TERRAIN PREVIEW",
                (panel.x + 20, panel.y + 14), 13, ACCENT, bold=True)
        ui.text(dst, style, (panel.right - 20, panel.y + 14), 13, INK_DIM, bold=True, anchor="topright")
        rect = pygame.Rect(panel.x + 20, panel.y + 40, panel.w - 40, 110)
        if self.preview_style != style:
            theme = "Meadow" if style == "Random" else style
            rng = np.random.default_rng(147)
            sky = make_background(theme, rng, w=rect.w, h=240, sun=False, tod="day")
            self.preview = pygame.transform.smoothscale(sky, rect.size)
            heights = gen_heights(theme, rect.w, H, rng)
            points = [(x, int(heights[x] * rect.h / H)) for x in range(0, rect.w, 3)]
            points.append((rect.w - 1, int(heights[-1] * rect.h / H)))
            palette = STYLES[theme]
            pygame.draw.polygon(self.preview, palette["strata"][0], points + [(rect.w, rect.h), (0, rect.h)])
            pygame.draw.lines(self.preview, palette["crust"], False, points, 3)
            self.preview_style = style
        dst.blit(self.preview, rect)
        pygame.draw.rect(dst, EDGE, rect, 1)
        ui.text(dst, FIELD_NOTES[style], (rect.x, rect.bottom + 10), 15, INK)
        ui.text(dst, "Daylight and weather vary by round.", (rect.x, rect.bottom + 34), 14, INK_DIM)

    def draw(self, dst):
        self.rows = []
        mouse = self.app.mouse
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        ui.text(dst, "New Game", (90, 36), 42, INK, serif=True)
        ui.text(dst, "Set the field, then name and paint each crew.", (92, 94), 16, INK_DIM)
        c = self.cfg
        style = "Random" if c["style"] == 0 else STYLE_NAMES[c["style"] - 1]
        teams = "Off (free for all)" if not c["teams"] else "%d teams" % c["teams"]
        vals = [("Players", str(c["n"])), ("Rounds", str(c["rounds"]) if c["rounds"] else "Endless"), ("Ground", style),
                ("Teams", teams), ("Aim help", AIM_HELP[c["aim"]]), ("Screen edges", "Wrap" if c["wrap"] else "Open")]
        for i, (label, v) in enumerate(vals):
            stepper(dst, mouse, self.rows, i, self.focus == i, label, v, 126 + i * 56)
        self.draw_field_preview(dst, style)
        ui.text(dst, "CREWS", (640, 126), 13, ACCENT, bold=True)
        ui.text(dst, "click a name to rename (F2) · click the tank to repaint (F3)", (1190, 127), 12, INK_DIM,
                anchor="topright")
        for i in range(c["n"]):
            row = self.TOP_ROWS + i
            y = 148 + i * 72
            focus = self.focus == row
            r = pygame.Rect(640, y, 550, 62)
            ui.panel(dst, r, PANEL_HI if focus else PANEL, ACCENT if focus else EDGE, 10, 2 if focus else 1)
            col = PALETTE[c["colors"][i]][0]
            sw = pygame.Rect(r.x + 8, r.y + 6, 62, 50)
            if sw.collidepoint(mouse):
                pygame.draw.rect(dst, (58, 66, 96), sw, border_radius=8)
            ui.draw_tank_icon(dst, sw.centerx, sw.bottom - 4, col, 1.4, 50)
            self.rows.append((("color", i), sw))
            nr = pygame.Rect(r.x + 78, r.y + 12, 190, 38)
            editing = self.editing == i
            if editing or nr.collidepoint(mouse):
                pygame.draw.rect(dst, (12, 14, 22) if editing else (40, 46, 66), nr, border_radius=6)
            if editing:
                pygame.draw.rect(dst, ACCENT, nr, 1, border_radius=6)
            name = c["names"][i] + ("▌" if editing and int(time.time() * 2) % 2 == 0 else "")
            ui.text(dst, name, (nr.x + 8, nr.centery), 20, col, bold=True, anchor="midleft",
                    max_width=nr.w - 16)
            self.rows.append((("name", i), nr))
            if c["teams"] and c["n"] > c["teams"]:
                tm = i % c["teams"]
                ui.text(dst, TEAM_NAMES[tm], (r.x + 300, r.centery), 13, TEAM_COLORS[tm], bold=True, anchor="midright")
            kb = pygame.Rect(r.right - 236, r.y + 12, 222, 38)
            hov = kb.collidepoint(mouse)
            kind = KINDS[c["kinds"][i]]
            pygame.draw.rect(dst, (66, 74, 104) if hov else (46, 52, 74), kb, border_radius=8)
            ui.arrow(dst, (kb.x + 16, kb.centery), INK_DIM, -1)
            ui.arrow(dst, (kb.right - 16, kb.centery), INK_DIM, 1)
            ui.text(dst, kind, kb.center, 17, GOOD if kind == "Human" else INK, bold=True, anchor="center",
                    max_width=kb.w - 56)
            self.rows.append((("adj", row, -1), pygame.Rect(kb.x, kb.y, 40, kb.h)))
            self.rows.append((("adj", row, 1), pygame.Rect(kb.x + 40, kb.y, kb.w - 40, kb.h)))
        sb = ui.Button((W - 90 - 260, H - 92, 260, 58), "Start Battle", "start", primary=True, size=22)
        sb.focus = self.focus == self.nrows() - 1
        sb.draw(dst, mouse)
        bb = ui.Button((W - 90 - 260 - 180, H - 92, 160, 58), "Back", "back")
        bb.draw(dst, mouse)
        self.rows.append((("start",), sb.rect))
        self.rows.append((("back",), bb.rect))
        ui.text(dst, "↑↓ choose · ←→ change · Enter start · Esc back", (90, H - 62), 14, INK_DIM, anchor="midleft")


# ====================================================================== game
class GameScene:
    battle_type = Battle
    practice = False
    practice_card = None
    round_over_card = pygame.Rect(W // 2 - 300, 155, 600, 150)

    def __init__(self, app, match, online=None):
        self.app = app
        self.match = match
        self.online = online            # online.Session, or None for a game on this machine
        self.rng = np.random.default_rng(int(time.time()) if not app.selftest else 99)
        self.pause = None
        self.battle = None
        self.waiting = False            # online: until the leader's round message arrives
        self.wait_bg = None
        if online is None:
            self.start_round()
        else:
            self.waiting = True
            self.reset_turn_state()
            self.banner_t = 0.0

    def reset_turn_state(self):
        self.ai_job = None
        self.ai_dec = None
        self.ai_wait = 0.0
        self.dragging = False
        self.warp_armed = False
        self.held = set()
        self.preview_key = None
        self.preview_pts = []
        self.preview_hit = None
        self.turn_seen = -1
        self.turn_banner_t = 0.0
        self.over_handled = False
        self.buttons = {}
        self.arsenal = None
        self.shot = None
        self.impact = None
        self.impact_t = 0.0
        self.shot_log = deque(maxlen=6)
        self.shot_log_open = False
        self.shot_log_button = None
        self.vitals = [(t.hp, t.shield) for t in self.battle.tanks] if self.battle is not None else []
        self.hit_pulses = {}
        self.trace_key_down = False

    def control(self, tank):
        """Who plays this tank's turn: 'human' (this keyboard), 'ai' (run here) or 'remote'."""
        if self.online is not None:
            return self.online.control(tank.player)
        return "ai" if tank.player.is_ai else "human"

    def pick_conditions(self, style):
        s = self.app.settings
        if self.app.selftest:
            return [("night", "rain"), ("day", "snow"), ("dusk", None)][self.match.round_no % 3]
        tod = TIMES[int(self.rng.choice(3, p=[0.35, 0.37, 0.28]))]
        weather = None
        if s.get("weather", True):
            odds = {"Meadow": (0.3, 0.0), "Rust Canyon": (0.1, 0.0), "Spires": (0.2, 0.2),
                    "Mesa": (0.12, 0.0), "Frost Dunes": (0.0, 0.6), "Glass Basin": (0.20, 0.0),
                    "Twin Summits": (0.14, 0.16), "Tidal Steps": (0.45, 0.0)}[style]
            r = self.rng.random()
            weather = "rain" if r < odds[0] else ("snow" if r < odds[0] + odds[1] else None)
        return tod, weather

    def start_round(self, style=None, tod=None, weather=None, seed=None):
        """New field. Online, the leader's machine chose style, conditions and seed for everyone."""
        m = self.match
        if style is None:
            style = m.style if m.style != "Random" else STYLE_NAMES[int(self.rng.integers(len(STYLE_NAMES)))]
            if self.app.selftest:
                style = STYLE_NAMES[m.round_no % len(STYLE_NAMES)]
            tod, weather = self.pick_conditions(style)
        if any(m.flags.values()) or any(p.god for p in m.players):
            m.cheat_rounds.add(m.round_no + 1)   # toggles still on count as cheating
        if seed is None:
            seed = int(self.rng.integers(1 << 30))
        self.battle = self.battle_type(m, style, seed, self.app.sound, fast=self.app.fast, tod=tod,
                                       weather=weather, shake_on=self.app.settings.get("shake", True),
                                       reduced_blasts=self.app.settings.get("reduced_blasts", False))
        self.battle.sync = self.online
        self.waiting = False
        self.reset_turn_state()
        cond = {"day": "Day", "dusk": "Dusk", "night": "Night"}[tod]
        if weather:
            cond += ", " + weather
        self.banner = (m.round_label(), "%s  ·  %s" % (style, cond))
        self.banner_t = 2.4 if not self.app.fast else 0.3
        self.app.sound.play("round", 0.6)

    # -------------------------------------------------------------- input
    def human_turn(self):
        b = self.battle
        return (b is not None and not self.waiting and b.phase == "aim" and self.pause is None
                and not self.shot_log_open and self.control(b.cur) == "human")

    def handle(self, e):
        if e.type == pygame.WINDOWFOCUSLOST or (e.type == pygame.KEYUP and e.key == pygame.K_v):
            self.trace_key_down = False
        if self.online is not None and e.type in (pygame.KEYDOWN, pygame.MOUSEBUTTONDOWN):
            self.online.activity()          # an away player is back
        if self.pause:
            act = self.pause.handle(e)
            if act:
                self.pause_action(act)
            return
        if self.arsenal is not None:
            if self.human_turn():
                if self.arsenal.handle(e, self.battle):
                    self.arsenal = None
                return
            self.arsenal = None
        if self.shot_log_open:
            if ((e.type == pygame.KEYDOWN and e.key == pygame.K_ESCAPE)
                    or (e.type == pygame.MOUSEBUTTONDOWN and e.button == 1
                        and self.shot_log_rects()[1].collidepoint(e.pos))):
                self.shot_log_open = False
            return
        if self.battle is not None and not self.waiting:
            if ((e.type == pygame.KEYDOWN and e.key == pygame.K_F2)
                    or (e.type == pygame.MOUSEBUTTONDOWN and e.button == 1
                        and self.shot_log_button is not None and self.shot_log_button.collidepoint(e.pos))):
                self.shot_log_open = True
                self.dragging = False
                self.held.clear()
                self.app.sound.play("click", 0.5)
                return
        if e.type == pygame.KEYDOWN and e.key == pygame.K_ESCAPE:
            self.pause = PauseMenu(self.app)
            self.dragging = False
            return
        if e.type == pygame.KEYDOWN and e.key == pygame.K_v:
            if not self.trace_key_down:
                self.trace_key_down = True
                visible = not self.app.settings["shot_trail"]
                self.app.settings["shot_trail"] = visible
                store.save_settings(self.app.settings)
                self.app.toast("Shot trail shown" if visible else "Shot trail hidden", "")
            return
        if e.type == pygame.KEYDOWN and e.key in (pygame.K_LEFT, pygame.K_RIGHT):
            self.held.add(e.key)
        elif e.type == pygame.KEYUP and e.key in (pygame.K_LEFT, pygame.K_RIGHT):
            self.held.discard(e.key)
        b = self.battle
        if b is None or self.waiting:
            return
        if self.warp_armed and e.type == pygame.MOUSEBUTTONDOWN and e.button == 1 and e.pos[1] > HUD_H:
            self.warp_armed = False
            b.teleport(b.cur, e.pos[0], e.pos[1])
            return
        if not self.human_turn():
            return
        t = b.cur
        if e.type == pygame.KEYDOWN:
            mods = e.mod
            fine = self.match.flags.get("eagle") and mods & pygame.KMOD_SHIFT
            step = 0.1 if fine else (5 if mods & pygame.KMOD_CTRL else 1)
            k = e.key
            snap = (lambda v: round(v, 1)) if fine else round
            if k == pygame.K_LEFT:
                t.angle = min(180.0, snap(t.angle) + step)
            elif k == pygame.K_RIGHT:
                t.angle = max(0.0, snap(t.angle) - step)
            elif k == pygame.K_UP:
                t.power = min(100.0, snap(t.power) + step)
            elif k == pygame.K_DOWN:
                t.power = max(5.0, snap(t.power) - step)
            elif k == pygame.K_PAGEUP:
                t.power = min(100.0, round(t.power) + 10)
            elif k == pygame.K_PAGEDOWN:
                t.power = max(5.0, round(t.power) - 10)
            elif k in (pygame.K_SPACE, pygame.K_RETURN, pygame.K_KP_ENTER):
                b.fire()
            elif k == pygame.K_e:
                self.open_arsenal()
            elif k == pygame.K_TAB:
                b.cycle_weapon(-1 if mods & pygame.KMOD_SHIFT else 1)
                self.app.sound.play("click", 0.5)
            elif pygame.K_0 <= k <= pygame.K_9:
                i = (k - pygame.K_1) % 10
                if i < len(WEAPON_KEYS):
                    b.set_weapon(WEAPON_KEYS[i])
                    self.app.sound.play("click", 0.5)
            elif k == pygame.K_b:
                b.use_shield()
            elif k == pygame.K_h:
                b.use_repair()
            elif k == pygame.K_k:
                b.use_magnet()
        elif e.type == pygame.MOUSEBUTTONDOWN:
            if e.button == 1:
                for bid, rect in self.buttons.items():
                    if rect.collidepoint(e.pos):
                        self.hud_click(bid)
                        return
                if e.pos[1] > HUD_H:
                    self.dragging = True
                    self.aim_at(e.pos)
            elif e.button == 3:
                b.fire()
        elif e.type == pygame.MOUSEMOTION and self.dragging:
            self.aim_at(e.pos)
        elif e.type == pygame.MOUSEBUTTONUP and e.button == 1:
            self.dragging = False
        elif e.type == pygame.MOUSEWHEEL:
            t.power = max(5.0, min(100.0, round(t.power) + e.y))

    def aim_at(self, pos):
        t = self.battle.cur
        px, py = t.pivot()
        dx, dy = pos[0] - px, py - pos[1]
        ang = math.degrees(math.atan2(dy, dx))
        if ang < 0:
            ang = 180.0 if ang < -90 else 0.0
        t.angle = float(round(ang))
        t.power = float(max(5, min(100, round(math.hypot(dx, dy) / 3.2))))

    def open_arsenal(self):
        self.arsenal = Arsenal(self.battle.cur)
        self.dragging = False
        self.warp_armed = False
        self.held.clear()
        self.app.sound.play("click", 0.5)

    def update_impact(self, dt):
        self.impact_t -= dt
        b = self.battle
        self.hit_pulses = {i: (left - dt, col) for i, (left, col) in self.hit_pulses.items() if left > dt}
        vitals = [(t.hp, t.shield) for t in b.tanks]
        for i, ((old_hp, old_shield), (hp, shield)) in enumerate(zip(self.vitals, vitals)):
            if hp < old_hp:
                self.hit_pulses[i] = (0.43, (255, 144, 103))
            elif shield != old_shield:
                self.hit_pulses[i] = (0.43, (134, 222, 255))
        self.vitals = vitals

        if self.shot is not b.last_fire:
            self.shot = b.last_fire
            self.impact = None
            self.impact_t = 0.0
        if self.shot is None or self.impact is not None or b.phase not in ("aim", "over"):
            return
        weapon, shooter, before = self.shot
        damage = shields = knockouts = restored = 0
        for (hp, shield), t in zip(before, b.tanks):
            damage += max(0, hp - t.hp)
            shields += max(0, shield - t.shield)
            restored += max(0, t.shield - shield)
            knockouts += hp > 0 and t.hp == 0
        result = []
        if damage:
            result.append(f"{damage} damage")
        if shields:
            result.append(f"{shields} absorbed by shields")
        if restored:
            result.append(f"+{restored} shielding")
        if knockouts:
            result.append(f"{knockouts} KO")
        self.impact = weapon, "  ·  ".join(result) or "No tank damage"
        self.impact_t = 3.3
        self.shot_log.append((weapon, shooter, self.impact[1]))

    def draw_hit_pulses(self, dst):
        b = self.battle
        ox, oy = b.shake_offset()
        for i, (left, col) in self.hit_pulses.items():
            x, y = b.tanks[i].center()
            x, y = round(x + ox), round(y + oy)
            strength = left / 0.43
            radius = int(17 + 18 * (1.0 - strength))
            glow = ui.shade(col, 0.43 + 0.57 * strength)
            rect = pygame.Rect(x - radius, y - radius, 2 * radius, 2 * radius)
            for quadrant in range(4):
                start = math.pi * (0.16 + quadrant / 2)
                pygame.draw.arc(dst, glow, rect, start, start + math.pi * 0.23, 2)

    def hud_click(self, bid):
        b = self.battle
        t = b.cur
        if bid == "arsenal":
            self.open_arsenal()
            return
        self.app.sound.play("click", 0.5)
        if bid == "fire":
            b.fire()
        elif bid == "a-":
            t.angle = max(0.0, round(t.angle) - 1)
        elif bid == "a+":
            t.angle = min(180.0, round(t.angle) + 1)
        elif bid == "p-":
            t.power = max(5.0, round(t.power) - 1)
        elif bid == "p+":
            t.power = min(100.0, round(t.power) + 1)
        elif bid == "w-":
            b.cycle_weapon(-1)
        elif bid == "w+":
            b.cycle_weapon(1)
        elif bid == "shield":
            b.use_shield()
        elif bid == "repair":
            b.use_repair()
        elif bid == "lodestone":
            b.use_magnet()

    def pause_action(self, act):
        if act in ("new", "title", "quit") and self.online is not None:
            self.online.close()             # the others see us leave; the computer takes our tank
            self.app.online = None
        if act == "resume":
            self.pause = None
        elif act == "new":
            self.app.goto(SetupScene(self.app))
        elif act == "title":
            self.app.goto(TitleScene(self.app))
        elif act == "quit":
            self.app.running = False

    # -------------------------------------------------------------- update
    def update(self, dt):
        if self.online is not None:
            self.online.pump_game(self)     # online games go on behind the pause menu
            if self.battle is None or self.waiting or self.online.frozen():
                return                      # frozen: link down, or a snapshot is on its way
        elif self.pause or self.shot_log_open:
            return
        b = self.battle
        if self.match.flags.get("money"):
            for p in self.match.players:
                if not p.is_ai and p.money < 900_000:
                    p.money = 999_999
        self.banner_t -= dt
        if b.phase == "flight" and self.control(b.cur) == "human":
            b.steer = (pygame.K_LEFT in self.held) - (pygame.K_RIGHT in self.held)
            if self.online is not None:
                self.online.steer(b, b.steer)
        b.update(dt)
        self.update_impact(dt)
        if self.arsenal is not None and not self.human_turn():
            self.arsenal = None
        if b.turns != self.turn_seen and b.phase == "aim":
            self.turn_seen = b.turns
            self.turn_banner_t = 1.3 if not self.app.fast else 0.1
            self.held.clear()
        self.turn_banner_t -= dt
        if b.phase == "aim" and self.control(b.cur) == "ai" and self.banner_t < 1.2:
            self.update_ai(dt)
        elif b.phase != "aim":
            self.ai_job = None
            self.ai_dec = None
        if b.phase == "over" and not self.over_handled:
            if b.over_t > (3.2 if not self.app.fast else 0.4):
                self.over_handled = True
                self.round_done()

    def update_ai(self, dt):
        b = self.battle
        t = b.cur
        fast = self.app.fast
        if self.ai_dec is None:
            if self.ai_job is None:
                self.ai_job = ai.plan(b, t, self.rng, selftest=self.app.selftest)
                self.ai_wait = 0.6 if not fast else 0.0
            start = time.perf_counter()
            try:
                while fast or time.perf_counter() - start < 0.008:
                    r = next(self.ai_job)
                    if r is not None:
                        self.ai_dec = r
                        self.ai_job = None
                        for a in r.get("actions", []):
                            {"shield": b.use_shield, "repair": b.use_repair, "magnet": b.use_magnet}[a]()
                        if t.player.has(r["weapon"]):
                            t.weapon = r["weapon"]
                        break
            except StopIteration:
                self.ai_job = None
                self.ai_dec = {"weapon": "pebble", "angle": t.angle, "power": t.power}
            return
        d = self.ai_dec
        if fast:
            t.angle, t.power = float(d["angle"]), float(d["power"])
        else:
            t.angle += max(-90 * dt, min(90 * dt, d["angle"] - t.angle))
            t.power += max(-70 * dt, min(70 * dt, d["power"] - t.power))
        self.ai_wait -= dt
        tol = 0.01 if fast else 0.5
        if self.ai_wait <= 0 and abs(t.angle - d["angle"]) < tol and abs(t.power - d["power"]) < tol:
            t.angle, t.power = float(d["angle"]), float(d["power"])
            b.fire()
            self.ai_dec = None

    def round_done(self):
        m = self.match
        m.history.append((self.battle.style, self.battle.win_label))
        m.round_no += 1
        if m.finished():
            if self.online is not None:
                self.online.finish()
                self.app.online = None
            self.app.goto(ScoreScene(self.app, m))
            return
        if self.online is not None:     # shop on your own screen; the leader starts the round
            me = self.online.my_player()
            self.waiting = me is None
            if me is not None:
                self.online.shop_started()
                self.app.goto(ShopScene(self.app, m, [me], self))
            return
        for p in m.players:
            if p.is_ai:
                ai.shop(p, self.rng)
        humans = [p for p in m.players if not p.is_ai]
        if humans:
            self.app.goto(ShopScene(self.app, m, humans, self))
        else:
            self.start_round()

    # -------------------------------------------------------------- draw
    def aim_mode(self):
        if self.match.flags.get("eagle"):
            return 2
        return self.match.aim_help

    def update_preview(self):
        b = self.battle
        t = b.cur
        mode = self.aim_mode()
        weapon = self.arsenal.keys[self.arsenal.focus] if self.arsenal is not None else t.weapon
        key = (mode, weapon, round(t.angle, 1), round(t.power, 1), b.wind_eff, b.g, t.x, t.y, b.turns)
        if key == self.preview_key:
            return
        self.preview_key = key
        self.preview_pts = []
        self.preview_hit = None
        if mode == 0:
            return
        spec = WEAPON_BY_KEY[weapon]
        if spec[5] == "beam":
            mx, my = t.muzzle()
            x, y, hit = b.trace_beam(t, spec[6], mx, my, math.radians(t.angle))
            distance = math.hypot(x - mx, y - my)
            if distance > 0:
                limit = int(distance) if mode == 2 else min(185, int(distance))
                self.preview_pts = [(round(mx + (x - mx) * p / distance),
                                     round(my + (y - my) * p / distance))
                                    for p in range(0, limit, 12)]
                if mode == 2 and (hit or (0 <= x < W and HUD_H <= y < H)):
                    self.preview_hit = round(x), round(y)
            return
        xs, ys, i, hit = b.trace(t, t.angle, t.power, t_max=16.0, dt=1 / 30, weapon=weapon)
        n = i + 1 if mode == 2 else min(i + 1, 17)
        self.preview_pts = [(int(xs[j]), int(ys[j])) for j in range(0, n)]
        if mode == 2 and hit:
            self.preview_hit = (int(xs[i]), int(ys[i]))

    def online_note(self):
        """(title, line) while this machine's online game is frozen, else None."""
        s = self.online
        if s is None or not s.frozen():
            return None
        if s.reconnecting:
            dots = "." * (1 + int(time.time() * 3) % 3)
            return "Connection lost", "Reconnecting%s  (try %d)" % (dots, s.tries + 1)
        lead = s.leader()
        names = dict(zip(s.seats, s.names))
        if lead is not None and lead in names:
            return "Back online", "%s hands you the game at the next turn…" % names[lead]
        return "Back online", "Waiting for the others to come back…"

    def draw_note(self, dst, title, who):
        r = pygame.Rect(0, 0, 640, 120)
        r.center = (W // 2, H // 2 - 60)
        ui.panel(dst, r, PANEL, ACCENT_DK, 12, 2)
        ui.text(dst, title, (r.centerx, r.y + 18), 30, INK, anchor="midtop", serif=True)
        ui.text(dst, who, (r.centerx, r.y + 70), 16, INK_DIM, anchor="midtop")

    def draw_clock(self, dst, left, p):
        """The turn's countdown, under the HUD, for everyone."""
        secs = max(0, int(math.ceil(left)))
        urgent = secs <= 10
        r = pygame.Rect(0, 0, 132, 40)
        r.midtop = (W // 2, HUD_H + 8)
        ui.panel(dst, r, PANEL, BAD if urgent else EDGE, 10, 2)
        cx, cy = r.x + 24, r.centery
        frac = max(0.0, min(1.0, left / max(1, self.online.cfg.get("timer", 1))))
        pygame.draw.circle(dst, (14, 16, 26), (cx, cy), 12)
        if frac > 0:
            pygame.draw.arc(dst, BAD if urgent else p.color, (cx - 12, cy - 12, 24, 24), math.pi / 2,
                            math.pi / 2 + frac * 2 * math.pi, 4)
        ui.text(dst, "%d:%02d" % (secs // 60, secs % 60), (r.right - 14, cy), 24, BAD if urgent else INK,
                bold=True, anchor="midright")

    def draw_away(self, dst):
        """This machine's crew is away: the computer plays it until a key is pressed."""
        s = self.online
        back = s.my_seat() in s.want_back
        r = pygame.Rect(0, 0, 720, 64)
        r.midbottom = (W // 2, H - 14)
        ui.panel(dst, r, PANEL, ACCENT, 12, 2)
        if back:
            ui.text(dst, "Welcome back", (r.centerx, r.y + 10), 20, ACCENT, bold=True, anchor="midtop")
            ui.text(dst, "Your crew is yours again from the next turn.", (r.centerx, r.y + 38), 15, INK,
                    anchor="midtop")
        else:
            ui.text(dst, "You're away: the computer plays your crew", (r.centerx, r.y + 10), 20, ACCENT,
                    bold=True, anchor="midtop")
            ui.text(dst, "Press any key or click to take it back.", (r.centerx, r.y + 38), 15, INK, anchor="midtop")

    def draw_spectator(self, dst):
        s = self.online
        available = any(s.cpu_seat(pid) for pid in s.seats)
        detail = "You'll take over a CPU tank when one is ready." if available else "All tanks are occupied."
        r = pygame.Rect(0, 0, 500, 62)
        r.midbottom = (W // 2, H - 14)
        ui.panel(dst, r, PANEL, ACCENT, 12, 2)
        ui.text(dst, "Spectating", (r.centerx, r.y + 9), 19, ACCENT, bold=True, anchor="midtop")
        ui.text(dst, detail, (r.centerx, r.y + 36), 15, INK, anchor="midtop")

    def draw_waiting(self, dst):
        b = self.battle
        note = self.online_note()
        if b is None:
            if self.wait_bg is None:
                self.wait_bg = make_background("Meadow", np.random.default_rng(3), sun=False, tod="night")
            dst.blit(self.wait_bg, (0, 0))
            if self.match.round_no == 0:
                title, who = "Setting up the field", "Waiting for the first round…"
            else:
                title, who = "Supply depot", "Starting the round…"
        else:
            b.draw(dst)
            title = "Supply depot"
            names = self.online.waiting_for() if self.online else []
            who = ("Waiting for " + ", ".join(names) + " to finish shopping…") if names else "Starting the round…"
        if note:
            title, who = note
        r = pygame.Rect(0, 0, 640, 120)
        r.center = (W // 2, H // 2 - 60)
        ui.panel(dst, r, PANEL, ACCENT_DK, 12, 2)
        ui.text(dst, title, (r.centerx, r.y + 18), 30, INK, anchor="midtop", serif=True)
        ui.text(dst, who, (r.centerx, r.y + 70), 16, INK_DIM, anchor="midtop")
        if self.online is not None and self.online.my_seat() is None and not note:
            self.draw_spectator(dst)
        if self.pause:
            self.pause.draw(dst)

    def draw(self, dst):
        b = self.battle
        if b is None or self.waiting:
            self.draw_waiting(dst)
            return
        human = self.human_turn()
        b.draw(dst, show_aim=human and self.aim_mode() == 0, show_trace=self.app.settings["shot_trail"])
        if self.hit_pulses:
            self.draw_hit_pulses(dst)
        if human and self.aim_mode():
            self.update_preview()
            aim_color = weapon_color(self.preview_key[1])
            n = len(self.preview_pts)
            for j, (x, y) in enumerate(self.preview_pts):
                if y < HUD_H:
                    continue
                k = 1 - j / max(1, n) * 0.6
                pygame.draw.circle(dst, ui.lerp_col((107, 107, 131), aim_color, k), (x, y), 2)
            if self.preview_hit:
                hx, hy = self.preview_hit
                pygame.draw.circle(dst, aim_color, (hx, hy), 10, 2)
                pygame.draw.line(dst, aim_color, (hx - 14, hy), (hx + 14, hy), 1)
                pygame.draw.line(dst, aim_color, (hx, hy - 14), (hx, hy + 14), 1)
        if self.dragging and human:
            t = b.cur
            px, py = t.pivot()
            mx, my = self.app.mouse
            pygame.draw.line(dst, (255, 240, 200), (px, py), (mx, my), 1)
            ui.text(dst, "%d° · %d" % (round(t.angle), round(t.power)), (mx + 14, my - 10), 14,
                    (255, 240, 200), bold=True, anchor="midleft", shadow=True)
        if self.warp_armed:
            mx, my = self.app.mouse
            pygame.draw.circle(dst, (190, 220, 255), (mx, my), 16, 2)
            ui.text(dst, "click to warp", (mx, my + 22), 13, (190, 220, 255), anchor="midtop", shadow=True)
        self.draw_hud(dst)
        if self.banner_t > 0:
            r = pygame.Rect(0, 0, 500, 96)
            r.center = (W // 2, 190)
            ui.panel(dst, r, PANEL, ACCENT_DK, 12, 2)
            ui.text(dst, self.banner[0], (r.centerx, r.y + 14), 30, INK, anchor="midtop", serif=True)
            ui.text(dst, self.banner[1], (r.centerx, r.y + 58), 17, ACCENT, bold=True, anchor="midtop")
        elif self.turn_banner_t > 0 and b.phase == "aim":
            p = b.cur.player
            label = "Your turn" if self.online is not None and self.control(b.cur) == "human" else "%s's turn" % p.name
            y = 150 if self.online is not None and self.online.turn_left() is not None else 120   # under the clock
            ui.text(dst, label, (W // 2, y), 30, p.color, bold=True, anchor="center", shadow=True)
        if b.phase == "over":
            self.draw_round_over(dst)
        self.draw_combat_feedback(dst)
        if self.online is not None:
            left = self.online.turn_left()
            if left is not None:
                self.draw_clock(dst, left, b.cur.player)
            me = self.online.my_player()
            if me is None and not self.online.frozen():
                self.draw_spectator(dst)
            elif me is not None and me.away and not self.online.frozen():
                self.draw_away(dst)
            note = self.online_note()
            if note:
                dst.blit(ui.dim_overlay((W, H), 110), (0, 0))
                self.draw_note(dst, *note)
        if self.arsenal is not None and human:
            self.arsenal.draw(dst, b.cur, self.app.mouse)
        if self.shot_log_open:
            self.draw_shot_log(dst)
        if self.pause:
            self.pause.draw(dst)

    def draw_round_over(self, dst):
        b = self.battle
        r = self.round_over_card
        ui.panel(dst, r, PANEL, ACCENT, 14, 2)
        if b.win_label:
            verb = "hold" if b.win_label.startswith("Team") else "holds"
            ui.text(dst, "%s %s the ridge" % (b.win_label, verb), (r.centerx, r.y + 22), 32, b.win_color,
                    anchor="midtop", serif=True)
            ui.text(dst, "Survivor bonus %s" % money(SURVIVOR_BONUS), (r.centerx, r.y + 72), 17, INK, anchor="midtop")
        else:
            ui.text(dst, "No one is left standing", (r.centerx, r.y + 22), 32, INK, anchor="midtop", serif=True)
        nxt = "Final standings next" if self.match.finished(after_current=True) else "Supply depot next"
        ui.text(dst, nxt, (r.centerx, r.y + 108), 14, INK_DIM, anchor="midtop")

    def draw_hud(self, dst):
        b = self.battle
        t = b.cur
        p = t.player
        human = self.human_turn()
        aiming = human and self.arsenal is None
        mouse = self.app.mouse
        flags = self.match.flags
        self.buttons = {}
        dst.fill(PANEL, (0, 0, W, HUD_H))
        line = W
        left = self.online.turn_left() if self.online is not None else None
        if left is not None:            # the coloured line under the HUD runs down with the clock
            line = int(W * max(0.0, min(1.0, left / max(1, self.online.cfg.get("timer", 1)))))
            dst.fill((44, 50, 70), (0, HUD_H - 3, W, 3))
        dst.fill(p.color, (0, HUD_H - 3, line, 3))
        for x in (282, 562, 822, 1002, 1134):
            dst.fill((44, 50, 70), (x, 8, 1, HUD_H - 18))

        def small_btn(bid, rect, label, enabled=True, glyph=None, direction=0):
            rect = pygame.Rect(rect)
            hov = enabled and rect.collidepoint(mouse)
            fill = (70, 80, 112) if hov else ((46, 52, 74) if enabled else (32, 34, 46))
            pygame.draw.rect(dst, fill, rect, border_radius=6)
            ink = INK if enabled else (100, 104, 120)
            if direction:
                ui.arrow(dst, rect.center, ink, direction)
            elif glyph:
                draw_glyph(dst, glyph, rect.x + 16, rect.centery, 0.5)
                ui.text(dst, label, (rect.right - 8, rect.centery), 14, ink, bold=True, anchor="midright")
            else:
                ui.text(dst, label, rect.center, 14, ink, bold=True, anchor="center")
            if enabled:
                self.buttons[bid] = rect

        # A: who
        pygame.draw.circle(dst, p.color, (22, 21), 8)
        if p.team is not None:
            pygame.draw.circle(dst, TEAM_COLORS[p.team], (22, 21), 9, 2)
        kind = driver_label(p)
        if p.team is not None:
            kind = TEAM_NAMES[p.team] + " · " + kind
        ui.text(dst, p.name, (38, 9), 20, p.color, bold=True,
                max_width=224 - ui.font(12, True).size(kind)[0])
        ui.text(dst, kind, (272, 12), 12, INK_DIM, bold=True, anchor="topright")
        bar = pygame.Rect(14, 40, 120, 12)
        dst.fill((12, 12, 18), bar.inflate(2, 2))
        hc = (110, 220, 110) if t.hp > 60 else ((240, 200, 70) if t.hp > 30 else (240, 80, 70))
        if p.god:
            hc = (255, 210, 90)
        dst.fill(hc, (bar.x, bar.y, int(bar.w * t.hp / TANK_MAX_HP), bar.h))
        if t.shield > 0:
            dst.fill((150, 220, 255), (bar.x, bar.bottom + 2, int(bar.w * t.shield / SHIELD_HP), 3))
        ui.text(dst, "%d" % t.hp, (140, 46), 15, INK, bold=True, anchor="midleft")
        if self.practice:
            cash = "Practice"
        elif flags.get("money") and not p.is_ai:
            cash = "∞"
        else:
            cash = money(p.money) if p.money < 100_000 else "$%dk" % (p.money // 1000)
        ui.text(dst, cash, (272, 46), 17, ACCENT, bold=True, anchor="midright")

        # B: angle / power
        fine = flags.get("eagle")
        ui.text(dst, "ANGLE", (296, 7), 11, INK_DIM, bold=True)
        small_btn("a+", (292, 25, 26, 30), "", aiming, direction=-1)
        ui.text(dst, ("%.1f°" if fine else "%d°") % (t.angle if fine else round(t.angle)), (345, 40),
                15 if fine else 21, INK, bold=True, anchor="center")
        small_btn("a-", (372, 25, 26, 30), "", aiming, direction=1)
        ui.text(dst, "POWER", (410, 7), 11, INK_DIM, bold=True)
        small_btn("p-", (406, 25, 24, 30), "−", aiming)
        pb = pygame.Rect(434, 29, 90, 22)
        dst.fill((12, 12, 18), pb)
        fw = int(pb.w * t.power / 100)
        dst.fill(ACCENT_DK, (pb.x, pb.y, fw, pb.h))
        dst.fill(ACCENT, (pb.x, pb.y, fw, 6))
        ui.text(dst, ("%.1f" % t.power) if fine else ("%d" % round(t.power)), pb.center, 15, INK, bold=True,
                anchor="center", shadow=True)
        small_btn("p+", (528, 25, 24, 30), "+", aiming)

        # C: weapon
        ui.text(dst, "WEAPON", (574, 7), 11, INK_DIM, bold=True)
        ui.text(dst, "E  Arsenal", (814, 7), 11, INK_DIM, anchor="topright")
        small_btn("w-", (568, 25, 26, 30), "", aiming, direction=-1)
        small_btn("w+", (790, 25, 26, 30), "", aiming, direction=1)
        spec = WEAPON_BY_KEY[t.weapon]
        role, col = WEAPON_ROLES[t.weapon]
        chip = pygame.Rect(598, 21, 188, 39)
        hovering = human and (chip.collidepoint(mouse) or self.arsenal is not None)
        ui.panel(dst, chip, PANEL_HI if hovering else (28, 33, 47), col if hovering else (51, 58, 81), 7)
        dst.blit(weapon_badge(t.weapon, 31), (chip.x + 4, chip.y + 4))
        cnt = p.count(t.weapon)
        cw = 17 if cnt == "∞" else ui.font(14, True).size("×" + cnt)[0]
        ui.text(dst, spec[1], (chip.x + 42, chip.y + 5), 15, INK, bold=True, max_width=chip.w - 56 - cw)
        ui.text(dst, role, (chip.x + 42, chip.bottom - 15), 10, col, max_width=chip.w - 52)
        if cnt == "∞":
            cx, cy = chip.right - 13, chip.y + 13
            points = [(-6, -3), (-4, -3), (4, 3), (6, 3), (8, 0), (6, -3), (4, -3),
                      (-4, 3), (-6, 3), (-8, 0)]
            pygame.draw.lines(dst, col, True, [(cx + x, cy + y) for x, y in points], 2)
        else:
            ui.text(dst, "×" + cnt, (chip.right - 7, chip.y + 5), 14, col, bold=True, anchor="topright")
        if human:
            self.buttons["arsenal"] = chip

        # D: items
        ui.text(dst, "ITEMS  B·H·K", (830, 7), 11, INK_DIM, bold=True)
        ui.text(dst, "chute ×%d" % p.inv.get("chute", 0), (996, 7), 11, (170, 176, 196), anchor="topright")
        small_btn("shield", (828, 25, 54, 30), str(p.inv.get("shield", 0)),
                  aiming and p.inv.get("shield", 0) > 0 and t.shield < SHIELD_HP, glyph="shield")
        small_btn("repair", (886, 25, 54, 30), str(p.inv.get("repair", 0)),
                  aiming and p.inv.get("repair", 0) > 0 and t.hp < TANK_MAX_HP, glyph="repair")
        small_btn("lodestone", (944, 25, 54, 30), str(p.inv.get("lodestone", 0)),
                  aiming and p.inv.get("lodestone", 0) > 0 and not t.magnet, glyph="lodestone")

        # E: wind and round
        ui.text(dst, "WIND", (1012, 7), 11, INK_DIM, bold=True)
        if not self.practice:
            ui.text(dst, self.match.round_label(compact=True), (1126, 7), 11, INK_DIM,
                    bold=True, anchor="topright")
        if self.match.wrap_edges:
            for x, direction in ((7, 1), (W - 7, -1)):
                pygame.draw.lines(dst, (122, 232, 203), False,
                                  [(x, HUD_H + 33), (x + 7 * direction, HUD_H + 39), (x, HUD_H + 45)], 2)
        cx, cy = 1068, 34
        w = b.wind_eff
        if abs(w) < 0.5:
            label = "no air" if flags.get("moon") else ("still" if flags.get("nowind") else "calm")
            ui.text(dst, label, (cx, cy), 16, INK, bold=True, anchor="center")
        else:
            ln = 10 + abs(w) * 4.4
            d = 1 if w > 0 else -1
            col = ui.lerp_col((150, 220, 255), (255, 110, 80), abs(w) / MAX_WIND)
            x0, x1 = cx - d * ln / 2, cx + d * ln / 2
            pygame.draw.line(dst, col, (x0, cy), (x1, cy), 4)
            pygame.draw.polygon(dst, col, [(x1 + d * 8, cy), (x1 - d * 2, cy - 7), (x1 - d * 2, cy + 7)])
            ui.text(dst, "%d %s" % (abs(round(w)), "→" if w > 0 else "←"), (cx, 55), 13, INK, bold=True,
                    anchor="center")

        # F: fire
        if b.phase == "aim" and (p.is_ai or (self.online is not None and self.online.computer_plays(p))):
            ui.text(dst, "thinking…", (1207, 33), 16, INK_DIM, anchor="center")
        elif b.phase == "aim" and self.control(t) == "remote":
            ui.text(dst, "their turn", (1207, 33), 16, INK_DIM, anchor="center")
        else:
            fb = ui.Button((1144, 10, 126, 46), "FIRE", "fire", primary=True, size=22, enabled=aiming)
            fb.draw(dst, mouse)
            if aiming:
                self.buttons["fire"] = fb.rect

        # status line under the HUD: active cheats, mute, steering hint
        on = [n for n, f in (("gold rain", "money"), ("eagle eye", "eagle"), ("still air", "nowind"),
                             ("floaty", "floaty"), ("lunacy", "moon"), ("spectra", "rainbow")) if flags.get(f)]
        on += ["ironclad: " + q.name for q in self.match.players if q.god]
        if on:
            ui.text(dst, "CHEATS  " + " · ".join(on), (W - 12, HUD_H + 8), 13, (255, 200, 110), bold=True,
                    anchor="topright", shadow=True)
        if self.app.sound.muted:
            ui.text(dst, "sound off (M)", (12, HUD_H + 8), 13, (246, 242, 230), shadow=True)
    def combat_card_rect(self):
        """Prefer the top right. Leave the hulls and labels clear even on high ground."""
        b = self.battle
        blocked = list(b.tank_display_rects(*b.shake_offset()))
        blocked += [self.app.toast_rect(i) for i in range(len(self.app.toasts))]
        if self.practice_card is not None:
            blocked.append(self.practice_card)
        if b.phase == "over":
            blocked.append(self.round_over_card)
        for y in range(HUD_H + 35, H - 62, 68):
            for x in (W - 386, 12):
                r = pygame.Rect(x, y, 374, 62)
                if r.collidelist(blocked) == -1:
                    return r
        return None

    def draw_combat_feedback(self, dst):
        b = self.battle
        self.shot_log_button = None
        if self.impact_t > 0 and b.phase in ("aim", "over"):
            weapon, label = self.impact
        elif b.last_fire is not None and b.phase in ("flight", "settle"):
            weapon = b.last_fire[0]
            if any(p.kind == "guided" and not p.dead for p in b.projectiles):
                label = "Hold Left or Right to steer" if self.control(b.cur) == "human" else "Guided shell in flight"
            elif b.phase == "settle":
                label = "Resolving impact"
            else:
                label = "In flight"
        else:
            weapon = b.cur.weapon
            label = WEAPON_BY_KEY[weapon][2]
        r = self.combat_card_rect()
        if r is None:
            return
        col = weapon_color(weapon)
        button_label = "Shot log · F2"
        button_width = ui.font(12, True).size(button_label)[0] + 18
        button = ui.Button((r.right - button_width - 6, r.y + 4, button_width, 24),
                           button_label, "shot_log", size=12)
        ui.panel(dst, r, PANEL, ui.shade(col, 0.55), 9)
        dst.blit(weapon_badge(weapon, 32), (r.x + 9, r.y + 15))
        ui.text(dst, WEAPON_BY_KEY[weapon][1], (r.x + 49, r.y + 8), 15, col, bold=True,
                max_width=button.rect.left - r.x - 55)
        lines = ui.wrap(label, 14, r.w - 59)
        for i, line in enumerate(lines):
            ui.text(dst, line, (r.x + 49, r.y + (32 if len(lines) == 1 else 27) + 16 * i), 14, INK)
        button.draw(dst, self.app.mouse)
        self.shot_log_button = button.rect

    def shot_log_rects(self):
        panel = pygame.Rect(0, 0, 728, 99 + max(1, len(self.shot_log)) * 63)
        panel.center = (W // 2, H // 2)
        close = pygame.Rect(panel.right - 113, panel.y + 16, 90, 32)
        return panel, close

    def draw_shot_log(self, dst):
        r, close = self.shot_log_rects()
        dst.blit(ui.dim_overlay((W, H), 155), (0, 0))
        ui.panel(dst, r, PANEL, EDGE, 12)
        ui.text(dst, "Shot Log", (r.x + 24, r.y + 15), 25, INK, bold=True)
        ui.text(dst, "Recent shots this round", (r.x + 24, r.y + 49), 14, INK_DIM)
        ui.Button(close, "Close  Esc", "close", size=13).draw(dst, self.app.mouse)
        if not self.shot_log:
            ui.text(dst, "Shot results appear here after impact.", (r.x + 24, r.y + 100), 17, INK_DIM)
        for i, (weapon, shooter, label) in enumerate(reversed(self.shot_log)):
            row = pygame.Rect(r.x + 22, r.y + 81 + i * 63, r.w - 44, 56)
            ui.panel(dst, row, PANEL_HI, radius=7)
            dst.blit(weapon_badge(weapon, 34), (row.x + 10, row.y + 11))
            ui.text(dst, WEAPON_BY_KEY[weapon][1], (row.x + 56, row.y + 8), 16, weapon_color(weapon), bold=True)
            ui.text(dst, shooter, (row.right - 14, row.y + 9), 14, INK_DIM,
                    anchor="topright", max_width=260)
            ui.text(dst, label, (row.x + 56, row.y + 32), 14, INK)


# ====================================================================== practice
class PracticeScene(GameScene):
    battle_type = PracticeBattle
    practice = True
    practice_card = pygame.Rect(14, HUD_H + 12, 476, 127)
    WINDS = (0.0, 6.0, -6.0)
    COURSES = (
        ("Meadow", "day", None, 9, 0.0, 2),
        ("Rust Canyon", "dusk", None, 37, 6.0, 1),
        ("Frost Dunes", "night", "snow", 83, -6.0, 0),
        ("Glass Basin", "dusk", None, 28, 0.0, 2),
        ("Twin Summits", "night", None, 53, 6.0, 1),
        ("Tidal Steps", "day", None, 61, -6.0, 2),
    )
    KEYS = {pygame.K_r: "reset", pygame.K_t: "recall", pygame.K_w: "wind", pygame.K_c: "course"}

    def __init__(self, app):
        self.course = 0
        self.best = {}
        specs = [("You", PLAYER_COLORS[0][0], 0)]
        specs.extend(("Target %s" % letter, PLAYER_COLORS[i][0], 0)
                     for i, letter in enumerate("ABC", 1))
        super().__init__(app, Match(specs, 1, "Meadow", aim_help=2))

    def start_round(self):
        style, tod, weather, seed, wind, aim_help = self.COURSES[self.course]
        for player in self.match.players:
            player.damage = player.kills = player.deaths = 0
        self.match.players[0].inv.update({key: -1 for key in WEAPON_KEYS if key not in HIDDEN_WEAPONS})
        self.match.aim_help = aim_help
        super().start_round(style=style, tod=tod, weather=weather, seed=seed)
        self.battle.cur = self.battle.tanks[0]
        self.battle.wind = wind
        self.banner_t = 0.0

    def handle(self, e):
        if e.type == pygame.KEYDOWN and self.pause is None and self.arsenal is None and not self.shot_log_open:
            action = self.KEYS.get(e.key)
            if action and self.human_turn():
                self.hud_click(action)
                return
        super().handle(e)

    def hud_click(self, bid):
        b = self.battle
        if bid == "reset":
            self.start_round()
        elif bid == "course":
            self.course = (self.course + 1) % len(self.COURSES)
            self.start_round()
        elif bid == "recall" and b.last_shot is not None:
            b.cur.angle, b.cur.power, b.cur.weapon, b.wind = b.last_shot
            self.app.sound.play("click", 0.5)
        elif bid == "wind":
            i = min(range(len(self.WINDS)), key=lambda i: abs(self.WINDS[i] - b.wind))
            b.wind = self.WINDS[(i + 1) % len(self.WINDS)]
            self.app.sound.play("click", 0.5)
        else:
            super().hud_click(bid)

    def update(self, dt):
        super().update(dt)
        self.turn_banner_t = 0.0
        b = self.battle
        if b.phase == "aim" and b.turns and not any(t.alive for t in b.tanks[1:]):
            best = self.best.get(self.course)
            if best is None or b.turns < best:
                self.best[self.course] = b.turns
                self.app.sound.play("round", 0.65)

    def draw_hud(self, dst):
        super().draw_hud(dst)
        b = self.battle
        r = self.practice_card
        ui.panel(dst, r, PANEL, EDGE)
        ui.text(dst, b.style + " Range", (r.x + 14, r.y + 10), 17, ACCENT, bold=True)
        shots = b.turns + (b.phase != "aim")
        remaining = sum(t.alive for t in b.tanks[1:])
        progress = "Shots %d  ·  Targets left %d" % (shots, remaining)
        ui.text(dst, progress, (r.right - 14, r.y + 13), 14, INK, anchor="topright")
        if not remaining:
            info = "Range cleared! Best this session: %d shots" % self.best.get(self.course, shots)
        elif b.last_shot is None:
            info = "Knock out three targets. Try every weapon with unlimited ammo."
        else:
            angle, power, weapon, _ = b.last_shot
            info = "Last shot: %s  ·  %.0f°  ·  %.0f power" % (WEAPON_BY_KEY[weapon][1], angle, power)
        ui.text(dst, info, (r.x + 14, r.y + 39), 14, GOOD if not remaining else INK_DIM, max_width=r.w - 28)
        guide = ("No aim guide", "Short aim guide", "Full aim guide")[self.aim_mode()]
        ui.text(dst, guide + "  ·  Targets never fire  ·  C next range", (r.x + 14, r.y + 61), 12, INK_DIM)
        controls = (("reset", "Reset  R"), ("recall", "Recall  T"), ("wind", "Wind  W"), ("course", "Next range"))
        for i, (bid, label) in enumerate(controls):
            btn = ui.Button((r.x + 14 + i * 113, r.y + 84, 107, 30), label, bid, size=13,
                            enabled=(self.human_turn() and self.arsenal is None
                                     and (bid != "recall" or b.last_shot is not None)))
            btn.draw(dst, self.app.mouse)
            if btn.enabled:
                self.buttons[bid] = btn.rect


# ====================================================================== shop
class ShopScene:
    def __init__(self, app, match, humans, game):
        self.app = app
        self.match = match
        self.humans = humans
        self.i = 0
        self.game = game
        self.focus = 0
        self.flash = {}
        self.catalog = [k for k in WEAPON_KEYS[1:] if k in humans[0].inv and k not in HIDDEN_WEAPONS]
        self.catalog.extend(it[0] for it in ITEMS)
        self.cols = 6 if len(self.catalog) > 20 else 5
        self.bg = make_background("Spires", np.random.default_rng(11), sun=False)
        self.dim = ui.dim_overlay((W, H), 150)
        self.pause = None
        self.cards = []

    @property
    def player(self):
        return self.humans[self.i]

    def info(self, key):
        if key in WEAPON_BY_KEY:
            w = WEAPON_BY_KEY[key]
            return w[1], w[2], w[3], w[4]
        it = ITEM_BY_KEY[key]
        return it[1], it[2], it[3], it[4]

    def buy(self, key):
        if ai.buy(self.player, key):
            self.app.sound.play("buy")
            self.flash[key] = (0.4, GOOD)
        else:
            self.app.sound.play("click")
            self.flash[key] = (0.4, BAD)

    def done(self):
        self.app.sound.play("click")
        self.i += 1
        self.focus = 0
        if self.i >= len(self.humans):
            self.app.goto(self.game)
            if self.game.online is not None:
                self.game.online.shop_done()
                self.game.waiting = True    # the leader starts the round when all crews are done
            else:
                self.game.start_round()

    def handle(self, e):
        if self.game.online is not None and e.type in (pygame.KEYDOWN, pygame.MOUSEBUTTONDOWN):
            self.game.online.activity()
        if self.pause:
            act = self.pause.handle(e)
            if act == "resume":
                self.pause = None
            elif act:
                self.game.pause_action(act)
            return
        n = len(self.catalog)
        c = self.cols
        if e.type == pygame.KEYDOWN:
            k = e.key
            if k == pygame.K_ESCAPE:
                self.pause = PauseMenu(self.app)
            elif k == pygame.K_RIGHT:
                self.focus = min(n, self.focus + 1)
            elif k == pygame.K_LEFT:
                self.focus = max(0, self.focus - 1)
            elif k == pygame.K_DOWN:
                self.focus = min(n, self.focus + c)
            elif k == pygame.K_UP:
                self.focus = max(0, self.focus - c) if self.focus < n else n - 1
            elif k in (pygame.K_RETURN, pygame.K_SPACE, pygame.K_KP_ENTER):
                if self.focus >= n:
                    self.done()
                else:
                    self.buy(self.catalog[self.focus])
            elif k == pygame.K_TAB:
                self.done()
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for key, rect in self.cards:
                if rect.collidepoint(e.pos):
                    if key == "done":
                        self.done()
                    else:
                        self.focus = self.catalog.index(key)
                        self.buy(key)
                    return
        elif e.type == pygame.MOUSEMOTION:
            for key, rect in self.cards:
                if rect.collidepoint(e.pos):
                    self.focus = n if key == "done" else self.catalog.index(key)

    def shop_left(self):
        s = self.game.online
        return s.shop_left() if s is not None else None

    def update(self, dt):
        left = self.shop_left()
        if left is not None and left <= 0 and self.app.scene is self:
            self.pause = None
            self.done()                 # online shopping has a limit: the shop closes by itself
            return
        if self.match.flags.get("money"):
            for p in self.match.players:
                if not p.is_ai and p.money < 900_000:
                    p.money = 999_999
        for k in list(self.flash):
            t, c = self.flash[k]
            t -= dt
            if t <= 0:
                del self.flash[k]
            else:
                self.flash[k] = (t, c)

    def draw(self, dst):
        self.cards = []
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        p = self.player
        m = self.match
        ui.text(dst, "Supply Depot", (55, 26), 40, INK, serif=True)
        lead = "%s  ·  shopping: " % m.round_label()
        ui.text(dst, lead, (57, 84), 17, INK_DIM)
        ui.text(dst, p.name, (57 + ui.font(17).size(lead)[0], 84), 17, p.color, bold=True)
        ui.text(dst, "CASH", (W - 55, 26), 13, INK_DIM, bold=True, anchor="topright")
        ui.text(dst, money(p.money), (W - 55, 44), 32, ACCENT, bold=True, anchor="topright")
        left = self.shop_left()
        if left is not None:
            secs = max(0, int(math.ceil(left)))
            col = BAD if secs <= 10 else INK
            x = W - 55 - max(170, ui.font(32, True).size(money(p.money))[0] + 40)
            ui.text(dst, "READY IN", (x, 26), 13, INK_DIM, bold=True, anchor="topright")
            ui.text(dst, "%d:%02d" % (secs // 60, secs % 60), (x, 44), 32, col, bold=True, anchor="topright")
        gap = 10
        cw = (W - 110 - (self.cols - 1) * gap) // self.cols
        rows = math.ceil(len(self.catalog) / self.cols)
        ch = min(160, (516 - (rows - 1) * gap) // rows)
        x0, y0 = 55, 122
        for i, key in enumerate(self.catalog):
            r = pygame.Rect(x0 + (i % self.cols) * (cw + gap), y0 + (i // self.cols) * (ch + gap), cw, ch)
            name, blurb, price, bundle = self.info(key)
            focus = self.focus == i
            afford = p.money >= price
            edge = ACCENT if focus else EDGE
            fl = self.flash.get(key)
            if fl:
                edge = fl[1]
            ui.panel(dst, r, PANEL_HI if focus else PANEL, edge, 12, 2 if (focus or fl) else 1)
            gl = pygame.Rect(r.x + 10, r.y + 10, 44, 44)
            if key in WEAPON_BY_KEY:
                dst.blit(weapon_badge(key, gl.w), gl)
            else:
                ui.panel(dst, gl, (14, 16, 26), None, 8)
                draw_glyph(dst, key, gl.centerx, gl.centery, 0.8)
            ui.text(dst, name, (r.x + 64, r.y + 10), 16, INK, bold=True, max_width=cw - 77)
            ui.text(dst, money(price), (r.x + 64, r.y + 31), 16, ACCENT if afford else BAD, bold=True)
            pw = ui.font(16, True).size(money(price))[0]
            ui.text(dst, "for %d" % bundle, (r.x + 72 + pw, r.y + 34), 13, INK_DIM)
            for j, line in enumerate(ui.wrap(blurb, 12, cw - 22)):
                ui.text(dst, line, (r.x + 11, r.y + 60 + j * 14), 12, (204, 206, 216))
            owned = p.inv.get(key, 0)
            ui.text(dst, "have %d" % owned, (r.right - 12, r.bottom - 8), 13, GOOD if owned else INK_DIM,
                    bold=True, anchor="bottomright")
            self.cards.append((key, r))
        sr = pygame.Rect(55, 652, 820, 112)
        ui.panel(dst, sr, PANEL, EDGE, 12)
        ui.text(dst, "STANDINGS", (sr.x + 18, sr.y + 12), 12, ACCENT, bold=True)
        if m.cheat_rounds:
            ui.text(dst, "cheats used", (sr.right - 16, sr.y + 12), 12, BAD, bold=True, anchor="topright")
        for j, q in enumerate(m.standings()[:6]):
            cx = sr.x + 18 + (j % 3) * 268
            cy = sr.y + 38 + (j // 3) * 32
            pygame.draw.circle(dst, q.color, (cx + 6, cy + 9), 6)
            ui.text(dst, q.name, (cx + 18, cy), 15, INK, bold=True, max_width=96)
            ui.text(dst, "%d wins · %d kills" % (q.wins, q.kills), (cx + 124, cy + 1), 14, INK_DIM)
        last = len(self.humans) - 1 == self.i
        label = ("Ready" if self.game.online is not None else "Start next round") if last else "Next shopper"
        db = ui.Button((W - 55 - 330, 666, 330, 82), label, "done",
                       primary=True, size=22)
        db.focus = self.focus >= len(self.catalog)
        db.draw(dst, self.app.mouse)
        self.cards.append(("done", db.rect))
        ui.text(dst, "arrows choose · Enter buy · Tab done · Esc menu", (W - 55 - 165, 778), 13, INK_DIM,
                anchor="center")
        if self.pause:
            self.pause.draw(dst)


# ====================================================================== standings
class ScoreScene:
    def __init__(self, app, match):
        self.app = app
        self.match = match
        self.bg = make_background("Rust Canyon", np.random.default_rng(21), sun=False)
        self.dim = ui.dim_overlay((W, H), 150)
        self.focus = 0
        self.buttons = [
            ui.Button((0, 0, 220, 56), "Play Again", "again", primary=True, size=20),
            ui.Button((0, 0, 220, 56), "Hall of Fame", "hall"),
            ui.Button((0, 0, 200, 56), "Main Menu", "title"),
            ui.Button((0, 0, 140, 56), "Quit", "quit"),
        ]
        if match.online is not None:     # online: no replay with the same crews from here
            self.buttons = self.buttons[1:]
        self.new_entries = store.record_match(match)
        top = store.load_scores()
        self.record = any(e in top for e in self.new_entries)
        app.sound.play("round")

    def act(self, bid):
        self.app.sound.play("click")
        if bid == "again":
            m = self.match
            specs = [(p.name, p.color, p.kind) for p in m.players]
            self.app.start_match(specs, m.rounds, m.style, teams=m.teams, aim_help=m.aim_help, wrap_edges=m.wrap_edges)
        elif bid == "hall":
            self.app.goto(HallScene(self.app, self.new_entries))
        elif bid == "title":
            self.app.goto(TitleScene(self.app))
        elif bid == "quit":
            self.app.running = False

    def handle(self, e):
        n = len(self.buttons)
        if e.type == pygame.KEYDOWN:
            if e.key in (pygame.K_LEFT, pygame.K_UP):
                self.focus = (self.focus - 1) % n
            elif e.key in (pygame.K_RIGHT, pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % n
            elif e.key in (pygame.K_RETURN, pygame.K_SPACE, pygame.K_KP_ENTER):
                self.act(self.buttons[self.focus].id)
            elif e.key == pygame.K_ESCAPE:
                self.act("title")
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for b in self.buttons:
                if b.hit(e.pos):
                    self.act(b.id)

    def update(self, dt):
        pass

    def draw(self, dst):
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        m = self.match
        st = m.standings()
        top = st[0]
        ui.text(dst, "Final Standings", (W // 2, 40), 46, INK, anchor="midtop", serif=True)
        if m.teams:
            ts = m.team_standings()
            if len(ts) > 1 and ts[0][1:4] == ts[1][1:4]:
                ui.text(dst, "The teams finish level", (W // 2, 104), 22, ACCENT, anchor="midtop")
            else:
                ui.text(dst, "Team %s takes the match" % TEAM_NAMES[ts[0][0]], (W // 2, 104), 24,
                        TEAM_COLORS[ts[0][0]], bold=True, anchor="midtop")
        else:
            tied = len(st) > 1 and (st[1].wins, st[1].kills, st[1].damage) == (top.wins, top.kills, top.damage)
            if tied or top.wins == 0:
                ui.text(dst, "The ridge stays contested", (W // 2, 104), 22, ACCENT, anchor="midtop")
            else:
                ui.text(dst, "%s takes the match" % top.name, (W // 2, 104), 24, top.color, bold=True, anchor="midtop")
        y_info = 140
        if m.cheat_rounds:
            rounds = ", ".join(str(r) for r in sorted(m.cheat_rounds))
            ui.text(dst, "Cheats used in round%s %s" % ("s" if len(m.cheat_rounds) > 1 else "", rounds),
                    (W // 2, y_info), 16, BAD, bold=True, anchor="midtop")
        elif self.record:
            ui.text(dst, "New entry in the Hall of Fame!", (W // 2, y_info), 16, GOOD, bold=True, anchor="midtop")
        r = pygame.Rect(0, 0, 940, 80 + 52 * len(st))
        r.midtop = (W // 2, 172)
        ui.panel(dst, r, PANEL, EDGE, 14)
        cols = [("#", 30, "topleft"), ("CREW", 80, "topleft"), ("DRIVER", 330, "topleft"), ("WINS", 540, "topright"),
                ("KILLS", 630, "topright"), ("DAMAGE", 730, "topright"), ("CASH", 900, "topright")]
        for label, x, an in cols:
            ui.text(dst, label, (r.x + x, r.y + 20), 13, ACCENT, bold=True, anchor=an)
        for i, p in enumerate(st):
            y = r.y + 54 + i * 52
            if i == 0 and top.wins > 0:
                dst.fill((44, 40, 30), (r.x + 12, y - 6, r.w - 24, 46))
            ui.text(dst, str(i + 1), (r.x + 30, y + 6), 21, INK, bold=True)
            ui.draw_tank_icon(dst, r.x + 98, y + 32, p.color, 1.2, 50)
            ui.text(dst, p.name, (r.x + 130, y + 6), 20, p.color, bold=True, max_width=184)
            drv = driver_label(p)
            if p.team is not None:
                drv = TEAM_NAMES[p.team] + " · " + drv
            ui.text(dst, drv, (r.x + 330, y + 9), 15, INK_DIM)
            for v, x in ((p.wins, 540), (p.kills, 630), (p.damage, 730)):
                ui.text(dst, str(v), (r.x + x, y + 6), 20, INK, bold=True, anchor="topright")
            ui.text(dst, money(p.money), (r.x + 900, y + 8), 17, ACCENT, anchor="topright")
        total = sum(b.rect.w for b in self.buttons) + 20 * (len(self.buttons) - 1)
        bx = W // 2 - total // 2
        for i, b in enumerate(self.buttons):
            b.rect.x = bx
            b.rect.y = min(H - 90, r.bottom + 40)
            bx += b.rect.w + 20
            b.focus = i == self.focus
            b.draw(dst, self.app.mouse)


# ====================================================================== online
class OnlineScene:
    """Play Online: host a game (you get a code), join one with a code, or rejoin your last one."""

    def __init__(self, app):
        self.app = app
        s = app.settings
        if not s.get("online_name"):
            s["online_name"] = online.default_name()
            store.save_settings(s)
        self.code = ""
        self.saved = store.recent_online(net.relay_url())   # the seat of a game we dropped out of
        self.focus = 4 if self.saved else 1
        self.editing = False         # typing the name
        self.bg = make_background("Rust Canyon", np.random.default_rng(14), sun=False, tod="night")
        self.dim = ui.dim_overlay((W, H), 140)
        self.rows = []
        self.lfocus = 0

    @property
    def session(self):
        return self.app.online

    @property
    def text_active(self):
        return self.editing or (self.state() == "menu" and self.focus == 2)

    def state(self):
        s = self.session
        if s is None:
            return "menu"
        if s.reconnecting:
            return "connecting"
        return {"connecting": "connecting", "lobby": "lobby", "rejoining": "rejoining"}.get(s.status, "error")

    def menu_keys(self):
        return ["name", "host", "code", "join"] + (["rejoin"] if self.saved else []) + ["back"]

    # -------------------------------------------------------------- actions
    def host(self, me=None):
        self.app.sound.play("click")
        self.app.online = online.Session(self.app, net.make_code(), True, self.app.settings["online_name"], me=me)
        self.lfocus = 0

    def join(self, code=None, me=None):
        code = net.clean_code(code if code is not None else self.code)
        if len(code) != net.CODE_LEN:
            self.app.sound.play("click")
            return
        if self.saved and code == self.saved["code"]:
            self.rejoin()                   # the same code again: it is our old seat
            return
        self.code = code
        self.app.sound.play("click")
        self.app.online = online.Session(self.app, code, False, self.app.settings["online_name"], me=me)
        self.lfocus = 0

    def rejoin(self):
        sv = self.saved
        if not sv:
            return
        self.app.sound.play("click")
        self.code = sv["code"]
        self.app.online = online.Session(self.app, sv["code"], False, sv.get("name") or self.app.settings["online_name"],
                                         url=sv["relay"], me=sv["id"], rejoin=True)
        self.lfocus = 0

    def leave(self):
        if self.session is not None:
            self.session.close()
            self.app.online = None
        self.saved = store.recent_online(net.relay_url())
        self.focus = 1

    def back(self):
        self.leave()
        self.app.goto(TitleScene(self.app))

    def lobby_options(self):
        rows = ["rounds", "style", "aim", "timer"]
        if self.session.supports_field_pack():
            rows.append("wrap")
        if self.session.supports_drop_in():
            rows.insert(0, "bots")
        return rows

    def lobby_rows(self):
        s = self.session
        return self.lobby_options() + ["start", "leave"] if s and s.hosting else ["leave"]

    def adjust(self, key, d):
        s = self.session
        c = s.lobby_cfg()
        if key == "timer":
            opts = online.TURN_TIMES
            i = opts.index(c["timer"]) if c["timer"] in opts else 1
            s.set_cfg(timer=opts[(i + d) % len(opts)])
        elif key == "bots":
            s.set_cfg(bots=max(0, min(s.bot_limit(), c["bots"] + d)))
        elif key == "rounds":
            s.set_cfg(rounds=max(0 if s.supports_field_pack() else 1, c["rounds"] + d))
        elif key == "style":
            styles = s.field_styles()
            style = c["style"] if c["style"] <= len(styles) else 0
            s.set_cfg(style=(style + d) % (len(styles) + 1))
        elif key == "aim":
            s.set_cfg(aim=(c["aim"] + d) % len(AIM_HELP))
        elif key == "wrap":
            s.set_cfg(wrap=int(not c["wrap"]))
        self.app.sound.play("click")

    def lobby_act(self, key):
        if key == "start":
            if self.session.start():
                self.app.sound.play("click")
        elif key == "leave":
            self.leave()
        elif key in self.lobby_options():
            self.adjust(key, 1)

    # -------------------------------------------------------------- input
    def handle(self, e):
        st = self.state()
        if st == "menu":
            self.handle_menu(e)
        elif st == "lobby":
            self.handle_lobby(e)
        elif e.type == pygame.KEYDOWN and e.key in (pygame.K_ESCAPE, pygame.K_RETURN, pygame.K_SPACE,
                                                    pygame.K_KP_ENTER):
            self.leave()
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for bid, rect in self.rows:
                if rect.collidepoint(e.pos) and bid[0] == "leave":
                    self.leave()

    def handle_menu(self, e):
        s = self.app.settings
        if self.editing:
            if e.type == pygame.KEYDOWN:
                if e.key in (pygame.K_RETURN, pygame.K_KP_ENTER, pygame.K_ESCAPE, pygame.K_TAB):
                    s["online_name"] = s["online_name"].strip() or online.default_name()
                    store.save_settings(s)
                    self.editing = False
                elif e.key == pygame.K_BACKSPACE:
                    s["online_name"] = s["online_name"][:-1]
                elif e.unicode and e.unicode.isprintable() and len(s["online_name"]) < 12:
                    s["online_name"] += e.unicode
            elif e.type == pygame.MOUSEBUTTONDOWN:
                s["online_name"] = s["online_name"].strip() or online.default_name()
                store.save_settings(s)
                self.editing = False
            return
        keys = self.menu_keys()
        n = len(keys)
        if e.type == pygame.KEYDOWN:
            k = e.key
            if k == pygame.K_ESCAPE:
                self.back()
            elif k == pygame.K_UP:
                self.focus = (self.focus - 1) % n
            elif k in (pygame.K_DOWN, pygame.K_TAB):
                self.focus = (self.focus + 1) % n
            elif self.focus == 2 and k == pygame.K_BACKSPACE:
                self.code = self.code[:-1]
            elif self.focus == 2 and e.unicode and e.unicode.isalpha():
                self.code = net.clean_code(self.code + e.unicode)
                if len(self.code) == net.CODE_LEN:
                    self.focus = 3
            elif k in (pygame.K_RETURN, pygame.K_KP_ENTER, pygame.K_SPACE):
                self.menu_act("join" if keys[self.focus] == "code" else keys[self.focus])
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for bid, rect in self.rows:
                if rect.collidepoint(e.pos):
                    if bid[0] == "code":
                        self.focus = 2
                    else:
                        self.menu_act(bid[0])
                    break

    def menu_act(self, key):
        if key == "name":
            self.focus = 0
            self.editing = True
        elif key == "host":
            self.host()
        elif key == "join":
            self.join()
        elif key == "rejoin":
            self.rejoin()
        elif key == "back":
            self.back()

    def handle_lobby(self, e):
        rows = self.lobby_rows()
        self.lfocus = min(self.lfocus, len(rows) - 1)
        if e.type == pygame.KEYDOWN:
            k = e.key
            if k == pygame.K_ESCAPE:
                self.leave()
            elif k == pygame.K_UP:
                self.lfocus = (self.lfocus - 1) % len(rows)
            elif k in (pygame.K_DOWN, pygame.K_TAB):
                self.lfocus = (self.lfocus + 1) % len(rows)
            elif k in (pygame.K_LEFT, pygame.K_RIGHT) and rows[self.lfocus] in self.lobby_options():
                self.adjust(rows[self.lfocus], -1 if k == pygame.K_LEFT else 1)
            elif k in (pygame.K_RETURN, pygame.K_KP_ENTER, pygame.K_SPACE):
                self.lobby_act(rows[self.lfocus])
        elif e.type == pygame.MOUSEBUTTONDOWN and e.button == 1:
            for bid, rect in self.rows:
                if rect.collidepoint(e.pos):
                    if bid[0] == "adj":
                        key = rows[bid[1]]
                        self.lfocus = bid[1]
                        self.adjust(key, bid[2])
                    else:
                        self.lobby_act(bid[0])
                    break

    def update(self, dt):
        pass

    # -------------------------------------------------------------- draw
    def draw(self, dst):
        self.rows = []
        dst.blit(self.bg, (0, 0))
        dst.blit(self.dim, (0, 0))
        st = self.state()
        if st == "menu":
            self.draw_menu(dst)
        elif st == "lobby":
            self.draw_lobby(dst)
        else:
            self.draw_status(dst, st)
        ui.text(dst, "relay " + net.relay_url(), (W // 2, H - 14), 12, (120, 126, 146), anchor="midbottom")

    def draw_menu(self, dst):
        mouse = self.app.mouse
        ui.text(dst, "Play Online", (90, 36), 42, INK, serif=True)
        ui.text(dst, "Play anyone who has Craterline, on any network. Nobody opens a port.", (92, 94), 16, INK_DIM)
        # name
        r = pygame.Rect(90, 140, 520, 58)
        focus = self.focus == 0
        ui.panel(dst, r, PANEL_HI if focus else PANEL, ACCENT if focus else EDGE, 10, 2 if focus else 1)
        ui.text(dst, "Your name", (r.x + 20, r.centery), 17, INK_DIM, bold=True, anchor="midleft")
        nr = pygame.Rect(r.x + 200, r.y + 10, 300, 38)
        if self.editing or nr.collidepoint(mouse):
            pygame.draw.rect(dst, (12, 14, 22) if self.editing else (40, 46, 66), nr, border_radius=6)
        if self.editing:
            pygame.draw.rect(dst, ACCENT, nr, 1, border_radius=6)
        name = self.app.settings["online_name"] + ("▌" if self.editing and int(time.time() * 2) % 2 == 0 else "")
        ui.text(dst, name, (nr.x + 10, nr.centery), 20, INK, bold=True, anchor="midleft")
        self.rows.append((("name",), r))
        # host
        hb = ui.Button((90, 226, 520, 60), "Host a game", "host", primary=True, size=22)
        hb.focus = self.focus == 1
        hb.draw(dst, mouse)
        self.rows.append((("host",), hb.rect))
        ui.text(dst, "You get a 6-letter code to give the others.", (100, 296), 14, INK_DIM)
        # code
        r = pygame.Rect(90, 340, 520, 84)
        focus = self.focus == 2
        ui.panel(dst, r, PANEL_HI if focus else PANEL, ACCENT if focus else EDGE, 10, 2 if focus else 1)
        ui.text(dst, "Join with a code", (r.x + 20, r.y + 12), 15, INK_DIM, bold=True)
        for i in range(net.CODE_LEN):
            box = pygame.Rect(r.x + 200 + i * 50, r.y + 16, 42, 52)
            pygame.draw.rect(dst, (12, 14, 22), box, border_radius=6)
            edge = ACCENT if focus and i == len(self.code) else EDGE
            pygame.draw.rect(dst, edge, box, 1, border_radius=6)
            if i < len(self.code):
                ui.text(dst, self.code[i], box.center, 28, INK, bold=True, anchor="center")
        ui.text(dst, "type the letters", (r.x + 20, r.y + 50), 13, (120, 126, 146))
        self.rows.append((("code",), r))
        jb = ui.Button((90, 440, 520, 54), "Join", "join", primary=len(self.code) == net.CODE_LEN, size=20)
        jb.focus = self.focus == 3
        jb.draw(dst, mouse)
        self.rows.append((("join",), jb.rect))
        if self.saved:
            sv = self.saved
            rb = ui.Button((90, 518, 520, 60), "Rejoin %s" % sv["code"], "rejoin", primary=True, size=22)
            rb.focus = self.focus == 4
            rb.draw(dst, mouse)
            self.rows.append((("rejoin",), rb.rect))
            mins = int(max(0, time.time() - float(sv["t"])) // 60)
            ago = "just now" if mins < 1 else ("%d min ago" % mins)
            ui.text(dst, "Back into the game you left (%s) with your own crew." % ago, (100, 588), 14, INK_DIM)
        bb = ui.Button((90, H - 110, 160, 54), "Back", "back")
        bb.focus = self.focus == len(self.menu_keys()) - 1
        bb.draw(dst, mouse)
        self.rows.append((("back",), bb.rect))
        # how it works
        hr = pygame.Rect(680, 140, 510, 354)
        ui.panel(dst, hr, PANEL, EDGE, 10)
        ui.text(dst, "HOW IT WORKS", (hr.x + 20, hr.y + 16), 13, ACCENT, bold=True)
        tips = ["One player hosts and reads out the code.",
                "The others choose Join and type it in.",
                "The host sets rounds and ground, then starts.",
                "Each crew aims on its own screen; every shot",
                "plays out on all screens.",
                "Turns have a clock; shop at the same time.",
                "If someone drops, the computer plays their",
                "tank until they rejoin.",
                "Games pass through a small relay that",
                "stores nothing. Up to 6 crews."]
        y = hr.y + 50
        for s in tips:
            cont = s[0].islower() or s in ("plays out on all screens.", "tank until they rejoin.")
            ui.text(dst, ("    " if cont else "·  ") + s, (hr.x + 20, y), 15, INK)
            y += 28
        ui.text(dst, "↑↓ choose · Enter select · Esc back", (90, H - 30), 14, INK_DIM, anchor="midleft")

    def draw_lobby(self, dst):
        s = self.session
        mouse = self.app.mouse
        rows = self.lobby_rows()
        self.lfocus = min(self.lfocus, len(rows) - 1)
        ui.text(dst, "Lobby", (90, 36), 42, INK, serif=True)
        subtitle = "Share the room code and start when you're ready." if s.hosting else "Room %s" % s.code
        ui.text(dst, subtitle, (92, 94), 16, INK_DIM)
        cr = pygame.Rect(90, 136, 520, 150)
        ui.panel(dst, cr, PANEL, ACCENT_DK, 12, 2)
        ui.text(dst, "GAME CODE", (cr.x + 20, cr.y + 16), 13, ACCENT, bold=True)
        for i, ch in enumerate(s.code):
            ui.text(dst, ch, (cr.x + 52 + i * 70, cr.y + 76), 60, INK, bold=True, anchor="center")
        ui.text(dst, "Others choose Play Online → Join and type this code.", (cr.x + 20, cr.y + 120), 14, INK_DIM)
        c = s.lobby_cfg()
        styles = s.field_styles()
        style = styles[c["style"] - 1] if 0 < c["style"] <= len(styles) else "Random"
        vals = {"rounds": ("Rounds", str(c["rounds"]) if c["rounds"] else "Endless"), "style": ("Ground", style),
                "aim": ("Aim help", AIM_HELP[c["aim"]]), "timer": ("Turn time", online.timer_label(c["timer"])),
                "wrap": ("Screen edges", "Wrap" if c["wrap"] else "Open"), "bots": ("CPU opponents", str(c["bots"]))}
        crews = s.crews() + s.lobby_bots()
        options = self.lobby_options()
        if s.hosting:
            for i, key in enumerate(options):
                stepper(dst, mouse, self.rows, i, rows[self.lfocus] == key, vals[key][0], vals[key][1],
                        300 + i * 56, w=520)
            if len(crews) < 2:
                note = "Add a CPU opponent or invite a player." if "bots" in options else "Waiting for others to join…"
            elif len(crews) > online.MAX_CREWS:
                note = "Six crews at most: someone has to leave."
            elif c["bots"]:
                note = "Players can join midgame and take over a CPU tank."
            else:
                note = "Start when everyone is in."
            ui.text(dst, note, (100, 310 + len(options) * 56), 15, INK_DIM)
        else:
            r = pygame.Rect(90, 306, 520, 60 + len(options) * 40)
            ui.panel(dst, r, PANEL, EDGE, 10)
            for i, key in enumerate(options):
                ui.text(dst, vals[key][0], (r.x + 20, r.y + 22 + i * 40), 17, INK_DIM, bold=True)
                ui.text(dst, vals[key][1], (r.right - 20, r.y + 22 + i * 40), 18, INK, bold=True, anchor="topright")
            host = s.host_name()
            ui.text(dst, ("Waiting for %s to start…" % host) if host else "Waiting for the host…",
                    (r.x + 20, r.bottom - 36), 15, ACCENT)
        # crews
        pr = pygame.Rect(680, 136, 510, 74 + 66 * max(1, len(crews)))
        ui.panel(dst, pr, PANEL, EDGE, 12)
        ui.text(dst, "CREWS", (pr.x + 20, pr.y + 18), 13, ACCENT, bold=True)
        ui.text(dst, "%d of %d" % (len(crews), online.MAX_CREWS), (pr.right - 20, pr.y + 18), 13, INK_DIM,
                bold=True, anchor="topright")
        for i, (pid, name, host) in enumerate(crews):
            y = pr.y + 50 + i * 66
            col = PLAYER_COLORS[i % len(PLAYER_COLORS)][0] if i < online.MAX_CREWS else INK_DIM
            ui.draw_tank_icon(dst, pr.x + 50, y + 44, col, 1.4, 50)
            ui.text(dst, name, (pr.x + 92, y + 12), 20, col, bold=True, max_width=306)
            tags = []
            if pid == s.me:
                tags.append("you")
            if host:
                tags.append("host")
            if pid.startswith(online.CPU_PREFIX):
                tags.append("computer")
            if tags:
                ui.text(dst, " · ".join(tags), (pr.right - 20, y + 16), 14, INK_DIM, bold=True, anchor="topright")
        # buttons
        lb = ui.Button((W - 90 - 260 - 180, H - 92, 160, 58), "Leave", "leave")
        lb.focus = rows[self.lfocus] == "leave"
        lb.draw(dst, mouse)
        self.rows.append((("leave",), lb.rect))
        if s.hosting:
            sb = ui.Button((W - 90 - 260, H - 92, 260, 58), "Start Battle", "start", primary=True, size=22,
                           enabled=s.can_start())
            sb.focus = rows[self.lfocus] == "start"
            sb.draw(dst, mouse)
            self.rows.append((("start",), sb.rect))
        ui.text(dst, "↑↓ choose · ←→ change · Enter select · Esc leave", (90, H - 62), 14, INK_DIM, anchor="midleft")

    def draw_status(self, dst, st):
        s = self.session
        r = pygame.Rect(0, 0, 640, 220)
        r.center = (W // 2, H // 2 - 40)
        ui.panel(dst, r, PANEL, ACCENT_DK, 14, 2)
        if st == "connecting":
            dots = "." * (1 + int(time.time() * 3) % 3)
            title = ("Reconnecting" if s.reconnecting else "Connecting") + dots
            ui.text(dst, title, (r.centerx, r.y + 34), 32, INK, anchor="midtop", serif=True)
            ui.text(dst, "game %s" % s.code, (r.centerx, r.y + 90), 18, ACCENT, bold=True, anchor="midtop")
            label = "Cancel"
        elif st == "rejoining":
            dots = "." * (1 + int(time.time() * 3) % 3)
            ui.text(dst, "Rejoining %s%s" % (s.code, dots), (r.centerx, r.y + 34), 32, INK, anchor="midtop", serif=True)
            ui.text(dst, "You get your crew back at the next turn.", (r.centerx, r.y + 90), 17, INK_DIM,
                    anchor="midtop")
            ui.text(dst, "The computer plays it until then.", (r.centerx, r.y + 116), 17, INK_DIM, anchor="midtop")
            label = "Cancel"
        else:
            ui.text(dst, "Not connected", (r.centerx, r.y + 34), 32, INK, anchor="midtop", serif=True)
            for i, line in enumerate(ui.wrap(s.error or "The connection closed.", 17, r.w - 60)[:2]):
                ui.text(dst, line, (r.centerx, r.y + 88 + i * 24), 17, BAD, anchor="midtop")
            label = "Back"
        b = ui.Button((0, 0, 200, 50), label, "leave", primary=True)
        b.rect.midbottom = (r.centerx, r.bottom - 20)
        b.focus = True
        b.draw(dst, self.app.mouse)
        self.rows.append((("leave",), b.rect))
