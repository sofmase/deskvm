"""Computer players: trajectory search with difficulty-scaled error, and shopping."""
import math

import numpy as np

from .config import (W, H, WEAPON_BY_KEY, WEAPON_KEYS, ITEM_BY_KEY, HIDDEN_WEAPONS)

SELFTEST_CYCLE = [k for k in WEAPON_KEYS if k not in HIDDEN_WEAPONS]
ANG_ERR = (6.0, 2.4, 0.7)
POW_ERR = (6.5, 2.6, 0.9)


def simulate(b, tank, angle, power, weapon):
    """First impact point of a ballistic shot, or None if it leaves the field."""
    xs, ys, i, hit = b.trace(tank, angle, power, t_max=16.0, dt=1 / 45, weapon=weapon)
    if not hit:
        return None
    return float(xs[i]), float(min(ys[i], H - 1))


def line_dirt(b, tank, target):
    """Angle to the target and how much dirt a straight beam must cut."""
    px, py = tank.pivot()
    cx, cy = target.center()
    ang = math.degrees(math.atan2(-(cy - py), cx - px))
    if ang < 0:
        ang = 180.0 if ang < -90 else 0.0
    ang = max(0.0, min(180.0, ang))
    a = math.radians(ang)
    mx, my = px + math.cos(a) * 17, py - math.sin(a) * 17
    dist = math.hypot(cx - mx, cy - my)
    n = max(2, int(dist / 2))
    ts = np.linspace(0, 1, n)
    xs = (mx + (cx - mx) * ts).astype(int)
    ys = (my + (cy - my) * ts).astype(int)
    ok = (xs >= 0) & (xs < W) & (ys >= 0) & (ys < H)
    dirt = int(np.count_nonzero(b.terrain.solid[xs[ok], ys[ok]])) * 2
    # make sure no other tank is in the way
    blocked = False
    for t in b.tanks:
        if t is tank or t is target or not t.alive:
            continue
        tx, ty = t.center()
        d = np.min((xs - tx) ** 2 + (ys - ty) ** 2)
        if d < 196:
            blocked = True
    return ang, dirt, blocked


def pick_target(b, tank, level, rng):
    enemies = [t for t in b.tanks if t.alive and b.is_enemy(tank, t)]
    if not enemies:
        return None
    if level == 0:
        return enemies[int(rng.integers(len(enemies)))]
    if level == 1:
        return min(enemies, key=lambda t: abs(t.x - tank.x))
    return min(enemies, key=lambda t: t.hp + abs(t.x - tank.x) * 0.08)


def choose_weapon(b, tank, target, level, rng, selftest=False):
    p = tank.player
    if selftest:
        return SELFTEST_CYCLE[b.turns % len(SELFTEST_CYCLE)]
    if p.inv.get("starfall", 0) > 0:
        return "starfall"
    if p.has("ward") and not p.inv.get("shield", 0) and tank.shield <= 15 and tank.hp <= 65:
        return "ward"
    dist = abs(target.x - tank.x)
    if p.has("needle") and level >= 1:
        ang, dirt, blocked = line_dirt(b, tank, target)
        if dirt <= WEAPON_BY_KEY["needle"][6]["cut"] - 20 and not blocked:
            return "needle"
    if p.has("sunburst") and level == 2 and dist > 340:
        return "sunburst"
    if p.has("thunderhead") and dist > 260:
        return "thunderhead"
    if p.has("mudslinger") and level >= 1 and rng.random() < 0.15:
        return "mudslinger"
    if p.has("cinderflow") and level >= 1 and rng.random() < 0.3:
        return "cinderflow"
    choices = ("boulder", "scatterseed", "tumbler", "skipper", "kite", "comet", "echo", "faultline", "pinwheel")
    pool = [k for k in choices if p.has(k)]
    if pool:
        if level == 2:
            priority = ("scatterseed", "comet", "echo", "kite", "pinwheel", "boulder", "faultline", "skipper", "tumbler")
            return next(k for k in priority if k in pool)
        if rng.random() < 0.8:
            return pool[int(rng.integers(len(pool)))]
    return "pebble"


def plan(b, tank, rng, selftest=False, level=None, weapon=None):
    """Generator: yields None while thinking, then a dict with the decision."""
    force = weapon
    if level is None:
        level = tank.player.level
    p = tank.player
    actions = []
    if p.inv.get("repair", 0) > 0 and tank.hp <= 60:
        actions.append("repair")
    if p.inv.get("shield", 0) > 0 and tank.shield == 0 and (tank.hp < 85 or level == 2):
        actions.append("shield")
    if p.inv.get("lodestone", 0) > 0 and not tank.magnet:
        actions.append("magnet")
    target = pick_target(b, tank, level, rng)
    if target is None:
        yield {"weapon": "pebble", "angle": 90, "power": 10, "actions": actions}
        return
    weapon = force or choose_weapon(b, tank, target, level, rng, selftest)
    if weapon == "ward":
        yield {"weapon": weapon, "angle": 90.0, "power": 20.0, "actions": actions, "target": tank}
        return
    tx, ty = target.center()
    side = 1 if tx > tank.x else -1
    # buried? dig out toward the target
    direct, dirt, _ = line_dirt(b, tank, target)
    mx, my = tank.muzzle(direct)
    if b.terrain.is_solid(mx, my) and not selftest and not force:
        w = "burrower" if p.has("burrower") else "pebble"
        ang = 60 if side > 0 else 120
        yield {"weapon": w, "angle": ang, "power": 60, "actions": actions}
        return
    if weapon == "needle":
        err = ANG_ERR[level] * 0.25
        yield {"weapon": weapon, "angle": max(0, min(180, direct + rng.normal(0, err))),
               "power": tank.power, "actions": actions}
        return
    params = WEAPON_BY_KEY[weapon][6]
    r_self = params.get("echo_r", params.get("r", 20)) + 22
    if weapon == "faultline":
        r_self += params["step"] * params["pulses"]
    elif weapon == "pinwheel":
        r_self += 108
    mates = [t for t in b.tanks if t.alive and t is not tank and not b.is_enemy(tank, t)]
    if weapon == "blink":
        r_self = 0
    best = (1e18, 90.0, 50.0)

    def score(ang, pw):
        imp = simulate(b, tank, ang, pw, weapon)
        if imp is None:
            return 1e9
        ix, iy = imp
        d = math.hypot(ix - tx, iy - ty)
        if math.hypot(ix - tank.x, iy - tank.y) < r_self:
            d += 2000
        for m in mates:
            if math.hypot(ix - m.x, iy - m.y) < r_self:
                d += 1500
        return d

    angles = list(range(15, 166, 4)) if b.match.wrap_edges else (
        list(range(15, 90, 4)) if side > 0 else list(range(91, 166, 4)))
    angles += list(range(88, 93, 2))
    n = 0
    for ang in angles:
        for pw in range(12, 101, 5):
            s = score(ang, pw)
            if s < best[0]:
                best = (s, ang, pw)
            n += 1
        if n % 60 < 19:
            yield None
    _, ba, bp = best
    for da in range(-4, 5):
        for dp in range(-4, 5, 1):
            ang, pw = ba + da, max(5, min(100, bp + dp))
            s = score(ang, pw)
            if s < best[0]:
                best = (s, ang, pw)
        yield None
    if level == 2:
        _, ba, bp = best
        for da in (-0.5, 0.5):
            for dp in (-0.5, 0, 0.5):
                s = score(ba + da, max(5, min(100, bp + dp)))
                if s < best[0]:
                    best = (s, ba + da, bp + dp)
    _, ba, bp = best
    ang = ba + rng.normal(0, ANG_ERR[level])
    pw = bp + rng.normal(0, POW_ERR[level])
    yield {"weapon": weapon, "angle": max(0.0, min(180.0, ang)), "power": max(5.0, min(100.0, pw)),
           "actions": actions, "target": target}


WISH = {
    0: [("boulder", 4), ("tumbler", 3), ("mudslinger", 2), ("skipper", 2), ("chute", 1), ("repair", 1),
        ("comet", 1)],
    1: [("boulder", 4), ("scatterseed", 2), ("tumbler", 2), ("skipper", 2), ("shield", 2), ("chute", 2),
        ("burrower", 1), ("needle", 1), ("repair", 1), ("mudslinger", 1), ("kite", 1), ("cinderflow", 1),
        ("comet", 2), ("echo", 1), ("ward", 1), ("pinwheel", 1)],
    2: [("scatterseed", 4), ("needle", 3), ("thunderhead", 2), ("boulder", 3), ("shield", 3),
        ("chute", 2), ("repair", 2), ("burrower", 1), ("skipper", 1), ("cinderflow", 2), ("lodestone", 2),
        ("kite", 1), ("comet", 2), ("echo", 2), ("faultline", 2), ("ward", 1),
        ("pinwheel", 2), ("sunburst", 1)],
}


def price_of(key):
    if key in WEAPON_BY_KEY:
        w = WEAPON_BY_KEY[key]
        return w[3], w[4]
    it = ITEM_BY_KEY[key]
    return it[3], it[4]


def buy(player, key):
    if key not in player.inv:
        return False
    price, bundle = price_of(key)
    if price <= 0 or player.money < price:
        return False
    player.money -= price
    player.inv[key] = player.inv.get(key, 0) + bundle
    return True


def shop(player, rng):
    level = max(0, player.level)
    wish = WISH[level]
    reserve = (0, 150, 300)[level]
    for _ in range(8):
        options = [(k, wt) for k, wt in wish if k in player.inv and price_of(k)[0] <= player.money - reserve]
        if not options:
            break
        if player.inv.get("shield", 0) >= 2:
            options = [o for o in options if o[0] != "shield"] or options
        tot = sum(wt for _, wt in options)
        r = rng.random() * tot
        for k, wt in options:
            r -= wt
            if r <= 0:
                buy(player, k)
                break
