"""Profile fresh workspace launch phases in isolated libraries, including useful work."""
import argparse
from contextlib import ExitStack
import fcntl
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import stat
import statistics
import subprocess
import tempfile
import time

from check_workspace_browser import prepare_browser_project

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]
click = runpy.run_path(str(Path(__file__).with_name("benchmark-browser-workspaces.py")))["click"]


def project(lib):
    source = lib.root / "project"
    source.mkdir()
    for i in range(64):
        (source / f"file-{i}").write_bytes(bytes([i]) * 4096)
    for command in (["init", "-q"], ["add", "."],
                    ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                     "-c", "commit.gpgsign=false", "commit", "-qm", "Fixture"]):
        subprocess.run(["git", "-C", source, *command], check=True, capture_output=True)
    response = lib.cli("project", "preview", source, "HEAD")
    response.check_returncode()
    baseline = json.loads(response.stdout)["baseline"]
    lib.cli("project", "save", source, "HEAD", baseline).check_returncode()
    key = lib.root / "profile.key"
    lib.cli("workspace", "pair", "Startup profile", "fixture", key, baseline).check_returncode()
    return key


def command(lib, key, index):
    started = time.monotonic()
    state = lib.rpc(key, "acquire", project="fixture", conversation="profile",
                    request_id=f"profile-{index}", profile="offline", ttl_seconds=150)
    ids = {key:state[key] for key in ("session", "run")}
    state = until(lambda:lib.rpc(key, "reconnect", **ids)["workspace"],
                  lambda s:s["phase"] not in ("queued", "preparing"), seconds=100)
    if state["phase"] != "ready":
        raise RuntimeError(state["detail"])
    ready = time.monotonic()
    answer = lib.rpc(key, "exec", **ids, version=state["version"], operation="first",
                     argv=["sh", "-c", "test -s file-31 && wc -c < file-31"], timeout=10)
    if answer["exit_code"] or answer["stdout"].strip() != "4096":
        raise RuntimeError("The first useful guest command did not succeed")
    return {"useful_seconds": time.monotonic() - started,
            "broker_ready_seconds": ready - started}


def cleanup(lib):
    # Never touch another library, and preserve failure evidence before cleanup.
    errors = []
    for state in lib.rpc(None, "activity"):
        if state["phase"] not in ("ended", "expired", "finalized"):
            try:
                lib.rpc(None, "end", session=state["session"], version=state["version"])
            except Exception as error:
                errors.append(f"End {state['session']}: {error}")
    if errors:
        raise RuntimeError("; ".join(errors))


def remove_retired_root(root):
    """Call only after the exact owned broker exited; worker locks then cannot be replaced."""
    with ExitStack() as locks:
        paths = list((root / ".workspaces/worker-locks").glob("*"))
        paths.extend((root / ".sandboxes").glob("*.lock"))
        owner = root / ".workspaces/owner.lock"
        if owner.exists():
            paths.append(owner)
        for path in paths:
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            stream = locks.enter_context(os.fdopen(fd, "rb"))
            if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                raise RuntimeError("Invalid fixture worker lock")
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        # Hold every acquired lock through deletion. No legacy or current worker
        # may still own its slot, and no broker can start another worker.
        shutil.rmtree(root)


def retire(lib, wait_seconds=15):
    """Never delete backing files until the owned broker and its VM workers retired."""
    result = {"retired": False, "errors": []}
    try:
        if lib.process and lib.process.poll() is None:
            try:
                cleanup(lib)
            except Exception as error:
                result["errors"].append("End: " + str(error)[:600])
            try:
                lib.stop()
            except Exception as error:
                result["errors"].append("Quit: " + str(error)[:600])
                # Popen identifies only the broker created by this fixture.
                if lib.process.poll() is None:
                    lib.process.kill()
                    lib.process.wait(timeout=5)
        if lib.process and lib.process.poll() is None:
            raise RuntimeError("The owned broker has not exited")
        deadline = time.monotonic() + wait_seconds
        while True:
            try:
                remove_retired_root(lib.root)
                result["retired"] = True
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise RuntimeError("A fixture VM worker still holds its reservation")
                time.sleep(.1)
    except Exception as error:
        result["errors"].append("Retirement: " + str(error)[:600])
        result["preserved_root"] = str(lib.root)
    finally:
        lib.log.close()
    return result


def measure(lib, key, browser, index):
    row = {"round": index, "first_launch": index == 0}
    try:
        if browser:
            launch = click(lib, key)
            row.update(useful_seconds=launch.clicked - launch.started,
                       broker_ready_seconds=launch.ready - launch.started,
                       painted_seconds=launch.painted - launch.started)
        else:
            row.update(command(lib, key, index))
        live = [s for s in lib.rpc(None, "activity") if s["phase"] == "ready"]
        if len(live) != 1:
            raise RuntimeError("Expected exactly one ready profiling VM")
        path = lib.root / ".workspaces" / live[0]["session"] / "startup-timing.json"
        if path.stat().st_mode & 0o777 != 0o600:
            raise RuntimeError("Startup trace is not owner-private")
        row["worker_cumulative_seconds"] = json.loads(path.read_text())
        steps = row["worker_cumulative_seconds"]
        if not steps or steps[-1][0] != "guest_command_ready":
            raise RuntimeError("Incomplete startup trace")
        if any(b[1] < a[1] for a, b in zip(steps, steps[1:])):
            raise RuntimeError("Startup timestamps are not monotonic")
        row["completed"] = True
    except Exception as error:
        row.update(completed=False, error=str(error)[:600])
    return row


def summarize(rows):
    cached = [row for row in rows if not row["first_launch"]]
    successful = [row["useful_seconds"] for row in cached if row["completed"]]
    result = {"attempted": len(rows), "failed": sum(not row["completed"] for row in rows),
              "subsequent_completed": len(successful)}
    if successful:
        result["subsequent_p50_seconds"] = statistics.median(successful)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "template", "desktop-template", "browser-pack", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=5,
                        help="launches per kind, including the first raw-cache miss (default: 5)")
    args = parser.parse_args()
    if args.rounds < 2:
        parser.error("use at least two rounds to separate first and subsequent launches")
    if args.output.exists():
        parser.error("choose a new output file")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    report = {
        "schema": 1, "status": "running", "errors": [], "cleanup": {},
        "requested_launches_per_kind": args.rounds,
        "endpoint": "Acquire invocation through useful command output, or a confirmed click "
                    "on a painted Firefox page. Worker traces start later, inside the worker.",
        "cache": "Each kind has a fresh library. Round zero is the first attempt; later "
                 "rounds are subsequent attempts, not guaranteed cache hits after failures. "
                 "No running VM is prewarmed. Inspect disk_cloned timings for preparation cost.",
        "limitations": "Diagnostic sample, not a tail-latency benchmark. Excludes image "
                        "download, browser runtime installation and model inference.",
        "machine": subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
        "memory_bytes": int(subprocess.check_output(["sysctl", "-n", "hw.memsize"], text=True)),
        "macos": subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip(),
        "vcpu_per_vm": 2, "gib_per_vm": 2,
        "commands": [], "browser": [],
    }
    for name, path in (("binary", args.binary), ("template", args.template),
                       ("desktop_template", args.desktop_template), ("browser_pack", args.browser_pack)):
        with path.open("rb") as stream:
            report[name + "_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()

    def save():
        temporary = args.output.with_suffix(args.output.suffix + ".tmp")
        temporary.write_text(json.dumps(report, indent=2) + "\n")
        temporary.replace(args.output)

    save()
    for kind in ("commands", "browser"):
        root = Path(tempfile.mkdtemp(prefix="dvm-profile-"))
        lib = None
        try:
            lib = Library(args, root)
            lib.env["DESKVM_STARTUP_TRACE"] = "1"
            lib.start()
            key = prepare_browser_project(lib)[0] if kind == "browser" else project(lib)
            for index in range(args.rounds):
                row = measure(lib, key, kind == "browser", index)
                report[kind].append(row)
                report[kind + "_summary"] = summarize(report[kind])
                save()
                print(kind, index, "PASS" if row["completed"] else row["error"], flush=True)
                cleanup(lib)
        except Exception as error:
            report["errors"].append({"kind": kind, "error": str(error)[:600]})
        finally:
            report[kind + "_summary"] = summarize(report[kind])
            if lib is None:
                # Construction does not launch a process; no VM can own these files.
                shutil.rmtree(root)
            else:
                report["cleanup"][kind] = retire(lib)
            save()
        cleanup_result = report["cleanup"].get(kind, {})
        if not cleanup_result.get("retired") or cleanup_result.get("errors"):
            report["errors"].append({"kind": kind, "error": "Fixture cleanup was not clean"})
            break
    failed = bool(report["errors"]) or any(
        len(report[kind]) != args.rounds or any(not row["completed"] for row in report[kind])
        for kind in ("commands", "browser"))
    report["status"] = "failed" if failed else "completed"
    save()
    return failed


if __name__ == "__main__":
    raise SystemExit(main())
