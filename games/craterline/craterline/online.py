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
  * Rejoin: a player whose link drops reconnects with the same id (the relay replaces the old
    socket). Until then, and until they have the game again, the computer plays their seat.
    At the next turn boundary (or between rounds) the leader sends them a snapshot (welcome)
    and the seat is theirs again. If everyone lost the link at once (the relay restarted),
    the returning player with the lowest id goes on from its own game and hands it out.
  * Turn timer (the host picks 20/45/90 s or off): when a player's clock runs out, their own
    machine says so (idle) and the leader fires a computer shot for them. Their machine yields
    first, so a turn never gets two shots. After two in a row the seat is "away" (the computer
    plays it) until the player presses a key (active); the leader gives it back at the next
    turn (seat). Shopping has a limit too; then the shop closes by itself.

Client messages (JSON, all carry "from"):
  hi {name, host}          lobby presence, sent on arrival and to every newcomer
  cfg {rounds, style, aim, timer}   the host's settings
  start {seats, names, rounds, style, aim, timer}
  busy {to}                "this game has already started" to a latecomer
  round {r, seed, style, tod, weather, players, state}
  aim {r, n, a, p, w}      the shooter's barrel, a few times a second (looks only)
  shot {r, n, seat, tank, player}
  steer {r, n, s}          Kite steering in flight
  result {r, n, state, next: {cur, wind} | over: true}
  shopped {r, seat, money, inv}
  status {sync, has, to?}  after (re)joining a running game: sync = waiting for a snapshot,
                           has = this machine still has a game; also the answer to a newcomer
  welcome {to, seats, names, cfg, round, started, history, players, flags, timeouts, idles,
           shopped, syncing, want, battle: {seed, style, tod, weather, n, state} | null}
  idle {r, n, seat}        that turn's clock ran out; the leader shoots for the seat
  active {seat}            an away player is back at the keyboard
  seat {r, n, seat}        the leader gives an away seat back from turn n (-1: between rounds)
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

from . import net, ai, store
from .config import (W, PLAYER_COLORS, CLASSIC_STYLE_NAMES, STYLE_NAMES, TIMES, WEAPON_BY_KEY, TANK_MAX_HP)
from .battle import Match

MAX_CREWS = 6
ARSENAL_VERSION = 1
FIELD_PACK_VERSION = 1
DROP_IN_VERSION = 1
CPU_PREFIX = "#cpu"
RESULT_GRACE = 6.0      # seconds a replay may lag behind the shooter's result before we snap
AIM_EVERY = 0.12
CFG_KEYS = ("rounds", "style", "aim", "timer", "wrap", "bots")
DEFAULT_ROUNDS = 5
TURN_TIMES = [20, 45, 90, 0]            # lobby choices, seconds (0: no limit)
DEFAULT_TIMER = 45
SHOP_TIMES = {20: 40, 45: 60, 90: 90}   # shopping limit for each turn time (others: twice the turn)
AWAY_AFTER = 2          # turns in a row that ran out before the seat counts as away
BACKUP_AFTER = 20.0     # the leader yields for a silent machine this long after its clock ran out
RECONNECT = (0.5, 1.0, 2.0, 4.0, 8.0, 10.0)   # seconds before each try
RECONNECT_FOR = 120.0   # then play on alone (the computer takes the others)
GIVE_UP_CODES = (4000, 4001, 404, 409)  # idle game, opened elsewhere, no such relay, full
STATUS_WAIT = 5.0       # a returning player waits this long to hear from everyone
SAVE_EVERY = 30.0       # refresh the saved seat (Rejoin is offered while it is recent)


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
    ammo = {k: int(v) for k, v in s["inv"].items()}
    p.inv.update({k: ammo.get(k, 0) for k in p.inv})
    p.inv.update(ammo)
    for k in ("wins", "kills", "damage", "deaths"):
        if k in s:
            setattr(p, k, int(s[k]))


def capture(b):
    """Everything a turn can change, taken when the shot has settled (before the turn passes)."""
    return {"mask": pack_mask(b.terrain.solid), "tanks": [tank_state(t) for t in b.tanks],
            "players": [player_state(p) for p in b.match.players],
            "cur": b.tanks.index(b.cur), "wind": float(b.wind)}


def apply_state(b, s, *, show_destruction=False):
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
        if t.alive:
            b.shown_destruction.discard(t.player.idx)
        elif t.wreck:
            if show_destruction:
                b.show_destruction(t)
            else:
                b.shown_destruction.add(t.player.idx)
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
    def __init__(self, app, code, hosting, name, url=None, me=None, rejoin=False):
        self.app = app
        self.code = code
        self.hosting = hosting
        self.name = name
        self.me = me or net.make_peer_id()
        self.url = url or net.relay_url()
        self.rejoin = rejoin             # coming back to a running game with a saved id
        self.conn = net.Connection(self.link())
        self.status = "connecting"       # connecting, lobby, rejoining, playing, over, closed
        self.error = None
        self.here = set()                # other ids the relay says are in the game
        self.peers = {}                  # id -> name, host and arsenal support from "hi"
        self.cfg = {"rounds": DEFAULT_ROUNDS, "style": 0, "aim": 1, "timer": DEFAULT_TIMER, "wrap": 0, "bots": 1}
        self.seats = []
        self.names = []
        self.human_order = []           # existing players keep leadership priority when a spectator joins
        self.drop_in = False
        self.bot_level = 2
        self.watchers = {}               # connected spectators -> (name, earliest round, earliest turn)
        self.shot_replay = None          # (round, turn, state before firing, shot message)
        self.match = None
        self.game = None                 # scenes.GameScene
        self.inbox = collections.deque()
        self.shopped = {}                # round -> {seat: msg}
        self.round_started = -1
        self.round_info = None           # seed, style, tod, weather of the round being played
        self.pending_result = None       # (msg, arrival time) for the current turn
        self.replaying = False
        self.last_aim = None
        self.aim_t = 0.0
        self.steer_sent = 0
        self.log = []                    # (round, turn, digest), for tests
        self.events = []                 # rejoins, timeouts, who fired: for tests
        self.rng = np.random.default_rng()
        # rejoin
        self.syncing = {}                # id -> has a game (True/False/None): back, waiting for a snapshot
        self.status_wait = set()         # ids we still expect a "status" from after (re)joining
        self.status_until = 0.0
        self.reconnecting = False
        self.retry_at = None
        self.lost_at = 0.0
        self.tries = 0
        self.saved_t = 0.0
        # turn timer
        self.timeouts = {}               # seat -> turns in a row that ran out
        self.idles = set()               # (round, turn, seat) that ran out: the computer shoots
        self.want_back = set()           # away seats whose player acted again
        self.clock_key = None
        self.clock_t0 = 0.0
        self.shop_t0 = 0.0
        self.shop_lead = None            # (round, time) the leader began waiting for shoppers

    def link(self):
        return "%s/game/%s?id=%s" % (self.url, self.code, self.me)

    # ---- plumbing
    def send(self, msg):
        msg["from"] = self.me
        try:
            self.conn.send(msg)
        except ValueError as exc:       # over the relay's size cap: should never happen
            print("craterline: not sent:", exc)

    def close(self):
        self.conn.close()
        self.reconnecting = False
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

    def note(self, *ev):
        self.events.append([round(time.time(), 2)] + list(ev))

    def save(self):
        store.save_online(self.code, self.me, self.name, self.url)
        self.saved_t = time.monotonic()

    def pump(self):
        now = time.monotonic()
        if self.reconnecting and self.retry_at is not None and now >= self.retry_at:
            self.retry_at = None
            self.tries += 1
            self.conn = net.Connection(self.link())
        for msg in self.conn.poll():
            try:
                self.on_message(msg)
            except (KeyError, IndexError, TypeError, ValueError) as exc:
                print("craterline: bad message %r: %s" % (msg.get("t"), exc))
        if self.status in ("playing", "rejoining"):
            self.check_sync()
        if self.status == "playing" and self.match is not None and not self.frozen():
            self.between_rounds()
            self.send_spectators()
            self.lead()
            if self.my_seat() is not None and now - self.saved_t > SAVE_EVERY:
                self.save()

    def on_message(self, msg):
        t = msg.get("t")
        src = msg.get("from")
        if t == "_hello":
            self.here = set(msg.get("peers", []))
            if self.reconnecting:
                self.reconnecting = False
                self.error = None
                self.note("reconnected", self.tries)
            if self.status == "connecting":
                self.status = "rejoining" if self.rejoin else "lobby"
            if self.status == "lobby":
                self.send_hi()
                if self.hosting:
                    self.send_cfg()
            elif self.status in ("playing", "rejoining"):
                self.ask_back()
                if self.status == "playing" and self.my_seat() is None:
                    self.send_hi()
        elif t == "_join":
            pid = msg["id"]
            self.here.add(pid)
            self.watchers.pop(pid, None)
            if self.status == "lobby":
                self.send_hi()
                if self.hosting:
                    self.send_cfg()
            elif self.status == "playing" and pid not in self.seats and not self.drop_in:
                self.send({"t": "busy", "to": pid})
            elif self.status == "playing" and pid in self.seats:
                if self.my_seat() is not None:
                    self.came_back(pid)
                else:
                    self.send({"t": "status", "sync": True, "has": False, "to": pid})
            elif self.status == "rejoining":
                self.send({"t": "status", "sync": True, "has": False, "to": pid})
        elif t == "_leave":
            pid = msg["id"]
            self.here.discard(pid)
            self.syncing.pop(pid, None)
            self.status_wait.discard(pid)
            self.watchers.pop(pid, None)
            was = self.peers.pop(pid, None)
            if self.status == "lobby" and was and was.get("host") and not self.hosting:
                rest = sorted(i for i in self.here if i in self.peers)
                if not rest or self.me < rest[0]:
                    self.hosting = True       # the host left: the lowest id takes over
                    self.send_hi()
                    self.send_cfg()
            if self.status == "playing" and pid in self.seats:
                self.drop(pid)
        elif t == "_closed":
            self.lost(msg.get("error") or "the connection closed", msg.get("code"))
        elif t == "hi":
            if src:
                self.peers[src] = {"name": str(msg.get("name", "?"))[:12], "host": bool(msg.get("host")),
                                   "arsenal": msg.get("arsenal") == ARSENAL_VERSION,
                                   "field_pack": msg.get("field_pack") == FIELD_PACK_VERSION,
                                   "drop_in": msg.get("drop_in") == DROP_IN_VERSION}
                self.here.add(src)
                if self.status == "playing" and src in self.seats and src not in self.syncing:
                    self.syncing[src] = False   # lost its link in the lobby and missed the start
                    self.drop(src, quiet=True)
                elif self.status == "playing" and self.leader() == self.me and src not in self.seats:
                    if not (self.drop_in and self.peers[src]["drop_in"]):
                        self.send({"t": "busy", "to": src})
        elif t == "cfg":
            if self.status == "lobby" and src in self.peers and self.peers[src].get("host"):
                for k in CFG_KEYS:
                    if k in msg:
                        self.cfg[k] = int(msg[k])
                style = msg.get("field_style", 0)
                if isinstance(style, int) and len(CLASSIC_STYLE_NAMES) < style <= len(STYLE_NAMES):
                    self.cfg["style"] = style
        elif t == "busy":
            if msg.get("to") == self.me and self.status in ("lobby", "rejoining"):
                if self.status == "rejoining":
                    store.clear_online()
                    self.error = "That game has no seat for you any more."
                else:
                    self.error = "That game has already started."
                self.status = "closed"
                self.conn.close()
        elif t == "start":
            if self.status == "lobby":
                if self.me in msg["seats"]:
                    self.begin(msg)
                elif msg.get("drop_in") == DROP_IN_VERSION:
                    self.send_hi()
                else:
                    self.error = "The game started without you (it was full)."
                    self.status = "closed"
                    self.conn.close()
        elif t == "status":
            if src:
                self.status_wait.discard(src)
                if msg.get("sync"):
                    self.syncing[src] = msg.get("has")
                    if self.match is not None and src in self.seats:
                        self.drop(src, quiet=True)
                elif src in self.syncing:
                    del self.syncing[src]
        elif t == "welcome":
            if msg["to"] == self.me:
                if self.status in ("rejoining", "lobby") or self.me in self.syncing:
                    self.welcomed(msg)
            else:
                self.syncing.pop(src, None)
                self.syncing.pop(msg["to"], None)
                if self.match is not None and msg["to"] in self.seats:
                    self.undrop(msg["to"])
                elif self.drop_in and msg.get("watch") is not None and msg["to"] in self.here:
                    self.watchers[msg["to"]] = tuple(msg["watch"])
        elif t == "active":
            if src in self.seats:
                self.want_back.add(int(msg["seat"]))
        elif t == "shopped":
            if not self.seats or src in self.seats:
                self.shopped.setdefault(int(msg["r"]), {})[int(msg["seat"])] = msg
        elif t in ("round", "aim", "shot", "steer", "result", "idle", "seat", "claim"):
            if self.status in ("playing", "rejoining"):
                self.inbox.append(msg)
            elif self.status == "lobby" and not self.hosting and t != "aim":
                # A shot or result from a different socket can precede the live snapshot.
                self.inbox.append(msg)
                if len(self.inbox) > 128:
                    self.inbox.popleft()

    # ---- lobby
    def send_hi(self):
        self.send({"t": "hi", "name": self.name, "host": self.hosting, "arsenal": ARSENAL_VERSION,
                   "field_pack": FIELD_PACK_VERSION, "drop_in": DROP_IN_VERSION})

    def supports_drop_in(self):
        return all(pid == self.me or self.peers[pid]["drop_in"] for pid, _, _ in self.crews())

    def bot_limit(self):
        return max(0, MAX_CREWS - len(self.crews())) if self.supports_drop_in() else 0

    def lobby_bots(self):
        return [(CPU_PREFIX + str(i), "CPU %d" % i, False)
                for i in range(1, self.lobby_cfg()["bots"] + 1)]

    def supports_field_pack(self):
        return all(pid == self.me or self.peers[pid].get("field_pack", False)
                   for pid, _, _ in self.crews())

    def field_styles(self):
        return STYLE_NAMES if self.supports_field_pack() else CLASSIC_STYLE_NAMES

    def lobby_cfg(self):
        cfg = dict(self.cfg)
        cfg["bots"] = max(0, min(cfg["bots"], self.bot_limit()))
        if not self.supports_field_pack():
            if cfg["style"] > len(CLASSIC_STYLE_NAMES):
                cfg["style"] = 0
            cfg["rounds"] = cfg["rounds"] or DEFAULT_ROUNDS
            cfg["wrap"] = 0
        return cfg

    def send_cfg(self):
        msg = {"t": "cfg", **self.lobby_cfg()}
        msg["bots"] = self.cfg["bots"]  # each lobby clamps the preference to its current open spaces
        # An older client may join after the host has selected a new map. Its style field
        # must still point into the original menu, even during the lobby.
        if msg["style"] > len(CLASSIC_STYLE_NAMES):
            msg["field_style"] = msg["style"]
            msg["style"] = 0
        self.send(msg)

    def set_cfg(self, **kw):
        self.cfg.update(kw)
        if self.hosting:
            self.send_cfg()

    def can_start(self):
        return self.hosting and self.status == "lobby" and 2 <= len(self.crews()) + len(self.lobby_bots()) <= MAX_CREWS

    def start(self):
        if not self.can_start():
            return False
        crews = self.crews()
        msg = {"t": "start", "seats": [c[0] for c in crews], "names": [c[1] for c in crews], **self.lobby_cfg()}
        if all(pid == self.me or self.peers[pid]["arsenal"] for pid in msg["seats"]):
            msg["arsenal"] = ARSENAL_VERSION
        if msg.get("arsenal") and self.supports_field_pack():
            msg["field_pack"] = FIELD_PACK_VERSION
        if self.supports_drop_in():
            bots = self.lobby_bots()
            msg["drop_in"] = DROP_IN_VERSION
            msg["cpu_level"] = self.cpu_kind()
            msg["seats"].extend(pid for pid, _, _ in bots)
            msg["names"].extend(name for _, name, _ in bots)
        self.send(msg)
        self.begin(msg)
        return True

    def new_match(self, seats, names, cfg):
        self.seats = list(seats)
        self.names = list(names)
        self.cfg = {k: int(cfg.get(k, 0)) for k in CFG_KEYS}
        self.drop_in = cfg.get("drop_in") == DROP_IN_VERSION
        self.bot_level = max(1, min(3, int(cfg.get("cpu_level", 2))))
        self.human_order = [pid for pid in self.seats if not self.cpu_seat(pid)]
        specs = [(name, PLAYER_COLORS[i % len(PLAYER_COLORS)][0], self.bot_level if self.cpu_seat(pid) else 0)
                 for i, (pid, name) in enumerate(zip(self.seats, self.names))]
        field_pack = cfg.get("field_pack") == FIELD_PACK_VERSION
        styles = STYLE_NAMES if field_pack else CLASSIC_STYLE_NAMES
        index = self.cfg["style"]
        style = styles[index - 1] if 0 < index <= len(styles) else "Random"
        m = Match(specs, self.cfg["rounds"], style, teams=0, aim_help=self.cfg["aim"],
                  extended_arsenal=cfg.get("arsenal") == ARSENAL_VERSION, field_pack=field_pack,
                  wrap_edges=field_pack and bool(self.cfg["wrap"]))
        for p, pid in zip(m.players, self.seats):
            p.peer = pid
            p.remote = pid != self.me
        m.online = self
        self.match = m
        return m

    def begin(self, msg):
        from . import scenes
        self.inbox.clear()
        self.new_match(msg["seats"], msg["names"], msg)
        self.status = "playing"
        self.save()
        for pid in self.seats:          # anyone who left between start and now
            if pid != self.me and pid not in self.here:
                self.drop(pid, quiet=True)
        self.game = scenes.GameScene(self.app, self.match, online=self)
        self.app.goto(self.game)

    # ---- who plays what
    def cpu_seat(self, pid):
        return self.drop_in and pid.startswith(CPU_PREFIX)

    def my_seat(self):
        return self.seats.index(self.me) if self.me in self.seats else None

    def my_player(self):
        seat = self.my_seat()
        return self.match.players[seat] if self.match is not None and seat is not None else None

    def live(self):
        """Seated players who are connected and have the game (not waiting for a snapshot)."""
        connected = self.here | ({self.me} if not self.reconnecting else set())
        return [pid for pid in self.human_order if pid in connected and pid not in self.syncing]

    def leader(self):
        """The first live human seat runs CPUs, starts rounds and hands out snapshots."""
        return next(iter(self.live()), None)

    def frozen(self):
        """Our link is down or we wait for a snapshot: this machine's game must not move."""
        return self.reconnecting or self.me in self.syncing

    def yielded(self, player):
        """This turn's clock ran out on its player: the computer takes the shot."""
        g = self.game
        b = g.battle if g is not None else None
        return (b is not None and b.cur.player is player
                and (self.match.round_no, b.turns, player.idx) in self.idles)

    def computer_plays(self, player):
        return self.cpu_seat(player.peer) or player.dropped or player.away or self.yielded(player)

    def control(self, player):
        """'human' (this machine's player), 'ai' (computer, run here) or 'remote'."""
        if self.frozen():
            return "remote"
        if self.computer_plays(player):
            return "ai" if self.leader() == self.me else "remote"
        if player.peer == self.me:
            return "ai" if self.app.autopilot else "human"
        return "remote"

    def cpu_kind(self):
        return max(1, min(3, self.app.settings.get("cpu_level", 2)))

    def drop(self, pid, quiet=False):
        i = self.seats.index(pid)
        p = self.match.players[i]
        if p.dropped or self.cpu_seat(pid):
            return
        p.dropped = True
        p.kind = self.cpu_kind()
        if not quiet:
            self.app.toast("%s left" % p.name, "The computer plays their crew now.")

    def undrop(self, pid):
        i = self.seats.index(pid)
        p = self.match.players[i]
        if not p.dropped:
            return
        p.dropped = False
        p.away = False
        p.kind = 0
        self.timeouts[i] = 0
        self.want_back.discard(i)
        if pid != self.me:
            self.app.toast("%s is back" % p.name, "They play their own crew again.")

    # ---- rejoin
    def lost(self, error, code):
        """Our link to the relay ended. Transient drops reconnect with the same id."""
        if self.status not in ("lobby", "playing", "rejoining"):
            if self.status == "connecting":
                self.error = error
                self.status = "closed"
            return
        now = time.monotonic()
        if code in GIVE_UP_CODES or (self.reconnecting and now - self.lost_at > RECONNECT_FOR):
            self.give_up(error, code)
            return
        if not self.reconnecting:
            self.reconnecting = True
            self.lost_at = now
            self.tries = 0
            self.note("lost", error)
        self.error = error
        self.retry_at = now + RECONNECT[min(self.tries, len(RECONNECT) - 1)]

    def give_up(self, error, code):
        self.reconnecting = False
        self.retry_at = None
        if code == 4001:
            error = "This crew was opened in another window."
        self.error = error
        if self.status in ("lobby", "rejoining"):
            self.status = "closed"
            return
        if self.status == "playing":            # play on here; the computer takes the others
            for pid in self.seats:
                if pid != self.me:
                    self.drop(pid, quiet=True)
            self.here.clear()
            self.syncing.clear()
            self.app.toast("Connection lost", "The computer plays the other crews.")

    def ask_back(self):
        """(Re)connected to a running game: ask for the game and learn who has it."""
        has = self.my_seat() is not None
        self.syncing = {self.me: has}
        self.status_wait = set(self.here)
        self.status_until = time.monotonic() + STATUS_WAIT
        if has:
            for pid in self.seats:
                if pid != self.me and pid not in self.here:
                    self.drop(pid, quiet=True)
        self.send({"t": "status", "sync": True, "has": has})
        self.note("back", self.me)

    def came_back(self, pid):
        """A seated player connected again: the computer keeps their seat until the snapshot."""
        if pid not in self.syncing:
            self.syncing[pid] = None
        self.drop(pid, quiet=True)
        p = self.match.players[self.seats.index(pid)]
        if self.me not in self.syncing:
            self.app.toast("%s is back" % p.name, "They take their crew at the next turn.")
        self.send({"t": "status", "sync": self.me in self.syncing, "has": self.match is not None, "to": pid})

    def check_sync(self):
        """While we wait for a snapshot: does anyone have the game to hand it to us?"""
        if self.me not in self.syncing or self.reconnecting:
            return
        if self.status_wait & self.here and time.monotonic() < self.status_until:
            return
        live = [i for i in self.here if i not in self.syncing and (not self.seats or i in self.seats)]
        if live:
            return                      # the live leader sends it at the next turn
        has = self.my_seat() is not None
        rivals = [i for i, h in self.syncing.items() if i != self.me and i in self.here and h is not False]
        if has and self.me == next(pid for pid in self.human_order if pid == self.me or pid in rivals):
            self.self_sync()
        elif not has and not rivals:
            store.clear_online()
            self.error = "Nobody in game %s can hand your crew back. The game may be over." % self.code
            self.status = "closed"
            self.conn.close()

    def self_sync(self):
        """Everyone lost the link (the relay restarted) and we have the lowest id: go on from here."""
        del self.syncing[self.me]
        self.status_wait.clear()
        for pid in self.seats:
            if pid != self.me and (pid not in self.here or pid in self.syncing):
                self.drop(pid, quiet=True)
        self.send({"t": "status", "sync": False, "has": True})
        b = self.game.battle if self.game is not None else None
        self.note("selfsync", self.match.round_no, b.turns if b is not None else -1)
        self.app.toast("Back online", "The game goes on from your screen.")

    def snapshot(self, pid, replay=None):
        """Everything a returning player or spectator needs to reconstruct the game."""
        m = self.match
        g = self.game
        b = g.battle if g is not None else None
        r = m.round_no
        battle = None
        if self.round_started == r and b is not None and self.round_info is not None:
            battle = dict(self.round_info, n=b.turns, state=replay[2] if replay else capture(b))
        flags = ["" if p.peer == pid else ("d" if p.dropped else "") + ("a" if p.away else "")
                 for p in m.players]
        cfg = self.cfg | ({"arsenal": ARSENAL_VERSION} if m.extended_arsenal else {})
        if m.field_pack:
            cfg["field_pack"] = FIELD_PACK_VERSION
        if self.drop_in:
            cfg.update(drop_in=DROP_IN_VERSION, cpu_level=self.bot_level)
        return {"t": "welcome", "to": pid, "seats": self.seats, "names": self.names, "cfg": cfg,
                "round": r, "started": self.round_started, "history": [list(h) for h in m.history],
                "players": [player_state(p) for p in m.players], "flags": flags,
                "timeouts": {str(k): v for k, v in self.timeouts.items()},
                "idles": [list(k) for k in self.idles if k[0] == r],
                "shopped": {str(s): v for s, v in self.shopped.get(r, {}).items()},
                "syncing": [i for i in self.syncing if i != pid], "want": sorted(self.want_back),
                "battle": battle, "watchers": self.watchers, "human_order": self.human_order}

    def send_spectators(self):
        if not self.drop_in or self.leader() != self.me:
            return
        pending = [pid for pid, peer in self.peers.items() if peer["drop_in"] and pid in self.here
                   and pid not in self.seats and pid not in self.watchers]
        if not pending:
            return
        r = self.match.round_no
        b = self.game.battle
        active = b is not None and self.round_started == r
        if active and b.phase == "over":
            return  # the scoreboard is already being resolved; send the next round's state
        replay = None
        if active and b.phase != "aim":
            if self.shot_replay is None or self.shot_replay[:2] != (r, b.turns):
                return
            replay = self.shot_replay
        for pid in pending:
            watch = (self.peers[pid]["name"], r, b.turns + 1 if active else 0)
            self.watchers[pid] = watch
            msg = self.snapshot(pid, replay)
            msg["watch"] = watch
            if replay is not None:
                msg["replay"] = replay[3]
            self.send(msg)
            self.syncing.pop(pid, None)
            self.note("spectator", pid, r, b.turns if active else -1)

    def claim_spectators(self, b):
        """Promote spectators in arrival order, using a live CPU tank at a turn boundary."""
        r, n = self.match.round_no, b.turns
        first = b.cur.player.idx
        free = [t.player.idx for t in b.tanks[first:] + b.tanks[:first]
                if t.alive and self.cpu_seat(t.player.peer)]
        for pid, (name, ready_round, ready_turn) in list(self.watchers.items()):
            if not free:
                break
            if pid not in self.here or (r, n) < (ready_round, ready_turn):
                continue
            msg = {"t": "claim", "r": r, "n": n, "seat": free.pop(0), "id": pid, "name": name}
            self.send(msg)
            self.claim_seat(msg)

    def claim_seat(self, msg):
        seat, pid = int(msg["seat"]), msg["id"]
        if not self.cpu_seat(self.seats[seat]) or pid in self.seats:
            return
        p = self.match.players[seat]
        self.seats[seat] = p.peer = pid
        self.human_order.append(pid)
        self.names[seat] = p.name = str(msg["name"])[:12]
        p.kind = 0
        p.remote = pid != self.me
        self.watchers.pop(pid, None)
        self.syncing.pop(pid, None)
        self.note("claim", pid, int(msg["r"]), int(msg["n"]), seat)
        if pid == self.me:
            self.save()
            self.app.toast("You're in", "Your tank is ready for its next turn.")
        elif pid not in self.here:
            self.drop(pid, quiet=True)

    def send_welcomes(self):
        m = self.match
        b = self.game.battle if self.game is not None else None
        for pid in sorted(i for i in self.syncing if i in self.here and i in self.seats):
            peer = self.peers.get(pid, {})
            if (m.field_pack and peer.get("field_pack") is False
                    or self.drop_in and peer.get("drop_in") is False):
                self.send({"t": "busy", "to": pid})
                self.syncing.pop(pid, None)
                continue
            msg = self.snapshot(pid)
            self.send(msg)
            self.syncing.pop(pid, None)
            self.undrop(pid)
            bs = msg["battle"]
            self.note("welcome", pid, m.round_no, bs["n"] if bs else -1, digest(b) if bs else None)

    def welcomed(self, msg):
        """The leader's snapshot: rebuild the match and take our crew back."""
        from . import scenes
        self.syncing = {pid: None for pid in msg["syncing"]}
        self.status_wait.clear()
        self.reconnecting = False
        m = self.new_match(msg["seats"], msg["names"], msg["cfg"])
        self.human_order = msg.get("human_order", self.human_order)
        self.watchers = {pid: tuple(info) for pid, info in msg.get("watchers", {}).items()}
        m.round_no = int(msg["round"])
        m.history = [tuple(h) for h in msg["history"]]
        for p, ps, f in zip(m.players, msg["players"], msg["flags"]):
            set_player(p, ps)
            p.dropped = "d" in f
            p.away = "a" in f
            if p.dropped or p.away:
                p.kind = self.cpu_kind()
        self.timeouts = {int(k): int(v) for k, v in msg["timeouts"].items()}
        self.idles = {tuple(k) for k in msg["idles"]}
        # Another crew's shop receipt can arrive before the leader's older snapshot.
        receipts = self.shopped.get(m.round_no, {}) | {int(s): v for s, v in msg["shopped"].items()}
        self.shopped = {m.round_no: receipts}
        self.want_back = set(msg["want"])
        self.round_started = int(msg["started"])
        self.pending_result = None
        self.shot_replay = None
        self.clock_key = None
        self.status = "playing"
        spectator = self.my_seat() is None
        if not spectator:
            self.save()
        g = scenes.GameScene(self.app, m, online=self)
        self.game = g
        bs = msg["battle"]
        if bs:
            self.round_info = {k: bs[k] for k in ("seed", "style", "tod", "weather")}
            g.start_round(style=bs["style"], tod=bs["tod"], weather=bs["weather"], seed=int(bs["seed"]))
            apply_state(g.battle, bs["state"])
            g.battle.turns = int(bs["n"])
            replay = msg.get("replay")
            if replay:
                self.inbox = collections.deque(event for event in self.inbox
                                               if event["t"] != "shot" or self.turn_of(event, g.battle) != 0)
                self.inbox.appendleft(replay)
            self.app.goto(g)
            self.note("welcome", self.me, m.round_no, int(bs["n"]), digest(g.battle))
        else:
            self.note("welcome", self.me, m.round_no, -1, None)
            if spectator or m.round_no == 0 or self.my_seat() in self.shopped[m.round_no]:
                self.app.goto(g)
            else:
                self.shop_started()
                self.app.goto(scenes.ShopScene(self.app, m, [self.my_player()], g))
        if not spectator:
            self.app.toast("You're back", "Your crew is yours again.")
        else:
            self.note("watching", m.round_no, int(bs["n"]) if bs else -1, bool(msg.get("replay")))

    # ---- rounds
    def between_rounds(self):
        """The leader hands out snapshots and returns away seats while nobody is fighting."""
        m = self.match
        if self.leader() != self.me or m.round_no <= self.round_started or m.finished():
            return
        self.send_welcomes()
        self.return_seats(-1)

    def lead(self):
        """The leader starts the next round when every connected crew has shopped (or ran out of time)."""
        m = self.match
        r = m.round_no
        if self.round_started == r or m.finished() or self.leader() != self.me:
            return
        if self.shop_lead is None or self.shop_lead[0] != r:
            self.shop_lead = (r, time.monotonic())
        if self.game is None or not self.game.waiting:
            return
        done = self.shopped.get(r, {})
        limit = self.shop_limit()
        late = bool(limit) and time.monotonic() - self.shop_lead[1] > limit + BACKUP_AFTER
        for i, (p, pid) in enumerate(zip(m.players, self.seats)):
            if (r > 0 and not late and not p.dropped and not p.away and (pid == self.me or pid in self.here)
                    and i not in done):
                return
        for i, p in enumerate(m.players):
            if r > 0 and i in done:
                set_player(p, done[i])
            elif r > 0 and (p.dropped or p.away or self.cpu_seat(p.peer)):
                ai.shop(p, self.rng)
        g = self.game
        styles = STYLE_NAMES if m.field_pack else CLASSIC_STYLE_NAMES
        style = m.style if m.style != "Random" else styles[int(self.rng.integers(len(styles)))]
        tod, weather = g.pick_conditions(style)
        seed = int(self.rng.integers(1 << 30))
        g.start_round(style=style, tod=tod, weather=weather, seed=seed)
        self.round_started = r
        self.round_info = {"seed": seed, "style": style, "tod": tod, "weather": weather}
        b = g.battle
        self.send({"t": "round", "r": r, "seed": seed, "style": style, "tod": tod, "weather": weather,
                   "state": capture(b)})
        self.log.append((r, -1, digest(b)))

    def waiting_for(self):
        """Names of connected crews that have not finished shopping for this round."""
        m = self.match
        done = self.shopped.get(m.round_no, {})
        return [p.name for i, (p, pid) in enumerate(zip(m.players, self.seats))
                if not p.dropped and not p.away and (pid == self.me or pid in self.here) and i not in done]

    def shop_limit(self):
        t = self.cfg.get("timer", 0)
        return SHOP_TIMES.get(t, 2 * t) if t else 0

    def shop_started(self):
        self.shop_t0 = time.monotonic()

    def shop_left(self):
        """Seconds left to shop, or None without a time limit."""
        limit = self.shop_limit()
        if not limit:
            return None
        return limit - (time.monotonic() - self.shop_t0)

    def shop_done(self):
        p = self.match.players[self.my_seat()]
        r = self.match.round_no
        msg = {"t": "shopped", "r": r, "seat": self.my_seat(), "money": p.money, "inv": dict(p.inv)}
        self.shopped.setdefault(r, {})[self.my_seat()] = msg
        self.send(msg)

    def finish(self):
        self.status = "over"
        self.conn.close()
        store.clear_online()

    # ---- turn timer
    def turn_left(self):
        """Seconds left on the current turn's clock, or None when it has none (no limit, computer)."""
        g = self.game
        b = g.battle if g is not None else None
        limit = self.cfg.get("timer", 0)
        if not limit or b is None or g.waiting or b.phase != "aim" or self.clock_key is None:
            return None
        if self.computer_plays(b.cur.player):
            return None
        return limit - (time.monotonic() - self.clock_t0)

    def tick_clock(self, b):
        m = self.match
        p = b.cur.player
        key = (m.round_no, b.turns, p.idx, self.computer_plays(p))
        if key != self.clock_key:
            self.clock_key = key
            self.clock_t0 = time.monotonic()
        left = self.turn_left()
        if left is None:
            return
        if p.peer == self.me and left <= 0:
            self.time_out(b, p.idx)
        elif p.peer != self.me and left <= -BACKUP_AFTER and self.leader() == self.me:
            self.time_out(b, p.idx)     # their machine went silent: take the shot for them

    def time_out(self, b, seat):
        msg = {"t": "idle", "r": self.match.round_no, "n": b.turns, "seat": seat}
        self.send(msg)
        self.ran_out(msg)

    def ran_out(self, msg):
        r, n, seat = int(msg["r"]), int(msg["n"]), int(msg["seat"])
        if (r, n, seat) in self.idles:
            return
        self.idles.add((r, n, seat))
        self.timeouts[seat] = self.timeouts.get(seat, 0) + 1
        p = self.match.players[seat]
        self.note("timeout", r, n, seat)
        mine = p.peer == self.me
        if self.timeouts[seat] >= AWAY_AFTER and not p.away:
            p.away = True
            p.kind = self.cpu_kind()
            self.note("away", r, n, seat)
            if mine:
                self.app.toast("You're away", "The computer plays your crew. Press a key.")
            else:
                self.app.toast("%s is away" % p.name, "The computer plays their crew for now.")
        elif mine:
            self.app.toast("Time's up", "The computer takes this shot for you.")
        else:
            self.app.toast("%s ran out of time" % p.name, "The computer takes this shot.")

    def activity(self):
        """A key or click on this machine: an away player takes their crew back at the next turn."""
        p = self.my_player()
        if p is None or not p.away or self.frozen():
            return
        seat = self.my_seat()
        if seat not in self.want_back:
            self.want_back.add(seat)
            self.send({"t": "active", "seat": seat})
            self.app.toast("Welcome back", "You get your crew back at the next turn.")

    def return_seats(self, n):
        """Leader: away seats whose player acted again are theirs from turn n (-1: between rounds)."""
        m = self.match
        for seat in sorted(self.want_back):
            p = m.players[seat]
            self.want_back.discard(seat)
            if p.away and not p.dropped:
                msg = {"t": "seat", "r": m.round_no, "n": n, "seat": seat}
                self.send(msg)
                self.seat_back(msg)

    def seat_back(self, msg):
        seat = int(msg["seat"])
        p = self.match.players[seat]
        self.want_back.discard(seat)
        if not p.away:
            return
        p.away = False
        if not p.dropped:
            p.kind = 0
        self.timeouts[seat] = 0
        self.note("seatback", int(msg["r"]), int(msg["n"]), seat)
        if p.peer == self.me:
            self.app.toast("Your crew again", "Your turns are yours to play.")

    # ---- turns (called by the game scene every frame, before the battle steps)
    def pump_game(self, g):
        if self.frozen():
            return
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
        if b.phase != "aim":
            return
        if (self.leader() == self.me and self.pending_result is None and not self.inbox
                and self.round_started == m.round_no):
            self.claim_spectators(b)
            self.send_welcomes()            # a turn boundary: hand the game to returning players
            self.return_seats(b.turns)
        self.tick_clock(b)
        # the barrel of a turn played here, for the others to watch
        if self.control(b.cur.player) != "remote":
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
        if msg.get("from") not in self.seats:
            return "drop"
        if t == "round":
            r = int(msg["r"])
            if r < m.round_no or r <= self.round_started:
                return "drop"
            if r > m.round_no or not g.waiting:
                return "wait"
            g.start_round(style=msg["style"], tod=msg["tod"], weather=msg["weather"], seed=int(msg["seed"]))
            apply_state(g.battle, msg["state"])
            self.round_started = r
            self.round_info = {k: msg[k] for k in ("seed", "style", "tod", "weather")}
            self.pending_result = None
            self.log.append((r, -1, digest(g.battle)))
            return "done"
        if t == "seat" and int(msg["n"]) < 0:   # given back between rounds
            if m.round_no >= int(msg["r"]):
                self.seat_back(msg)
                return "done"
            return "wait"
        if b is None or g.waiting or int(msg["r"]) > m.round_no:
            return "wait" if int(msg["r"]) >= m.round_no else "drop"
        when = self.turn_of(msg, b)
        if t == "claim":
            if when > 0:
                return "wait"
            self.claim_seat(msg)
            return "done"
        if t in ("idle", "seat"):           # these count even when we are past that turn
            if when > 0:
                return "wait"
            (self.ran_out if t == "idle" else self.seat_back)(msg)
            return "done"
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
            if msg.get("from") == self.seats[seat]:
                self.timeouts[seat] = 0     # the player fired: no longer idle
            if self.drop_in:
                self.shot_replay = (m.round_no, b.turns, capture(b), msg)
            self.note("shot", m.round_no, b.turns, seat, msg.get("from"))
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
        seat = b.tanks.index(t)
        shot = {"t": "shot", "r": self.match.round_no, "n": b.turns, "seat": seat,
                "tank": tank_state(t), "player": player_state(t.player)}
        if self.drop_in:
            self.shot_replay = (self.match.round_no, b.turns, capture(b), shot)
        self.send(shot)
        if t.player.peer == self.me and not self.computer_plays(t.player):
            self.timeouts[seat] = 0
        self.note("shot", self.match.round_no, b.turns, seat, self.me)
        self.steer_sent = 0

    def steer(self, b, s):
        if s != self.steer_sent:
            self.steer_sent = s
            self.send({"t": "steer", "r": self.match.round_no, "n": b.turns, "s": s})

    def settled(self, b):
        """Battle hook: the shot has settled. The shooter's machine decides; the others wait."""
        if self.pending_result is not None:     # the shooter's word, even if they left since
            self.apply_result(b, self.pending_result[0])
            return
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
            self.log.append((self.match.round_no, n, digest(b)))

    def apply_result(self, b, msg):
        self.pending_result = None
        apply_state(b, msg["state"], show_destruction=True)
        b.turns = int(msg["n"])
        if msg.get("over"):
            b.end_round()
        else:
            nx = msg["next"]
            b.next_turn(cur=int(nx["cur"]), wind=float(nx["wind"]))
        self.log.append((self.match.round_no, int(msg["n"]), digest(b)))


def default_name():
    return "Crew %d" % random.randint(10, 99)


def timer_label(t):
    return "Off" if not t else "%d s" % t


__all__ = ["Session", "capture", "apply_state", "digest", "pack_mask", "unpack_mask", "default_name",
           "timer_label", "MAX_CREWS", "TURN_TIMES", "TANK_MAX_HP", "TIMES", "W"]


