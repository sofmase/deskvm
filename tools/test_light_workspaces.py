"""Real offline Light VMs in an isolated Mac library. No owner workspace is used."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import runpy
import tempfile
import time
import uuid

from check_workspace_browser import prepare_browser_project
from workspace_browser_fixture import button_visible

profile = runpy.run_path(str(Path(__file__).with_name("profile-workspace-startup.py")))
Library, until = profile["Library"], profile["until"]


def check(lib):
    # An unpaired light command needs neither a display nor the browser pack.
    boot_ids = set()
    for i in range(2):
        started = time.monotonic()
        command = lib.cli("sandbox", "run", "--light", "--json", "--", "sh", "-ec",
                          "test ! -e /etc/systemd/system/deskvm-browser.socket; "
                          "test ! -e /run/deskvm-browser-ready; "
                          "test $(nproc) = 1; awk '/^MemTotal:/{exit ($2 >= 1048576)}' /proc/meminfo; "
                          "cat /proc/sys/kernel/random/boot_id")
        assert command.returncode == 0, (command.stdout, command.stderr)
        boot_ids.add(uuid.UUID(json.loads(command.stdout)["stdout"].strip()))
        print(f"Disposable Light command {i + 1} in {time.monotonic()-started:.3f}s", flush=True)
    assert len(boot_ids) == 2
    assert not (lib.root / ".cache/prepared-browser-v1").exists()

    lib.start()
    lib.rpc(None, "capacity", limits=dict(max_vms=2, memory_gib=2))
    lib.rpc(None, "parking_storage", gib=128)
    key, _ = prepare_browser_project(lib, lightweight=True, memory_gib=1)

    def request():
        return uuid.uuid4().hex

    def ids(s):
        return {k: s[k] for k in ("session", "run")}

    def phase(s, expected):
        value = until(lambda: lib.rpc(key, "reconnect", **ids(s))["workspace"],
                      lambda state: state["phase"] in (expected, "lost", "ended", "expired"), 160)
        assert value["phase"] == expected, value
        return value

    def acquire(**kwargs):
        s = lib.rpc(key, "acquire", project="web", conversation=request(), request_id=request(),
                    ttl_seconds=900, profile="offline", **kwargs)
        ready = phase(s, "ready")
        assert ready["policy"]["lightweight"] and ready["policy"]["browser"]
        assert ready["policy"]["memory_gib"] == 1
        return ready

    def run(s, script):
        reply = lib.rpc(key, "exec", **ids(s), version=s["version"], operation=request(),
                        argv=["sh", "-ec", script], timeout=30)
        assert reply["exit_code"] == 0, reply
        return reply["stdout"]

    def round_trip(s):
        for action, expected in (("park", "parked"), ("resume", "ready")):
            lib.rpc(key, "lifecycle", **ids(s), version=s["version"], request_id=request(),
                    operation=action)
            s = phase(s, expected)
        return s

    def observe(s, owner=False, **kw):
        scope = {"session": s["session"]} if owner else ids(s)
        return lib.rpc(None if owner else key, "window_observe", **scope, version=s["version"], **kw)

    def click(s, win, owner=False, denied=False):
        scope = {"session": s["session"]} if owner else ids(s)
        return lib.rpc(None if owner else key, "window_input", **scope, version=s["version"],
                       window=win, event={"type": "click", "x": 170, "y": 200},
                       operation=request(), denied=denied)

    def close(s):
        lib.rpc(None, "end", session=s["session"], version=s["version"])

    identity = "cat /proc/sys/kernel/random/boot_id /etc/machine-id"
    dormant = "test ! -e /run/deskvm-browser-ready; test ! -e /run/deskvm-browser-runtime; "
    first = acquire()
    assert observe(dict(first, version=first["version"] + 1), denied=True)
    assert click(first, 1, denied=True)
    boot = run(first, dormant + "test -s index.html; echo yes > parent; " + identity)
    assert first["park_supported"], first
    first = round_trip(first)
    assert run(first, dormant + "test -s parent; " + identity) == boot
    print("PASS dormant park and resume, no browser before first valid observation", flush=True)

    # Two viewers race the same first frame. They must see just one window.
    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(lambda owner: observe(first, owner), (True, False)))
    win = replies[0]["window"]
    assert win == replies[1]["window"] != 0
    frame = until(lambda: observe(first, image=True),
                  lambda f: "|0|" in f["title"] and button_visible(f["png"], f["width"], f["height"]), 15)
    page = frame["title"].split("|")[0]
    assert click(first, win)["status"] == "delivered"
    until(lambda: observe(first), lambda f: page + "|1|" in f["title"])
    assert run(first, "test -f /run/deskvm-browser-ready; " + identity) == boot
    first = round_trip(first)
    until(lambda: observe(first), lambda f: page + "|1|" in f["title"])
    print("PASS simultaneous observers and active Firefox park/resume", flush=True)

    second = acquire(from_baseline_of=dict(ids(first), version=first["version"]))
    assert second["parent"] == first["session"]
    assert lib.rpc(None, "capacity", limits=None)["used_memory_gib"] == 2
    other_boot = run(second, dormant + "test ! -e parent; " + identity)
    assert len(boot.splitlines()) == 2 and not set(boot.splitlines()).intersection(other_boot.splitlines())
    # A person can be the very first viewer, with no prior agent frame.
    asked = lib.rpc(key, "ask", **ids(second), version=second["version"],
                    operation=request(), question="Choose the checkout layout.")
    held = lib.rpc(None, "take", session=second["session"], version=asked["version"])
    assert observe(second, denied=True)
    # Exercise the native viewer itself. Its first frame must arrive before
    # this test calls the owner observation API directly.
    assert lib.cli("activity", held["session"]).stdout.strip() == "ok"
    shot = lib.root / (".snap-workspace-" + held["session"] + ".png")
    def native_frame():
        lib.cli("snap").check_returncode()
        return shot.exists() and shot.stat().st_size > 3000
    until(native_frame, bool, 30)
    new = until(lambda: observe(held, True, image=True),
                lambda f: "|0|" in f["title"] and button_visible(f["png"], f["width"], f["height"]), 30)
    token = new["title"].split("|")[0]
    assert token and token != page
    assert click(held, new["window"], owner=True)["status"] == "delivered"
    until(lambda: observe(held, True), lambda f: token + "|1|" in f["title"])
    back = lib.rpc(None, "return", session=second["session"], version=held["version"], note="This layout")
    assert click(held, new["window"], owner=True, denied=True)
    assert click(second, new["window"], denied=True)
    second["version"] = back["version"]
    assert token + "|1|" in observe(second)["title"]
    assert click(second, new["window"])["status"] == "delivered"
    until(lambda: observe(second), lambda f: token + "|2|" in f["title"])
    assert page + "|1|" in observe(first)["title"]
    close(second)
    print("PASS independent baseline fork, person opens Firefox first, stale inputs denied", flush=True)

    asked = lib.rpc(key, "ask", **ids(first), version=first["version"],
                    operation=request(), question="Confirm this page")
    started = time.monotonic()
    held = lib.rpc(None, "take", session=first["session"], version=asked["version"])
    assert click(held, observe(held, True)["window"], owner=True)["status"] == "delivered"
    print(f"Take control, observe and acknowledge first click in {time.monotonic()-started:.3f}s", flush=True)
    until(lambda: observe(held, True), lambda f: page + "|2|" in f["title"])
    review = lib.rpc(None, "review", session=held["session"], version=held["version"])
    assert review["files"] == ["parent"], review["files"]
    patch = lib.root / "chosen.patch"
    lib.rpc(None, "export", session=held["session"], version=held["version"],
            path=str(patch), review=review["review"])
    assert b"+yes\n" in patch.read_bytes()
    close(held)
    print("PASS original page and approved patch preserved", flush=True)

    # Starting Firefox must not wait for the current command to exit.
    third = acquire()
    run(third, dormant + "true")
    with ThreadPoolExecutor(max_workers=1) as pool:
        waiting = pool.submit(run, third, """
            for i in $(seq 1 150); do
                test ! -f /run/deskvm-browser-ready || exit 0
                sleep 0.1
            done
            exit 1
        """)
        until(lambda: phase(third, "ready"), lambda s: s.get("active"), 5)
        assert observe(third)["window"] != 0
        waiting.result(timeout=20)
    close(third)
    print("PASS first view during a running command", flush=True)


def main():
    parser = argparse.ArgumentParser()
    for name in ("binary", "template", "desktop-template", "browser-pack"):
        parser.add_argument("--" + name, required=True, type=Path)
    args = parser.parse_args()
    lib = Library(args, Path(tempfile.mkdtemp(prefix="dvm-light-")))
    lib.env.pop("DESKVM_PREPARED_OS", None)
    try:
        check(lib)
    finally:
        retired = profile["retire"](lib)
        assert retired["retired"] and not retired["errors"], retired


if __name__ == "__main__":
    main()
