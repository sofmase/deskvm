"""Exercise profiler failure retirement with owned subprocesses and real file locks."""
from pathlib import Path
import json
import runpy
import subprocess
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

profiler = runpy.run_path(str(Path(__file__).with_name("profile-workspace-startup.py")))
retire, cleanup, main = (profiler[name] for name in ("retire", "cleanup", "main"))


def sleeper(root):
    lock = root / ".workspaces/worker-locks/fixture.lock"
    lock.parent.mkdir(parents=True, exist_ok=True)
    process = subprocess.Popen(
        [sys.executable, "-c",
         "import fcntl,sys; f=open(sys.argv[1],'w'); fcntl.flock(f,fcntl.LOCK_EX); "
         "print('locked',flush=True); sys.stdin.read()", str(lock)],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    assert process.stdout.readline() == "locked\n"
    return process


class Library:
    def __init__(self, root, process):
        self.root, self.process = root, process
        self.log = (root / "library.log").open("w")

    def rpc(self, *args, **kwargs):
        return []

    def stop(self):
        raise RuntimeError("injected quit failure")


with tempfile.TemporaryDirectory(prefix="dvm-profile-faults-") as directory:
    outer = Path(directory)
    root = outer / "quit-fails"
    root.mkdir()
    process = sleeper(root)
    lib = Library(root, process)
    try:
        result = retire(lib, wait_seconds=0)
        assert result["retired"] and result["errors"], result
        assert process.poll() is not None and not root.exists() and lib.log.closed
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        process.stdin.close()
        process.stdout.close()

    root = outer / "surviving-worker"
    root.mkdir()
    (root / "backing-disk").write_bytes(b"must survive")
    worker = sleeper(root)
    broker = subprocess.Popen([sys.executable, "-c", "pass"])
    broker.wait(timeout=5)
    lib = Library(root, broker)
    try:
        result = retire(lib, wait_seconds=0)
        assert not result["retired"] and result["preserved_root"] == str(root), result
        assert (root / "backing-disk").read_bytes() == b"must survive"
        assert lib.log.closed
        worker.stdin.close()
        worker.wait(timeout=5)
        # A later confirmed retirement can safely remove the preserved fixture.
        assert retire(lib, wait_seconds=0)["retired"] and not root.exists()
    finally:
        if worker.poll() is None:
            worker.kill()
            worker.wait(timeout=5)
        worker.stdout.close()

    ended = []
    def rpc(key, action, **fields):
        if action == "activity":
            return [dict(session=name, phase="ready", version=1) for name in ("a", "b")]
        ended.append(fields["session"])
        if fields["session"] == "a":
            raise RuntimeError("injected End failure")
    try:
        cleanup(SimpleNamespace(rpc=rpc))
        raise AssertionError("End failure was hidden")
    except RuntimeError:
        assert ended == ["a", "b"]

    class SetupFailure(Library):
        def __init__(self, args, root):
            super().__init__(root, None)
            self.env = {}

        def start(self):
            raise RuntimeError("injected setup failure")

    fixture = outer / "input"
    fixture.write_bytes(b"fixture input")
    output = outer / "result.json"
    argv = ["profile", "--output", str(output), "--rounds", "2"]
    for flag in ("binary", "template", "desktop-template", "browser-pack"):
        argv.extend(["--" + flag, str(fixture)])
    with (patch.object(sys, "argv", argv), patch.dict(main.__globals__, Library=SetupFailure),
          patch.object(subprocess, "check_output", side_effect=["fixture", "24000000000", "fixture"])):
        assert main() is True
    report = json.loads(output.read_text())
    assert report["status"] == "failed" and report["errors"], report
    assert report["commands_summary"]["attempted"] == 0
    assert report["browser_summary"]["attempted"] == 0
    assert all(row["retired"] for row in report["cleanup"].values())

print("PASS: failed quit reaped, surviving worker preserved, all End actions attempted, setup failure recorded")
