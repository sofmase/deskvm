"""Settings and the high-score table, kept as JSON in ~/.config/craterline.

The online seat (player id + game code, for Rejoin) lives in ~/.local/share/craterline/online.json.
CRATERLINE_HOME, when set, holds all of these (tests and the self-test use it).
"""
import json
import os
import time

DEFAULTS = {
    "volume": 80,          # 0..100
    "cpu_level": 2,        # default kind for new CPU seats: 1 easy, 2 normal, 3 hard
    "aim_help": 1,         # 0 off, 1 short arc, 2 full arc
    "weather": True,
    "shake": True,
    "reduced_blasts": False,
    "shot_trail": True,
    "setup": None,         # last New Game setup
    "online_name": "",     # name shown to other players online
}


def config_dir():
    d = os.environ.get("CRATERLINE_HOME")
    if not d:
        base = os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config")
        d = os.path.join(base, "craterline")
    try:
        os.makedirs(d, exist_ok=True)
    except OSError:
        pass
    return d


def data_dir():
    d = os.environ.get("CRATERLINE_HOME")
    if not d:
        base = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
        d = os.path.join(base, "craterline")
    try:
        os.makedirs(d, exist_ok=True)
    except OSError:
        pass
    return d


def _read(name, default, where=None):
    try:
        with open(os.path.join(where or config_dir(), name)) as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def _write(name, data, where=None):
    path = os.path.join(where or config_dir(), name)
    tmp = path + ".tmp"
    try:
        with open(tmp, "w") as f:
            json.dump(data, f, indent=1)
        os.replace(tmp, path)
        return True
    except OSError as exc:
        print("craterline: could not save", name, exc)
        return False


def load_settings():
    s = dict(DEFAULTS)
    data = _read("settings.json", {})
    if isinstance(data, dict):
        for k in DEFAULTS:
            if k in data:
                s[k] = data[k]
    return s


def save_settings(s):
    _write("settings.json", s)


def load_scores():
    data = _read("highscores.json", [])
    return [e for e in data if isinstance(e, dict) and "score" in e] if isinstance(data, list) else []


def score_of(p):
    return p.wins * 500 + p.kills * 150 + p.damage


def record_match(match):
    """Add every human crew of a finished match to the table. Returns the new entries."""
    scores = load_scores()
    new = []
    for p in match.players:
        if p.is_ai or p.remote:
            continue
        e = {"name": p.name, "score": score_of(p), "wins": p.wins, "kills": p.kills,
             "damage": p.damage, "rounds": match.rounds, "date": time.strftime("%Y-%m-%d"),
             "cheats": bool(match.cheat_rounds)}
        scores.append(e)
        new.append(e)
    scores.sort(key=lambda e: -e["score"])
    _write("highscores.json", scores[:10])
    return new


# ---------------------------------------------------------------- online seat (Rejoin)
REJOIN_FOR = 3600          # seconds after the last save that "Rejoin" is still offered


def load_online():
    """The seat of the last online match: {code, id, name, relay, t}, or None."""
    d = _read("online.json", None, data_dir())
    if not isinstance(d, dict) or not all(k in d for k in ("code", "id", "relay", "t")):
        return None
    return d


def save_online(code, pid, name, relay):
    _write("online.json", {"code": code, "id": pid, "name": name, "relay": relay, "t": time.time()}, data_dir())


def clear_online():
    try:
        os.remove(os.path.join(data_dir(), "online.json"))
    except OSError:
        pass


def recent_online(relay):
    """The saved seat if it is for this relay and recent enough to rejoin."""
    d = load_online()
    if d and d["relay"] == relay and 0 <= time.time() - float(d["t"]) < REJOIN_FOR:
        return d
    return None


def load_ranges(courses):
    data = _read("ranges.json", {})
    if not isinstance(data, dict):
        return {}
    return {c.style: r for c in courses if isinstance(r := data.get(c.style), dict)
            and type(r.get("shots")) is int and r["shots"] > 0
            and type(r.get("stars")) is int and 1 <= r["stars"] <= 3}


def record_range(records, style, shots, stars):
    """Fastest clear and most stars may come from different runs."""
    old = records.get(style, {})
    best = {"shots": min(shots, old.get("shots", shots)), "stars": max(stars, old.get("stars", 0))}
    if old == best:
        return True
    if not _write("ranges.json", {**records, style: best}):
        return False
    records[style] = best
    return True
