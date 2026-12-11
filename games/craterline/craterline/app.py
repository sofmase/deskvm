"""Window, main loop, cheats wiring, icon and the headless self-test."""
import math
import os
import sys
import tempfile
import time
import traceback

import numpy as np
import pygame

from .config import (W, H, FPS, TITLE, WEAPON_KEYS, TANK_MAX_HP, HUD_H, PALETTE, INK, ACCENT, PANEL)
from .sound import Sound
from . import scenes, ui, ai, store, cheats
from .battle import Match


def make_icon(size=256):
    s = 256
    art = pygame.Surface((s, s), pygame.SRCALPHA)
    for y in range(s):
        c = ui.lerp_col((34, 30, 74), (240, 150, 100), (y / s) ** 1.3)
        pygame.draw.line(art, (*c, 255), (0, y), (s, y))
    pygame.draw.circle(art, (255, 224, 170), (182, 78), 30)
    ridge = [(0, 170), (40, 150), (80, 160), (120, 132), (170, 150), (210, 138), (256, 156), (256, 256), (0, 256)]
    pygame.draw.polygon(art, (92, 64, 104), ridge)
    ground = [(0, 200)]
    for x in range(0, 257, 8):
        y = 196 + 8 * math.sin(x * 0.03)
        if 150 < x < 214:
            y += 26 * math.sin((x - 150) / 64 * math.pi)
        ground.append((x, y))
    ground += [(256, 256), (0, 256)]
    pygame.draw.polygon(art, (150, 92, 54), ground)
    pygame.draw.lines(art, (210, 150, 90), False, ground[1:-2], 5)
    for i in range(1, 8):
        t = i / 8
        pygame.draw.circle(art, (255, 246, 220), (int(64 + t * 118), int(170 - 150 * t + 150 * t * t - 10)), 4)
    pygame.draw.circle(art, (255, 200, 90), (182, 214), 26)
    pygame.draw.circle(art, (255, 250, 220), (182, 214), 13)
    ui.draw_tank_icon(art, 58, 204, (232, 86, 64), 2.6, 52)
    mask = pygame.Surface((s, s), pygame.SRCALPHA)
    pygame.draw.rect(mask, (255, 255, 255, 255), (0, 0, s, s), border_radius=46)
    art.blit(mask, (0, 0), special_flags=pygame.BLEND_RGBA_MIN)
    pygame.draw.rect(art, (255, 214, 160, 255), (0, 0, s, s), 4, border_radius=46)
    if size != s:
        art = pygame.transform.smoothscale(art, (size, size))
    return art


class RetinaWindow:
    """Present the logical game surface in a high-density macOS window."""

    def __init__(self, icon, nearest):
        from pygame._sdl2.video import Renderer, Texture

        dw, dh = pygame.display.get_desktop_sizes()[0]
        scale = min(1.0, dw * 0.94 / W, dh * 0.9 / H)
        self.window = pygame.Window(TITLE, (int(W * scale), int(H * scale)),
                                    position=pygame.WINDOWPOS_CENTERED,
                                    resizable=True, allow_high_dpi=True)
        try:
            self.window.set_icon(icon)
            self.renderer = Renderer(self.window)
            self.texture = Texture(self.renderer, (W, H), streaming=True,
                                   scale_quality=0 if nearest else 1)
        except (AttributeError, TypeError, pygame.error):
            self.close()
            raise
        self.renderer.draw_color = (0, 0, 0, 255)
        self.fullscreen = False

    def present(self, surface):
        area = pygame.Rect(0, 0, W, H).fit(self.renderer.get_viewport())
        if area.width and area.height:
            self.texture.update(surface)
            self.renderer.clear()
            self.texture.draw(dstrect=area)
            self.renderer.present()

    def mouse_pos(self, point):
        """Translate Cocoa window points through the pixel viewport to the game grid."""
        output = self.renderer.get_viewport()
        area = pygame.Rect(0, 0, W, H).fit(output)
        width, height = self.window.size
        if not (width and height and area.width and area.height):
            return -1, -1
        x, y = point
        return (math.floor((x * output.width / width - area.x) * W / area.width),
                math.floor((y * output.height / height - area.y) * H / area.height))

    def toggle_fullscreen(self):
        if self.fullscreen:
            self.window.set_windowed()
        else:
            self.window.set_fullscreen(desktop=True)
        self.fullscreen = not self.fullscreen

    def close(self):
        self.texture = self.renderer = None
        self.window.destroy()


class App:
    def __init__(self, selftest=False):
        os.environ.setdefault("SDL_VIDEO_X11_WMCLASS", "craterline")
        # keep KWin compositing on while the game window is up
        os.environ.setdefault("SDL_VIDEO_X11_NET_WM_BYPASS_COMPOSITOR", "0")
        quality = os.environ.setdefault("SDL_RENDER_SCALE_QUALITY", "0" if sys.platform == "darwin" else "1")
        nearest = quality in ("0", "nearest")
        # Pygame 2.6 reads this literal hint to decide whether to round the window scale.
        os.environ.setdefault("SDL_HINT_RENDER_SCALE_QUALITY", "0" if nearest else "1")
        pygame.display.init()
        pygame.font.init()
        icon = make_icon(64)
        self.retina = None
        if pygame.display.get_driver() == "cocoa":
            try:
                self.retina = RetinaWindow(icon, nearest)
            except (ImportError, AttributeError, TypeError, pygame.error):
                pass  # Older Pygame builds still support the display module.
        if self.retina is None:
            pygame.display.set_caption(TITLE)
            try:
                pygame.display.set_icon(icon)
            except pygame.error:
                pass
            self.screen = pygame.display.set_mode((W, H), pygame.SCALED | pygame.RESIZABLE)
        else:
            self.screen = pygame.Surface((W, H), depth=32)
        pygame.key.set_repeat(230, 30)
        self.selftest = selftest
        self.fast = selftest
        self.settings = store.load_settings()
        self.sound = Sound(self.settings["volume"] / 100)
        self.action_keys = set()
        self.mute_key_down = False
        self.clock = pygame.time.Clock()
        self.setup = self.default_setup()
        self.mouse = (0, 0)
        self.running = True
        self.console = cheats.Console()
        self.codes = cheats.CodeBuffer()
        self.toasts = []
        self.cheats_seen = False
        self.applied = []          # cheat codes run this session (self-test reads it)
        self.last_dt = 1 / 60
        self.online = None         # online.Session while in an online lobby or match
        self.autopilot = False     # online test bots: the computer plays this machine's seat
        self.scene = scenes.TitleScene(self)

    def default_setup(self):
        lvl = self.settings["cpu_level"]
        cfg = {"n": 2, "rounds": 5, "style": 0, "kinds": [0, lvl, lvl, lvl, lvl, lvl],
               "names": [PALETTE[i][1] for i in range(6)], "colors": list(range(6)), "teams": 0,
               "aim": self.settings["aim_help"], "wrap": False}
        saved = self.settings.get("setup")
        if isinstance(saved, dict):
            for k, v in saved.items():
                if k in cfg and type(v) is type(cfg[k]) and (not isinstance(v, list) or len(v) == 6):
                    cfg[k] = v
        return cfg

    def goto(self, scene):
        if isinstance(scene, (scenes.SetupScene, scenes.TitleScene, scenes.ScoreScene)):
            self.toasts.clear()
        self.scene = scene

    def toggle_sound(self):
        if self.sound.toggle():
            self.toast("Sound muted", "")
        elif self.sound.volume <= 0:
            self.toast("Sound volume is 0%", "Adjust sound volume in Options.")
        else:
            self.sound.play("click", 0.65)
            if self.sound.ok:
                self.toast("Sound on", "")
            else:
                self.toast("Audio unavailable", "Press M twice to retry the audio device.")

    def start_match(self, specs, rounds, style, teams=0, aim_help=1, wrap_edges=False, quick=False):
        self.goto(scenes.GameScene(self, Match(specs, rounds, style, teams=teams, aim_help=aim_help,
                                              wrap_edges=wrap_edges, quick=quick)))

    # ------------------------------------------------------------ cheats glue
    def toast(self, title, msg):
        if title.startswith(("Shot trail ", "Sound ")):
            group = "Shot trail " if title.startswith("Shot trail ") else "Sound "
            self.toasts = [t for t in self.toasts if not t[0].startswith(group)]
        self.toasts.append([title, msg or "", 2.8])
        self.toasts = self.toasts[-3:]

    def toast_rect(self, index):
        return pygame.Rect(W - 412, HUD_H + 30 + index * 60, 400, 54)

    def cheats_used_hint(self):
        m = getattr(self.scene, "match", None)
        return bool(m and m.cheat_rounds)

    def cheat_scene(self):
        sc = self.scene
        if getattr(sc, "practice", False):
            return False
        if getattr(getattr(sc, "match", None), "online", None) is not None:
            return False           # cheats would split the machines' games apart
        return (isinstance(sc, (scenes.GameScene, scenes.ShopScene)) and sc.pause is None
                and not getattr(sc, "shot_log_open", False))

    def run_code(self, code, arg=""):
        if code == "give" and not arg:
            self.console.show("give ")
            return
        cheats.apply(self, code, arg)

    # ------------------------------------------------------------ loop
    def process(self, events, dt):
        if self.online is not None:
            self.online.pump()     # never blocks: the socket lives on its own thread
        for e in events:
            if e.type in (pygame.QUIT, pygame.WINDOWCLOSE):
                self.running = False
                continue
            if e.type == pygame.WINDOWFOCUSLOST or (e.type == pygame.KEYUP and e.key == pygame.K_m):
                self.mute_key_down = False
            # A held Enter from setup, the arsenal or a rematch must never fire a shot.
            if e.type == pygame.WINDOWFOCUSLOST:
                self.action_keys.clear()
            elif e.type == pygame.KEYUP:
                self.action_keys.discard(e.key)
            elif e.type == pygame.KEYDOWN and e.key in (pygame.K_SPACE, pygame.K_RETURN, pygame.K_KP_ENTER):
                if e.key in self.action_keys and not getattr(self.scene, "text_active", False):
                    continue
                self.action_keys.add(e.key)
            if self.console.open:
                self.console.handle(e, self)
                continue
            if e.type == pygame.KEYDOWN and e.key == pygame.K_BACKQUOTE and self.cheat_scene():
                self.console.show()
                continue
            text_active = getattr(self.scene, "text_active", False)
            if e.type == pygame.KEYDOWN and e.key == pygame.K_F11:
                try:
                    if self.retina is None:
                        pygame.display.toggle_fullscreen()
                    else:
                        self.retina.toggle_fullscreen()
                except pygame.error:
                    pass
            elif e.type == pygame.KEYDOWN and e.key == pygame.K_m and not text_active:
                if not self.mute_key_down:
                    self.mute_key_down = True
                    self.toggle_sound()
            else:
                if e.type in (pygame.MOUSEMOTION, pygame.MOUSEBUTTONDOWN, pygame.MOUSEBUTTONUP):
                    if self.retina is not None:
                        e.pos = self.retina.mouse_pos(e.pos)
                        if e.type == pygame.MOUSEBUTTONDOWN and not self.screen.get_rect().collidepoint(e.pos):
                            continue
                    self.mouse = e.pos
                if (e.type == pygame.KEYDOWN and self.cheat_scene() and getattr(e, "unicode", "")
                        and e.unicode.isalpha()):
                    code = self.codes.feed(e.unicode)
                    if code:
                        self.run_code(code)
                        continue
                self.scene.handle(e)
        if not self.console.open:
            self.scene.update(dt)
        for t in self.toasts:
            t[2] -= dt
        self.toasts = [t for t in self.toasts if t[2] > 0]
        self.last_dt = dt

    def draw(self):
        self.scene.draw(self.screen)
        paused = (getattr(self.scene, "pause", None) is not None or getattr(self.scene, "shot_log_open", False)
                  or getattr(self.scene, "course_map", None) is not None or getattr(self.scene, "arsenal", None) is not None)
        for i, (title, msg, left) in enumerate([] if paused else self.toasts):
            r = self.toast_rect(i)
            k = min(1.0, left / 0.3)
            s = pygame.Surface(r.size, pygame.SRCALPHA)
            s.fill((14, 16, 26, int(235 * k)))
            self.screen.blit(s, r)
            pygame.draw.rect(self.screen, ACCENT, r, 1, border_radius=8)
            ui.text(self.screen, title, (r.x + 16, r.y + 7), 16, ACCENT, bold=True)
            ui.text(self.screen, msg, (r.x + 16, r.y + 29), 14, INK)
        if self.console.open:
            self.console.draw(self.screen, self.last_dt)

    def run(self, max_seconds=None):
        t0 = time.time()
        # Present the menu before processing any input.
        self.draw()
        self.present()
        frames = 1
        while self.running:
            dt = min(self.clock.tick(FPS) / 1000.0, 0.05)
            events = pygame.event.get()
            self.mouse = pygame.mouse.get_pos()
            if self.retina is not None:
                self.mouse = self.retina.mouse_pos(self.mouse)
            self.process(events, dt)
            self.draw()
            self.present()
            frames += 1
            if max_seconds and time.time() - t0 > max_seconds:
                break
        if self.online is not None:
            self.online.close()
        if max_seconds:
            el = time.time() - t0
            size = pygame.display.get_window_size() if self.retina is None else self.retina.window.size
            print("bench: %d frames in %.1f s = %.1f fps, window %s, driver %s" % (
                frames, el, frames / el, size, pygame.display.get_driver()))
        if self.retina is not None:
            self.retina.close()
        pygame.quit()

    def present(self):
        if self.retina is None:
            pygame.display.flip()
        else:
            self.retina.present(self.screen)


# ====================================================================== self-test
def _key(k, mod=0, uni=""):
    pygame.event.post(pygame.event.Event(pygame.KEYDOWN, key=k, mod=mod, unicode=uni, scancode=0))
    pygame.event.post(pygame.event.Event(pygame.KEYUP, key=k, mod=mod, unicode=uni, scancode=0))


def _type(s):
    for ch in s:
        k = pygame.K_SPACE if ch == " " else ord(ch.lower())
        _key(k, 0, ch)


def _click(pos, button=1):
    pygame.event.post(pygame.event.Event(pygame.MOUSEMOTION, pos=pos, rel=(0, 0), buttons=(0, 0, 0)))
    pygame.event.post(pygame.event.Event(pygame.MOUSEBUTTONDOWN, pos=pos, button=button))
    pygame.event.post(pygame.event.Event(pygame.MOUSEBUTTONUP, pos=pos, button=button))


class Pilot:
    """Plays the human seat with real key and mouse events, following a script of tasks."""

    def __init__(self, app, snap, rng, fired):
        self.app = app
        self.snap = snap
        self.rng = rng
        self.fired = fired
        self.gen = None
        self.last = None
        self.turns = 0
        self.steer_seen = False
        self.tasks = [(0, self.t_console), (0, self.t_typed_warp), (0, self.t_blink), (1, self.t_moon_star),
                      (1, self.t_lastone), (2, self.t_unplug)]

    def tick(self, sc):
        if self.gen is not None:
            try:
                next(self.gen)
                return
            except StopIteration:
                self.gen = None
        if not sc.human_turn():
            return
        key = (id(sc.battle), sc.battle.turns)
        if key == self.last:
            return
        self.last = key
        self.turns += 1
        task = None
        if self.tasks and self.tasks[0][0] <= sc.match.round_no:
            task = self.tasks.pop(0)[1]
        self.gen = task(sc) if task else self.t_default(sc)
        try:
            next(self.gen)
        except StopIteration:
            self.gen = None

    # ---------------------------------------------------------------- helpers
    def console(self, *lines):
        _key(pygame.K_BACKQUOTE, 0, "`")
        for line in lines:
            _type(line)
            _key(pygame.K_RETURN, 0, "\r")

    def aim_and_fire(self, sc, weapon):
        b = sc.battle
        t = b.cur
        for _ in range(20):
            if t.weapon == weapon:
                break
            _key(pygame.K_TAB)
            yield
        assert t.weapon == weapon, ("could not select", weapon, t.weapon)
        dec = None
        for r in ai.plan(b, t, self.rng, level=1, weapon=weapon if weapon != "needle" else None):
            if r is not None:
                dec = r
        da = int(round(dec["angle"])) - int(round(t.angle))
        dp = int(round(dec["power"])) - int(round(t.power))
        k = pygame.K_LEFT if da > 0 else pygame.K_RIGHT
        for _ in range(abs(da) // 5):
            _key(k, pygame.KMOD_CTRL)
        for _ in range(abs(da) % 5):
            _key(k)
        for _ in range(abs(dp) // 10):
            _key(pygame.K_PAGEUP if dp > 0 else pygame.K_PAGEDOWN)
        for _ in range(abs(dp) % 10):
            _key(pygame.K_UP if dp > 0 else pygame.K_DOWN)
        yield
        _key(pygame.K_SPACE)
        yield

    def missing(self):
        for k in ai.SELFTEST_CYCLE:
            if k not in self.fired:
                return k
        return "boulder"

    # ---------------------------------------------------------------- tasks
    def t_default(self, sc):
        yield from self.aim_and_fire(sc, self.missing())

    def t_console(self, sc):
        app, b, t = self.app, sc.battle, sc.battle.cur
        p = t.player
        _key(pygame.K_ESCAPE)
        yield
        assert sc.pause is not None, "Esc should pause"
        self.snap("pause")
        _key(pygame.K_ESCAPE)
        yield
        assert sc.pause is None, "Esc should resume"
        self.console("help", "goldrain", "ironclad", "fullcrate", "eagleeye", "stillair", "give lodestone",
                     "floaty", "spectra", "nonsense")
        yield
        assert app.console.open
        self.snap("console")
        assert p.money >= 999_999, p.money
        assert p.god, "ironclad"
        assert p.inv["kite"] >= 99 and p.inv["shield"] >= 9, "fullcrate"
        f = sc.match.flags
        assert f.get("eagle") and f.get("nowind") and f.get("floaty") and f.get("rainbow"), f
        assert p.inv["lodestone"] >= 9, "give"
        assert b.wind_eff == 0 and b.g < 200, (b.wind_eff, b.g)
        assert any("unknown" in line for line in app.console.log), "unknown code should be reported"
        _key(pygame.K_ESCAPE)
        yield
        assert not app.console.open and sc.pause is None, "Esc closes only the console"
        _key(pygame.K_ESCAPE)
        yield
        assert sc.pause is not None and sc.pause.show_cheats, "cheat list should show once a cheat was used"
        self.snap("pause_cheats")
        _key(pygame.K_ESCAPE)
        yield
        _key(pygame.K_k)
        _key(pygame.K_b)
        yield
        assert t.magnet and t.shield > 0, "lodestone / shield keys"
        for _ in range(3):
            yield
        sc.preview_key = None
        self.snap("aim")
        assert len(sc.preview_pts) > 20, "eagle eye should draw a full arc"
        yield from self.aim_and_fire(sc, "kite")
        while not b.projectiles and app.scene is sc:
            yield
        pygame.event.post(pygame.event.Event(pygame.KEYDOWN, key=pygame.K_LEFT, mod=0, unicode="", scancode=0))
        for _ in range(25):
            yield
            if b.steer:
                self.steer_seen = True
        pygame.event.post(pygame.event.Event(pygame.KEYUP, key=pygame.K_LEFT, mod=0, unicode="", scancode=0))
        yield

    def t_typed_warp(self, sc):
        app, b, t = self.app, sc.battle, sc.battle.cur
        f = sc.match.flags
        _type("stillair")
        yield
        assert not f.get("nowind"), "typed 'stillair' should toggle wind back on"
        _type("warpdrive")
        yield
        assert sc.warp_armed, "typed 'warpdrive' should arm the warp"
        _click((W // 2 + 37, 300))
        yield
        assert abs(t.x - (W // 2 + 37)) < 1.5, ("warp", t.x)
        for _ in range(30):
            yield
        yield from self.aim_and_fire(sc, "cinderflow")

    def t_blink(self, sc):
        b, t = sc.battle, sc.battle.cur
        x0 = t.x
        yield from self.aim_and_fire(sc, "blink")
        while (b.projectiles or b.phase == "flight") and self.app.scene is sc:
            yield
        assert abs(t.x - x0) > 3 or not t.alive, "Blink Flare should move the tank"

    def t_moon_star(self, sc):
        b = sc.battle
        self.console("lunacy")
        _key(pygame.K_ESCAPE)
        yield
        assert sc.match.flags.get("moon") and b.bg is b.bg_space, "lunacy"
        for _ in range(4):
            yield
        sc.preview_key = None
        self.snap("moon")
        self.console("lunacy", "starfall")
        _key(pygame.K_ESCAPE)
        yield
        assert not sc.match.flags.get("moon") and b.cur.weapon == "starfall"
        yield from self.aim_and_fire(sc, "starfall")
        for _ in range(60 * 20):
            big = [bl for bl in b.blasts if bl.r >= 150]
            if big and big[0].t > 0.12:
                self.snap("starfall")
                return
            if self.app.scene is not sc:
                break
            yield
        raise AssertionError("Starfall never went off")

    def t_unplug(self, sc):
        b = sc.battle
        self.console("unplugcpu")
        _key(pygame.K_ESCAPE)
        yield
        assert all(not t.alive for t in b.tanks if t.player.is_ai), "unplugcpu"

    def t_lastone(self, sc):
        b = sc.battle
        _type("lastoneup")
        yield
        assert len(b.sides_alive()) == 1, "lastoneup"


def selftest(outdir="/tmp"):
    os.environ["CRATERLINE_HOME"] = tempfile.mkdtemp(prefix="craterline-selftest-")
    try:
        return _selftest(outdir)
    except Exception:
        traceback.print_exc()
        print("SELFTEST FAILED (exception)")
        return 1


def _selftest(outdir):
    t0 = time.time()
    app = App(selftest=True)
    rng = np.random.default_rng(5)
    shots = {}
    errors = []
    perf = {"upd": [], "draw": []}

    def snap(name):
        app.draw()
        path = os.path.join(outdir, "craterline_%s.png" % name)
        pygame.image.save(app.screen, path)
        shots[name] = path
        print("  saved", path)

    def frames(n, render_every=4):
        for i in range(n):
            app.process(pygame.event.get(), 1 / 60)
            if i % render_every == 0:
                app.draw()

    print("craterline self-test  (config in %s)" % os.environ["CRATERLINE_HOME"])
    app.draw()
    assert app.scene.demo is None and not app.sound.attempted, "first title frame must not load the demo or audio"
    mute_down = pygame.event.Event(pygame.KEYDOWN, key=pygame.K_m, unicode="m")
    mute_up = pygame.event.Event(pygame.KEYUP, key=pygame.K_m)
    app.process([mute_down, mute_down], 1 / 60)
    assert app.sound.muted and not app.sound.attempted, "held M toggles once and does not start the mixer"
    app.process([mute_up, mute_down, mute_up], 1 / 60)
    assert not app.sound.muted and app.sound.attempted
    if os.environ.get("SDL_AUDIODRIVER") == "dummy":
        assert app.sound.ok, "the SDL test device should accept the sound effects"
    if app.sound.ok:
        app.sound.play("round")
        assert pygame.mixer.get_busy(), "sound reaches a mixer channel"
        app.sound.set_volume(0)
        assert not pygame.mixer.get_busy(), "setting volume to zero stops existing effects"
        app.sound.set_volume(app.settings["volume"] / 100)
    frames(240)
    snap("title")
    # Practice has independent controls and returns each turn to the trainee.
    for _ in range(3):
        _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    sc = app.scene
    assert isinstance(sc, scenes.PracticeScene) and sc.human_turn() and sc.aim_mode() == 2
    b = sc.battle
    assert b.cur.x == min(t.x for t in b.tanks) and b.wind == 0
    app.draw()
    _click(sc.buttons["arsenal"].center)
    frames(1)
    assert sc.arsenal is not None and sc.arsenal.keys[sc.arsenal.focus] == "pebble"
    _key(pygame.K_RIGHT)
    _key(pygame.K_RETURN)
    frames(1)
    assert sc.arsenal is None and b.cur.weapon == "boulder"
    _key(pygame.K_e)
    frames(1)
    picker = sc.arsenal
    comet = picker.cards[picker.keys.index("comet")]
    pygame.event.post(pygame.event.Event(pygame.MOUSEMOTION, pos=comet.center, rel=(0, 0), buttons=(0, 0, 0)))
    frames(1)
    assert b.cur.weapon == "boulder" and picker.keys[picker.focus] == "comet"
    snap("arsenal")
    _click(comet.center)
    frames(1)
    assert sc.arsenal is None and b.cur.weapon == "comet" and sc.preview_key[1] == "comet"
    _key(pygame.K_1)
    _key(pygame.K_w)
    _key(pygame.K_SPACE)
    frames(2)
    assert b.last_shot == (b.cur.angle, b.cur.power, b.cur.weapon, 6.0) and b.phase == "flight"
    for _ in range(480):
        app.process(pygame.event.get(), 1 / 60)
        if sc.human_turn():
            break
    assert sc.human_turn() and b.turns == 1 and b.cur is b.tanks[0]
    assert sc.impact is not None and sc.impact[0] == "pebble"
    assert list(sc.shot_log) == [("pebble", "You", sc.impact[1])]
    _key(pygame.K_F2)
    frames(1)
    assert sc.shot_log_open
    snap("shot_log")
    _click(sc.shot_log_rects()[1].center)
    frames(1)
    assert sc.human_turn()
    assert len(b.trace_points) > 5, "the actual shot's trail should remain after impact"
    _key(pygame.K_v)
    frames(1)
    assert app.settings["shot_trail"] is False
    _key(pygame.K_v)
    frames(1)
    assert app.settings["shot_trail"] is True
    b.cur.angle, b.cur.power = 12.0, 23.0
    _key(pygame.K_w)
    _key(pygame.K_t)
    frames(2)
    assert (b.cur.angle, b.cur.power, b.cur.weapon, b.wind) == b.last_shot
    snap("practice")
    _key(pygame.K_r)
    frames(2)
    assert sc.battle is not b and sc.battle.turns == 0 and sc.battle.last_shot is None
    _key(pygame.K_c)
    frames(1)
    assert sc.battle.style == "Rust Canyon" and sc.aim_mode() == 1 and sc.battle.wind == 6.0
    _key(pygame.K_c)
    frames(1)
    assert sc.battle.style == "Frost Dunes" and sc.aim_mode() == 0 and sc.battle.wind == -6.0
    assert not store.load_scores()
    _key(pygame.K_ESCAPE)
    _key(pygame.K_DOWN)
    _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    assert isinstance(app.scene, scenes.TitleScene), "Practice → Main Menu"
    # Play Online: the menu draws and Esc goes back (no network is touched)
    _key(pygame.K_DOWN)
    _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    assert isinstance(app.scene, scenes.OnlineScene), "title → Play Online"
    _type("abcdef")
    frames(2)
    assert app.scene.code == "", "letters go to the code only when the code box has focus"
    _key(pygame.K_DOWN)
    _type("qwe1rty")
    frames(2)
    assert app.scene.code == "QWERTY" and app.scene.focus == 3, app.scene.code
    snap("online")
    assert app.online is None
    _key(pygame.K_ESCAPE)
    frames(2)
    assert isinstance(app.scene, scenes.TitleScene), "Esc on Play Online → title"
    # a saved seat from a game we dropped out of: Play Online offers "Rejoin <CODE>", focused
    from . import net
    store.save_online("KQXWRT", "selftest", "Ada", net.relay_url())
    _key(pygame.K_DOWN)
    _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    sc = app.scene
    assert isinstance(sc, scenes.OnlineScene) and sc.saved and sc.menu_keys()[sc.focus] == "rejoin", "Rejoin offered"
    assert any(bid[0] == "rejoin" for bid, _ in sc.rows), "Rejoin button drawn"
    snap("online_rejoin")
    _key(pygame.K_ESCAPE)
    frames(2)
    store.clear_online()
    assert app.online is None and isinstance(app.scene, scenes.TitleScene), "Esc on Rejoin screen → title"
    # Options: change volume and default CPU level, check they are saved
    for _ in range(5):
        _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    assert isinstance(app.scene, scenes.OptionsScene), "title → Options"
    _key(pygame.K_LEFT)                     # volume 80 → 70
    _key(pygame.K_DOWN)
    _key(pygame.K_RIGHT)                    # CPU Normal → Hard
    frames(2)
    snap("options")
    saved = store.load_settings()
    assert saved["volume"] == 70 and saved["cpu_level"] == 3, saved
    _key(pygame.K_ESCAPE)
    frames(2)
    # Hall of Fame (empty)
    for _ in range(4):
        _key(pygame.K_DOWN)
    _key(pygame.K_RETURN)
    frames(2)
    assert isinstance(app.scene, scenes.HallScene), "title → Hall of Fame"
    _key(pygame.K_ESCAPE)
    frames(2)
    # Setup: 4 crews, 3 rounds, 2 teams, mixed CPU levels, rename and repaint
    _key(pygame.K_RETURN)
    frames(2)
    assert isinstance(app.scene, scenes.SetupScene), "title → setup"
    sc = app.scene
    left, right = [rect for action, rect in sc.rows if action[:2] == ("adj", 3)][:2]
    width = right.left - left.right - 20
    team_value, size = ui.fit_text("Off (free for all)", 18, width, True)
    assert team_value == "Off (free for all)" and ui.font(size, True).size(team_value)[0] <= width
    assert sc.preview_style == "Random"
    sc.adjust(2, 1)
    app.draw()
    assert sc.preview_style == scenes.STYLE_NAMES[0]
    sc.adjust(2, -1)
    snap("setup_freeforall")
    _key(pygame.K_RIGHT)
    _key(pygame.K_RIGHT)                    # 4 players
    _key(pygame.K_DOWN)
    _key(pygame.K_LEFT)                     # 4 rounds
    _key(pygame.K_DOWN)
    _key(pygame.K_DOWN)
    _key(pygame.K_RIGHT)                    # 2 teams
    _key(pygame.K_DOWN)                     # aim help (Short arc)
    _key(pygame.K_DOWN)                     # screen edges (Open)
    _key(pygame.K_DOWN)                     # crew 1: Human
    _key(pygame.K_DOWN)                     # crew 2: Hard
    _key(pygame.K_DOWN)
    _key(pygame.K_LEFT)                     # crew 3: Normal
    _key(pygame.K_DOWN)
    _key(pygame.K_LEFT)
    _key(pygame.K_LEFT)                     # crew 4: Easy
    frames(2)
    app.draw()
    _click((750, 148 + 31))                 # crew 1 name
    frames(1)
    for _ in range(12):
        _key(pygame.K_BACKSPACE)
    _type("Ada")
    _key(pygame.K_m, 0, "m")                # must type, not mute
    _key(pygame.K_RETURN, 0, "\r")
    frames(2)
    _click((680, 148 + 72 + 31))            # repaint crew 2
    frames(3)
    snap("setup")
    cfg = app.setup
    assert cfg["names"][0] == "Adam" and not app.sound.muted, (cfg["names"][0], app.sound.muted)
    assert cfg["n"] == 4 and cfg["rounds"] == 4 and cfg["teams"] == 2, cfg
    assert cfg["kinds"][:4] == [0, 3, 2, 1], cfg["kinds"]
    assert cfg["colors"][1] != 1, "repaint"
    _click((750, 148 + 31))                  # leave the rename box active
    frames(1)
    assert sc.editing == 0
    _click(next(rect.center for action, rect in sc.rows if action == ("start",)))
    frames(2)
    assert isinstance(app.scene, scenes.GameScene), "Start Battle should also work while renaming"
    game = app.scene
    match = game.match
    assert [p.team for p in match.players] == [0, 1, 0, 1]
    specs = [(p.name, p.color, 0) for p in match.players[:2]]
    stock = scenes.GameScene(app, scenes.Match(specs, 1, "Meadow"))
    app.goto(stock)
    _key(pygame.K_e)
    frames(1)
    picker = stock.arsenal
    locked = picker.cards[picker.keys.index("ward")]
    _click(locked.center)
    _key(pygame.K_SPACE)
    frames(1)
    assert stock.arsenal is picker and stock.battle.cur.weapon == "pebble" and stock.battle.phase == "aim"
    _key(pygame.K_ESCAPE)
    frames(1)
    assert stock.arsenal is None and stock.pause is None
    app.goto(game)
    for p in match.players:
        if p.is_ai:
            p.cheat_unlimited = True
    fired = set()
    pilot = Pilot(app, snap, rng, fired)
    got = set()
    shop_steps = 0
    max_frames = 60 * 60 * 60
    f = 0
    human = match.players[0]
    weather_seen = []
    while f < max_frames:
        f += 1
        sc = app.scene
        if isinstance(sc, scenes.GameScene):
            b = sc.battle
            if not weather_seen or weather_seen[-1][0] != match.round_no:
                weather_seen.append((match.round_no, b.tod, b.weather, len(b.drops)))
            fired |= b.fired_keys
            for t in b.tanks:
                assert 0 <= t.hp <= TANK_MAX_HP, ("hp out of range", t.hp)
                assert 0 <= t.x < W, ("tank x out of field", t.x)
                assert t.y <= H + 0.01, ("tank below field", t.y)
                if t.player is human and human.god and match.round_no >= 1:
                    assert t.hp == TANK_MAX_HP, "ironclad crew took damage"
            pilot.tick(sc)
            sc = app.scene
            if isinstance(sc, scenes.GameScene):
                b = sc.battle
                big = [bl for bl in b.blasts if 30 <= bl.r < 150 and 0.06 < bl.t < 0.16 and not bl.dirt]
                if big and len(b.particles) > 30:
                    name = {0: "game", 1: "snow"}.get(match.round_no)
                    if name and name not in got and b.turns >= 1:
                        got.add(name)
                        snap(name)
                if "fire" not in got and len(b.fires) > 8:
                    got.add("fire")
                    snap("fire")
        elif isinstance(sc, scenes.ShopScene):
            shop_steps += 1
            if shop_steps == 1:
                _key(pygame.K_RETURN)                 # Boulder
                for _ in range(sc.catalog.index("lodestone")):
                    _key(pygame.K_RIGHT)              # Lodestone
                _key(pygame.K_RETURN)
            elif shop_steps == 6 and "shop" not in got:
                got.add("shop")
                assert human.inv["lodestone"] >= 1
                snap("shop")
                assert all(rect.bottom < 652 for key, rect in sc.cards if key != "done")
            elif shop_steps >= 8:
                _key(pygame.K_TAB)
                shop_steps = 0
        elif isinstance(sc, scenes.ScoreScene):
            frames(10)
            snap("scoreboard")
            break
        tu = time.perf_counter()
        app.process(pygame.event.get(), 1 / 60)
        if isinstance(app.scene, scenes.GameScene):
            perf["upd"].append(time.perf_counter() - tu)
        if f % 5 == 0:
            td = time.perf_counter()
            app.draw()
            if isinstance(app.scene, scenes.GameScene):
                perf["draw"].append(time.perf_counter() - td)
    else:
        errors.append("match did not finish within %d frames" % max_frames)
    if isinstance(app.scene, scenes.ScoreScene):
        _key(pygame.K_RIGHT)
        _key(pygame.K_RETURN)
        frames(3)
        if isinstance(app.scene, scenes.HallScene):
            snap("hall")
            sc = store.load_scores()
            if not sc or not sc[0].get("cheats"):
                errors.append("high score entry missing or not marked as cheated: %s" % sc)
        else:
            errors.append("standings → Hall of Fame failed")
        _key(pygame.K_ESCAPE)
        frames(3)
        if not isinstance(app.scene, scenes.TitleScene):
            errors.append("Esc on Hall of Fame should return to title")
    cfgdir = os.environ["CRATERLINE_HOME"]
    for fn in ("settings.json", "highscores.json"):
        if not os.path.exists(os.path.join(cfgdir, fn)):
            errors.append("%s was not written" % fn)
    missing = set(ai.SELFTEST_CYCLE + ["starfall"]) - fired
    if missing:
        errors.append("weapons never fired: %s" % sorted(missing))
    want = {c[0] for c in cheats.CHEATS}
    if set(app.applied) != want:
        errors.append("cheats not exercised: %s" % sorted(want - set(app.applied)))
    if not pilot.steer_seen:
        errors.append("Kite steering never engaged")
    if pilot.tasks:
        errors.append("scripted pilot tasks left over: %s" % [t[1].__name__ for t in pilot.tasks])
    for name in ("online", "online_rejoin", "game", "snow", "fire", "shop", "pause", "console", "pause_cheats", "aim", "moon",
                 "starfall"):
        if name not in shots:
            errors.append("no %s screenshot" % name)
    if not match.cheat_rounds:
        errors.append("cheated rounds were not recorded")
    pygame.image.save(make_icon(256), os.path.join(outdir, "craterline_icon.png"))
    print("  rounds played: %d of %d" % (match.round_no, match.rounds))
    print("  conditions per round: " + ", ".join("R%d %s/%s (%d drops)" % (r + 1, tod, w or "clear", n)
                                                for r, tod, w, n in weather_seen))
    print("  frames simulated: %d  (%.1f s of game time)" % (f, f / 60))
    print("  human seat turns (synthetic input): %d" % pilot.turns)
    print("  weapons fired: %s" % sorted(fired))
    print("  cheats exercised: %s" % sorted(set(app.applied)))
    print("  cheated rounds: %s" % sorted(match.cheat_rounds))
    print("  standings: " + ", ".join("%s[%s] W%d K%d D%d" % (p.name, "AB"[p.team], p.wins, p.kills, p.damage)
                                      for p in match.standings()))
    for k in ("upd", "draw"):
        v = sorted(perf[k]) or [0]
        print("  %s ms: mean %.2f  p95 %.2f  max %.2f" % ("update" if k == "upd" else "draw",
                                                       1000 * sum(v) / len(v), 1000 * v[int(len(v) * 0.95)],
                                                       1000 * v[-1]))
    print("  sound: %s" % ("on" if app.sound.ok else "off"))
    print("  wall time: %.1f s" % (time.time() - t0))
    if match.round_no != match.rounds:
        errors.append("expected %d rounds, played %d" % (match.rounds, match.round_no))
    if errors:
        print("SELFTEST FAILED")
        for e in errors:
            print("  -", e)
        return 1
    print("SELFTEST PASSED")
    return 0


# ====================================================================== online test bot
def online_bot(role, code, out, rounds=3, crews=2, quit_after=0, timeout=300.0, name=None, pid=None, timer=0,
               cut_after=0, leave_after=0, idle=False, shots=None, cpu=0):
    """One headless machine of an online game, played by the computer (tools/online_test.py).

    role 'host' creates the game with `code` and starts it once `crews` players are in;
    'join' joins it; 'rejoin' uses the seat saved by an earlier process (Play Online → Rejoin).
    The computer plays this machine's seat through the normal turn flow.
    pid: this machine's player id (seat order). timer: the host's turn time in seconds.
    quit_after > 0: vanish (hard exit, rc 3) after that many turns, to test a dropout.
    leave_after > 0: quit through the pause menu (rc 4) after that many turns, keeping the saved seat.
    cut_after > 0: cut the TCP link once after that many turns (a network blip); it reconnects.
    idle: do nothing on our turns until the seat is away and the computer has shot for it, then
    press a key and play again (the computer plays our seat as if we were at the keyboard).
    shots: a directory for PNGs of the online screens (lobby, clocks, away, frozen, shop).
    Writes the session's per-turn state digests, events and the final standings to `out` (JSON).
    """
    import json
    from . import online
    os.environ.setdefault("CRATERLINE_HOME", tempfile.mkdtemp(prefix="craterline-bot-"))
    app = App()
    app.fast = True
    app.autopilot = not idle
    app.sound.volume = 0
    sc = scenes.OnlineScene(app)
    app.goto(sc)
    app.settings["online_name"] = name or ("Bot " + "".join(chr(65 + int(c, 16) % 26) for c in os.urandom(2).hex()[:3]))
    result = {"role": role, "ok": False}
    if role == "host":
        app.online = online.Session(app, code, True, app.settings["online_name"], me=pid)
        app.online.set_cfg(rounds=rounds, style=0, aim=1, timer=timer, bots=cpu)
    elif role == "rejoin":
        if not sc.saved:
            result["error"] = "no saved seat to rejoin"
        else:
            sc.rejoin()
    else:
        sc.join(code, me=pid)
    session = app.online
    rng = np.random.default_rng()
    t0 = time.time()
    frame = 0
    turns_seen = set()
    cut = acted = False
    taken = set()

    def snap(tag):
        if shots and tag not in taken:
            taken.add(tag)
            app.draw()
            pygame.image.save(app.screen, os.path.join(shots, "online_%s.png" % tag))

    while session is not None and time.time() - t0 < timeout:
        frame += 1
        scene = app.scene
        if isinstance(scene, scenes.OnlineScene):
            if session.status == "closed":
                result["error"] = session.error
                break
            if scene.state() == "rejoining":
                snap("rejoining")
            if role == "host" and session.status == "lobby" and len(session.crews()) >= crews:
                snap("lobby_host")
                session.start()
        elif isinstance(scene, scenes.ShopScene):
            if not session.frozen():
                snap("shop")
                ai.shop(scene.player, rng)
                scene.done()
        elif isinstance(scene, scenes.GameScene) and scene.battle is not None:
            b = scene.battle
            if session.my_seat() is None:
                snap("spectating")
            turns_seen.add((scene.match.round_no, b.turns))
            mine = b.cur.player.peer == session.me
            safe = b.phase == "aim" and not mine and session.conn.outbox.empty() and not session.frozen()
            if quit_after and len(turns_seen) > quit_after:
                print("bot %s: leaving after %d turns" % (session.me, quit_after), flush=True)
                os._exit(3)
            if leave_after and len(turns_seen) > leave_after and safe:
                print("bot %s: quitting through the menu after %d turns" % (session.me, leave_after), flush=True)
                result.update(left=True, seats=session.seats)
                scene.pause_action("title")
                result["rc"] = 4
                break
            if cut_after and not cut and len(turns_seen) > cut_after and safe:
                print("bot %s: cutting the link after %d turns" % (session.me, cut_after), flush=True)
                session.conn.cut()
                cut = True
            if session.frozen():
                snap("frozen")
            left = session.turn_left()
            if left is not None and left < timer - 0.3:
                snap("clock_mine" if scene.control(b.cur) == "human" else "clock_remote")
            me = session.my_player()
            if idle and not acted and me is not None and me.away:
                snap("away")
                seat = session.my_seat()
                away_at = max(e[0] for e in session.events if e[1] == "away" and e[4] == seat)
                if any(e[1] == "shot" and e[4] == seat and e[5] != session.me and e[0] >= away_at
                       for e in session.events):
                    pygame.event.post(pygame.event.Event(pygame.KEYDOWN, key=pygame.K_UP, mod=0, unicode="",
                                                         scancode=0))
                    acted = True
                    app.autopilot = True    # from here the computer plays our turns as if we were here
        elif isinstance(scene, scenes.ScoreScene):
            m = scene.match
            result.update(ok=True, standings=[[p.name, p.wins, p.kills, p.damage, p.money, p.dropped] for p in m.players])
            break
        app.process(pygame.event.get(), 1 / 60)
        if frame % 20 == 0:
            app.draw()
        if frame % 4 == 0:
            time.sleep(0.001)       # let the network thread in
    else:
        if session is not None:
            result["error"] = "timed out in %s" % type(app.scene).__name__
            if session.game is not None and session.game.battle is not None:
                b = session.game.battle
                result["error"] += ", round %d turn %d (%s), queued %s" % (
                    session.match.round_no + 1, b.turns, b.phase, [msg["t"] for msg in list(session.inbox)[:6]])
    if session is not None:
        result.update(me=session.me, seats=session.seats, log=session.log, events=session.events)
    result["frames"] = frame
    result["wall"] = round(time.time() - t0, 1)
    with open(out, "w") as f:
        json.dump(result, f)
    if app.online is not None:
        app.online.close()
    if session is not None:
        session.conn.close(wait=0.5)
    pygame.quit()
    if result.get("rc") == 4:
        time.sleep(0.2)             # the goodbye frame goes out on the network thread
        os._exit(4)
    return 0 if result["ok"] else 1
