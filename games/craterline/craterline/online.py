"""Online play: lobby membership and match sync over the relay (net.py).

Nobody is the server. The relay forwards messages between the players of one game code.
  * Seats are the players' random ids, sorted, so every machine agrees on the order.
  * The shooter decides: whoever's turn it is simulates the shot and, once it has settled,
    sends the result (terrain mask, tanks, money, items, next turn, wind). The others replay
    the shot from its inputs (weapon, angle, power) for the show, then snap to the result.
    Physics uses the frame time, so machines are never assumed to agree on their own.
  * A seat whose player left is played by the computer (ai.py), run by the "leader": the
    connected player with the lowest id. The leader also starts every round (seed, ground,
    weather) once every connected crew has finished shopping.

Client messages (JSON, all carry "from"):
  hi {name, host}          lobby presence, sent on arrival and to every newcomer
  cfg {rounds, style, aim} the host's settings
  start {seats, names, rounds, style, aim}
  busy {to}                "this game has already started" to a latecomer
  round {r, seed, style, tod, weather, players, state}
  aim {r, n, a, p, w}      the shooter's barrel, a few times a second (looks only)
  shot {r, n, seat, tank, player}
  steer {r, n, s}          Kite steering in flight
  result {r, n, state, next: {cur, wind} | over: true}
  shopped {r, seat, money, inv}
"""
import base64
import collections
import hashlib
import json
import os
import random
import time
import zlib

import numpy as np

from . import net, ai
from .config import (W, PLAYER_COLORS, STYLE_NAMES, TIMES, WEAPON_BY_KEY, TANK_MAX_HP)
from .battle import Match

MAX_CREWS = 6
RESULT_GRACE = 6.0      # seconds a replay may lag behind the shooter's result before we snap
AIM_EVERY = 0.12


# ---------------------------------------------------------------- state snapshots
def pack_mask(solid):
    return base64.b64encode(zlib.compress(np.packbits(solid).tobytes(), 6)).decode()


def unpack_mask(s, shape):
    bits = np.frombuffer(zlib.decompress(base64.b64decode(s)), np.uint8)
    return np.unpackbits(bits)[: shape[0] * shape[1]].reshape(shape).astype(bool)


def tank_state(t):
    # plain floats: a tank resting on the ground has an int y on the machine that simulated it
    return [float(t.x), float(t.y), int(t.hp), bool(t.alive), bool(t.wreck), int(t.shield), bool(t.magnet),
            float(t.angle), float(t.power), t.weapon]


def set_tank(t, s):
    t.x, t.y, t.hp, t.alive, t.wreck, t.shield, t.magnet, t.angle, t.power, w = s
    t.x, t.y = float(t.x), float(t.y)
    t.weapon = w if w in WEAPON_BY_KEY else "pebble"
    t.falling = False
    t.vy = 0.0
    t.fall_from = t.y
    t.chute = False


def player_state(p):
    return {"money": int(p.money), "inv": {k: int(v) for k, v in p.inv.items()}, "wins": int(p.wins),
            "kills": int(p.kills), "damage": int(p.damage), "deaths": int(p.deaths)}


def set_player(p, s):
    p.money = int(s["money"])
    p.inv.update({k: int(v) for k, v in s["inv"].items()})
    for k in ("wins", "kills", "damage", "deaths"):
        if k in s:
            setattr(p, k, int(s[k]))


def capture(b):
    """Everything a turn can change, taken when the shot has settled (before the turn passes)."""
    return {"mask": pack_mask(b.terrain.solid), "tanks": [tank_state(t) for t in b.tanks],
            "players": [player_state(p) for p in b.match.players],
            "cur": b.tanks.index(b.cur), "wind": float(b.wind)}


def apply_state(b, s):
    """Snap a battle to another machine's state. Terrain colour is kept where it can be."""
    ter = b.terrain
    auth = unpack_mask(s["mask"], ter.solid.shape)
    diff = auth != ter.solid
    if diff.any():
        added = auth & ~ter.solid
        n = int(np.count_nonzero(added))
        if n:   # dirt we did not see land: paint it loose dirt
            base = (np.array(ter.pal["loose"], float) * ter.light).astype(np.int16)
            noise = ter.rng.integers(-10, 11, (n, 1), dtype=np.int16)
            ter.color[added] = np.clip(base + noise, 0, 255).astype(np.uint8)
        cols = np.flatnonzero(diff.any(axis=1))
        ter.solid[:] = auth
        ter.falling.clear()
        x0, x1 = int(cols[0]), int(cols[-1]) + 1
        ter.dirty = None
        ter.rebuild(x0, x1)
        b.world.blit(b.bg, (x0, 0), (x0, 0, x1 - x0, b.world.get_height()))
        b.world.blit(ter.surf, (x0, 0), (x0, 0, x1 - x0, b.world.get_height()))
    for t, ts in zip(b.tanks, s["tanks"]):
        set_tank(t, ts)
    for p, ps in zip(b.match.players, s["players"]):
        set_player(p, ps)
    b.cur = b.tanks[s["cur"]]
    b.wind = float(s["wind"])
    b.burn.clear()


def calm(b):
    """Stop whatever this machine is still animating, before a snap."""
    b.projectiles = []
    b.beams = []
    b.fires = []
    b.pending = []
    b.burn.clear()
    b.steer = 0


def digest(b):
    """Short hash of the game state that must agree on every machine."""
    h = hashlib.sha1(np.packbits(b.terrain.solid).tobytes())
    st = {"tanks": [tank_state(t) for t in b.tanks], "players": [player_state(p) for p in b.match.players],
          "cur": b.tanks.index(b.cur), "wind": float(b.wind), "phase": b.phase, "turns": b.turns}
    h.update(json.dumps(st, sort_keys=True).encode())
    if os.environ.get("CRATERLINE_SYNC_DEBUG"):
        st["mask"] = hashlib.sha1(np.packbits(b.terrain.solid).tobytes()).hexdigest()[:8]
        return [h.hexdigest()[:16], st]
    return h.hexdigest()[:16]


# ---------------------------------------------------------------- session
class Session:
    def __init__(self, app, code, hosting, name, url=None):
        self.app = app
        self.code = code
        self.hosting = hosting
        self.name = name
        self.me = net.make_peer_id()
        self.url = url or net.relay_url()
        self.conn = net.Connection("%s/game/%s?id=%s" % (self.url, code, self.me))
        self.status = "connecting"       # connecting, lobby, playing, over, closed
        self.error = None
        self.here = set()                # other ids the relay says are in the game
        self.peers = {}                  # id -> {"name", "host"} for those who said hi
        self.cfg = {"rounds": 5, "style": 0, "aim": 1}
        self.seats = []
        self.match = None
        self.game = None                 # scenes.GameScene
        self.inbox = collections.deque()
        self.shopped = {}                # round -> {seat: msg}
        self.round_started = -1
        self.pending_result = None       # (msg, arrival time) for the current turn
        self.replaying = False
        self.last_aim = None
        self.aim_t = 0.0
        self.steer_sent = 0
        self.log = []                    # (round, turn, digest), for tests
        self.rng = np.random.default_rng()

    # ---- plumbing
    def send(self, msg):
        msg["from"] = self.me
        try:
            self.conn.send(msg)
        except ValueError as exc:       # over the relay's size cap: should never happen
            print("craterline: not sent:", exc)

    def close(self):
        self.conn.close()
        if self.status != "over":
            self.status = "closed"

    def crews(self):
        """Lobby list in seat order: (id, name, is_host)."""
        ids = sorted({self.me} | {i for i in self.here if i in self.peers})
        out = []
        for i in ids:
            if i == self.me:
                out.append((i, self.name, self.hosting))
            else:
                out.append((i, self.peers[i]["name"], self.peers[i].get("host", False)))
        return out

    def host_name(self):
        for i, name, host in self.crews():
            if host:
                return name
        return None

    def pump(self):
        for msg in self.conn.poll():
            try:
                self.on_message(msg)
            except (KeyError, IndexError, TypeError, ValueError) as exc:
                print("craterline: bad message %r: %s" % (msg.get("t"), exc))
        if self.status == "playing" and self.match is not None:
            self.lead()

    def on_message(self, msg):
        t = msg.get("t")
        src = msg.get("from")
        if t == "_hello":
            self.here = set(msg.get("peers", []))
            if self.status == "connecting":
                self.status = "lobby"
            self.send({"t": "hi", "name": self.name, "host": self.hosting})
            if self.hosting:
                self.send_cfg()
        elif t == "_join":
            pid = msg["id"]
            self.here.add(pid)
            if self.status == "lobby":
                self.send({"t": "hi", "name": self.name, "host": self.hosting})
                if self.hosting:
                    self.send_cfg()
            elif self.status == "playing" and pid not in self.seats:
                self.send({"t": "busy", "to": pid})
        elif t == "_leave":
            pid = msg["id"]
            self.here.discard(pid)
            was = self.peers.pop(pid, None)
            if self.status == "lobby" and was and was.get("host") and not self.hosting:
                rest = sorted(i for i in self.here if i in self.peers)
                if not rest or self.me < rest[0]:
                    self.hosting = True       # the host left: the lowest id takes over
                    self.send({"t": "hi", "name": self.name, "host": True})
                    self.send_cfg()
            if self.status == "playing" and pid in self.seats:
                self.drop(pid)
        elif t == "_closed":
            if self.status in ("connecting", "lobby"):
                self.error = msg.get("error") or "the connection closed"
                self.status = "closed"
            elif self.status == "playing":
                self.error = msg.get("error") or "the connection closed"
                for pid in list(self.here):
                    if pid in self.seats:
                        self.drop(pid, quiet=True)
                self.here.clear()
                self.app.toast("Connection lost", "The computer plays the other crews.")
        elif t == "hi":
            if src:
                self.peers[src] = {"name": str(msg.get("name", "?"))[:12], "host": bool(msg.get("host"))}
                self.here.add(src)
        elif t == "cfg":
            if self.status == "lobby" and src in self.peers and self.peers[src].get("host"):
                for k in ("rounds", "style", "aim"):
                    if k in msg:
                        self.cfg[k] = int(msg[k])
        elif t == "busy":
            if msg.get("to") == self.me and self.status == "lobby":
                self.error = "That game has already started."
                self.status = "closed"
                self.conn.close()
        elif t == "start":
            if self.status == "lobby":
                if self.me in msg["seats"]:
                    self.begin(msg)
                else:
                    self.error = "The game started without you (it was full)."
                    self.status = "closed"
                    self.conn.close()
        elif t == "shopped":
            self.shopped.setdefault(int(msg["r"]), {})[int(msg["seat"])] = msg
        elif t in ("round", "aim", "shot", "steer", "result"):
            if self.status == "playing":
                self.inbox.append(msg)

    # ---- lobby
    def send_cfg(self):
        self.send({"t": "cfg", **self.cfg})

    def set_cfg(self, **kw):
        self.cfg.update(kw)
        if self.hosting:
            self.send_cfg()

    def can_start(self):
        return self.hosting and self.status == "lobby" and 2 <= len(self.crews()) <= MAX_CREWS

    def start(self):
        if not self.can_start():
            return False
        crews = self.crews()
        msg = {"t": "start", "seats": [c[0] for c in crews], "names": [c[1] for c in crews], **self.cfg}
        self.send(msg)
        self.begin(msg)
        return True

    def begin(self, msg):
        from . import scenes
        self.seats = list(msg["seats"])
        names = msg["names"]
        self.cfg = {"rounds": int(msg["rounds"]), "style": int(msg["style"]), "aim": int(msg["aim"])}
        specs = [(names[i], PLAYER_COLORS[i % len(PLAYER_COLORS)][0], 0) for i in range(len(self.seats))]
        style = "Random" if self.cfg["style"] == 0 else STYLE_NAMES[self.cfg["style"] - 1]
        m = Match(specs, self.cfg["rounds"], style, teams=0, aim_help=self.cfg["aim"])
        for p, pid in zip(m.players, self.seats):
            p.peer = pid
            p.remote = pid != self.me
        m.online = self
        self.match = m
        self.status = "playing"
        for pid in self.seats:          # anyone who left between start and now
            if pid != self.me and pid not in self.here:
                self.drop(pid, quiet=True)
        self.game = scenes.GameScene(self.app, m, online=self)
        self.app.goto(self.game)

    # ---- who plays what
    def my_seat(self):
        return self.seats.index(self.me)

    def leader(self):
        """The connected player with the lowest id runs the computer seats and starts rounds."""
        return min([self.me] + [i for i in self.here if i in self.seats])

    def control(self, player):
        """'human' (this machine's player), 'ai' (computer, run here) or 'remote'."""
        if player.peer == self.me:
            return "ai" if self.app.autopilot else "human"
        if player.dropped and self.leader() == self.me:
            return "ai"
        return "remote"

    def drop(self, pid, quiet=False):
        i = self.seats.index(pid)
        p = self.match.players[i]
        if p.dropped:
            return
        p.dropped = True
        p.kind = max(1, min(3, self.app.settings.get("cpu_level", 2)))
        if not quiet:
            self.app.toast("%s left" % p.name, "The computer plays their crew now.")

    # ---- rounds
    def lead(self):
        """The leader starts the next round when every connected crew has shopped."""
        m = self.match
        r = m.round_no
        if self.round_started == r or r >= m.rounds or self.leader() != self.me:
            return
        if self.game is None or not self.game.waiting:
            return
        done = self.shopped.get(r, {})
        for i, (p, pid) in enumerate(zip(m.players, self.seats)):
            if r > 0 and not p.dropped and (pid == self.me or pid in self.here) and i not in done:
                return
        for i, p in enumerate(m.players):
            if r > 0 and i in done:
                set_player(p, done[i])
            elif r > 0 and p.dropped:
                ai.shop(p, self.rng)
        g = self.game
        style = m.style if m.style != "Random" else STYLE_NAMES[int(self.rng.integers(len(STYLE_NAMES)))]
        tod, weather = g.pick_conditions(style)
        seed = int(self.rng.integers(1 << 30))
        g.start_round(style=style, tod=tod, weather=weather, seed=seed)
        self.round_started = r
        b = g.battle
        self.send({"t": "round", "r": r, "seed": seed, "style": style, "tod": tod, "weather": weather,
                   "state": capture(b)})
        self.log.append((r, -1, digest(b)))

    def waiting_for(self):
        """Names of connected crews that have not finished shopping for this round."""
        m = self.match
        done = self.shopped.get(m.round_no, {})
        return [p.name for i, (p, pid) in enumerate(zip(m.players, self.seats))
                if not p.dropped and (pid == self.me or pid in self.here) and i not in done]

    def shop_done(self):
        p = self.match.players[self.my_seat()]
        r = self.match.round_no
        msg = {"t": "shopped", "r": r, "seat": self.my_seat(), "money": p.money, "inv": dict(p.inv)}
        self.shopped.setdefault(r, {})[self.my_seat()] = msg
        self.send(msg)

    def finish(self):
        self.status = "over"
        self.conn.close()

    # ---- turns (called by the game scene every frame, before the battle steps)
    def pump_game(self, g):
        m = self.match
        while self.inbox:
            msg = self.inbox[0]
            verdict = self.handle_game(g, msg)
            if verdict == "wait":
                break
            self.inbox.popleft()
        b = g.battle
        if b is None or g.waiting:
            return
        pr = self.pending_result
        if pr is not None and b.phase in ("flight", "settle") and time.monotonic() - pr[1] > RESULT_GRACE:
            calm(b)
            self.apply_result(b, pr[0])
        elif pr is not None and b.phase == "aim":
            self.apply_result(b, pr[0])     # we never saw the shot: just take the outcome
        # the barrel of a turn played here, for the others to watch
        if b.phase == "aim" and self.control(b.cur.player) != "remote":
            now = time.monotonic()
            t = b.cur
            cur = (round(t.angle, 1), round(t.power, 1), t.weapon)
            if cur != self.last_aim and now - self.aim_t > AIM_EVERY:
                self.last_aim = cur
                self.aim_t = now
                self.send({"t": "aim", "r": m.round_no, "n": b.turns, "a": cur[0], "p": cur[1], "w": cur[2]})

    def turn_of(self, msg, b):
        """-1 stale, 0 this turn, 1 ahead of us."""
        here = (self.match.round_no, b.turns if b is not None else -1)
        there = (int(msg["r"]), int(msg["n"]))
        return (there > here) - (there < here)

    def handle_game(self, g, msg):
        t = msg["t"]
        m = self.match
        b = g.battle
        if t == "round":
            r = int(msg["r"])
            if r < m.round_no or r <= self.round_started:
                return "drop"
            if r > m.round_no or not g.waiting:
                return "wait"
            g.start_round(style=msg["style"], tod=msg["tod"], weather=msg["weather"], seed=int(msg["seed"]))
            apply_state(g.battle, msg["state"])
            self.round_started = r
            self.pending_result = None
            self.log.append((r, -1, digest(g.battle)))
            return "done"
        if b is None or g.waiting or int(msg["r"]) > m.round_no:
            return "wait" if int(msg["r"]) >= m.round_no else "drop"
        when = self.turn_of(msg, b)
        if when < 0:
            return "drop"
        if t == "aim":
            if when == 0 and b.phase == "aim" and self.control(b.cur.player) == "remote":
                c = b.cur
                c.angle, c.power = float(msg["a"]), float(msg["p"])
                if msg["w"] in WEAPON_BY_KEY:
                    c.weapon = msg["w"]
            return "done" if when == 0 else "wait"
        if t == "shot":
            if when > 0 or b.phase != "aim":
                return "wait" if b.phase != "over" else "drop"
            seat = int(msg["seat"])
            b.cur = b.tanks[seat]
            set_tank(b.cur, msg["tank"])
            set_player(b.cur.player, msg["player"])
            self.replaying = True
            try:
                b.fire()
            finally:
                self.replaying = False
            return "done"
        if t == "steer":
            if when > 0 or b.phase == "aim":
                return "wait"
            if b.phase == "flight":
                b.steer = int(msg["s"])
            return "done"
        if t == "result":
            if when > 0:
                return "wait"
            if self.pending_result is None:
                self.pending_result = (msg, time.monotonic())
            return "done"
        return "drop"

    def fired(self, b, t):
        """Battle.fire hook: a shot from this machine goes out with everything it needs."""
        if self.replaying or self.control(t.player) == "remote":
            return
        self.send({"t": "shot", "r": self.match.round_no, "n": b.turns, "seat": b.tanks.index(t),
                   "tank": tank_state(t), "player": player_state(t.player)})
        self.steer_sent = 0

    def steer(self, b, s):
        if s != self.steer_sent:
            self.steer_sent = s
            self.send({"t": "steer", "r": self.match.round_no, "n": b.turns, "s": s})

    def settled(self, b):
        """Battle hook: the shot has settled. The shooter's machine decides; the others wait."""
        if self.control(b.cur.player) != "remote":
            n = b.turns
            state = capture(b)
            b.finish_turn()
            msg = {"t": "result", "r": self.match.round_no, "n": n, "state": state}
            if b.phase == "over":
                msg["over"] = True
            else:
                msg["next"] = {"cur": b.tanks.index(b.cur), "wind": b.wind}
            self.send(msg)
            self.pending_result = None
            self.log.append((self.match.round_no, n, digest(b)))
            return
        if self.pending_result is not None:
            self.apply_result(b, self.pending_result[0])

    def apply_result(self, b, msg):
        self.pending_result = None
        apply_state(b, msg["state"])
        b.turns = int(msg["n"])
        if msg.get("over"):
            b.end_round()
        else:
            nx = msg["next"]
            b.next_turn(cur=int(nx["cur"]), wind=float(nx["wind"]))
        self.log.append((self.match.round_no, int(msg["n"]), digest(b)))


def default_name():
    return "Crew %d" % random.randint(10, 99)


__all__ = ["Session", "capture", "apply_state", "digest", "pack_mask", "unpack_mask", "default_name",
           "MAX_CREWS", "TANK_MAX_HP", "TIMES", "W"]
