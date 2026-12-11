"""One round of play: tanks, shots, blasts, falling dirt, fire, weather."""
from collections import namedtuple
import colorsys
import math
import random

import numpy as np
import pygame

from .config import (W, H, HUD_H, GRAVITY, WIND_ACCEL, POWER_TO_SPEED, MAX_WIND, TANK_MAX_HP,
                     FALL_SAFE, FALL_DMG, TURN_CAP, MONEY_PER_HP, KILL_BONUS, SURVIVOR_BONUS,
                     ROUND_STIPEND, WEAPON_KEYS, WEAPON_BY_KEY, ITEMS, SHIELD_HP,
                     REPAIR_HP, START_MONEY, INK, TEAM_NAMES, TEAM_COLORS, NEW_WEAPONS,
                     FIELD_PACK_WEAPONS)
from .terrain import Terrain, make_background, make_space_background
from . import ui

SUBSTEPS = 4
MAX_PARTICLES = 650
MAGNET_R = 120
LIGHT = {"day": 1.06, "dusk": 1.0, "night": 0.62}
PROJECTILE_COLORS = {"dive": (98, 225, 255), "echo": (218, 153, 248),
                     "fault": (255, 184, 89), "ward": (136, 244, 183),
                     "sunburst": (255, 166, 70), "pinwheel": (240, 141, 180), "rampart": (211, 180, 117)}
STARTER_AMMO = {"boulder": 2, "skipper": 1, "comet": 1}
DESTRUCTION_STYLES = ("rupture", "fountain", "cookoff")


class Player:
    def __init__(self, idx, name, color, kind, team=None, extended_arsenal=True, field_pack=True):
        self.idx = idx
        self.name = name
        self.color = color
        self.kind = kind            # 0 human, 1..3 CPU easy/normal/hard
        self.team = team
        self.money = START_MONEY
        self.inv = {k: 0 for k in WEAPON_KEYS
                    if (extended_arsenal or k not in NEW_WEAPONS) and (field_pack or k not in FIELD_PACK_WEAPONS)}
        self.inv.update({i[0]: 0 for i in ITEMS})
        self.inv["pebble"] = -1     # unlimited
        if extended_arsenal:
            self.inv.update(STARTER_AMMO)
        self.wins = self.kills = self.damage = self.deaths = 0
        self.cheat_unlimited = False  # self-test only
        self.god = False
        self.peer = None            # online: the player's id at the relay
        self.remote = False         # online: played on another machine
        self.dropped = False        # online: left the game; the computer plays the seat
        self.away = False           # online: its turn clock ran out twice; the computer plays it

    @property
    def is_ai(self):
        return self.kind > 0

    @property
    def level(self):
        return self.kind - 1

    def has(self, key):
        return self.cheat_unlimited or self.inv.get(key, 0) != 0

    def count(self, key):
        n = self.inv.get(key, 0)
        return "∞" if n < 0 or (self.cheat_unlimited and key in WEAPON_BY_KEY) else str(n)

    def use(self, key):
        if self.cheat_unlimited:
            return
        if self.inv.get(key, 0) > 0:
            self.inv[key] -= 1


class Match:
    def __init__(self, specs, rounds, style, teams=0, aim_help=1, extended_arsenal=True, field_pack=True,
                 wrap_edges=False, quick=False):
        # specs: list of (name, color, kind)
        self.extended_arsenal = extended_arsenal
        self.field_pack = field_pack and extended_arsenal
        self.quick = quick
        self.wrap_edges = wrap_edges
        self.players = [Player(i, n, c, k, (i % teams) if teams else None, extended_arsenal, self.field_pack)
                        for i, (n, c, k) in enumerate(specs)]
        self.rounds = rounds
        self.style = style
        self.teams = teams
        self.aim_help = aim_help
        self.round_no = 0
        self.history = []
        self.flags = {}
        self.cheat_rounds = set()
        self.online = None          # online.Session for a game over the relay

    def finished(self, after_current=False):
        return bool(self.rounds) and self.round_no + after_current >= self.rounds

    def round_label(self, compact=False):
        n = self.round_no + 1
        if compact:
            return f"R{n}/{self.rounds}" if self.rounds else f"R{n}"
        return f"Round {n} of {self.rounds}" if self.rounds else f"Round {n}"

    def standings(self):
        return sorted(self.players, key=lambda p: (-p.wins, -p.kills, -p.damage, p.idx))

    def team_standings(self):
        out = []
        for t in range(self.teams):
            ps = [p for p in self.players if p.team == t]
            out.append((t, max((p.wins for p in ps), default=0), sum(p.kills for p in ps),
                        sum(p.damage for p in ps), ps))
        return sorted(out, key=lambda e: (-e[1], -e[2], -e[3]))


# Presentation only. Keep one bounded trace per seat and never send it over the relay.
PreviousShot = namedtuple("PreviousShot", "angle power wind points")


class Tank:
    def __init__(self, player, x, y):
        self.player = player
        self.x = float(x)
        self.y = float(y)
        self.hp = TANK_MAX_HP
        self.alive = True
        self.angle = 60.0 if x < W / 2 else 120.0
        self.power = 55.0
        self.weapon = "pebble"
        self.shield = 0
        self.magnet = False
        self.vy = 0.0
        self.falling = False
        self.fall_from = self.y
        self.chute = False
        self.wreck = False
        self.previous = None

    def pivot(self):
        return self.x, self.y - 12

    def muzzle(self, angle=None):
        a = math.radians(self.angle if angle is None else angle)
        px, py = self.pivot()
        return px + math.cos(a) * 17, py - math.sin(a) * 17

    def center(self):
        return self.x, self.y - 7


class Projectile:
    def __init__(self, key, kind, params, x, y, vx, vy, owner):
        self.key, self.kind, self.p = key, kind, params
        self.x, self.y, self.vx, self.vy = x, y, vx, vy
        self.owner = owner
        self.mode = "fly"
        self.age = 0.0
        self.trail = []
        self.bounces = params.get("bounces", 0)
        self.dead = False
        self.dir = 1
        self.speed = 0.0
        self.roll_t = 0.0
        self.travel = 0.0
        self.dx = self.dy = 0.0
        self.spin = 0.0
        self.deflected = False


class Blast:
    __slots__ = ("x", "y", "r", "t", "dur", "dirt", "hue", "sunburst", "destruction")

    def __init__(self, x, y, r, dirt=False, hue=None, sunburst=False, destruction=None):
        self.x, self.y, self.r = x, y, r
        self.t = 0.0
        self.dur = 2.5 if sunburst else 0.4 + r / 150.0
        self.dirt = dirt
        self.hue = hue
        self.sunburst = sunburst
        self.destruction = destruction
        if destruction is not None:
            self.dur = 1.18


def hue_rgb(h, s=0.85, v=1.0):
    r, g, b = colorsys.hsv_to_rgb(h % 1.0, s, v)
    return int(r * 255), int(g * 255), int(b * 255)


class Battle:
    def __init__(self, match, style, seed, sound=None, fast=False, tod="dusk", weather=None, shake_on=True,
                 reduced_blasts=False):
        self.match = match
        self.style = style
        self.sound = sound
        self.fast = fast
        self.tod = tod
        self.shake_on = shake_on
        self.reduced_blasts = reduced_blasts
        self.rng = np.random.default_rng(seed)
        self.prng = random.Random(seed)
        self.destruction_offset = seed % len(DESTRUCTION_STYLES)
        self.destruction_rng = random.Random(seed ^ 0x6C75)
        self.shown_destruction = set()
        self.terrain = Terrain(style, self.rng, light=LIGHT.get(tod, 1.0))
        self.bg_normal = make_background(style, self.rng, tod=tod)
        self.bg_space = None
        self.bg = self.bg_normal
        players = match.players
        n = len(players)
        order = list(range(n))
        self.prng.shuffle(order)
        if match.teams:
            # alternate teams along the ridge so nobody starts next to a mate
            buckets = [[i for i in order if players[i].team == t] for t in range(match.teams)]
            order = []
            while any(buckets):
                for b in buckets:
                    if b:
                        order.append(b.pop())
        margin = 70
        span = (W - 2 * margin) / max(1, n - 1) if n > 1 else 0
        self.tanks = [None] * n
        for slot, pi in enumerate(order):
            x = margin + slot * span + self.prng.uniform(-span * 0.18, span * 0.18) if n > 1 else W / 2
            x = min(max(x, 40), W - 40)
            ty = self.terrain.flatten(x)
            self.tanks[pi] = Tank(players[pi], x, ty)
        self.world = self.bg.copy()
        self.terrain.flush()
        self.world.blit(self.terrain.surf, (0, 0))
        self.wind = float(self.prng.randint(-MAX_WIND, MAX_WIND))
        self.projectiles = []
        self.trace_projectile = None
        self.trace_color = INK
        self.trace_points = []
        self.blasts = []
        self.particles = []
        self.beams = []
        self.floaters = []
        self.last_fire = None
        self.pending = []
        self.fires = []
        self.burn = {}
        self.shake = 0.0
        self.phase = "aim"
        self.time = 0.0
        self.turn_t = 0.0
        self.settle_t = 0.0
        self.turns = 0
        self.steer = 0
        self.cur = self.tanks[self.prng.randrange(n)]
        self.winner = None
        self.winners = []
        self.win_label = None
        self.win_color = INK
        self.over_t = 0.0
        self.fired_kinds = set()
        self.fired_keys = set()
        self.drill_snd_t = 0.0
        self.fire_snd_t = 0.0
        self.deflections = 0
        self.sync = None            # online.Session: owns turn ends and sees every shot
        self.weather = weather
        self._flakes = None
        self.drops = []
        if weather == "rain":
            self.drops = [[self.prng.uniform(0, W), self.prng.uniform(HUD_H, H), self.prng.uniform(520, 720)]
                          for _ in range(150)]
        elif weather == "snow":
            self.drops = [[self.prng.uniform(0, W), self.prng.uniform(HUD_H, H), self.prng.uniform(40, 80)]
                          for _ in range(140)]
        if match.flags.get("moon"):
            self.refresh_sky()

    # ------------------------------------------------------------ world rules
    @property
    def g(self):
        f = self.match.flags
        return GRAVITY * (0.17 if f.get("moon") else (0.45 if f.get("floaty") else 1.0))

    @property
    def wind_eff(self):
        f = self.match.flags
        return 0.0 if (f.get("nowind") or f.get("moon")) else self.wind

    def is_enemy(self, a, b):
        if a is None or b is None or a is b:
            return False
        if a.player.team is None or b.player.team is None:
            return True
        return a.player.team != b.player.team

    def side(self, t):
        return ("team", t.player.team) if t.player.team is not None else ("solo", t.player.idx)

    def refresh_sky(self):
        if self.match.flags.get("moon"):
            if self.bg_space is None:
                self.bg_space = make_space_background(np.random.default_rng(7))
            self.bg = self.bg_space
        else:
            self.bg = self.bg_normal
        self.world = self.bg.copy()
        self.world.blit(self.terrain.surf, (0, 0))

    # ------------------------------------------------------------ helpers
    def play(self, name, vol=1.0):
        if self.sound:
            self.sound.play(name, vol)

    def alive_tanks(self):
        return [t for t in self.tanks if t.alive]

    def tank_hit(self, x, y, ignore=None, rad=11):
        for t in self.tanks:
            if not t.alive or t is ignore:
                continue
            cx, cy = t.center()
            if (x - cx) ** 2 + (y - cy) ** 2 < rad * rad:
                return t
        return None

    def ground_under(self, t):
        g = H
        for dx in (-9, -5, 0, 5, 9):
            g = min(g, self.terrain.surface_y(t.x + dx, t.y - 2))
        return g

    def add_particles(self, x, y, n, color, speed=160, kind=0, life=0.9, size=2, up=0.0, *, rng=None):
        n = min(n, max(0, MAX_PARTICLES - len(self.particles)))
        r = self.prng if rng is None else rng
        rainbow = self.match.flags.get("rainbow") and kind == 2
        for i in range(n):
            a = r.uniform(0, 2 * math.pi)
            s = r.uniform(0.25, 1.0) * speed
            lf = life * r.uniform(0.6, 1.2)
            c = hue_rgb(self.time * 0.7 + i / max(1, n)) if rainbow else color
            self.particles.append([x, y, math.cos(a) * s, math.sin(a) * s - up, lf, lf, c, size, kind])

    def show_destruction(self, tank):
        """Eject earth and metal once per wreck, independently of damage and terrain."""
        seat = tank.player.idx
        if seat in self.shown_destruction:
            return
        self.shown_destruction.add(seat)
        if tank.y >= H:
            return
        x, y = tank.x, tank.y - 10
        style = DESTRUCTION_STYLES[(self.destruction_offset + seat) % len(DESTRUCTION_STYLES)]
        self.blasts.append(Blast(x, y, 46, destruction=style))
        rng = self.destruction_rng
        if style == "rupture":
            dirt, sparks, shards, speed, lift = 36, 18, 12, 380, 170
        elif style == "fountain":
            dirt, sparks, shards, speed, lift = 22, 38, 8, 180, 310
        else:
            dirt, sparks, shards, speed, lift = 30, 24, 10, 270, 225
        for side in (-1, 1):
            edge = x + side * 20
            ground = self.terrain.surface_y(edge, y)
            if ground < H and ground - y <= 54:
                color = self.terrain.sample_color(edge, ground + 2)
                self.add_particles(edge, ground - 3, dirt // 2, color, speed=speed, life=1.7,
                                   size=3, up=lift, rng=rng)
        self.add_particles(x, y, sparks, (255, 181, 76), speed=speed * 0.7, kind=2, life=0.9,
                           size=3, up=lift * 0.75, rng=rng)
        self.add_particles(x, y, shards, tank.player.color, speed=speed * 0.85, kind=4, life=1.5,
                           size=6, up=lift, rng=rng)
        self.add_particles(x, y, 11, (77, 69, 65), speed=83, kind=1, life=2.1, size=7, up=65, rng=rng)
        self.play("dirt" if style == "rupture" else "rumble", 0.55)

    def trace(self, tank, angle, power, t_max=20.0, dt=1 / 40, weapon=None):
        """Flight path from the muzzle: (xs, ys, end_index, hit) with the round's gravity and wind."""
        a = math.radians(angle)
        px, py = tank.pivot()
        x0, y0 = px + math.cos(a) * 17, py - math.sin(a) * 17
        v = power * POWER_TO_SPEED
        vx, vy = math.cos(a) * v, -math.sin(a) * v
        ax = self.wind_eff * WIND_ACCEL
        ts = np.arange(1, int(t_max / dt)) * dt
        drift = np.minimum(ts, -vy / self.g) if (weapon or tank.weapon) == "comet" else ts
        xs = x0 + vx * drift + 0.5 * ax * drift * drift
        if self.match.wrap_edges:
            xs %= W
        ys = y0 + vy * ts + 0.5 * self.g * ts * ts
        xi = xs.astype(int)
        yi = ys.astype(int)
        out = (xi < 0) | (xi >= W)
        below = yi >= H
        inb = ~out & (yi >= 0) & ~below
        hit = below.copy()
        hit[inb] |= self.terrain.solid[xi[inb], yi[inb]]
        for t in self.tanks:
            if not t.alive:
                continue
            cx, cy = t.center()
            near = (xs - cx) ** 2 + (ys - cy) ** 2 < 121
            if t is tank:
                near[: int(0.3 / dt)] = False
            hit |= near
        ev = hit | out
        i = int(ev.argmax())
        if not ev[i]:
            return xs, ys, len(xs) - 1, False
        return xs, ys, i, bool(hit[i] and not out[i])

    # ------------------------------------------------------------ actions
    def set_weapon(self, key):
        if self.cur.player.has(key):
            self.cur.weapon = key

    def cycle_weapon(self, d=1):
        p = self.cur.player
        owned = [k for k in WEAPON_KEYS if p.has(k) and (k != "starfall" or p.inv.get(k, 0) > 0)]
        if self.cur.weapon not in owned:
            self.cur.weapon = "pebble"
            return
        i = owned.index(self.cur.weapon)
        self.cur.weapon = owned[(i + d) % len(owned)]

    def use_shield(self):
        t = self.cur
        if self.phase != "aim" or t.player.inv.get("shield", 0) <= 0 or t.shield >= SHIELD_HP:
            return False
        t.player.inv["shield"] -= 1
        t.shield = SHIELD_HP
        self.play("shield")
        return True

    def use_repair(self):
        t = self.cur
        if self.phase != "aim" or t.player.inv.get("repair", 0) <= 0 or t.hp >= TANK_MAX_HP:
            return False
        t.player.inv["repair"] -= 1
        gain = min(TANK_MAX_HP - t.hp, REPAIR_HP)
        t.hp += gain
        self.floaters.append([t.x, t.y - 76, "+%d" % gain, (130, 230, 130), 1.2])
        self.play("buy")
        return True

    def use_magnet(self):
        t = self.cur
        if self.phase != "aim" or t.player.inv.get("lodestone", 0) <= 0 or t.magnet:
            return False
        t.player.inv["lodestone"] -= 1
        t.magnet = True
        self.add_particles(t.x, t.y - 10, 18, (200, 150, 255), speed=120, kind=2, life=0.6)
        self.play("shield", 0.8)
        return True

    def fire(self):
        if self.phase != "aim":
            return False
        t = self.cur
        if self.sync is not None:
            self.sync.fired(self, t)
        key = t.weapon if t.player.has(t.weapon) else "pebble"
        self.last_fire = (key, t.player.name, tuple((tank.hp, tank.shield) for tank in self.tanks))
        t.player.use(key)
        spec = WEAPON_BY_KEY[key]
        kind, params = spec[5], spec[6]
        self.fired_kinds.add(kind)
        self.fired_keys.add(key)
        mx, my = t.muzzle()
        a = math.radians(t.angle)
        self.trace_color = t.player.color
        self.trace_points = [(round(mx), round(my))]
        t.previous = PreviousShot(t.angle, t.power, self.wind_eff, self.trace_points)
        self.trace_projectile = None
        self.phase = "flight"
        self.turn_t = 0.0
        self.steer = 0
        self.add_particles(mx, my, 6, (200, 200, 205), speed=60, kind=1, life=0.8, size=3)
        self.add_particles(mx, my, 5, (255, 220, 150), speed=90, kind=2, life=0.25)
        if kind == "beam":
            self.fire_beam(t, params, mx, my, a)
        else:
            v = t.power * POWER_TO_SPEED
            self.trace_projectile = Projectile(key, kind, params, mx, my, math.cos(a) * v, -math.sin(a) * v, t)
            self.projectiles.append(self.trace_projectile)
            self.play("fire")
        if not t.player.has(key) or (key == "starfall" and t.player.inv.get(key, 0) <= 0):
            t.weapon = "pebble"
        return True

    def trace_beam(self, t, params, mx, my, a):
        """Return the beam endpoint and any tank it hits without changing the field."""
        dx, dy = math.cos(a), -math.sin(a)
        x, y = mx, my
        cut = 0
        hit = None
        dist = 0.0
        while dist < params["len"]:
            x += dx * 2
            y += dy * 2
            dist += 2
            if x < 0 or x >= W or y >= H or y < -200:
                break
            hit = self.tank_hit(x, y, ignore=t, rad=12)
            if hit:
                break
            if self.terrain.is_solid(x, y):
                cut += 2
                if cut > params["cut"]:
                    break
        return x, y, hit

    def fire_beam(self, t, params, mx, my, a):
        x, y, hit = self.trace_beam(t, params, mx, my, a)
        self.trace_points.append((round(x), round(y)))
        self.terrain.carve_line(mx, my, x, y, 3)
        self.beams.append([mx, my, x, y, 0.0, t.player.color])
        self.add_particles(x, y, 18, (255, 240, 200), speed=200, kind=2, life=0.5, size=2)
        self.play("beam")
        if hit:
            self.damage(hit, params["dmg"], t)
            self.blasts.append(Blast(x, y, 12))

    def teleport(self, t, x, y):
        if t is None or not t.alive:
            return
        self.add_particles(t.x, t.y - 8, 24, (190, 220, 255), speed=150, kind=2, life=0.6)
        t.x = float(min(max(x, 14), W - 14))
        xi = int(t.x)
        yi = int(min(max(y, HUD_H + 20), H - 1))
        col = self.terrain.solid[xi]
        if col[yi]:  # inside dirt: stand on top of this lump
            air = np.flatnonzero(~col[:yi])
            ty = int(air[-1]) + 1 if air.size else 0
        else:
            ty = self.terrain.surface_y(xi, yi)
        t.y = float(min(ty, H))
        t.falling = False
        t.vy = 0.0
        t.fall_from = t.y
        self.add_particles(t.x, t.y - 8, 30, (190, 220, 255), speed=170, kind=2, life=0.7)
        self.blasts.append(Blast(t.x, t.y - 8, 14, hue=0.58))
        self.play("shield")

    # ------------------------------------------------------------ cheats
    def cheat_kill(self, pred):
        n = 0
        for t in self.tanks:
            if t.alive and pred(t):
                t.hp = 0
                t.alive = False
                t.wreck = True
                t.player.deaths += 1
                self.pending.append([0.2 + 0.25 * n, ("deathblast", t, None)])
                n += 1
        if n and self.phase == "aim":
            self.phase = "settle"
            self.settle_t = 0.0
        return n

    # ------------------------------------------------------------ damage
    def damage(self, t, amount, owner):
        if not t.alive:
            return
        if t.player.god:
            if amount >= 1:
                self.floaters.append([t.x, t.y - 76, "0", (255, 220, 120), 0.8])
            return
        if t.shield > 0:
            absorbed = min(t.shield, amount)
            t.shield -= int(math.ceil(absorbed))
            amount -= absorbed
            if t.shield <= 0:
                t.shield = 0
                self.add_particles(t.x, t.y - 10, 16, (150, 230, 255), speed=140, kind=2, life=0.6)
        amount = int(round(amount))
        if amount <= 0:
            return
        amount = min(amount, t.hp)
        t.hp -= amount
        self.floaters.append([t.x, t.y - 76, "-%d" % amount, (255, 120, 100), 1.2])
        paid = self.is_enemy(owner, t)
        if paid:
            owner.player.money += amount * MONEY_PER_HP
            owner.player.damage += amount
        if t.hp <= 0:
            t.alive = False
            t.wreck = True
            t.player.deaths += 1
            if paid:
                owner.player.kills += 1
                owner.player.money += KILL_BONUS
            self.pending.append([0.35, ("deathblast", t, owner)])

    def explode(self, x, y, r, dmg, owner, sound=True, hue=None, sunburst=False, *, fireball=True):
        cols = []
        for _ in range(6):
            sx = x + self.prng.uniform(-r, r) * 0.7
            sy = y + self.prng.uniform(-r, r) * 0.7
            if self.terrain.is_solid(sx, sy):
                cols.append(self.terrain.sample_color(sx, sy))
        self.terrain.carve(x, y, r)
        if self.match.flags.get("rainbow"):
            hue = self.time * 0.37 + x * 0.002
        if fireball:
            self.blasts.append(Blast(x, y, r, hue=hue, sunburst=sunburst))
        self.shake = max(self.shake, min(16.0, r / 4.5))
        for t in self.tanks:
            if not t.alive:
                continue
            cx, cy = t.center()
            d = math.hypot(cx - x, cy - y)
            if d < r + 12:
                f = 1.0 - max(0.0, d - 8) / (r + 12)
                self.damage(t, dmg * max(0.2, f), owner)
        for c in cols:
            self.add_particles(x, y, 5, c, speed=220 + r * 2, kind=0, life=1.1, size=3, up=120)
        self.add_particles(x, y, 10 + r // 5, (255, 196, 90), speed=200 + r * 2, kind=2, life=0.55)
        self.add_particles(x, y, 3 + r // 14, (255, 240, 200), speed=70, kind=3, life=0.9, size=2, up=60)
        self.add_particles(x, y, 4 + r // 12, (90, 88, 92), speed=40, kind=1, life=1.8, size=5, up=30)
        if sound:
            self.play("boom_l" if r >= 50 else "boom_s", 0.6 + min(0.4, r / 120))
            if sunburst:
                self.play("rumble", 0.78)

    # ------------------------------------------------------------ projectiles
    def impact(self, p, x, y, tank, prevx, prevy):
        if p is self.trace_projectile:
            self.trace_points.append((round(x), round(y)))
        k = p.kind
        prm = p.p
        if k in ("shell", "cluster", "guided"):
            self.explode(x, y, prm["r"], prm["dmg"], p.owner)
            p.dead = True
        elif k == "dive":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner, hue=0.54)
            p.dead = True
        elif k == "echo":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner, hue=0.76)
            p.x, p.y, p.age, p.mode = x, y, 0.0, "echo"
            p.trail.clear()
        elif k == "fault":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner, hue=0.08)
            p.x, p.y, p.age, p.mode = x, y, 0.0, "fault"
            p.trail.clear()
            self.play("dirt", 0.65)
        elif k == "ward":
            self.ward_burst(x, y, prm, p.owner)
            p.dead = True
        elif k == "sunburst":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner, sunburst=True)
            p.dead = True
        elif k == "pinwheel":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner, hue=0.92)
            fragment = {"r": prm["fragment_r"], "dmg": prm["fragment_dmg"]}
            carry = max(-38.0, min(38.0, p.vx * 0.15))
            for vx, vy in ((-145, -165), (-78, -116), (78, -116), (145, -165)):
                self.projectiles.append(Projectile(p.key, "shell", fragment, x, y - 9, vx + carry, vy, p.owner))
            p.dead = True
        elif k == "rampart":
            if 0 <= x < W:
                ground = min(H - 2, self.terrain.surface_y(x))
                for lift, width in ((0, 26), (12, 24), (24, 22), (36, 18), (48, 15)):
                    self.terrain.add_dirt(x, ground - lift, width)
                self.blasts.append(Blast(x, ground - 24, 32, dirt=True))
                self.add_particles(x, ground - 36, 20, self.terrain.pal["loose"], speed=95, kind=0, life=0.7)
                self.play("dirt")
            p.dead = True
        elif k == "roller":
            if tank:
                self.explode(x, y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
                return
            p.mode = "roll"
            p.x, p.y = prevx, prevy
            hl = self.terrain.surface_y(p.x - 8, p.y - 40)
            hr = self.terrain.surface_y(p.x + 8, p.y - 40)
            if hl > hr + 2:
                p.dir = -1
            elif hr > hl + 2:
                p.dir = 1
            else:
                p.dir = 1 if p.vx >= 0 else -1
            p.speed = max(70.0, abs(p.vx) * 0.6)
            self.play("bounce", 0.6)
        elif k == "bouncer":
            if tank or p.bounces <= 0:
                self.explode(x, y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
                return
            p.bounces -= 1
            nx = ny = 0.0
            for ox in range(-4, 5, 2):
                for oy in range(-4, 5, 2):
                    if self.terrain.is_solid(x + ox, y + oy):
                        nx -= ox
                        ny -= oy
            ln = math.hypot(nx, ny)
            nx, ny = (0.0, -1.0) if ln < 1e-6 else (nx / ln, ny / ln)
            dot = p.vx * nx + p.vy * ny
            if dot < 0:
                p.vx -= 2 * dot * nx
                p.vy -= 2 * dot * ny
            p.vx *= 0.72
            p.vy *= 0.72
            p.x, p.y = prevx, prevy
            self.blasts.append(Blast(x, y, 8))
            self.terrain.carve(x, y, 6, scorch=True)
            self.play("bounce")
            if math.hypot(p.vx, p.vy) < 50:
                self.explode(x, y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
        elif k == "digger":
            if tank:
                self.explode(x, y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
                return
            ln = math.hypot(p.vx, p.vy) or 1.0
            p.dx, p.dy = p.vx / ln, p.vy / ln
            p.mode = "drill"
            p.x, p.y = x, y
            p.travel = 0.0
            self.play("drill")
        elif k == "dirt":
            self.terrain.add_dirt(x, y, prm["r"])
            self.blasts.append(Blast(x, y, prm["r"] * 0.6, dirt=True))
            self.add_particles(x, y, 30, self.terrain.pal["loose"], speed=200, kind=0, life=1.0, size=3, up=80)
            self.play("dirt")
            p.dead = True
        elif k == "fire":
            self.explode(x, y, prm["r"], prm["dmg"], p.owner)
            hl = self.terrain.surface_y(x - 10, y - 40)
            hr = self.terrain.surface_y(x + 10, y - 40)
            bias = -1 if hl > hr else 1
            for _ in range(prm["n"]):
                d = bias if self.prng.random() < 0.7 else -bias
                self.fires.append([x + self.prng.uniform(-12, 12), y - 2, d, self.prng.uniform(35, 95),
                                   prm["life"] * self.prng.uniform(0.6, 1.0), p.owner])
            self.play("dirt", 0.8)
            p.dead = True
        elif k == "teleport":
            self.teleport(p.owner, x, y)
            p.dead = True

    def ward_burst(self, x, y, params, owner):
        radius = params["r"]
        self.blasts.append(Blast(x, y, radius, hue=0.43))
        for t in self.tanks:
            if not t.alive or self.is_enemy(owner, t):
                continue
            cx, cy = t.center()
            if math.hypot(cx - x, cy - y) > radius:
                continue
            gain = min(SHIELD_HP - t.shield, params["shield"])
            if gain > 0:
                t.shield += gain
                self.floaters.append([t.x, t.y - 76, "+%d shield" % gain, (122, 238, 208), 1.2])
        self.play("shield")

    def sweep_fault(self, p):
        prm = p.p
        for direction in (-1, 1):
            x = p.x + direction * p.travel
            if 0 <= x < W:
                y = self.terrain.surface_y(x)
                if y < H:
                    self.terrain.carve(x, y + prm["depth"], prm["r"])
                    self.blasts.append(Blast(x, y, prm["r"], hue=0.08))

    def split_cluster(self, p):
        prm = p.p
        n = prm["n"]
        for i in range(n):
            off = (i - (n - 1) / 2) * 48
            q = Projectile(p.key, "shell", {"r": prm["r"], "dmg": prm["dmg"]},
                           p.x, p.y, p.vx + off, p.vy - 20 + self.prng.uniform(-15, 15), p.owner)
            q.age = 1.0
            self.projectiles.append(q)
        self.add_particles(p.x, p.y, 12, (255, 230, 160), speed=120, kind=2, life=0.4)
        self.play("click", 0.8)
        p.dead = True

    def step_projectile(self, p, dt):
        if p.mode in ("fly", "dive"):
            ax = 0.0 if p.mode == "dive" else self.wind_eff * WIND_ACCEL
            ay = self.g
            for t in self.tanks:  # a lodestone field shoves enemy shells away
                if t.magnet and t.alive and self.is_enemy(p.owner, t):
                    cx, cy = t.center()
                    dx, dy = p.x - cx, p.y - cy
                    d = math.hypot(dx, dy)
                    if 1 < d < MAGNET_R:
                        f = 150000.0 / (d + 40)
                        ax += f * dx / d
                        ay += f * dy / d
                        if not p.deflected:
                            p.deflected = True
                            self.deflections += 1
                            self.play("bounce", 0.5)
            if p.kind == "guided" and self.steer and p.owner is self.cur:
                a = -self.steer * p.p["turn"] * dt
                ca, sa = math.cos(a), math.sin(a)
                p.vx, p.vy = p.vx * ca - p.vy * sa, p.vx * sa + p.vy * ca
            if p.kind == "dive" and p.mode == "fly" and ay > 0 and p.vy + ay * dt >= 0:
                apex = max(0.0, -p.vy / ay)
                nx = p.x + p.vx * apex + 0.5 * ax * apex * apex
                p.mode = "dive"
                p.vx = 0.0
            else:
                nx = p.x + p.vx * dt + 0.5 * ax * dt * dt
                p.vx += ax * dt
            ny = p.y + p.vy * dt + 0.5 * ay * dt * dt
            p.vy += ay * dt
            p.age += dt
            p.spin += dt * 12
            if p.kind == "cluster" and p.vy > 0:
                self.split_cluster(p)
                return
            prevx = p.x
            if self.match.wrap_edges:
                wrapped = nx % W
                prevx += wrapped - nx
                nx = wrapped
            if nx < -60 or nx > W + 60 or p.age > 40:
                p.dead = True
                return
            if ny >= H - 1:
                self.impact(p, nx, H - 2, None, prevx, p.y)
                return
            hit = self.tank_hit(nx, ny, p.owner if p.age < 0.3 else None)
            if hit or self.terrain.is_solid(nx, ny):
                self.impact(p, nx, ny, hit, prevx, p.y)
            else:
                p.x, p.y = nx, ny
        elif p.mode == "echo":
            p.age += dt
            if p.age >= p.p["delay"]:
                self.explode(p.x, p.y, p.p["echo_r"], p.p["echo_dmg"], p.owner, hue=0.82)
                p.dead = True
        elif p.mode == "fault":
            p.age += dt
            step = p.p["step"]
            steps = min(p.p["pulses"], int(p.age / p.p["interval"]))
            while p.travel < steps * step:
                p.travel += step
                self.sweep_fault(p)
            p.dead = steps == p.p["pulses"]
        elif p.mode == "roll":
            p.roll_t += dt
            p.spin += dt * p.dir * 20
            nx = p.x + p.dir * p.speed * dt
            prm = p.p
            if nx < 1 or nx >= W - 1:
                p.dead = True
                return
            if self.tank_hit(nx, p.y - 4, None, rad=13) or self.terrain.is_solid(nx, p.y - 7):
                self.explode(p.x, p.y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
                return
            gy = self.terrain.surface_y(nx, p.y - 6) - 1
            if gy > p.y + 4:
                p.mode = "fly"
                p.vx = p.dir * p.speed
                p.vy = 0.0
                p.x = nx
                return
            slope = (gy - p.y) / max(1e-3, abs(nx - p.x))
            p.speed += slope * 420 * dt * (self.g / GRAVITY) - 40 * dt
            p.x, p.y = nx, gy
            if p.speed < 18 or p.roll_t > 5.0 or p.y >= H - 2:
                self.explode(p.x, p.y, prm["r"], prm["dmg"], p.owner)
                p.dead = True
        elif p.mode == "drill":
            prm = p.p
            d = 330 * dt
            p.x += p.dx * d
            p.y += p.dy * d
            p.travel += d
            p.spin += dt * 30
            self.terrain.carve(p.x, p.y, prm["w"] / 2, scorch=False)
            if self.prng.random() < 0.25:
                self.add_particles(p.x, p.y, 1, self.terrain.pal["loose"], speed=90, kind=0, life=0.6, size=2)
            hit = self.tank_hit(p.x, p.y, p.owner if p.travel < 30 else None)
            if hit or p.travel >= prm["len"] or not (0 <= p.x < W) or p.y >= H - 1:
                self.explode(min(max(p.x, 0), W - 1), min(p.y, H - 2), prm["r"], prm["dmg"], p.owner)
                p.dead = True

    # ------------------------------------------------------------ fire
    def update_fires(self, dt):
        if not self.fires:
            return
        dps = WEAPON_BY_KEY["cinderflow"][6]["dps"]
        keep = []
        for f in self.fires:
            f[4] -= dt
            if f[4] <= 0:
                continue
            nx = f[0] + f[2] * f[3] * dt
            if nx < 1 or nx > W - 2:
                continue
            gy = self.terrain.surface_y(nx, f[1] - 7)
            if gy < f[1] - 6:          # wall: turn back
                f[2] = -f[2]
                f[3] *= 0.6
            else:
                oy = f[1]
                f[1] = min(float(gy), f[1] + 260 * dt) if gy > f[1] + 1 else float(gy)
                f[0] = nx
                f[3] = max(15.0, min(160.0, f[3] + (f[1] - oy) * 6 - 10 * dt))
            for t in self.tanks:
                if t.alive and abs(t.x - f[0]) < 14 and abs(t.y - f[1]) < 16:
                    acc = self.burn.setdefault(t, [0.0, f[5]])
                    acc[0] += dps * dt
                    acc[1] = f[5]
            if self.prng.random() < 0.06:
                self.add_particles(f[0], f[1] - 3, 1, (80, 70, 70), speed=20, kind=1, life=1.2, size=3, up=20)
            keep.append(f)
        self.fires = keep
        self.fire_snd_t -= dt
        if self.fires and self.fire_snd_t <= 0:
            self.play("dirt", 0.25)
            self.fire_snd_t = 0.5
        for t, acc in list(self.burn.items()):
            if acc[0] >= 5 or (not self.fires and acc[0] >= 1):
                amt = int(acc[0])
                acc[0] -= amt
                self.damage(t, amt, acc[1])
        if not self.fires:
            self.burn.clear()

    # ------------------------------------------------------------ tanks
    def update_tanks(self, dt):
        moving = False
        g = self.g
        for t in self.tanks:
            if t.wreck and not t.alive and t.y >= H:
                continue
            gr = self.ground_under(t)
            if gr > t.y + 0.5:
                if not t.falling:
                    t.falling = True
                    t.fall_from = t.y
                    t.vy = 0.0
                t.vy += g * dt
                if (t.alive and not t.chute and t.y - t.fall_from > FALL_SAFE
                        and t.player.inv.get("chute", 0) > 0):
                    t.chute = True
                    t.player.inv["chute"] -= 1
                    self.play("chute")
                if t.chute:
                    t.vy = min(t.vy, 70.0)
                t.y = min(t.y + t.vy * dt, gr, float(H))
                moving = True
            elif t.falling:
                dist = t.y - t.fall_from
                t.falling = False
                t.vy = 0.0
                if t.alive:
                    if not t.chute and dist > FALL_SAFE:
                        owner = self.cur if self.cur is not t else None
                        self.damage(t, (dist - FALL_SAFE) * FALL_DMG * (g / GRAVITY) ** 0.5, owner)
                        self.add_particles(t.x, t.y, 10, (150, 140, 130), speed=80, kind=1, life=0.8, size=3)
                    if dist > 4:
                        self.play("thud", 0.7)
                t.chute = False
        return moving

    # ------------------------------------------------------------ turn flow
    def sides_alive(self):
        return {self.side(t) for t in self.tanks if t.alive}

    def finish_turn(self):
        if len(self.sides_alive()) <= 1 or self.turns >= TURN_CAP:
            self.end_round()
        else:
            self.next_turn()

    def next_turn(self, cur=None, wind=None):
        """Pass the turn on. Online, the shooter's machine decided cur (tank index) and wind."""
        n = len(self.tanks)
        if cur is not None:
            self.cur = self.tanks[cur]
        else:
            i = self.tanks.index(self.cur)
            for k in range(1, n + 1):
                c = self.tanks[(i + k) % n]
                if c.alive:
                    self.cur = c
                    break
        if wind is not None:
            self.wind = float(wind)
        elif self.prng.random() < 0.15:
            self.wind = float(self.prng.randint(-MAX_WIND, MAX_WIND))
        else:
            self.wind = float(max(-MAX_WIND, min(MAX_WIND, round(self.wind + self.prng.uniform(-3, 3)))))
        self.turns += 1
        self.turn_t = 0.0
        self.phase = "aim"
        self.steer = 0
        if not self.cur.player.has(self.cur.weapon):
            self.cur.weapon = "pebble"

    def end_round(self):
        sides = self.sides_alive()
        self.winners = []
        if len(sides) == 1:
            kind, val = next(iter(sides))
            if kind == "team":
                self.winners = [p for p in self.match.players if p.team == val]
                self.win_label = "Team " + TEAM_NAMES[val]
                self.win_color = TEAM_COLORS[val]
            else:
                p = self.match.players[val]
                self.winners = [p]
                self.win_label = p.name
                self.win_color = p.color
        self.winner = self.winners[0] if self.winners else None
        for p in self.match.players:
            p.money += ROUND_STIPEND
        for p in self.winners:
            p.wins += 1
            p.money += SURVIVOR_BONUS
        self.phase = "over"
        self.over_t = 0.0
        self.play("round", 0.8)

    def update(self, dt):
        self.time += dt
        self.turn_t += dt
        sdt = dt / SUBSTEPS
        for _ in range(SUBSTEPS):
            if not self.projectiles:
                break
            for p in list(self.projectiles):
                if not p.dead:
                    self.step_projectile(p, sdt)
            self.projectiles = [p for p in self.projectiles if not p.dead]
        for p in self.projectiles:
            if p is self.trace_projectile:
                x, y = self.trace_points[-1]
                if (x - p.x) ** 2 + (y - p.y) ** 2 >= 64:
                    if len(self.trace_points) >= 256:
                        self.trace_points[:] = self.trace_points[::2]
                    self.trace_points.append((round(p.x), round(p.y)))
            p.trail.append((p.x, p.y))
            if len(p.trail) > 16:
                p.trail.pop(0)
            if p.mode == "drill":
                self.drill_snd_t -= dt
                if self.drill_snd_t <= 0:
                    self.play("drill", 0.5)
                    self.drill_snd_t = 0.22
            if p.key == "starfall" and self.prng.random() < 0.6:
                self.add_particles(p.x, p.y, 1, (255, 250, 210), speed=40, kind=2, life=0.6)
        self.update_fires(dt)
        for ev in list(self.pending):
            ev[0] -= dt
            if ev[0] <= 0:
                self.pending.remove(ev)
                kind, t, owner = ev[1]
                if kind == "deathblast":
                    self.explode(t.x, t.y - 6, 34, 30, owner, fireball=False)
                    self.add_particles(t.x, t.y - 8, 20, t.player.color, speed=200, kind=0, life=1.2, size=3, up=150)
                    self.show_destruction(t)
        for b in self.blasts:
            b.t += dt
        self.blasts = [b for b in self.blasts if b.t < b.dur]
        for bm in self.beams:
            bm[4] += dt
        self.beams = [bm for bm in self.beams if bm[4] < 0.6]
        self.update_particles(dt)
        self.update_weather(dt)
        for f in self.floaters:
            f[1] -= 26 * dt
            f[4] -= dt
        self.floaters = [f for f in self.floaters if f[4] > 0]
        moving = self.terrain.step_fall()
        tanks_moving = self.update_tanks(dt)
        rng = self.terrain.flush()
        if rng:
            x0, x1 = rng
            area = pygame.Rect(x0, 0, x1 - x0, H)
            self.world.blit(self.bg, (x0, 0), area)
            self.world.blit(self.terrain.surf, (x0, 0), area)
        self.shake *= math.exp(-dt * 5.5)
        if self.shake < 0.3:
            self.shake = 0.0
        if self.phase == "flight" and not self.projectiles and not self.beams:
            self.phase = "settle"
            self.settle_t = 0.0
        if self.phase == "settle":
            self.settle_t += dt
            if (not moving and not tanks_moving and not self.pending and not self.projectiles
                    and not self.fires and self.settle_t > (0.15 if self.fast else 0.55)):
                if self.sync is None:
                    self.finish_turn()
                else:
                    self.sync.settled(self)     # sends or waits for the shooter's result
        elif self.phase == "over":
            self.over_t += dt

    def update_particles(self, dt):
        drift = self.wind_eff * 6
        g = self.g
        keep = []
        solid = self.terrain.is_solid
        for q in self.particles:
            q[4] -= dt
            if q[4] <= 0:
                continue
            kind = q[8]
            if kind == 1:          # smoke: drifts with the wind, rises
                q[2] += (drift - q[2]) * dt
                q[3] += (-30 - q[3]) * dt
            elif kind in (0, 4):   # earth and metal: fall and stop on dirt
                q[3] += g * dt
            elif kind == 2:        # spark: drag and light gravity
                q[2] *= 1 - 1.8 * dt
                q[3] = q[3] * (1 - 1.8 * dt) + g * 0.5 * dt
            else:                  # ember: floats up and flickers
                q[2] += (drift - q[2]) * dt * 0.5
                q[3] += (-40 - q[3]) * dt
            q[0] += q[2] * dt
            q[1] += q[3] * dt
            if kind in (0, 4) and solid(q[0], q[1]):
                continue
            keep.append(q)
        self.particles = keep

    def update_weather(self, dt):
        if not self.drops or self.match.flags.get("moon"):
            return
        snow = self.weather == "snow"
        drift = self.wind_eff * (22 if not snow else 12)
        solid = self.terrain.solid
        for i, d in enumerate(self.drops):
            d[1] += d[2] * dt
            d[0] += (drift + (math.sin(self.time * 1.7 + i) * 14 if snow else 0)) * dt
            xi, yi = int(d[0]), int(d[1])
            if yi >= H or xi < 0 or xi >= W or (yi > 0 and solid[xi, yi]):
                d[0] = self.prng.uniform(-40, W + 40)
                d[1] = self.prng.uniform(HUD_H - 60, HUD_H)

    # ------------------------------------------------------------ drawing
    def shake_offset(self):
        if not self.shake_on or self.shake <= 0:
            return 0, 0
        t, s = self.time, self.shake
        return (int(s * (0.6 * math.sin(t * 57) + 0.4 * math.sin(t * 31 + 1.3))),
                int(s * (0.6 * math.sin(t * 49 + 0.7) + 0.4 * math.sin(t * 23 + 2.1))))

    def draw(self, dst, show_aim=False, show_trace=False, own_trace=False):
        ox, oy = self.shake_offset()
        if ox or oy:
            dst.fill(self.bg.get_at((0, HUD_H)))
        dst.blit(self.world, (ox, oy))
        trace, color = self.trace_points, self.trace_color
        if own_trace and self.cur.previous:
            trace, color = self.cur.previous.points, self.cur.player.color
        if show_trace and len(trace) > 1:
            points = [(x + ox, y + oy) for x, y in trace]
            ends = []
            if self.match.wrap_edges:
                ends = [i for i, (a, b) in enumerate(zip(points, points[1:]), 1) if abs(a[0] - b[0]) > W / 2]
            start = 0
            for end in (*ends, len(points)):
                if end - start >= 2:
                    line = points[start:end]
                    pygame.draw.lines(dst, (32, 31, 53), False, line, 3)
                    pygame.draw.lines(dst, ui.lerp_col(color, (236, 225, 198), 0.25), False, line, 1)
                start = end
        for t in self.tanks:
            self.draw_tank(dst, t, ox, oy)
        for f in self.fires:
            fl = 0.5 + 0.5 * math.sin(self.time * 23 + f[0])
            pygame.draw.circle(dst, (200, 60, 20), (int(f[0]) + ox, int(f[1]) - 3 + oy), 4)
            pygame.draw.circle(dst, (255, int(120 + 110 * fl), 40), (int(f[0]) + ox, int(f[1]) - 4 + oy), 2 + int(fl * 2))
        if show_aim and self.phase == "aim":
            t = self.cur
            mx, my = t.muzzle()
            a = math.radians(t.angle)
            ln = 18 + t.power * 1.1
            for i in range(0, int(ln), 9):
                pygame.draw.circle(dst, (250, 246, 230),
                                   (int(mx + math.cos(a) * i + ox), int(my - math.sin(a) * i + oy)), 2)
        for p in self.projectiles:
            self.draw_projectile(dst, p, ox, oy)
        for bm in self.beams:
            x0, y0, x1, y1, tt, col = bm
            k = 1 - tt / 0.6
            pygame.draw.line(dst, ui.lerp_col((60, 20, 30), col, k), (x0 + ox, y0 + oy), (x1 + ox, y1 + oy),
                             max(1, int(7 * k)))
            pygame.draw.line(dst, ui.lerp_col((80, 80, 80), (255, 255, 255), k), (x0 + ox, y0 + oy),
                             (x1 + ox, y1 + oy), 2)
        for b in self.blasts:
            self.draw_blast(dst, b, ox, oy)
        sky = self.bg.get_at((W // 2, HUD_H + 200))[:3]
        flick = int(self.time * 20)
        for q in self.particles:
            x, y = int(q[0]) + ox, int(q[1]) + oy
            kind = q[8]
            k = q[4] / q[5]
            if kind == 1:
                pygame.draw.circle(dst, ui.lerp_col(sky, q[6], k), (x, y), int(q[7] * (2 - k)))
            elif kind == 2:
                dst.fill(ui.lerp_col((160, 40, 20), q[6], k), (x, y, q[7], q[7]))
            elif kind == 3:
                if (flick + x) % 3:
                    dst.fill(ui.lerp_col((200, 80, 30), q[6], k), (x, y, 2, 2))
            elif kind == 4:
                spin = q[4] * 17 + q[5] * 9
                dx, dy = int(q[7] * math.cos(spin)), int(q[7] * math.sin(spin))
                col = ui.lerp_col((67, 60, 57), q[6], k)
                pygame.draw.polygon(dst, col, ((x - dx, y - dy), (x + dx, y + dy),
                                               (x - dy // 2, y + dx // 2)))
            else:
                dst.fill(q[6], (x, y, q[7], q[7]))
        self.draw_weather(dst)
        for t in self.tanks:
            self.draw_label(dst, t, ox, oy)
        if self.floaters:
            self.draw_floaters(dst, ox, oy)
        for p in self.projectiles:
            if p.y < HUD_H + 4 and 0 <= p.x < W:
                x = int(p.x)
                pygame.draw.polygon(dst, (255, 230, 150), [(x, HUD_H + 4), (x - 6, HUD_H + 14), (x + 6, HUD_H + 14)])
                ui.text(dst, "%d" % int(HUD_H - p.y), (x, HUD_H + 16), 12, (255, 230, 150), anchor="midtop", shadow=True)

    def draw_weather(self, dst):
        if not self.drops or self.match.flags.get("moon"):
            return
        if self.weather == "rain":
            dx = -self.wind_eff * 1.6
            col = (170, 190, 220) if self.tod != "night" else (110, 126, 160)
            for d in self.drops:
                x, y = int(d[0]), int(d[1])
                pygame.draw.line(dst, col, (x, y), (x + dx, y - 11))
        else:
            if self._flakes is None:   # soft round flakes in three sizes, drawn once
                self._flakes = []
                for r in (2, 3, 4):
                    f = pygame.Surface((2 * r + 2, 2 * r + 2), pygame.SRCALPHA)
                    pygame.draw.circle(f, (235, 242, 255, 110), (r + 1, r + 1), r + 1)
                    pygame.draw.circle(f, (250, 252, 255, 255), (r + 1, r + 1), r)
                    self._flakes.append((f, r + 1))
            for i, d in enumerate(self.drops):
                f, o = self._flakes[i % 3]
                dst.blit(f, (int(d[0]) - o, int(d[1]) - o))

    def draw_tank(self, dst, t, ox, oy):
        x, y = int(t.x) + ox, int(t.y) + oy
        if not t.alive:
            if t.wreck:
                hull = [(x - 12, y), (x + 12, y), (x + 8, y - 8), (x - 8, y - 8)]
                pygame.draw.polygon(dst, (44, 40, 40), hull)
                pygame.draw.line(dst, (30, 28, 28), (x - 2, y - 8), (x + 9, y - 13), 3)
                if self.prng.random() < 0.05 and len(self.particles) < 500:
                    self.particles.append([t.x, t.y - 8, 0, -20, 1.6, 1.6, (70, 68, 70), 4, 1])
            return
        col = t.player.color
        if t.chute:
            cy = y - 52
            pygame.draw.arc(dst, (250, 250, 250), (x - 22, cy - 14, 44, 30), 0, math.pi, 4)
            pygame.draw.polygon(dst, col, [(x - 20, cy), (x, cy - 13), (x + 20, cy)])
            for sx in (-19, 0, 19):
                pygame.draw.line(dst, (220, 220, 220), (x + sx, cy), (x, y - 14), 1)
        if t.magnet:
            for i in range(6):
                a0 = self.time * 1.6 + i * math.pi / 3
                pygame.draw.arc(dst, (190, 140, 255), (x - 30, y - 39, 60, 60), a0, a0 + 0.5, 2)
        if t.player.god:
            pygame.draw.circle(dst, (255, 210, 90), (x, y - 8), 17, 1)
        ui.draw_tank_icon(dst, x, y, col, 1.0, t.angle)
        if t.shield > 0:
            k = t.shield / SHIELD_HP
            sc = ui.lerp_col((90, 120, 160), (170, 235, 255), k)
            pygame.draw.circle(dst, sc, (x, y - 9), 23, 2)
            pygame.draw.circle(dst, ui.shade(sc, 0.7), (x, y - 9), 20, 1)

    def name_tag(self, t, x, y):
        name, size = ui.fit_text(t.player.name, 14, 144, True)
        w, h = ui.font(size, True).size(name)
        team = 12 if t.player.team is not None else 0
        r = pygame.Rect(0, 0, w + team + 14, h + 5)
        r.midbottom = (x, y - 44)
        r.left = max(3, min(W - 3 - r.w, r.left))
        return name, size, r

    def tank_display_rects(self, ox, oy):
        """Screen bounds of the hull, equipment and crew labels, including shake."""
        for t in self.tanks:
            x, y = int(t.x) + ox, int(t.y) + oy
            if t.alive:
                yield pygame.Rect(x - 32, y - (68 if t.chute else 40), 65, 74 if t.chute else 46)
                _, _, tag = self.name_tag(t, x, y - 22 * int(t.chute))
                yield tag.inflate(4, 4)
                if t is self.cur and self.phase == "aim":
                    yield pygame.Rect(x - 9, tag.y - 18, 19, 18)
            elif t.wreck:
                yield pygame.Rect(x - 14, y - 15, 29, 18)

    def draw_floaters(self, dst, ox, oy):
        occupied = list(self.tank_display_rects(ox, oy))
        for x, y, label, color, _ in reversed(self.floaters):
            image = ui.render(label, 18, color, True)
            rect = image.get_rect(center=(int(x) + ox, int(y) + oy))
            rect.left = max(3, min(rect.left, W - rect.width - 4))
            # Keep a number near its impact, moving upward to clear a nearby crew or number.
            while rect.top >= HUD_H:
                hit = rect.inflate(2, 4).collidelist(occupied)
                if hit == -1:
                    ui.text(dst, label, rect.topleft, 18, color, bold=True, shadow=True)
                    occupied.append(rect.inflate(2, 4))
                    break
                rect.bottom = occupied[hit].top - 3

    def draw_label(self, dst, t, ox, oy):
        if not t.alive:
            return
        x, y = int(t.x) + ox, int(t.y) + oy
        if t.chute:
            y -= 22
        name, size, tag = self.name_tag(t, x, y)
        active = t is self.cur and self.phase == "aim"
        ui.panel(dst, tag, (19, 22, 37), (255, 196, 99) if active else None, 5)
        ui.text(dst, name, (tag.right - 7, tag.centery), size, (255, 225, 157) if active else INK,
                bold=True, anchor="midright")
        if t.player.team is not None:
            pygame.draw.circle(dst, TEAM_COLORS[t.player.team], (tag.x + 9, tag.centery), 4)
        bar = pygame.Rect(x - 16, y - 40, 32, 5)
        dst.fill((20, 20, 26), bar.inflate(2, 2))
        w = int(32 * t.hp / TANK_MAX_HP)
        hc = (110, 220, 110) if t.hp > 60 else ((240, 200, 70) if t.hp > 30 else (240, 80, 70))
        if t.player.god:
            hc = (255, 210, 90)
        dst.fill(hc, (bar.x, bar.y, w, bar.h))
        if active:
            ay = tag.y - 14 + int(math.sin(self.time * 6) * 3)
            pygame.draw.polygon(dst, (255, 236, 170), [(x - 7, ay), (x + 7, ay), (x, ay + 8)])

    def draw_projectile(self, dst, p, ox, oy):
        tr = p.trail
        n = len(tr)
        hot = p.key == "starfall"
        tint = PROJECTILE_COLORS.get(p.kind) or PROJECTILE_COLORS.get(p.key)
        for i, (tx, ty) in enumerate(tr if p.mode not in ("echo", "fault") else ()):
            if i % 2:
                continue
            k = (i + 1) / max(1, n)
            c = ui.lerp_col((90, 90, 110), tint or (255, 230, 180), k)
            pygame.draw.circle(dst, c, (int(tx) + ox, int(ty) + oy), 1 + int(k * (5 if hot else 2)))
        x, y = int(p.x) + ox, int(p.y) + oy
        if hot:
            pygame.draw.circle(dst, (255, 200, 90), (x, y), 11)
            pygame.draw.circle(dst, (255, 255, 230), (x, y), 7)
        elif p.kind == "dirt":
            pygame.draw.circle(dst, self.terrain.pal["loose"], (x, y), 6)
            pygame.draw.circle(dst, ui.shade(self.terrain.pal["loose"], 0.6), (x, y), 6, 1)
        elif p.kind == "roller":
            pygame.draw.circle(dst, (60, 60, 64), (x, y - 3), 5)
            a = p.spin
            pygame.draw.line(dst, (230, 200, 90), (x, y - 3), (x + math.cos(a) * 5, y - 3 + math.sin(a) * 5), 2)
        elif p.kind == "digger":
            a = math.atan2(p.vy if p.mode == "fly" else p.dy, p.vx if p.mode == "fly" else p.dx)
            pts = [(x + math.cos(a) * 8, y + math.sin(a) * 8), (x + math.cos(a + 2.5) * 6, y + math.sin(a + 2.5) * 6),
                   (x + math.cos(a - 2.5) * 6, y + math.sin(a - 2.5) * 6)]
            pygame.draw.polygon(dst, (200, 200, 210), pts)
        elif p.kind == "bouncer":
            pygame.draw.circle(dst, (120, 220, 255), (x, y), 4)
            pygame.draw.circle(dst, (255, 255, 255), (x, y), 2)
        elif p.kind == "cluster":
            pygame.draw.circle(dst, (250, 200, 80), (x, y), 5)
            pygame.draw.circle(dst, (120, 70, 20), (x, y), 5, 1)
        elif p.kind == "guided":
            a = math.atan2(p.vy, p.vx)
            pts = [(x + math.cos(a) * 9, y + math.sin(a) * 9), (x + math.cos(a + 2.4) * 7, y + math.sin(a + 2.4) * 7),
                   (x + math.cos(a - 2.4) * 7, y + math.sin(a - 2.4) * 7)]
            pygame.draw.polygon(dst, (120, 230, 200), pts)
            pygame.draw.polygon(dst, (20, 60, 50), pts, 1)
        elif p.kind == "fire":
            pygame.draw.circle(dst, (255, 120, 40), (x, y), 5)
            pygame.draw.circle(dst, (255, 230, 120), (x, y), 2)
        elif p.kind == "teleport":
            fl = int(self.time * 12) % 2
            pygame.draw.circle(dst, (190, 220, 255), (x, y), 5 + fl)
            pygame.draw.circle(dst, (255, 255, 255), (x, y), 2)
        elif p.kind == "dive":
            if p.mode == "dive":
                pygame.draw.polygon(dst, tint, [(x, y + 8), (x - 5, y - 7), (x + 5, y - 7)])
            else:
                pygame.draw.circle(dst, tint, (x, y), 5)
            pygame.draw.circle(dst, (240, 252, 255), (x, y), 2)
        elif p.kind == "echo":
            radius = 7 + int(6 * p.age / p.p["delay"]) if p.mode == "echo" else 6
            pygame.draw.circle(dst, tint, (x, y), radius, 2)
            pygame.draw.circle(dst, (249, 229, 255), (x, y), 3)
        elif p.kind == "fault":
            pygame.draw.polygon(dst, tint, [(x - 7, y + 4), (x - 4, y - 5),
                                            (x + 4, y - 5), (x + 7, y + 4)])
            pygame.draw.line(dst, (112, 64, 35), (x - 4, y + 1), (x + 4, y + 1), 2)
        elif p.kind == "ward":
            pygame.draw.polygon(dst, tint, [(x, y - 8), (x + 5, y), (x, y + 8), (x - 5, y)])
            pygame.draw.line(dst, (236, 255, 247), (x, y - 6), (x, y + 3), 2)
        elif tint:
            radius = 8 if p.kind == "sunburst" else (5 if p.kind != "shell" else 3)
            pygame.draw.circle(dst, (36, 29, 43), (x, y), radius + 1)
            pygame.draw.circle(dst, tint, (x, y), radius)
            pygame.draw.circle(dst, INK, (x - 1, y - 1), max(1, radius // 2))
        else:
            r = 3 if p.p.get("r", 20) < 30 else (4 if p.p.get("r", 20) < 60 else 6)
            pygame.draw.circle(dst, (30, 30, 34), (x, y), r + 1)
            pygame.draw.circle(dst, (250, 244, 220), (x, y), r - 1)

    def draw_blast(self, dst, b, ox, oy):
        k = b.t / b.dur
        x, y = int(b.x) + ox, int(b.y) + oy
        if b.destruction is not None:
            self.draw_destruction(dst, x, y, b)
            return
        if b.sunburst:
            self.draw_sunburst(dst, x, y, b.r, b.t)
            return
        if b.dirt:
            rr = int(b.r * min(1.0, k * 4))
            pygame.draw.circle(dst, ui.lerp_col((200, 170, 120), self.terrain.pal["loose"], k), (x, y), max(1, rr), 3)
            return
        if b.hue is not None:
            hot, mid, cool = hue_rgb(b.hue, 0.25), hue_rgb(b.hue + 0.15), hue_rgb(b.hue + 0.35, 0.9, 0.5)
        else:
            hot, mid, cool = (255, 250, 225), (240, 110, 36), (80, 50, 46)
        grow = min(1.0, k / 0.22)
        rr = int(b.r * (0.45 + 0.55 * grow))
        if k < 0.6 and b.r >= 14:  # shock ring runs ahead of the fireball
            sr = int(b.r * (0.6 + 1.3 * k / 0.6))
            pygame.draw.circle(dst, ui.lerp_col((255, 255, 255), mid, k / 0.6), (x, y), sr, max(1, int(3 * (1 - k / 0.6))))
        if k < 0.08:
            pygame.draw.circle(dst, (255, 255, 255), (x, y), int(rr * 1.15))
        elif k < 0.55:
            kk = k / 0.55
            pygame.draw.circle(dst, ui.lerp_col(hot, mid, kk), (x, y), rr)
            pygame.draw.circle(dst, ui.lerp_col((255, 255, 255), hot, kk), (x, y), int(rr * 0.58))
        else:
            kk = (k - 0.55) / 0.45
            pygame.draw.circle(dst, ui.lerp_col(mid, cool, kk), (x, y), int(rr * (1 + 0.2 * kk)), max(1, int(7 * (1 - kk))))

    def draw_destruction(self, dst, x, y, blast):
        sky = self.bg.get_at((min(W - 1, max(0, x)), min(H - 1, max(HUD_H, y - 60))))[:3]
        if blast.destruction == "rupture":
            pulses = ((0, 0, 0.00, 1.55, 0.22), (0, -4, 0.16, 1.12, 0.27))
            color = (243, 151, 80)
        elif blast.destruction == "fountain":
            pulses = ((0, -17, 0.04, 0.52, 0.84), (0, -39, 0.22, 0.65, 0.96))
            color = (255, 208, 127)
        else:
            pulses = ((-15, 0, 0.0, 0.62, 0.65), (16, -13, 0.19, 0.54, 0.68),
                      (-5, -27, 0.37, 0.7, 0.78))
            color = (244, 130, 95)
        for dx, dy, delay, width, height in pulses:
            age = (blast.t - delay) / 0.62
            if 0 <= age < 1:
                radius = blast.r * (0.25 + age * 1.65)
                w, h = max(2, int(radius * width)), max(2, int(radius * height))
                tint = ui.lerp_col(color, sky, 0.65 * age + (0.24 if self.reduced_blasts else 0))
                if age < 0.46:
                    heat = 1 - age / 0.46
                    core_w = max(2, int(w * (0.45 + 0.2 * heat)))
                    core_h = max(2, int(h * (0.45 + 0.2 * heat)))
                    hot = ui.lerp_col(tint, (253, 228, 176), heat * (0.36 if self.reduced_blasts else 0.83))
                    pygame.draw.ellipse(dst, hot, (x + dx - core_w, y + dy - core_h, core_w * 2, core_h * 2))
                pygame.draw.ellipse(dst, tint, (x + dx - w, y + dy - h, w * 2, h * 2),
                                    max(1, int(3 * (1 - age))))

    def draw_sunburst(self, dst, x, y, radius, t):
        # A ground shock front, a rising column and a wind-sheared canopy. This only draws pixels
        # so display settings never affect the crater, damage or online turn result.
        sky = self.bg.get_at((min(W - 1, max(0, x)), min(H - 1, max(HUD_H, y - radius))))[:3]
        for delay, stretch, color in ((0.0, 1.0, (255, 223, 167)), (0.13, 0.78, (255, 157, 86))):
            wave = (t - delay) / 0.82
            if 0 <= wave < 1:
                wide = int(radius * stretch * (0.58 + 2.2 * wave))
                high = max(2, wide // 4)
                col = ui.lerp_col(color, sky, 0.63 * wave + (0.28 if self.reduced_blasts else 0))
                pygame.draw.ellipse(dst, col, (x - wide, y - high, 2 * wide, 2 * high), max(1, int(5 - 4 * wave)))
        if t < 0.29:
            fire = min(1.0, t / 0.26)
            outer = int(radius * (0.52 + 0.54 * fire))
            ember = ui.lerp_col((248, 148, 76), (178, 78, 55), fire)
            core = ui.lerp_col((246, 162, 95) if self.reduced_blasts else (255, 244, 192), (249, 116, 48), fire)
            pygame.draw.circle(dst, ember, (x, y), outer)
            pygame.draw.circle(dst, core, (x, y - outer // 10), outer * 4 // 5)
            if not self.reduced_blasts:
                heat = ui.lerp_col((255, 251, 220), (255, 182, 87), fire)
                pygame.draw.circle(dst, heat, (x, y - outer // 7), outer // 2)
        if t < 0.82:
            ember = ui.lerp_col((255, 216, 136), sky, t / 0.82)
            for i in range(18):
                a = i * (2 * math.pi / 18) + math.sin(i) * 0.14
                reach = radius * (0.26 + t * (1.55 + 0.50 * math.sin(i * 3.1)))
                px = int(x + math.cos(a) * reach)
                py = int(y + math.sin(a) * reach * 0.55 - t * radius / 3)
                pygame.draw.line(dst, ember, (px, py),
                                 (int(px - math.cos(a) * 8), int(py - math.sin(a) * 5)), 2)
        rise = min(1.0, t / 0.95)
        fade = max(0, (t - 0.93) / 1.57)
        drift = self.wind_eff * 6 * t
        if t >= 0.12:
            for i in range(9):
                f = i / 8
                cy = int(y - radius * (0.1 + f * 1.25) * rise)
                cx = int(x + drift * f + math.sin(f * 10 + t * 2) * 11 * rise)
                rr = int(radius * (0.16 + f * 0.10) * (0.45 + 0.55 * rise))
                shade = ui.lerp_col((126, 68, 55), (91, 75, 87), f)
                pygame.draw.circle(dst, ui.lerp_col(shade, sky, fade), (cx, cy), rr)
            cy = y - int(radius * (0.23 + 1.19 * rise))
            for dx, dy, size in ((-0.60, 0.10, 0.29), (0.61, 0.10, 0.27), (-0.31, -0.13, 0.36),
                                 (0.29, -0.13, 0.35), (0, -0.24, 0.40)):
                cx = int(x + drift + dx * radius * rise)
                p = (cx, cy + int(dy * radius * rise))
                rr = int(radius * size * (0.44 + 0.56 * rise))
                smoke = ui.lerp_col((241, 149, 81), (96, 76, 93), rise)
                shade = ui.lerp_col(ui.shade(smoke, 0.78), sky, fade)
                rim = ui.lerp_col(ui.shade(smoke, 1.16), sky, fade)
                pygame.draw.circle(dst, shade, p, rr)
                pygame.draw.circle(dst, ui.lerp_col(smoke, sky, fade), (p[0] - rr // 9, p[1] - rr // 6), rr * 4 // 5)
                pygame.draw.circle(dst, rim, (p[0] - rr // 4, p[1] - rr // 3), rr // 2)


class PracticeBattle(Battle):
    """Use the match's physics, but keep the controls with the human crew."""

    last_shot = None

    def fire(self):
        shot = (self.cur.angle, self.cur.power, self.cur.weapon, self.wind)
        if not super().fire():
            return False
        self.last_shot = shot
        return True

    def damage(self, t, amount, owner):
        if t is not self.tanks[0]:
            super().damage(t, amount, owner)

    def finish_turn(self):
        self.next_turn(cur=0, wind=self.wind)
