"""Check combat feedback layout and shot reports on SDL's dummy display."""

import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

os.environ.setdefault("SDL_VIDEODRIVER", "dummy")
os.environ.setdefault("SDL_AUDIODRIVER", "dummy")
os.environ.setdefault("PYGAME_HIDE_SUPPORT_PROMPT", "1")
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import pygame

from craterline import online, ui
from craterline.app import App, RetinaWindow
from craterline.config import H, HUD_H, PLAYER_COLORS, W
from craterline.scenes import PracticeScene


class CombatFeedbackTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        home = tempfile.TemporaryDirectory()
        cls.addClassCleanup(home.cleanup)
        environment = patch.dict(os.environ, {"CRATERLINE_HOME": home.name})
        environment.start()
        cls.addClassCleanup(environment.stop)
        cls.app = App(selftest=True)
        cls.addClassCleanup(pygame.quit)

    def setUp(self):
        self.app.toasts.clear()
        self.app.start_match([(name, color, 0) for color, name in PLAYER_COLORS[:4]], 1, "Meadow")
        self.scene = self.app.scene
        self.battle = self.scene.battle

    def test_aim_flight_and_impact_leave_low_tanks_visible(self):
        scene, b = self.scene, self.battle
        for tank, x in zip(b.tanks, (120, 400, 925, W - 19)):
            tank.x, tank.y = x, H - 16
        # The old aiming and impact cards sat on the lower corners of the field.
        for phase in ("aim", "flight", "settle", "aim"):
            with self.subTest(phase=phase):
                if phase == "flight":
                    b.fire()
                b.phase = phase
                scene.update_impact(1 / 60)
                with patch.object(scene, "draw_combat_feedback"):
                    self.app.draw()
                    field = self.app.screen.copy()
                before = pygame.image.tobytes(field.subsurface((0, H - 100, W, 100)), "RGB")
                scene.draw_combat_feedback(field)
                after = pygame.image.tobytes(field.subsurface((0, H - 100, W, 100)), "RGB")
                self.assertEqual(before, after)
                self.assertIsNotNone(scene.shot_log_button)
                self.assertGreaterEqual(scene.shot_log_button.w - 16,
                                        ui.font(12, True).size("Shot log · F2")[0])

    def test_card_moves_clear_of_high_tanks_practice_controls_and_toasts(self):
        self.app.goto(PracticeScene(self.app))
        scene = self.app.scene
        initial = scene.combat_card_rect()
        tank = scene.battle.cur
        tank.x, tank.y = initial.centerx, initial.bottom + 15
        tank.chute = True
        self.app.toast("Shot trail shown", "")
        new = scene.combat_card_rect()
        blocked = [self.app.toast_rect(0), scene.practice_card]
        blocked.extend(scene.battle.tank_display_rects(0, 0))
        self.assertNotEqual(new, initial)
        self.assertEqual(new.collidelist(blocked), -1)

    def test_visible_damage_labels_avoid_tank_and_screen_edge(self):
        b = self.battle
        t = b.tanks[0]
        t.x, t.y, t.chute = 2, H - 10, True
        # Both numbers initially sit over the tank, with text extending offscreen.
        b.floaters = [[t.x, t.y - 12, "-18", (255, 120, 100), 1.2],
                      [t.x, t.y - 12, "-36", (255, 120, 100), 1.2]]
        blocked = list(b.tank_display_rects(0, 0))
        with patch.object(ui, "text", wraps=ui.text) as draw_text:
            b.draw_floaters(self.app.screen, 0, 0)
        self.assertEqual(draw_text.call_count, 2)
        for call in draw_text.call_args_list:
            _, label, (x, y), size, color = call.args
            box = ui.render(label, size, color, True).get_rect(topleft=(x, y)).inflate(2, 4)
            self.assertTrue(pygame.Rect(0, HUD_H, W, H - HUD_H).contains(box))
            self.assertEqual(box.collidelist(blocked), -1)
            blocked.append(box)

    def test_direct_fire_records_real_ammo_and_post_sync_damage_once(self):
        scene, b = self.scene, self.battle
        attacker, victim = b.cur, next(t for t in b.tanks if t is not b.cur)
        attacker.weapon = "sunburst"  # no ammo, so Battle falls back to Pebble
        attacker.player.inv["sunburst"] = 0
        victim.shield = 12
        b.fire()
        scene.update_impact(1 / 60)
        self.assertEqual(list(scene.shot_log), [])
        # An authoritative online result can arrive after the replay has already drifted.
        result = online.capture(b)
        result["tanks"][victim.player.idx][2] = 77
        result["tanks"][victim.player.idx][5] = 0
        online.apply_state(b, result)
        b.next_turn()
        for _ in range(4):
            scene.update_impact(1 / 60)
        self.assertEqual(list(scene.shot_log),
                         [("pebble", attacker.player.name, "23 damage  ·  12 absorbed by shields")])

    def test_rejoining_leader_keeps_shop_receipt_received_before_snapshot(self):
        with patch.object(online.net, "Connection"):
            host = online.Session(self.app, "TESTER", True, "Adam", me="a0")
            leader = online.Session(self.app, "TESTER", False, "Blair", me="b1")
        seats = ["a0", "b1", "c2"]
        names = ["Adam", "Blair", "Casey"]
        cfg = host.cfg | {"rounds": 2, "timer": 0}
        host.new_match(seats, names, cfg)
        leader.new_match(seats, names, cfg)
        leader.match.round_no = 1
        leader.round_started = 0
        leader.shopped[1] = {
            i: {"money": 500, "inv": {"pebble": 1}}
            for i in (0, 1)
        }
        snapshot = leader.snapshot("a0")
        host.here = {"b1", "c2"}
        host.on_message({"t": "shopped", "from": "c2", "r": 1, "seat": 2,
                         "money": 350, "inv": {"pebble": 1}})

        host.welcomed(snapshot)
        host.lead()

        self.assertFalse(host.game.waiting)
        self.assertEqual(host.round_started, 1)
        self.assertEqual(host.match.players[2].money, 350)

    def test_destruction_profiles_show_distinct_pulses_and_keep_the_battle_state(self):
        b = self.battle
        state = online.capture(b)
        rng_state = b.prng.getstate()
        for tank in b.tanks[:3]:
            b.show_destruction(tank)
        styles = {blast.destruction for blast in b.blasts}
        self.assertEqual(styles, {"rupture", "fountain", "cookoff"})
        self.assertTrue({0, 1, 2, 4}.issubset({particle[8] for particle in b.particles}))
        samples = set()
        for blast in b.blasts:
            size = (220, 180)
            frame = pygame.Surface(size)
            blast.t = 0.32
            b.draw_destruction(frame, size[0] // 2, 100, blast)
            samples.add(pygame.image.tobytes(frame, "RGB"))
        self.assertEqual(len(samples), 3)
        self.assertEqual(online.capture(b), state)
        self.assertEqual(b.prng.getstate(), rng_state)

    def test_online_result_shows_missing_wreck_effect_once_and_snapshots_remain_quiet(self):
        b = self.battle
        tank = b.tanks[1]
        before = online.capture(b)
        tank.alive, tank.wreck, tank.hp = False, True, 0
        after = online.capture(b)

        online.apply_state(b, before)
        online.apply_state(b, after, show_destruction=True)
        online.apply_state(b, after, show_destruction=True)
        self.assertEqual(len(b.blasts), 1)

        b.blasts.clear()
        online.apply_state(b, before)
        online.apply_state(b, after)
        online.apply_state(b, after, show_destruction=True)
        self.assertEqual(b.blasts, [])

    def test_retina_mouse_coordinates_exclude_the_letterbox(self):
        view = RetinaWindow.__new__(RetinaWindow)
        view.window = SimpleNamespace(size=(1280, 840))
        view.renderer = SimpleNamespace(get_viewport=lambda: pygame.Rect(0, 0, 2560, 1680))
        self.assertEqual(view.mouse_pos((640, 420)), (640, 400))
        self.assertEqual(view.mouse_pos((0, 20)), (0, 0))
        self.assertEqual(view.mouse_pos((1279, 819)), (1279, 799))
        self.assertEqual(view.mouse_pos((5, 19)), (5, -1))


if __name__ == "__main__":
    unittest.main()
