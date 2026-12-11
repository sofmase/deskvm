"""Real-VM admission, queue recovery and native capacity controls in one isolated library."""
from workspace_ui_navigation import reveal
import argparse
from concurrent.futures import ThreadPoolExecutor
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


def check(lib):
    def rpc(key, action, **fields):
        if action == "acquire":
            fields.setdefault("profile", "offline")
        return lib.rpc(key, action, **fields)
    source = lib.root / "source"
    source.mkdir()
    (source / "hello").write_text("baseline\n")
    def git(*args):
        subprocess.run(["git", "-C", source, *args], check=True, capture_output=True)
    git("init", "-q")
    git("add", "hello")
    git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "Fixture")
    def command(*args):
        result = lib.cli(*args)
        result.check_returncode()
        return json.loads(result.stdout)
    baseline = command("project", "preview", source, "HEAD")["baseline"]
    command("project", "save", source, "HEAD", baseline)
    key = lib.root / "harness.key"
    command("workspace", "pair", "Queue harness", "project-a", key, baseline)
    def acquire(request_id, **fields):
        return rpc(key, "acquire", **dict(project="project-a", conversation="queue-chat",
                   ttl_seconds=180, profile="offline", request_id=request_id, **fields))
    def scope(s):
        return {k: s[k] for k in ("session", "run")}
    def state(s):
        return rpc(key, "reconnect", **scope(s))["workspace"]
    def ready(s):
        value = until(lambda: state(s), lambda v: v["phase"] not in ("queued", "preparing"))
        assert value["phase"] == "ready", value
        return value
    def end(s):
        s = state(s)
        return rpc(None, "end", session=s["session"], version=s["version"])
    def capacity(**limits):
        return rpc(None, "capacity", limits=limits or None)
    def idle():
        return until(capacity, lambda v: v["used_vms"] == 0)
    def ui(action="inspect", **fields):
        result = command("workspace-ui", json.dumps(dict(action=action, **fields)))
        assert result["ok"], result
        return result["result"]
    def press(action, s=None):
        identity = s["session"] if s else ""
        reveal(ui, action, identity)
        view = until(ui, lambda v: any(b["session"] == identity and b["action"] == action and b["enabled"] for b in v["actions"]))
        button = next(b for b in view["actions"] if b["session"] == identity and b["action"] == action and b["enabled"])
        ui("press", tag=button["tag"])
    def answer(button):
        view = until(ui, lambda v: v["modal"] and button in v["modal"]["buttons"])["modal"]
        ui("answer", window=view["window"], button=button)
    def native_limits(count, memory):
        press("capacity")
        view = until(ui, lambda v: v["modal"] and "Save limits" in v["modal"]["buttons"])["modal"]
        assert "Personal VMs and other libraries are outside this pool" in "\n".join(view["text"])
        for tag, choice in ((2201, count - 1), (2202, memory - 2)):
            ui("field", window=view["window"], tag=tag, choice=choice)
        answer("Save limits")

    lib.cli("activity").check_returncode()
    native_limits(1, 2)
    until(capacity, lambda snapshot: snapshot["limits"] == dict(max_vms=1, memory_gib=2))
    first = ready(acquire("first"))
    queued = acquire("queued")
    assert queued["phase"] == "queued" and queued["queue_position"] == 1
    assert not (lib.root / ".workspaces" / queued["session"]).exists()
    again = acquire("queued")
    assert all(again[k] == queued[k] for k in ("session", "run", "expires"))
    assert "different" in rpc(key, "acquire", denied=True, request_id="queued", conversation="other",
                              project="project-a", ttl_seconds=180, profile="offline")
    link = rpc(key, "activity_link", **scope(queued))["url"]
    assert lib.cli("open-workspace", link).stdout == "ok\n"
    press("cancel_queued", queued)
    answer("Cancel workspace")
    until(lambda: state(queued), lambda v: v["phase"] == "ended")
    assert state(first)["phase"] == "ready"
    assert acquire("queued")["phase"] == "ended"
    lib.cli("activity").check_returncode()

    child_request = dict(from_baseline_of={**scope(first), "version": first["version"]})
    child = acquire("fork", **child_request)
    taken = rpc(None, "take", session=first["session"], version=first["version"])
    replay = acquire("fork", **child_request)
    assert replay["session"] == child["session"] and replay["expires"] == child["expires"]
    assert replay["baseline"] == baseline and replay["parent"] == first["session"]
    end(taken)
    child = ready(child)
    assert rpc(key, "exec", **scope(child), version=child["version"], operation="baseline",
               argv=["cat", "hello"], timeout=10)["stdout"] == "baseline\n"
    end(child)
    idle()
    print("PASS: native limits, queued link/cancel, stable retry deadline and fork replay after source takeover", flush=True)

    capacity(max_vms=2, memory_gib=4)
    policy = lib.root / "large.json"
    policy.write_text(json.dumps(dict(memory_gib=4)))
    large_key = lib.root / "large.key"
    command("workspace", "pair", "Large VM", "project-a", large_key, baseline, policy)
    large = rpc(large_key, "acquire", project="project-a", conversation="large", request_id="large", ttl_seconds=180)
    until(lambda: rpc(large_key, "reconnect", **scope(large))["workspace"], lambda v: v["phase"] == "ready")
    queued = acquire("ram-wait")
    assert queued["phase"] == "queued" and capacity()["used_memory_gib"] == 4
    assert "reducing" in rpc(None, "capacity", denied=True, limits=dict(max_vms=2, memory_gib=2))
    # Busy disposable calls must neither steal the queue's next slot nor boot another VM.
    for _ in range(3):
        result = lib.cli("sandbox", "run", "--json", "--", "true")
        assert result.returncode and "capacity" in result.stdout, result
    rpc(None, "end", session=large["session"], version=large["version"])
    queued = ready(queued)
    end(queued)
    idle()
    capacity(max_vms=1, memory_gib=2)
    assert "requires 4 GiB" in rpc(large_key, "acquire", denied=True, project="project-a",
                                  conversation="large", request_id="oversized", ttl_seconds=180)
    assert not any(s["conversation"] == "large" and s["phase"] == "queued" for s in rpc(None, "activity"))
    print("PASS: aggregate RAM, oversized rejection, reduction guard and disposable queue priority", flush=True)

    # The converse contention: a disposable VM owns the slot before a retained request.
    with ThreadPoolExecutor(max_workers=1) as pool:
        running = pool.submit(lib.cli, "sandbox", "run", "--json", "--", "sleep", "4")
        until(capacity, lambda v: v["used_vms"] == 1)
        waiting = acquire("after-disposable")
        assert waiting["phase"] == "queued"
        assert running.result(timeout=30).returncode == 0
    waiting = ready(waiting)
    end(waiting)
    idle()

    first = ready(acquire("limits-holder"))
    expiring = rpc(key, "acquire", project="project-a", conversation="queue-chat",
                   ttl_seconds=10, request_id="expires", profile="offline")
    until(lambda: state(expiring), lambda v: v["phase"] == "expired", seconds=15)
    assert not (lib.root / ".workspaces" / expiring["session"]).exists()
    queued = [acquire(f"bounded-{i}") for i in range(31)]
    assert [v["queue_position"] for v in queued] == list(range(1, 32))
    assert "32 workspaces" in rpc(key, "acquire", denied=True, project="project-a",
                                  conversation="queue-chat", ttl_seconds=180, request_id="overflow")
    for s in queued:
        end(s)
    if lib.args.deepagents_python:
        program = """
import json,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client, WorkspacePending
client=Client(Path(sys.argv[2]),Path(sys.argv[3]),'project-a','pending-chat')
try:
    client.acquire('timed-wait',startup_timeout=.1)
    raise AssertionError('expected queued timeout')
except WorkspacePending as error:
    s=error.workspace
    assert s['phase']=='queued' and 'may still start' in str(error)
    result=client.call('release',**{k:s[k] for k in ('session','run','version')})
    assert result['phase']=='ended'
print('PASS: Deep Agents pending exception preserves IDs and explicit cancellation')
"""
        result = subprocess.run([lib.args.deepagents_python, "-c", program,
            str(Path(__file__).resolve().parents[1] / "integrations/langchain"), lib.binary, key],
            env=lib.env, text=True, capture_output=True, timeout=30)
        assert result.returncode == 0, result.stderr
        print(result.stdout.strip(), flush=True)
    revoked_key, client = lib.pair("Revoke")
    revoked = rpc(revoked_key, "acquire", project="project-a", conversation="revoked", request_id="queued", ttl_seconds=180)
    assert revoked["phase"] == "queued"
    rpc(None, "revoke", client=client)
    assert next(s for s in rpc(None, "activity") if s["session"] == revoked["session"])["phase"] == "ended"
    assert not (lib.root / ".workspaces" / revoked["session"]).exists()
    end(first)
    idle()
    print("PASS: mixed admission, expiry without a VM, bounded FIFO, queued revocation and cancellation", flush=True)

    def worker_pid(s):
        children = subprocess.run(["/usr/bin/pgrep", "-P", str(lib.process.pid)], text=True, capture_output=True).stdout.split()
        for pid in children:
            cmd = subprocess.check_output(["/bin/ps", "-p", pid, "-o", "command="], text=True).strip()
            if cmd == f"{lib.binary} workspace worker {s['session']}":
                return int(pid)
        raise AssertionError("test worker not found")
    first = ready(acquire("worker-crash"))
    queued = acquire("after-worker-crash")
    os.kill(worker_pid(first), signal.SIGKILL)
    queued = ready(queued)
    assert state(first)["phase"] == "lost"
    end(queued)
    idle()
    print("PASS: dead idle worker releases reservation and next workspace starts", flush=True)

    first = ready(acquire("broker-crash"))
    queued = acquire("after-broker-crash")
    survivor = worker_pid(first)
    workspace = lib.root / ".workspaces" / first["session"]
    lock = lib.root / ".workspaces/worker-locks" / (first["session"] + ".lock")
    inode = lock.stat().st_ino
    disk_before = (workspace / "disk").stat()
    def lock_busy():
        with lock.open("rb") as stream:
            try:
                fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return False
            except BlockingIOError:
                return True
    os.kill(survivor, signal.SIGSTOP)
    try:
        lib.stop(crash=True)
        lib.start()
        assert state(first)["phase"] == "lost"
        time.sleep(1.2)
        status = state(queued)
        assert status["phase"] == "queued" and status["expires"] == queued["expires"]
        assert capacity()["used_vms"] == 1
        assert acquire("after-broker-crash")["session"] == queued["session"]
        ended = end(first)
        assert ended["phase"] == "ended" and ended["cleanup_pending"], ended
        assert lock_busy() and lock.stat().st_ino == inode
        assert workspace.is_dir()
        # A restarted broker may acknowledge End, but its sweeper must not delete
        # the disk of the stopped, surviving worker or reuse its reservation.
        time.sleep(1.2)
        assert state(first)["cleanup_pending"] and workspace.is_dir()
        assert capacity()["used_vms"] == 1 and state(queued)["phase"] == "queued"
        duplicate = lib.cli("workspace", "worker", first["session"])
        assert duplicate.returncode and "Missing workspace worker exclusion" in duplicate.stderr
        disk_after = (workspace / "disk").stat()
        assert (disk_before.st_ino, disk_before.st_size) == (disk_after.st_ino, disk_after.st_size)
        lib.cli("activity").check_returncode()
        reveal(ui, "show_detail", first["session"])
        until(ui, lambda v: "VM retirement or disk cleanup pending" in v["activity_text"])
    finally:
        os.kill(survivor, signal.SIGCONT)
    queued = ready(queued)
    until(lambda: state(first), lambda v: not v["cleanup_pending"])
    assert not workspace.exists() and not lock_busy() and lock.stat().st_ino == inode
    end(queued)
    idle()
    print("PASS: broker crash and End preserve live disk, stable exclusion, queued deadline and capacity until worker exit; Activity reports pending cleanup", flush=True)

    first = ready(acquire("revocation-gap-holder"))
    revoked_key, revoked_client = lib.pair("Revocation gap")
    ghost = rpc(revoked_key, "acquire", project="project-a", conversation="revocation-gap", request_id="queued", ttl_seconds=180)
    assert ghost["phase"] == "queued"
    lib.stop(crash=True)
    # Reconstruct the durable crash boundary after key revocation commits but
    # before the per-session cleanup. No production test hook is required.
    with sqlite3.connect(lib.root / ".workspaces/workspaces.sqlite") as db:
        db.execute("UPDATE clients SET key_digest='revoked-'||id WHERE id=?", (revoked_client,))
    lib.start()
    until(lambda: rpc(None, "activity"), lambda rows: next(s for s in rows if s["session"] == ghost["session"])["phase"] == "ended")
    idle()
    assert capacity()["queued"] == 0
    assert lib.cli("sandbox", "run", "--json", "--", "true").returncode == 0
    assert not (lib.root / ".workspaces" / ghost["session"]).exists()
    print("PASS: committed revocation survives a crash without an unschedulable queue or priority leak", flush=True)

    capacity(max_vms=2, memory_gib=4)
    first = ready(acquire("failure-holder"))
    sibling = ready(acquire("failure-sibling"))
    failing = acquire("startup-failure")
    # An existing launch directory must fail closed, never reuse another disk.
    (lib.root / ".workspaces" / failing["session"]).mkdir()
    end(first)
    until(lambda: state(failing), lambda v: v["phase"] == "lost")
    assert state(sibling)["phase"] == "ready"
    replacement = ready(acquire("after-failure"))
    assert capacity()["used_vms"] == 2
    for s in (sibling, replacement):
        end(s)
    idle()
    assert (source / "hello").read_text() == "baseline\n"
    print("PASS: failed launch releases capacity, preserves sibling and never changes source files", flush=True)

    def corrupt_marker(s):
        path = lib.root / ".workspaces/worker-locks" / (s["session"] + ".lock")
        original = path.read_bytes()
        path.write_bytes(b"unknown format")
        return path, original
    # Access changes commit even if subsequent disk cleanup fails. A bad marker
    # is a deterministic fail-closed filesystem condition without changing permissions.
    first = ready(acquire("end-cleanup-error"))
    broken, original = corrupt_marker(first)
    ended = end(first)
    assert ended["phase"] == "ended" and ended["cleanup_pending"]
    assert (lib.root / ".workspaces" / first["session"]).is_dir()
    lib.stop(crash=True)
    lib.start()
    assert state(first)["cleanup_pending"]
    broken.write_bytes(original)
    until(lambda: state(first), lambda s: not s["cleanup_pending"])
    assert not (lib.root / ".workspaces" / first["session"]).exists()

    revoke_key, revoke_client = lib.pair("Cleanup error revocation")
    pending = [rpc(revoke_key, "acquire", project="project-a", conversation="revoke-errors",
                   profile="offline", request_id=f"revoke-{i}", ttl_seconds=180) for i in range(2)]
    victims = [until(lambda s=s: rpc(revoke_key, "reconnect", **scope(s))["workspace"],
                     lambda s: s["phase"] == "ready") for s in pending]
    broken, original = corrupt_marker(victims[0])
    rpc(None, "revoke", client=revoke_client)
    ended = {s["session"]: s for s in rpc(None, "activity")}
    assert all(ended[s["session"]]["phase"] == "ended" for s in victims)
    assert ended[victims[0]["session"]]["cleanup_pending"]
    idle()
    broken.write_bytes(original)
    until(lambda: rpc(None, "activity"), lambda rows: all(
        not s["cleanup_pending"] for s in rows if s["session"] in {v["session"] for v in victims}))
    assert all(not (lib.root / ".workspaces" / s["session"]).exists() for s in victims)
    print("PASS: End commits despite cleanup error; restart preserves retry; revocation still terminates every VM", flush=True)


def check_legacy_cleanup(lib, current_binary):
    """Upgrade a library whose actual previous-build worker is still alive."""
    key, _ = lib.pair("Previous build")
    def acquire(request_id):
        return lib.rpc(key, "acquire", project="project-a", conversation="upgrade",
                       request_id=request_id, profile="offline", ttl_seconds=180)
    def state(s):
        return lib.rpc(key, "reconnect", session=s["session"], run=s["run"])["workspace"]
    def capacity():
        return lib.rpc(None, "capacity", limits=None)
    lib.rpc(None, "capacity", limits=dict(max_vms=1, memory_gib=2))
    first = acquire("legacy-worker")
    first = until(lambda: state(first), lambda s: s["phase"] == "ready")
    queued = acquire("after-upgrade")
    workspace = lib.root / ".workspaces" / first["session"]
    lock = lib.root / ".workspaces/worker-locks" / (first["session"] + ".lock")
    assert not lock.exists(), "Use a previous binary without per-workspace exclusion"
    children = subprocess.check_output(["/usr/bin/pgrep", "-P", str(lib.process.pid)], text=True).split()
    survivors = [int(pid) for pid in children if subprocess.check_output(
        ["/bin/ps", "-p", pid, "-o", "command="], text=True).strip() ==
        f"{lib.binary} workspace worker {first['session']}"]
    assert len(survivors) == 1
    survivor = survivors[0]
    os.kill(survivor, signal.SIGSTOP)
    try:
        lib.stop(crash=True)
        lib.binary = current_binary.resolve(strict=True)
        lib.start()
        lost = state(first)
        assert lost["phase"] == "lost"
        ended = lib.rpc(None, "end", session=lost["session"], version=lost["version"])
        assert ended["phase"] == "ended" and ended["cleanup_pending"], ended
        assert lock.read_bytes() == b"" and workspace.is_dir()
        inode = lock.stat().st_ino
        # Pending cleanup survives another broker crash. Merely acquiring the
        # new empty lock must never label the legacy live worker as guarded.
        lib.stop(crash=True)
        lib.start()
        time.sleep(1.2)
        assert state(first)["cleanup_pending"] and workspace.is_dir()
        assert lock.read_bytes() == b"" and lock.stat().st_ino == inode
        assert state(queued)["phase"] == "queued" and capacity()["used_vms"] == 1
    finally:
        os.kill(survivor, signal.SIGCONT)
    until(lambda: state(first), lambda s: not s["cleanup_pending"])
    assert not workspace.exists() and lock.stat().st_ino == inode
    next_vm = until(lambda: state(queued), lambda s: s["phase"] == "ready")
    assert next_vm["expires"] == queued["expires"]
    lib.rpc(None, "end", session=next_vm["session"], version=next_vm["version"])
    until(capacity, lambda s: s["used_vms"] == 0)
    print("PASS: actual previous-build survivor retains disk/capacity through upgrade, End and repeated broker crash; legacy cleanup completes only after exit", flush=True)


def finish(lib):
    if lib.process and lib.process.poll() is None:
        for s in lib.rpc(None, "activity"):
            if s["phase"] not in ("ended", "expired", "finalized"):
                lib.rpc(None, "end", session=s["session"], version=s["version"])
    lib.stop(crash=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "template"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--deepagents-python", type=Path)
    parser.add_argument("--legacy-binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-queue-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            check(lib)
        finally:
            finish(lib)
    if args.legacy_binary:
        with tempfile.TemporaryDirectory(prefix="dvm-upgrade-") as directory:
            lib = Library(args, Path(directory))
            lib.binary = args.legacy_binary.resolve(strict=True)
            try:
                lib.start()
                check_legacy_cleanup(lib, args.binary)
            finally:
                finish(lib)
