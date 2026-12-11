"""Play the menu, duel and range loop using SDL events and a disposable profile."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

os.environ.setdefault("SDL_VIDEODRIVER", "dummy")
os.environ.setdefault("SDL_AUDIODRIVER", "dummy")
os.environ.setdefault("PYGAME_HIDE_SUPPORT_PROMPT", "1")
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import pygame

from craterline import online, ranges, scenes, store
from craterline.app import App, _key, _click
from craterline.config import PLAYER_COLORS


class PlayTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        home = tempfile.TemporaryDirectory()
        cls.addClassCleanup(home.cleanup)
        env = patch.dict(os.environ, {"CRATERLINE_HOME": home.name})
        env.start()
        cls.addClassCleanup(env.stop)
        cls.app = App(selftest=True)
        cls.addClassCleanup(pygame.quit)

    def setUp(self):
        self.app.goto(scenes.TitleScene(self.app))
        self.app.action_keys.clear()
        pygame.event.clear()

    def frame(self):
        self.app.process(pygame.event.get(), 1 / 60)
        return self.app.scene

    def down(self, key):
        pygame.event.post(pygame.event.Event(pygame.KEYDOWN, key=key, mod=0, unicode=""))

    def mouse(self, kind, pos):
        pygame.event.post(pygame.event.Event(kind, pos=pos, button=1))

    def quick(self):
        _click(self.app.scene.buttons[1].rect.center)
        sc = self.frame()
        self.assertTrue(sc.match.quick)
        self.assertTrue(sc.human_turn())
        self.app.draw()
        return sc

    def test_enter_from_menu_and_arsenal_cannot_repeat_into_fire(self):
        _key(pygame.K_DOWN)
        self.down(pygame.K_RETURN)
        sc = self.frame()
        self.down(pygame.K_RETURN)
        self.frame()
        self.assertTrue(sc.human_turn())
        self.assertEqual(sc.match.rounds, 1)
        self.assertEqual(self.app.setup["rounds"], 5)
        pygame.event.post(pygame.event.Event(pygame.KEYUP, key=pygame.K_RETURN))
        _key(pygame.K_e)
        self.down(pygame.K_RETURN)
        self.down(pygame.K_RETURN)
        self.frame()
        self.assertIsNone(sc.arsenal)
        self.assertIsNone(sc.battle.last_fire)

    def test_power_drag_and_focus_loss(self):
        sc = self.quick()
        t = sc.battle.cur
        angle = t.angle
        self.mouse(pygame.MOUSEBUTTONDOWN, sc.power_bar.center)
        self.mouse(pygame.MOUSEMOTION, (940, 530))
        self.frame()
        self.assertEqual((t.angle, t.power), (angle, 100))
        self.mouse(pygame.MOUSEMOTION, (2, 200))
        self.frame()
        self.assertEqual(t.power, 5)
        pygame.event.post(pygame.event.Event(pygame.WINDOWFOCUSLOST))
        self.mouse(pygame.MOUSEMOTION, (420, 420))
        self.frame()
        self.assertEqual((t.angle, t.power), (angle, 5))
        _click(sc.turn_card.center)
        self.frame()
        self.assertEqual((t.angle, t.power), (angle, 5))

    def test_previous_aim_survives_other_turn_without_rewinding_wind_or_ammo(self):
        sc = self.quick()
        b = sc.battle
        tank = b.cur
        _key(pygame.K_2)
        _key(pygame.K_SPACE)
        self.frame()
        self.down(pygame.K_LSHIFT)
        for _ in range(1200):
            self.frame()
            if sc.human_turn():
                break
        self.assertEqual(b.turns, 2)
        self.assertIs(b.cur, tank)
        self.assertIsNot(tank.previous.points, b.trace_points)
        self.assertGreater(len(tank.previous.points), 2)
        _key(pygame.K_1)
        _key(pygame.K_UP)
        _key(pygame.K_LEFT)
        self.frame()
        self.app.draw()
        state = online.capture(b)
        _click(sc.buttons["recall"].center)
        self.frame()
        state["tanks"][0][7:9] = [tank.previous.angle, tank.previous.power]
        self.assertEqual(online.capture(b), state)
        self.assertEqual(tank.weapon, "pebble")
        self.assertFalse(sc.dragging)

    def test_shift_advances_only_local_cpu_steps(self):
        sc = self.quick()
        b = sc.battle
        self.down(pygame.K_LSHIFT)
        start = b.time
        self.frame()
        self.assertAlmostEqual(b.time - start, 1 / 60)
        b.cur = b.tanks[1]
        start = b.time
        self.frame()
        self.assertAlmostEqual(b.time - start, 3 / 60)
        pygame.event.post(pygame.event.Event(pygame.WINDOWFOCUSLOST))
        start = b.time
        self.frame()
        self.assertAlmostEqual(b.time - start, 1 / 60)

    def test_map_navigation_and_custom_wind(self):
        _click(self.app.scene.buttons[3].rect.center)
        sc = self.frame()
        _key(pygame.K_l)
        self.frame()
        self.app.draw()
        _key(pygame.K_DOWN)
        _key(pygame.K_RETURN)
        self.frame()
        self.assertEqual(sc.course, 3)
        _key(pygame.K_w)
        _key(pygame.K_SPACE)
        for _ in range(600):
            self.frame()
            if sc.human_turn():
                break
        self.assertTrue(sc.attempt.custom)
        _key(pygame.K_w)
        _key(pygame.K_w)
        self.frame()
        self.assertEqual(sc.battle.wind, 0)
        self.assertTrue(sc.attempt.custom)
        _key(pygame.K_r)
        self.frame()
        self.assertFalse(sc.attempt.custom)
        self.assertEqual(sc.battle.turns, 0)

    def test_first_clear_once_and_next_course(self):
        self.app.goto(scenes.PracticeScene(self.app))
        sc = self.app.scene
        b = sc.battle
        with patch.object(store, "record_range", return_value=True) as record:
            b.fire()
            for t in b.tanks[1:]:
                t.hp = 0
                t.alive = False
            for _ in range(600):
                self.frame()
                if sc.course_map:
                    break
            self.assertIsNotNone(sc.course_map)
            self.app.draw()
            _key(pygame.K_ESCAPE)
            self.frame()
            self.assertTrue(sc.human_turn())
            _key(pygame.K_c)
            self.frame()
            self.assertEqual(sc.course, 1)
            record.assert_called_once_with(sc.best, "Meadow", 1, 2)

    def test_stars_require_hits_and_fastest_clear_is_independent(self):
        attempt = ranges.Attempt(ranges.COURSES[0])
        attempt.cleared = True
        attempt.shots = attempt.course.par + 1
        self.assertEqual(attempt.stars(), 1)
        attempt.shots -= 1
        attempt.hits.update(("pebble", "pebble", "boulder"))
        self.assertEqual(attempt.stars(), 2)
        attempt.hits.add("comet")
        self.assertEqual(attempt.stars(), 3)
        attempt.custom = True
        self.assertEqual(attempt.stars(), 0)
        records = {}
        self.assertTrue(store.record_range(records, "Meadow", 6, 3))
        self.assertTrue(store.record_range(records, "Meadow", 3, 2))
        self.assertEqual(store.load_ranges(ranges.COURSES)["Meadow"], {"shots": 3, "stars": 3})
        with patch.object(store, "_write", return_value=False):
            self.assertFalse(store.record_range(records, "Meadow", 2, 3))
        self.assertEqual(records["Meadow"]["shots"], 3)

    def test_recap_and_rematch_reset_the_field(self):
        sc = self.quick()
        sc.battle.end_round()
        sc.round_done()
        self.app.draw()
        score = self.app.scene
        self.assertEqual(len(score.recaps), 1)
        _click(score.buttons[0].rect.center)
        again = self.frame()
        self.assertTrue(again.human_turn())
        self.assertEqual(again.match.rounds, 1)
        self.assertFalse(again.recaps)
        self.assertIsNone(again.battle.cur.previous)

    def test_six_crew_scoreboard_fits_with_five_recent_rounds(self):
        self.app.start_match([(name, rgb, 0) for rgb, name in PLAYER_COLORS], 6, "Random", teams=2)
        game = self.app.scene
        for i in range(6):
            if i:
                game.start_round()
            game.battle.end_round()
            game.round_done()
        self.app.draw()
        score = self.app.scene
        self.assertEqual([r[0] for r in score.recaps], [2, 3, 4, 5, 6])
        for button in score.buttons:
            self.assertTrue(self.app.screen.get_rect().contains(button.rect))


if __name__ == "__main__":
    unittest.main()
