#!/usr/bin/env python3
"""Headless online test: game instances play whole matches through a local relay.

    python3 tools/online_test.py [--relay ws://127.0.0.1:8787] [--rounds 3]

Starts tools/relay_local.py on a free port (unless --relay points at a running one, e.g.
`npx wrangler dev`), then runs separate game processes (`main.py --online-bot`), each with
the computer playing its own seat through the real lobby, turn, shop and sync code.

Scenario 1: two crews play --rounds rounds.
Scenario 2: three crews; one vanishes after a few turns (hard exit, no goodbye), the computer
takes over its tank on the others' machines and they finish the match.

Passes when every machine that finished logged the same state digest after every turn and
round start, and ended with the same standings. Needs pygame and numpy (like the game).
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


def run_match(relay, rounds, crews, quitter=None, timeout=300):
    code = net.make_code()
    tmp = tempfile.mkdtemp(prefix="craterline-online-test-")
    env = dict(os.environ, CRATERLINE_RELAY=relay, SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    procs = []
    for i in range(crews):
        role = "host" if i == 0 else "join"
        out = os.path.join(tmp, "bot%d.json" % i)
        cmd = [sys.executable, os.path.join(GAME, "main.py"), "--online-bot", role, "--code", code,
               "--out", out, "--rounds", str(rounds), "--crews", str(crews), "--timeout", str(timeout)]
        if quitter is not None and i == quitter[0]:
            cmd += ["--quit-after", str(quitter[1])]
        procs.append((i, out, subprocess.Popen(cmd, env=dict(env, CRATERLINE_HOME=os.path.join(tmp, "home%d" % i)))))
        time.sleep(0.3)
    results = {}
    for i, out, p in procs:
        rc = p.wait(timeout + 30)
        res = {}
        if os.path.exists(out):
            with open(out) as f:
                res = json.load(f)
        res["rc"] = rc
        results[i] = res
    return code, results


def check(name, results, quitter=None):
    errors = []
    done = {i: r for i, r in results.items() if r.get("ok")}
    for i, r in results.items():
        if quitter is not None and i == quitter:
            if r.get("rc") != 3:
                errors.append("bot %d should have vanished (rc 3), rc=%s" % (i, r.get("rc")))
            continue
        if not r.get("ok"):
            errors.append("bot %d did not finish: %s" % (i, r.get("error")))
    full = {i: {(e[0], e[1]): e[2] for e in r.get("log", [])} for i, r in done.items()}
    logs = {i: {k: (v[0] if isinstance(v, list) else v) for k, v in lg.items()} for i, lg in full.items()}
    keys = None
    for i, lg in logs.items():
        if keys is None:
            keys = set(lg)
        elif set(lg) != keys:
            errors.append("bot %d logged other turns: %s" % (i, sorted(set(lg) ^ keys)[:6]))
    if keys:
        for k in sorted(keys):
            vals = {i: lg.get(k) for i, lg in logs.items()}
            if len(set(vals.values())) != 1:
                errors.append("state differs after round %d turn %d: %s" % (k[0] + 1, k[1], vals))
                sts = [lg[k][1] for lg in full.values() if isinstance(lg.get(k), list)]
                if len(sts) == 2:
                    for f in sts[0]:
                        if sts[0][f] != sts[1][f]:
                            errors.append("    %s: %s  vs  %s" % (f, sts[0][f], sts[1][f]))
    # who has left is each machine's own news (the last to finish sees the others go)
    stands = {i: json.dumps([s[:5] for s in r.get("standings")]) for i, r in done.items()}
    if len(set(stands.values())) > 1:
        errors.append("standings differ: %s" % stands)
    turns = len([k for k in (keys or ()) if k[1] >= 0])
    rounds = len([k for k in (keys or ()) if k[1] < 0])
    print("%s: %d machines finished, %d rounds, %d turns compared, all equal: %s"
          % (name, len(done), rounds, turns, "yes" if not errors else "NO"))
    for i, r in sorted(done.items()):
        print("  bot %d (%s): %d frames, %.1f s" % (i, r.get("me"), r.get("frames", 0), r.get("wall", 0)))
    if done:
        print("  standings (name, wins, kills, damage, cash, left): %s" % next(iter(done.values()))["standings"])
    for e in errors:
        print("  FAIL:", e)
    return not errors and turns > 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--relay", help="use a running relay instead of starting relay_local.py")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--timeout", type=float, default=300)
    a = ap.parse_args()
    relay_proc = None
    relay = a.relay
    if not relay:
        port = free_port()
        relay_proc = subprocess.Popen([sys.executable, os.path.join(HERE, "relay_local.py"), "--port", str(port)])
        relay = "ws://127.0.0.1:%d" % port
        for _ in range(50):
            try:
                socket.create_connection(("127.0.0.1", port), 0.2).close()
                break
            except OSError:
                time.sleep(0.1)
    print("relay:", relay)
    ok = True
    try:
        t0 = time.time()
        _, res = run_match(relay, a.rounds, 2, timeout=a.timeout)
        ok &= check("two crews, %d rounds" % a.rounds, res)
        _, res = run_match(relay, 2, 3, quitter=(2, 4), timeout=a.timeout)
        ok &= check("three crews, one leaves after 4 turns", res, quitter=2)
        print("wall time: %.1f s" % (time.time() - t0))
    finally:
        if relay_proc:
            relay_proc.terminate()
    print("ONLINE TEST PASSED" if ok else "ONLINE TEST FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
