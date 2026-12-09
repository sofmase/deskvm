"""Settings and the high-score table, kept as JSON in ~/.config/craterline."""
import json
import os
import time

DEFAULTS = {
    "volume": 80,          # 0..100
    "cpu_level": 2,        # default kind for new CPU seats: 1 easy, 2 normal, 3 hard
    "aim_help": 1,         # 0 off, 1 short arc, 2 full arc
    "weather": True,
    "shake": True,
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


def _read(name, default):
    try:
        with open(os.path.join(config_dir(), name)) as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def _write(name, data):
    path = os.path.join(config_dir(), name)
    tmp = path + ".tmp"
    try:
        with open(tmp, "w") as f:
            json.dump(data, f, indent=1)
        os.replace(tmp, path)
    except OSError as exc:
        print("craterline: could not save", name, exc)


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
