"""Actual Park/Resume journeys and crash recovery in an isolated Mac library."""
from workspace_ui_navigation import reveal
import argparse
import fcntl
import json
import os
from pathlib import Path
import runpy
import signal
import sqlite3
import subprocess
import tempfile
import time

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]
PAGE = runpy.run_path(str(Path(__file__).with_name("test_workspace_checkpoint.py")))["PAGE"]


def check(lib, browser=False):
    if browser:
        from check_workspace_browser import prepare_browser_project
        key, client = prepare_browser_project(lib, PAGE)
        project = "web"
    else:
        key, client = lib.pair("Parking harness")
        project = "project-a"
    store = lib.root / ".workspaces"
    database = store / "journal.sqlite3"
    # Keep tests tied to the actual journal filename, not a guessed second DB.
    database = next(path for path in store.iterdir() if path.suffix in (".sqlite", ".sqlite3", ".db"))
    sequence = 0
    def ident():
        nonlocal sequence
        sequence += 1
        return f"lifecycle-{sequence}"
    def scope(s):
        return {k: s[k] for k in ("session", "run")}
    def state(s):
        return lib.rpc(key, "reconnect", **scope(s))["workspace"]
    def phase(s, expected, seconds=180):
        value = until(lambda: state(s), lambda v: v["phase"] in (expected, "lost", "ended", "expired"), seconds)
        assert value["phase"] == expected, value
        return value
    def acquire():
        return lib.rpc(key, "acquire", project=project, conversation="parking-chat",
                       request_id=ident(), ttl_seconds=1800, profile="offline")
    def life(s, operation, owner=False, request=None, denied=False):
        fields = {"session": s["session"]} if owner else scope(s)
        return lib.rpc(None if owner else key, "lifecycle", **fields, version=s["version"],
                       operation=operation, request_id=request or ident(), denied=denied)
    def end(s):
        s = state(s)
        return lib.rpc(None, "end", session=s["session"], version=s["version"])
    def execute(s, *argv, owner=False, denied=False):
        fields = {"session": s["session"]} if owner else scope(s)
        return lib.rpc(None if owner else key, "exec", **fields, version=s["version"],
                       operation=ident(), argv=list(argv), timeout=15, denied=denied)
    def capacity():
        return lib.rpc(None, "capacity", limits=None)
    def idle():
        until(capacity, lambda v:v["used_vms"] == 0)
    def rows(sql, *args):
        with sqlite3.connect(database) as db:
            return db.execute(sql, args).fetchall()
    def saved(s):
        generation = rows("SELECT generation FROM workspace_runtime WHERE session=?", s["session"])[0][0]
        return store / "runtime" / s["session"] / "checkpoints" / generation / "checkpoint"
    def ui(action="inspect", **fields):
        reply = json.loads(lib.cli("workspace-ui", json.dumps(dict(action=action, **fields))).stdout)
        assert reply["ok"], reply
        return reply["result"]
    def press(s, action):
        reveal(ui, action, s["session"])
        # Wait for the exact current lease before sending one native action.
        view = until(ui, lambda v:any(a["session"] == s["session"] and a["version"] == s["version"]
                     and a["action"] == action and a["enabled"] for a in v["actions"]))
        button = next(a for a in view["actions"] if a["session"] == s["session"]
                      and a["version"] == s["version"] and a["action"] == action)
        ui("press", tag=button["tag"])
    def observe(s, owner=False):
        fields = {"session":s["session"]} if owner else scope(s)
        return lib.rpc(None if owner else key, "window_observe", **fields, version=s["version"], image=False)
    def input(s, event, owner=False, denied=False):
        fields = {"session":s["session"]} if owner else scope(s)
        window = observe(state(s), owner)["window"]
        return lib.rpc(None if owner else key, "window_input", **fields, version=s["version"],
                       operation=ident(), window=window, event=event, denied=denied)
    def worker(s):
        listing = subprocess.check_output(["ps", "-axo", "pid=,command="], text=True)
        return next(int(line.split(None,1)[0]) for line in listing.splitlines()
                    if f"workspace worker {s['session']}" in line)

    lib.rpc(None, "capacity", limits=dict(max_vms=1, memory_gib=2))
    first = phase(acquire(), "ready")
    assert first["park_supported"], first
    original = execute(first, "sh", "-c", "echo saved > retained; cat /proc/sys/kernel/random/boot_id")
    assert original["exit_code"] == 0, original
    boot = original["stdout"].strip()
    if browser:
        until(lambda:observe(first), lambda v:"Parking 0" in v.get("title", ""))
        input(first, dict(type="click", x=200, y=200))
        until(lambda:observe(first), lambda v:"Parking 1" in v.get("title", ""))
        input(first, dict(type="key", code=42, pressed=True))

    # Budget rejection has no lifecycle or worker side effects.
    lib.rpc(None, "parking_storage", gib=1)
    assert "budget" in life(first, "park", denied=True)
    assert state(first)["phase"] == "ready"
    assert lib.rpc(None, "parking_storage", gib=None)["reserved_bytes"] == 0
    lib.rpc(None, "parking_storage", gib=128)
    second = acquire()
    assert second["phase"] == "queued"
    request = ident()
    parked_reply = life(first, "park", request=request)
    assert parked_reply["transition"]["status"] == "pending"
    assert execute(first, "true", denied=True)
    parked = phase(first, "parked")
    assert parked["expires"] == first["expires"]
    assert parked["version"] == first["version"] + 1
    assert not (store / first["session"]).exists()
    assert life(first, "park", request=request)["transition"]["status"] == "succeeded"
    assert life(parked, "park", request=request, denied=True)
    second = phase(second, "ready")
    third = acquire()
    resumed = life(parked, "resume")["workspace"]
    assert resumed["phase"] == "resume_queued" and resumed["queue_position"] == 2, resumed
    canceled = life(resumed, "cancel_resume")["workspace"]
    assert canceled["phase"] == "parked" and saved(canceled).exists()
    queued = life(canceled, "resume")["workspace"]
    assert queued["queue_position"] == 2
    end(second)
    third = phase(third, "ready")
    assert state(first)["phase"] == "resume_queued"
    end(third)
    resumed = phase(first, "ready")
    assert resumed["expires"] == first["expires"] and resumed["lifecycle"]["checkpoint_available"] is False
    check = execute(resumed, "sh", "-c", "cat retained /proc/sys/kernel/random/boot_id")
    kept, next_boot = check["stdout"].splitlines()
    assert kept == "saved" and next_boot == boot, check
    assert execute(first, "true", denied=True)
    if browser:
        until(lambda:observe(resumed), lambda v:"Parking 1" in v.get("title", ""))
        input(resumed, dict(type="click", x=200, y=200))
        until(lambda:observe(resumed), lambda v:"Parking 2" in v.get("title", ""))
        for pressed in (True, False):
            input(resumed, dict(type="key", code=35, pressed=pressed))
        until(lambda:observe(resumed), lambda v:"Parking 2 key:h" in v.get("title", ""))
        assert input(first, dict(type="key", code=35, pressed=True), denied=True)
    print("PASS: quota rollback, same boot/file, freed capacity, new FIFO position, queued cancel, stale lease", flush=True)

    # Native Park/Resume preserves a pending human question and its controller.
    question = lib.rpc(key, "ask", **scope(resumed), version=resumed["version"], operation="human-choice", question="Choose the layout")
    waiting = state(resumed)
    lib.cli("activity").check_returncode()
    press(waiting, "park")
    parked = phase(waiting, "parked")
    assert parked["owner"] == "waiting" and parked["pending"] == "human-choice"
    assert life(parked, "resume", denied=True)
    press(parked, "resume")
    waiting = phase(parked, "ready")
    assert waiting["owner"] == "waiting" and waiting["question"] == "Choose the layout"
    assert execute(waiting, "true", denied=True) and execute(waiting, "true", owner=True, denied=True)
    taken = lib.rpc(None, "take", session=waiting["session"], version=waiting["version"])
    if browser:
        until(lambda:observe(taken, True), lambda v:"Parking 2 key:h" in v.get("title", ""))
    execute(taken, "sh", "-c", "echo human > choice", owner=True)
    resumed = lib.rpc(None, "return", session=taken["session"], version=taken["version"], note="Use my choice")
    assert execute(resumed, "cat", "choice")["stdout"] == "human\n"
    print("PASS: native Park/Resume, pending question, waiting fence, human action and agent continuation", flush=True)

    # Acknowledged changes after Ready must never roll back to a consumed save.
    execute(resumed, "sh", "-c", "echo acknowledged > after-ready")
    lib.stop(crash=True)
    lib.start()
    lost = state(resumed)
    assert lost["phase"] == "lost" and lost["lifecycle"]["checkpoint_available"] is False
    assert life(lost, "resume", denied=True)
    obstructed = store / "runtime" / lost["session"] / "blocked-cleanup"
    obstructed.mkdir()
    (obstructed / "retained").write_text("cleanup must retain its charge")
    obstructed.chmod(0)
    end(lost)
    try:
        assert state(lost)["cleanup_pending"]
        assert lib.rpc(None, "parking_storage", gib=None)["reserved_bytes"] > 0
        lib.stop(crash=True)
        lib.start()
        assert state(lost)["cleanup_pending"]
    finally:
        obstructed.chmod(0o700)
    until(lambda:state(lost), lambda v:not v["cleanup_pending"])
    assert not (store / "runtime" / lost["session"]).exists()
    assert lib.rpc(None, "parking_storage", gib=None)["reserved_bytes"] == 0
    idle()
    print("PASS: post-Ready crash cannot roll back acknowledged work; End deletes checkpoint and attempt storage", flush=True)

    if not browser:
        # Interruption before any valid checkpoint settles as Lost, not pending.
        target = phase(acquire(), "ready")
        pid = worker(target)
        os.kill(pid, signal.SIGSTOP)
        try:
            life(target, "park")
            lib.stop(crash=True)
            os.kill(pid, signal.SIGKILL)
        finally:
            try: os.kill(pid, signal.SIGCONT)
            except ProcessLookupError: pass
        lib.start()
        lost = phase(target, "lost")
        assert lost["lifecycle"]["status"] == "failed"
        assert (store / target["session"]).exists()
        assert lib.rpc(None, "parking_storage", gib=None)["reserved_bytes"] > 0
        end(lost)
        idle()
        print("PASS: interrupted Park without publication settles failed and retains source until End", flush=True)

        # Freeze a restore before it can expose Ready, then restart the broker.
        target = phase(acquire(), "ready")
        life(target, "park")
        target = phase(target, "parked")
        request = ident()
        restoring = life(target, "resume", request=request)["workspace"]
        assert restoring["phase"] == "restoring"
        pid = worker(target)
        os.kill(pid, signal.SIGSTOP)
        try:
            assert state(target)["phase"] == "restoring"
            lib.stop(crash=True)
            lib.start()
            pending = state(target)
            assert pending["phase"] == "recovery_pending" and capacity()["used_vms"] == 1
            assert saved(target).exists()
            os.kill(pid, signal.SIGKILL)
        finally:
            try: os.kill(pid, signal.SIGCONT)
            except ProcessLookupError: pass
        parked = phase(target, "parked")
        assert life(target, "resume", request=request)["transition"]["status"] == "failed"
        assert state(target)["phase"] == "parked"
        assert rows("SELECT kind FROM workspace_storage WHERE session=?", target["session"]) == [("checkpoint",)]

        # Cancel an actual restoring worker. Its attempt is removed only after retirement.
        restoring = life(parked, "resume")["workspace"]
        pid = worker(target)
        os.kill(pid, signal.SIGSTOP)
        try:
            assert state(target)["phase"] == "restoring"
            assert life(restoring, "cancel_resume")["workspace"]["phase"] == "recovery_pending"
        finally:
            try: os.kill(pid, signal.SIGCONT)
            except ProcessLookupError: pass
        parked = phase(target, "parked")
        assert saved(parked).exists()
        life(parked, "resume")
        resumed = phase(target, "ready")
        assert execute(resumed, "true")["exit_code"] == 0
        end(resumed)
        idle()
        print("PASS: pre-Ready crash, surviving worker capacity, explicit retry, active cancellation and later successful restore", flush=True)

        # An existing corrupt checkpoint must settle, retaining bytes until End.
        target = phase(acquire(), "ready")
        life(target, "park")
        target = phase(target, "parked")
        component = saved(target) / "machine-id"
        component.chmod(0o600)
        component.write_bytes(b"invalid-machine-id")
        life(target, "resume")
        lost = phase(target, "lost")
        assert lost["lifecycle"]["status"] == "failed"
        assert lost["lifecycle"]["checkpoint_available"] is False
        assert saved(target).exists() and lib.rpc(None, "parking_storage", gib=None)["reserved_bytes"] > 0
        end(lost)
        idle()
        print("PASS: invalid existing checkpoint settles failed, disables reuse and retains charged files until End", flush=True)

        # The interrupted attempt has a complete-looking disk. Prevent fallback
        # to Parked by invalidating only the isolated checkpoint after cloning.
        target = phase(acquire(), "ready")
        assert execute(target, "sh", "-c", "echo original > marker && sync")["exit_code"] == 0
        receipt = rows("SELECT kind,key,version FROM workspace_ready_disk WHERE session=?", target["session"])
        assert receipt == [("live", "", target["version"])]
        life(target, "park")
        parked = phase(target, "parked")
        assert not (store / target["session"] / "disk").exists()
        restoring = life(parked, "resume")["workspace"]
        assert restoring["phase"] == "restoring"
        pid = worker(target)
        attempt_key = rows("SELECT attempt FROM workspace_runtime WHERE session=?", target["session"])[0][0]
        attempt_disk = store / "runtime" / target["session"] / "attempts" / attempt_key / "disk"
        until(attempt_disk.is_file, bool, seconds=10)
        os.kill(pid, signal.SIGSTOP)
        try:
            assert state(target)["phase"] == "restoring"
            assert attempt_disk.stat().st_size > 0
            component = saved(target) / "machine-id"
            component.chmod(0o600)
            component.write_bytes(b"invalid-after-clone")
            lib.stop(crash=True)
            os.kill(pid, signal.SIGKILL)
        finally:
            try:
                os.kill(pid, signal.SIGCONT)
            except ProcessLookupError:
                pass
        lib.start()
        lost = phase(target, "lost")
        assert rows("SELECT kind,key,version FROM workspace_ready_disk WHERE session=?", target["session"]) == receipt
        assert attempt_disk.is_file() and saved(target).is_dir()
        error = lib.rpc(None, "recover_review", session=target["session"], version=lost["version"], denied=True)
        assert "disk that reached Ready is unavailable" in error, error
        assert not rows("SELECT 1 FROM captured_reviews WHERE session=?", target["session"])
        assert attempt_disk.is_file() and capacity()["used_vms"] == 0
        end(lost)
        idle()
        assert not attempt_disk.exists()
        print("PASS: file recovery rejected an actual incomplete restore disk and retained checkpoint until End", flush=True)

        if lib.args.deepagents_python:
            subprocess.run([lib.args.deepagents_python, "integrations/langchain/check_parking.py",
                            lib.binary, key, project, "deepagents-parking-chat"],
                           env=lib.env, check=True, timeout=360)

    lib.cli("activity").check_returncode()
    ui()
    return dict(browser=browser, boot=boot, final_storage=lib.rpc(None, "parking_storage", gib=None))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    parser.add_argument("--desktop-template", type=Path)
    parser.add_argument("--browser-pack", type=Path)
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--results", type=Path)
    parser.add_argument("--deepagents-python", type=Path)
    args = parser.parse_args()
    args.activity_png = None
    with tempfile.TemporaryDirectory(prefix="dvm-lifecycle-") as temporary:
        lib = Library(args, Path(temporary))
        try:
            lib.start()
            result = check(lib, args.browser)
            if args.results:
                args.results.write_text(json.dumps(result, indent=2) + "\n")
        finally:
            if args.results:
                args.results.with_suffix(".library.log").write_text((lib.root / "library.log").read_text())
            # This root belongs solely to this fixture; End only its own runs.
            if lib.process is not None and lib.process.poll() is None:
                for s in lib.rpc(None, "activity"):
                    if s["phase"] not in ("ended", "expired", "finalized"):
                        lib.rpc(None, "end", session=s["session"], version=s["version"])
            lib.stop()
