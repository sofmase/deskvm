"""Exercise each new weapon and the existing shot snapshot with a level field."""

import json
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

os.environ.setdefault("PYGAME_HIDE_SUPPORT_PROMPT", "1")
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import numpy as np

from craterline import ai, online
from craterline.battle import Battle, Match, Projectile
from craterline.config import CLASSIC_STYLE_NAMES, FIELD_PACK_WEAPONS, H, HUD_H, W, PLAYER_COLORS, SHIELD_HP, STYLE_NAMES, WEAPON_BY_KEY
from craterline.terrain import gen_heights

NEW_WEAPONS = ("comet", "echo", "faultline", "ward")
GROUND = 580
FRAME = 1 / 60


def field(teams=0, extended_arsenal=True, rounds=1, wrap_edges=False):
    specs = [(name, color, 0) for color, name in PLAYER_COLORS[:4]]
    match = Match(specs, rounds, "Meadow", teams=teams, extended_arsenal=extended_arsenal, wrap_edges=wrap_edges)
    b = Battle(match, "Meadow", 9, fast=True, tod="day")
    b.terrain.solid[:, :GROUND] = False
    b.terrain.solid[:, GROUND:] = True
    b.terrain.rebuild(0, W)
    b.terrain.falling.clear()
    b.terrain.dirty = None
    for tank, x in zip(b.tanks, (190, 610, 790, 1070)):
        tank.x, tank.y = x, GROUND
    b.cur = b.tanks[0]
    b.wind = 4.0
    return b


def load(b, weapon, angle=51.0, power=58.0):
    b.cur.weapon = weapon
    if weapon != "pebble":
        b.cur.player.inv[weapon] = 2
    b.cur.angle, b.cur.power = angle, power


def impact(b, weapon, x, y):
    _, _, _, _, _, kind, params = WEAPON_BY_KEY[weapon]
    p = Projectile(weapon, kind, params, x, y, 0.0, 0.0, b.cur)
    b.projectiles.append(p)
    b.phase = "flight"
    b.impact(p, x, y, b.tank_hit(x, y), x, y - 1)
    return p


def settle(b):
    for _ in range(900):
        b.update(FRAME)
        if b.phase in ("aim", "over"):
            return
    raise AssertionError("shot did not settle")


class WeaponsTest(unittest.TestCase):
    def test_sunburst_carves_a_big_crater_with_independent_visuals(self):
        b, reduced = field(), field()
        reduced.reduced_blasts = True
        for battle in (b, reduced):
            impact(battle, "sunburst", 621, GROUND)
            self.assertTrue(battle.blasts[0].sunburst)
            self.assertGreater(battle.blasts[0].dur, 2)
            self.assertGreater(battle.terrain.surface_y(621), GROUND + 120)
        self.assertEqual(online.digest(b), online.digest(reduced))

    def test_pinwheel_sends_four_fragments_across_both_sides(self):
        b = field()
        with patch.object(b, "explode", wraps=b.explode) as explode:
            p = impact(b, "pinwheel", 685, GROUND)
            self.assertTrue(p.dead)
            self.assertEqual(sum(not q.dead for q in b.projectiles), 4)
            settle(b)
        centers = [c.args[0] for c in explode.call_args_list if c.args[2] == 19]
        self.assertEqual(len(centers), 4)
        self.assertLess(min(centers), 635)
        self.assertGreater(max(centers), 735)

    def test_rampart_builds_cover_without_impact_damage(self):
        b = field()
        impact(b, "rampart", 700, GROUND)
        settle(b)
        self.assertLess(b.terrain.surface_y(700), GROUND - 45)
        self.assertEqual(b.terrain.surface_y(660), GROUND)
        self.assertEqual([t.hp for t in b.tanks], [100] * 4)

    def test_wrapping_shells_and_preview_use_both_sides(self):
        for x, vx in ((W - 1, 120), (1, -120)):
            with self.subTest(x=x):
                for wrap in (False, True):
                    b = field(wrap_edges=wrap)
                    p = Projectile("pebble", "shell", {"r": 20, "dmg": 38}, x, 290, vx, 0, b.cur)
                    b.step_projectile(p, 0.02)
                    expected = x + vx * 0.02 + 0.5 * b.wind_eff * 7 * 0.02 ** 2
                    self.assertAlmostEqual(p.x, expected % W if wrap else expected)
        b = field(wrap_edges=True)
        b.cur.x = W - 48
        xs, _, i, hit = b.trace(b.cur, 38, 72)
        self.assertTrue(hit)
        self.assertTrue((np.abs(np.diff(xs[:i + 1])) > W / 2).any())

    def test_round_limits_and_new_map_shapes(self):
        b = field(rounds=0)
        b.match.round_no = 250
        self.assertFalse(b.match.finished(after_current=True))
        self.assertEqual(b.match.round_label(), "Round 251")
        b.match.rounds = 251
        self.assertTrue(b.match.finished(after_current=True))
        self.assertFalse(b.match.finished())
        new_styles = STYLE_NAMES[len(CLASSIC_STYLE_NAMES):]
        self.assertEqual(len(new_styles), 3)
        masks = set()
        for style in new_styles:
            a = gen_heights(style, W, H, np.random.default_rng(27))
            b = gen_heights(style, W, H, np.random.default_rng(27))
            self.assertTrue(np.array_equal(a, b))
            self.assertGreater(a.max() - a.min(), 120)
            self.assertTrue(((HUD_H < a) & (a < H)).all())
            masks.add(a.tobytes())
        self.assertEqual(len(masks), 3)

    def test_comet_preview_matches_its_vertical_drop(self):
        b = field()
        load(b, "comet", angle=57, power=69)
        xs, _, index, hit = b.trace(b.cur, b.cur.angle, b.cur.power)
        self.assertTrue(hit)
        self.assertEqual(xs[index - 6], xs[index])
        self.assertTrue(b.fire())
        p = b.projectiles[0]
        descent = []
        while not p.dead:
            b.update(FRAME)
            if p.mode == "dive":
                descent.append((p.x, p.y))
            self.assertLess(b.time, 6)
        self.assertGreater(len(descent), 10)
        for x, _ in descent:
            self.assertAlmostEqual(x, xs[index], places=5)
        self.assertAlmostEqual(b.blasts[0].x, xs[index], places=5)
        self.assertEqual(b.tanks[0].player.inv["comet"], 1)

    def test_echo_keeps_turn_open_until_second_burst(self):
        b = field()
        target = b.tanks[1]
        with patch.object(b, "explode", wraps=b.explode) as explode:
            p = impact(b, "echo", target.x, target.y)
            self.assertLess(target.hp, 100)
            for _ in range(40):
                b.update(FRAME)
            self.assertEqual(explode.call_count, 1)
            self.assertEqual(b.phase, "flight")
            self.assertFalse(p.dead)
            for _ in range(10):
                b.update(FRAME)
            self.assertEqual(explode.call_count, 2)
            first, second = [c.args for c in explode.call_args_list]
            self.assertEqual(first[:2], second[:2])
            self.assertGreater(second[2], first[2])
            self.assertTrue(p.dead)
        settle(b)

    def test_faultline_digs_both_ways_and_stops_at_the_edge(self):
        for x in (3, 640):
            with self.subTest(x=x):
                b = field()
                p = impact(b, "faultline", x, GROUND)
                for _ in range(40):
                    b.update(FRAME)
                for offset in (-96, 96):
                    xx = x + offset
                    if 0 <= xx < W:
                        self.assertGreater(b.terrain.surface_y(xx), GROUND + 25)
                self.assertEqual(b.terrain.surface_y(W - 1), GROUND)
                self.assertEqual(b.terrain.surface_y(x + 132), GROUND)
                self.assertTrue(p.dead)
                settle(b)

    def test_ward_shields_only_living_friendly_tanks_in_range(self):
        b = field(teams=2)
        owner, enemy, ally, fallen = b.tanks
        owner.x, enemy.x, ally.x, fallen.x = 400, 410, 470, 415
        ally.shield = 45
        fallen.player.team, fallen.alive = owner.player.team, False
        ground = b.terrain.solid.copy()
        impact(b, "ward", 419, GROUND - 8)
        self.assertEqual([t.shield for t in b.tanks], [45, 0, SHIELD_HP, 0])
        self.assertTrue(np.array_equal(ground, b.terrain.solid))
        self.assertEqual([t.hp for t in b.tanks], [100] * 4)
        self.assertEqual(owner.player.damage, 0)
        ally.x, ally.shield = 520, 0
        impact(b, "ward", 419, GROUND - 8)
        self.assertEqual(ally.shield, 0)

    def test_wallet_and_paid_loadouts(self):
        b = field()
        p = b.cur.player
        for crew in b.match.players:
            self.assertEqual([crew.inv[k] for k in ("pebble", "boulder", "skipper", "comet")], [-1, 2, 1, 1])
        for key in NEW_WEAPONS:
            initial = p.inv[key]
            price, bundle = ai.price_of(key)
            p.money = price
            self.assertTrue(ai.buy(p, key))
            self.assertEqual((p.money, p.inv[key]), (0, initial + bundle))
        seen = set()
        for _ in range(len(WEAPON_BY_KEY)):
            b.cycle_weapon()
            seen.add(b.cur.weapon)
        self.assertTrue(set(NEW_WEAPONS) <= seen)

    def test_shot_payload_replays_new_and_legacy_weapons(self):
        for key in (*NEW_WEAPONS, *sorted(FIELD_PACK_WEAPONS), "pebble"):
            with self.subTest(key=key):
                modern = key != "pebble"
                shooter, replay = field(teams=2, extended_arsenal=modern), field(teams=2, extended_arsenal=modern)
                load(shooter, key, angle=90.0 if key == "ward" else 51.0, power=20.0 if key == "ward" else 58.0)
                tank = online.tank_state(shooter.cur)
                player = online.player_state(shooter.cur.player)
                if not modern:
                    self.assertTrue(set(NEW_WEAPONS).isdisjoint(player["inv"]))
                tank, player = json.loads(json.dumps([tank, player]))
                online.set_tank(replay.cur, tank)
                online.set_player(replay.cur.player, player)
                self.assertTrue(shooter.fire() and replay.fire())
                settle(shooter)
                settle(replay)
                self.assertEqual(online.digest(shooter), online.digest(replay))
                self.assertEqual(online.capture(shooter), online.capture(replay))

    def test_mixed_lobby_keeps_legacy_ammo_and_catalog(self):
        for capability in ({}, {"arsenal": online.ARSENAL_VERSION}):
            with self.subTest(capability=capability), patch.object(online.net, "Connection"):
                session = online.Session(None, "AAAAAA", True, "Host", me="new")
                session.status = "lobby"
                session.on_message({"t": "hi", "from": "peer", "name": "Peer", **capability})
                with patch.object(session, "begin") as begin:
                    self.assertTrue(session.start())
                msg = begin.call_args.args[0]
                self.assertEqual(bool(msg.get("arsenal")), bool(capability))
                self.assertEqual(msg["bots"], 0)
                self.assertNotIn("drop_in", msg)
                match = session.new_match(msg["seats"], msg["names"], msg)
                self.assertEqual(match.extended_arsenal, bool(capability))
                for p in match.players:
                    self.assertEqual(p.inv["boulder"], 2 if capability else 0)
                    for key in NEW_WEAPONS:
                        self.assertEqual(key in p.inv, bool(capability))
                    if not capability:
                        self.assertFalse(ai.buy(p, "ward"))
                welcome = session.snapshot("peer")
                self.assertEqual(welcome["cfg"].get("arsenal"), msg.get("arsenal"))

    def test_lobby_negotiates_maps_weapons_rounds_and_wrap(self):
        for supports in (False, True):
            with self.subTest(modern=supports), patch.object(online.net, "Connection"):
                s = online.Session(None, "AAAAAA", True, "Host", me="new")
                s.status = "lobby"
                s.on_message({"t": "hi", "from": "peer", "name": "Peer", "arsenal": online.ARSENAL_VERSION,
                              "field_pack": online.FIELD_PACK_VERSION if supports else 0})
                with patch.object(s, "send") as send:
                    s.set_cfg(rounds=0, wrap=1, style=len(STYLE_NAMES))
                lobby = send.call_args.args[0]
                self.assertEqual(lobby["style"], 0)
                self.assertEqual(lobby.get("field_style"), len(STYLE_NAMES) if supports else None)
                with patch.object(s, "begin") as begin:
                    self.assertTrue(s.start())
                msg = begin.call_args.args[0]
                m = s.new_match(msg["seats"], msg["names"], msg)
                self.assertEqual(m.wrap_edges, supports)
                self.assertEqual(m.rounds, 0 if supports else online.DEFAULT_ROUNDS)
                self.assertEqual(m.style, STYLE_NAMES[-1] if supports else "Random")
                self.assertEqual(m.field_pack, supports)
                self.assertTrue(m.extended_arsenal)
                for p in m.players:
                    self.assertEqual(FIELD_PACK_WEAPONS.intersection(p.inv), FIELD_PACK_WEAPONS if supports else set())
                self.assertEqual(s.snapshot("peer")["cfg"].get("field_pack"), msg.get("field_pack"))

    def test_legacy_snapshot_clears_missing_ammo_without_removing_modern_keys(self):
        modern = field().cur.player
        legacy = field(extended_arsenal=False).cur.player
        modern_keys = set(modern.inv)
        online.set_player(modern, online.player_state(legacy))
        self.assertEqual(set(modern.inv), modern_keys)
        self.assertEqual(modern.inv["comet"], 0)

    def test_beam_preview_matches_its_hit_and_does_not_change_state(self):
        b = field()
        t = b.cur
        mx, my = t.muzzle(0)
        params = WEAPON_BY_KEY["needle"][6]
        before = online.capture(b)
        x, y, target = b.trace_beam(t, params, mx, my, 0)
        self.assertIs(target, b.tanks[1])
        self.assertEqual(before, online.capture(b))
        b.fire_beam(t, params, mx, my, 0)
        self.assertEqual(b.beams[0][2:4], [x, y])
        self.assertEqual(target.hp, 100 - params["dmg"])


if __name__ == "__main__":
    unittest.main()
