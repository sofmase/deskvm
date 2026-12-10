#!/usr/bin/env python3
"""Headless online test: game instances play whole matches through a local relay.

    python3 tools/online_test.py [--relay ws://127.0.0.1:8787] [--rounds 3] [--only a,b,c]
                                 [--shots DIR]

Starts tools/relay_local.py on a free port (unless --relay points at a running one, e.g.
`npx wrangler dev`), then runs separate game processes (`main.py --online-bot`), each with
the computer playing its own seat through the real lobby, turn, shop and sync code.

Scenario 1: two crews play --rounds rounds.
Scenario 2: three crews; one vanishes after a few turns (hard exit, no goodbye), the computer
takes over its tank on the others' machines and they finish the match.
Scenario a: three crews; the leader's link is cut mid-game (a network blip). It reconnects
with the same id, the next leader hands it the game at a turn boundary, it plays on.
Scenario b: three crews; one quits through the pause menu; a new process rejoins with the
seat it saved (Play Online → Rejoin) and plays to the end.
Scenario c: three crews, 2-second turns (--idle-timer); one crew is idle: its clock runs out twice, the seat
goes away (the leader's computer plays it), then the player presses a key and gets it back.
Scenario d: three crews; the relay itself restarts mid-game; everyone reconnects, the lowest id
goes on from its own game and hands it to the others.
Scenario e: the host starts alone with CPUs. A new player watches the battle before
taking a CPU's seat and firing their own shots. Remaining CPUs play through the match.
Scenario f: all tanks are occupied. A late player watches through the end of the match.

Passes when every pair of machines logged the same state digest for every turn and round start
they both saw, the finishers ended with the same standings, and each scenario's own story is
in the machines' event logs. Needs pygame and numpy (like the game).
"""
import argparse
import json
import os
import socket
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
GAME = os.path.join(HERE, "..")
sys.path.insert(0, GAME)
from craterline import net  # noqa: E402


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def start_relay(port):
    p = subprocess.Popen([sys.executable, os.path.join(HERE, "relay_local.py"), "--port", str(port)])
    for _ in range(50):
        try:
            socket.create_connection(("127.0.0.1", port), 0.2).close()
            break
        except OSError:
            time.sleep(0.1)
    return p


def run_bots(relay, rounds, bots, timer=0, timeout=300, shots=None, during=None, start_crews=None):
    """bots: list of dicts {id, args, rejoin}. rejoin: when that bot quits through the menu
    (rc 4), a new process starts with the same home and rejoins with the saved seat.
    during(elapsed): called while the bots run (scenario d restarts the relay from here)."""
    code = net.make_code()
    tmp = tempfile.mkdtemp(prefix="craterline-online-test-")
    env = dict(os.environ, CRATERLINE_RELAY=relay, SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    procs = {}

    def launch(key, i, role, extra):
        out = os.path.join(tmp, "bot%s.json" % key)
        cmd = [sys.executable, os.path.join(GAME, "main.py"), "--online-bot", role, "--code", code,
               "--out", out, "--rounds", str(rounds), "--crews", str(start_crews or len(bots)), "--timeout", str(timeout),
               "--timer", str(timer)] + extra
        if shots:
            cmd += ["--shots", shots]
        home = os.path.join(tmp, "home%d" % i)
        procs[key] = (i, out, subprocess.Popen(cmd, env=dict(env, CRATERLINE_HOME=home)))

    for i, bot in enumerate(bots):
        if bot.get("delay"):
            time.sleep(bot["delay"])
        extra = (["--id", bot["id"]] if bot.get("id") else []) + bot.get("args", [])
        launch(str(i), i, "host" if i == 0 else "join", extra)
        time.sleep(0.3)
    results = {}
    t0 = time.time()
    while len(results) < len(procs):
        if during:
            during(time.time() - t0)
        for key, (i, out, p) in list(procs.items()):
            if key in results or p.poll() is None:
                continue
            res = {}
            if os.path.exists(out):
                with open(out) as f:
                    res = json.load(f)
            res["rc"] = p.returncode
            results[key] = res
            if p.returncode == 4 and bots[i].get("rejoin"):
                time.sleep(0.5)
                launch(key + "r", i, "rejoin", [])
        if time.time() - t0 > timeout + 60:
            for key, (i, out, p) in procs.items():
                if p.poll() is None:
                    p.kill()
            break
        time.sleep(0.05)
    return code, results


def events(res, kind):
    return [e for e in res.get("events", []) if e[1] == kind]


def check(name, results, gone=(), story=None):
    """gone: keys of bots that are meant not to finish (rc 3 hard exit, rc 4 quit via the menu).
    story(results) returns a list of error strings for the scenario's own checks."""
    errors = []
    for k, r in sorted(results.items()):
        if k in gone:
            if r.get("rc") not in (3, 4):
                errors.append("bot %s should have left (rc 3/4), rc=%s: %s" % (k, r.get("rc"), r.get("error")))
        elif not r.get("ok"):
            errors.append("bot %s did not finish: %s" % (k, r.get("error")))
    full = {k: {(e[0], e[1]): e[2] for e in r.get("log", [])} for k, r in results.items()}
    logs = {k: {t: (v[0] if isinstance(v, list) else v) for t, v in lg.items()} for k, lg in full.items()}
    compared = set()
    keys = sorted(logs)
    for a in range(len(keys)):
        for b in range(a + 1, len(keys)):
            la, lb = logs[keys[a]], logs[keys[b]]
            for t in sorted(set(la) & set(lb)):
                compared.add(t)
                if la[t] != lb[t]:
                    errors.append("state differs after round %d turn %d: bot %s %s, bot %s %s"
                                  % (t[0] + 1, t[1], keys[a], la[t], keys[b], lb[t]))
                    sa, sb = full[keys[a]][t], full[keys[b]][t]
                    if isinstance(sa, list) and isinstance(sb, list):
                        for f in sa[1]:
                            if sa[1][f] != sb[1].get(f):
                                errors.append("    %s: %s  vs  %s" % (f, sa[1][f], sb[1].get(f)))
    done = {k: r for k, r in results.items() if r.get("ok")}
    # who has left is each machine's own news (the last to finish sees the others go)
    stands = {k: json.dumps([s[:5] for s in r.get("standings")]) for k, r in done.items()}
    if len(set(stands.values())) > 1:
        errors.append("standings differ: %s" % stands)
    if story:
        errors += story(results)
    turns = len([t for t in compared if t[1] >= 0])
    rounds = len([t for t in compared if t[1] < 0])
    print("%s: %d machines finished, %d rounds, %d turns compared, all equal: %s"
          % (name, len(done), rounds, turns, "yes" if not errors else "NO"))
    for k, r in sorted(results.items()):
        evs = [e[1] for e in r.get("events", []) if e[1] not in ("shot",)]
        print("  bot %s (%s): rc %s, %d frames, %.1f s, %d turns logged; events: %s"
              % (k, r.get("me"), r.get("rc"), r.get("frames", 0), r.get("wall", 0), len(r.get("log", [])),
                 " ".join(evs[:24]) or "-"))
    if done:
        print("  standings (name, wins, kills, damage, cash, left): %s" % next(iter(done.values()))["standings"])
    for e in errors:
        print("  FAIL:", e)
    return not errors and turns > 0


def came_back(results, key, pid, min_turns=3):
    """The bot `key` (player pid) got a snapshot and played on: its digests after the welcome
    match the leader's at the welcome, and it logged turns that others logged too."""
    errs = []
    r = results.get(key, {})
    mine = [e for e in events(r, "welcome") if e[2] == pid]
    if not mine:
        return ["bot %s was never welcomed back" % key]
    w = mine[-1]
    sent = [e for k, o in results.items() if k != key for e in events(o, "welcome")
            if e[2] == pid and e[3] == w[3] and e[4] == w[4]]
    if not sent:
        errs.append("no leader logged the welcome bot %s got (round %d turn %d)" % (key, w[3] + 1, w[4]))
    elif w[5] is not None and sent[-1][5] != w[5]:
        errs.append("welcome snapshot differs: leader %s, bot %s %s" % (sent[-1][5], key, w[5]))
    after = [(e[0], e[1]) for e in r.get("log", []) if (e[0], e[1]) > (w[3], w[4])]
    others = set((e[0], e[1]) for k, o in results.items() if k != key for e in o.get("log", []))
    if len([t for t in after if t in others and t[1] >= 0]) < min_turns:
        errs.append("bot %s played only %d compared turns after coming back" % (key, len(after)))
    print("  bot %s back at round %d turn %d, then %d turns logged" % (key, w[3] + 1, w[4], len(after)))
    return errs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--relay", help="use a running relay instead of starting relay_local.py")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--timeout", type=float, default=300)
    ap.add_argument("--only", default="1,2,a,b,c,d,e,f", help="scenarios to run (d needs our own relay)")
    ap.add_argument("--shots", help="save PNGs of the online screens here")
    ap.add_argument("--idle-timer", type=int, default=2, help="turn time in scenario c (seconds)")
    a = ap.parse_args()
    only = set(a.only.split(","))
    relay_proc = None
    relay = a.relay
    port = None
    if not relay:
        port = free_port()
        relay_proc = start_relay(port)
        relay = "ws://127.0.0.1:%d" % port
    print("relay:", relay)
    ok = True
    try:
        t0 = time.time()
        if "1" in only:
            _, res = run_bots(relay, a.rounds, [{}, {}], timeout=a.timeout, shots=a.shots)
            ok &= check("1. two crews, %d rounds" % a.rounds, res)
        if "2" in only:
            _, res = run_bots(relay, 2, [{}, {}, {"args": ["--quit-after", "4"]}], timeout=a.timeout, shots=a.shots)
            ok &= check("2. three crews, one leaves after 4 turns", res, gone=("2",))
        if "a" in only:
            bots = [{"id": "b1", "args": ["--cpu", "1"]}, {"id": "a0", "args": ["--cut-after", "5"]}, {"id": "c2"}]
            _, res = run_bots(relay, 4, bots, timeout=a.timeout, shots=a.shots)

            def story_a(res):
                errs = []
                if not events(res.get("1", {}), "lost") or not events(res.get("1", {}), "reconnected"):
                    errs.append("bot 1 never lost and regained its link")
                return errs + came_back(res, "1", "a0")
            ok &= check("a. the leader's link is cut mid-game and comes back", res, story=story_a)
        if "b" in only:
            bots = [{"id": "a0"}, {"id": "b1", "args": ["--leave-after", "6"], "rejoin": True}, {"id": "c2"}]
            _, res = run_bots(relay, 5, bots, timeout=a.timeout, shots=a.shots)

            def story_b(res):
                if "1r" not in res:
                    return ["the rejoining process never ran"]
                return came_back(res, "1r", "b1")
            ok &= check("b. a crew quits, a new process rejoins with the saved seat", res, gone=("1",),
                        story=story_b)
        if "c" in only:
            bots = [{"id": "a0"}, {"id": "b1"}, {"id": "c2", "args": ["--idle"]}]
            _, res = run_bots(relay, 4, bots, timer=a.idle_timer, timeout=a.timeout, shots=a.shots)

            def story_c(res):
                errs = []
                for k, r in sorted(res.items()):
                    if "c2" not in r.get("seats", []):
                        continue
                    s = r["seats"].index("c2")
                    outs = [(e[2], e[3]) for e in events(r, "timeout") if e[4] == s]
                    away = [(e[2], e[3]) for e in events(r, "away") if e[4] == s]
                    back = [(e[2], e[3]) for e in events(r, "seatback") if e[4] == s]
                    shots = [((e[2], e[3]), e[5]) for e in events(r, "shot") if e[4] == s]
                    if len(outs) < 2 or not away:
                        errs.append("bot %s: seat %d timed out %d times, away: %s" % (k, s, len(outs), away))
                        continue
                    ai = [t for t, frm in shots if frm != "c2" and t >= away[0]]
                    if not ai:
                        errs.append("bot %s: no computer shot for the away seat" % k)
                    if not back:
                        errs.append("bot %s: the seat never came back" % k)
                        continue
                    own = [t for t, frm in shots if frm == "c2" and t >= back[0]]
                    if not own:
                        errs.append("bot %s: the player never fired again after getting the seat back" % k)
                    print("  bot %s: timeouts at %s, away at %s, %d computer shots, back at %s, %d own shots after"
                          % (k, outs[:2], away[0], len(ai), back[0], len(own)))
                return errs
            ok &= check("c. an idle crew times out twice, goes away, comes back", res, story=story_c)
        if "d" in only and relay_proc is not None:
            state = {"done": False}

            def restart(elapsed):
                nonlocal relay_proc
                if not state["done"] and elapsed > 2.5:
                    state["done"] = True
                    print("restarting the relay", flush=True)
                    relay_proc.kill()
                    relay_proc.wait()
                    time.sleep(1.0)
                    relay_proc = start_relay(port)
            bots = [{"id": "b1"}, {"id": "a0"}, {"id": "c2"}]
            _, res = run_bots(relay, 6, bots, timeout=a.timeout, during=restart, shots=a.shots)

            def story_d(res):
                errs = []
                if not any(events(r, "selfsync") for r in res.values()):
                    errs.append("nobody went on from its own game after the restart")
                for k, r in sorted(res.items()):
                    if not events(r, "reconnected"):
                        errs.append("bot %s never reconnected" % k)
                return errs
            ok &= check("d. the relay restarts mid-game", res, story=story_d)
        if "e" in only:
            bots = [{"id": "host", "args": ["--cpu", "3"]}, {"id": "guest", "delay": 1}]
            _, res = run_bots(relay, max(2, a.rounds), bots, timeout=a.timeout, shots=a.shots, start_crews=1)

            def story_e(res):
                host, guest = res.get("0", {}), res.get("1", {})
                watched = events(guest, "watching")
                claimed = events(guest, "claim")
                if not watched or not claimed:
                    return ["guest did not spectate and take over a CPU tank"]
                r, n, seat = claimed[0][3:]
                start_r, start_n = watched[0][2:4]
                errors = []
                if (r, n) <= (start_r, start_n):
                    errors.append("guest took over during the turn they joined")
                if not any(e[4:] == [seat, "guest"] for e in events(guest, "shot")):
                    errors.append("guest never fired their own tank")
                cpu_seats = {i for i, pid in enumerate(host.get("seats", [])) if pid.startswith("#cpu")}
                if len(cpu_seats) != 2 or not any(e[4] in cpu_seats and e[5] == "host"
                                                  for e in events(host, "shot")):
                    errors.append("remaining CPUs did not play on the host")
                print("  joined at round %d turn %d (shot replay: %s), took crew %d at round %d turn %d"
                      % (start_r + 1, start_n, watched[0][4], seat + 1, r + 1, n))
                return errors
            ok &= check("e. solo host vs CPUs, guest spectates then takes a CPU seat", res, story=story_e)
        if "f" in only:
            bots = [{"id": "host"}, {"id": "player"}, {"id": "viewer", "delay": 0.6}]
            _, res = run_bots(relay, max(3, a.rounds), bots, timeout=a.timeout, shots=a.shots, start_crews=2)

            def story_f(res):
                viewer = res.get("2", {})
                if not events(viewer, "watching") or events(viewer, "claim") or "viewer" in viewer.get("seats", []):
                    return ["the viewer did not remain a spectator in the full match"]
                return []
            ok &= check("f. late spectator, no CPU tank available", res, story=story_f)
        print("wall time: %.1f s" % (time.time() - t0))
    finally:
        if relay_proc:
            relay_proc.terminate()
    print("ONLINE TEST PASSED" if ok else "ONLINE TEST FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
