"""Cheat codes: a console on the backquote key, and codes typed straight onto the keyboard.

Codes avoid the letters bound to in-game keys (B, H, K, M) so typing one never fires an action.
"""
import time

import pygame

from .config import (W, H, WEAPONS, WEAPON_KEYS, WEAPON_BY_KEY, ITEMS, ITEM_BY_KEY,
                     HIDDEN_WEAPONS, INK, INK_DIM, ACCENT, PANEL, EDGE, GOOD, BAD)
from . import ui

CHEATS = [
    ("goldrain", "Gold Rain", "bottomless wallets for human crews"),
    ("ironclad", "Ironclad", "current crew takes no damage (toggle)"),
    ("fullcrate", "Full Crate", "refill every weapon and item"),
    ("eagleeye", "Eagle Eye", "full trajectory line; Shift+arrows = 0.1 steps (toggle)"),
    ("stillair", "Still Air", "no wind (toggle)"),
    ("give", "Give", "give <weapon or item>: nine of anything"),
    ("lastoneup", "Last One Up", "current crew wins the round now"),
    ("starfall", "Starfall", "hands you a falling star"),
    ("floaty", "Floaty", "low gravity (toggle)"),
    ("lunacy", "Lunacy", "fight on the moon: no air, tiny gravity (toggle)"),
    ("unplugcpu", "Unplug CPU", "every computer tank drops dead"),
    ("warpdrive", "Warp Drive", "next click on the field moves your tank there"),
    ("spectra", "Spectra", "rainbow explosions (toggle)"),
]
CODES = {c[0]: c for c in CHEATS}
BOUND_LETTERS = set("bhkm")
assert not any(set(c) & BOUND_LETTERS for c in CODES), "a code uses a bound key"


def _context(app):
    """(match, battle, game_scene, player, tank) for whatever screen is up."""
    sc = app.scene
    game = sc if hasattr(sc, "battle") else getattr(sc, "game", None)
    match = getattr(sc, "match", None)
    if match is None:
        return None
    battle = game.battle if game is not None else None
    in_battle = game is sc and battle is not None and battle.phase != "over"
    if in_battle:
        tank = battle.cur
        player = tank.player
    else:
        tank = None
        player = getattr(sc, "player", None) or next((p for p in match.players if not p.is_ai), match.players[0])
    return match, (battle if in_battle else None), game, player, tank


def find_item(name):
    name = name.strip().lower().replace(" ", "")
    if not name:
        return None
    pool = [(w[0], w[1]) for w in WEAPONS if w[0] != "pebble"] + [(i[0], i[1]) for i in ITEMS]
    for key, title in pool:
        if name in (key, title.lower().replace(" ", "")):
            return key
    for key, title in pool:
        if key.startswith(name) or title.lower().replace(" ", "").startswith(name):
            return key
    return None


def apply(app, code, arg=""):
    """Run a cheat. Returns (ok, message)."""
    ctx = _context(app)
    if ctx is None:
        return False, "Cheats work during a match"
    match, battle, game, player, tank = ctx
    f = match.flags
    title = CODES[code][1]

    def toggle(flag):
        f[flag] = not f.get(flag)
        return "on" if f[flag] else "off"

    msg = None
    if code == "goldrain":
        msg = "money " + toggle("money")
        if f["money"]:
            for p in match.players:
                if not p.is_ai:
                    p.money = max(p.money, 999_999)
    elif code == "ironclad":
        player.god = not player.god
        msg = "%s %s" % (player.name, "is untouchable" if player.god else "is mortal again")
    elif code == "fullcrate":
        for k in WEAPON_KEYS:
            if k != "pebble" and k not in HIDDEN_WEAPONS:
                player.inv[k] = max(player.inv.get(k, 0), 99)
        for it in ITEMS:
            player.inv[it[0]] = max(player.inv.get(it[0], 0), 9)
        msg = "%s is fully stocked" % player.name
    elif code == "eagleeye":
        msg = "trajectory line " + toggle("eagle")
    elif code == "stillair":
        msg = "wind " + ("off" if toggle("nowind") == "on" else "back")
    elif code == "give":
        key = find_item(arg)
        if key is None:
            return False, "give what? e.g. 'give kite', 'give lodestone'"
        player.inv[key] = max(0, player.inv.get(key, 0)) + 9
        if tank is not None and key in WEAPON_BY_KEY:
            tank.weapon = key
        name = WEAPON_BY_KEY[key][1] if key in WEAPON_BY_KEY else ITEM_BY_KEY[key][1]
        msg = "9 × %s for %s" % (name, player.name)
    elif code == "lastoneup":
        if battle is None:
            return False, "only during a battle"
        battle.cheat_kill(lambda t: battle.is_enemy(t, tank))
        msg = "%s takes the round" % player.name
    elif code == "starfall":
        player.inv["starfall"] = max(0, player.inv.get("starfall", 0)) + 1
        if tank is not None:
            tank.weapon = "starfall"
        msg = "a falling star for %s" % player.name
    elif code == "floaty":
        msg = "low gravity " + toggle("floaty")
    elif code == "lunacy":
        msg = "moon mode " + toggle("moon")
        if battle is not None:
            battle.refresh_sky()
        elif game is not None:
            game.battle.refresh_sky()
    elif code == "unplugcpu":
        if battle is None:
            return False, "only during a battle"
        n = battle.cheat_kill(lambda t: t.player.is_ai)
        msg = "%d computer tank%s unplugged" % (n, "" if n == 1 else "s")
    elif code == "warpdrive":
        if battle is None or game is None:
            return False, "only during a battle"
        game.warp_armed = True
        msg = "click the field to warp %s" % player.name
    elif code == "spectra":
        msg = "rainbow blasts " + toggle("rainbow")
    match.cheat_rounds.add(match.round_no + 1)
    app.cheats_seen = True
    app.applied.append(code)
    app.toast("Cheat: " + title, msg)
    app.sound.play("buy")
    return True, msg


class CodeBuffer:
    """Watches letters typed during play and spots a code at the end of them."""

    def __init__(self):
        self.buf = ""
        self.last = 0.0

    def feed(self, ch, now=None):
        now = time.time() if now is None else now
        if now - self.last > 2.5:
            self.buf = ""
        self.last = now
        self.buf = (self.buf + ch.lower())[-16:]
        for code in CODES:
            if self.buf.endswith(code):
                self.buf = ""
                return code
        return None


class Console:
    def __init__(self):
        self.open = False
        self.text = ""
        self.log = []
        self.t = 0.0

    def show(self, prefill=""):
        self.open = True
        self.text = prefill
        if not self.log:
            self.log = ["Type a code and press Enter. 'help' lists them. Esc or ` closes."]

    def close(self):
        self.open = False
        self.text = ""

    def run(self, app):
        words = self.text.strip().lower().split()
        self.text = ""
        if not words:
            return
        code, arg = words[0], " ".join(words[1:])
        if code in ("help", "?", "list"):
            self.log += ["  " + c[0] + " – " + c[2] for c in CHEATS]
            app.cheats_seen = True
        elif code in CODES:
            ok, msg = apply(app, code, arg)
            self.log.append(("✓ " if ok else "✗ ") + "%s: %s" % (code, msg))
        else:
            self.log.append("✗ unknown code '%s'" % code)
        self.log = self.log[-14:]

    def handle(self, e, app):
        if e.type != pygame.KEYDOWN:
            return
        if e.key in (pygame.K_ESCAPE, pygame.K_BACKQUOTE):
            self.close()
        elif e.key in (pygame.K_RETURN, pygame.K_KP_ENTER):
            self.run(app)
        elif e.key == pygame.K_BACKSPACE:
            self.text = self.text[:-1]
        else:
            ch = getattr(e, "unicode", "")
            if ch and ch.isprintable() and ch != "`" and len(self.text) < 40:
                self.text += ch

    def draw(self, dst, dt):
        self.t += dt
        lines = self.log[-7:]
        h = 58 + 22 * len(lines)
        r = pygame.Rect(40, H - h - 20, W - 80, h)
        s = pygame.Surface(r.size, pygame.SRCALPHA)
        s.fill((8, 10, 18, 228))
        dst.blit(s, r)
        pygame.draw.rect(dst, ACCENT, r, 1, border_radius=6)
        for i, line in enumerate(lines):
            col = GOOD if line.startswith("✓") else (BAD if line.startswith("✗") else INK_DIM)
            ui.text(dst, line, (r.x + 16, r.y + 10 + i * 22), 15, col)
        caret = "▌" if int(self.t * 2) % 2 == 0 else " "
        ui.text(dst, "> " + self.text + caret, (r.x + 16, r.bottom - 36), 20, INK, bold=True)
