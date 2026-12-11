"""Compare real forks through Activity; export displayed digests through the owner API.

The final step checks that Save opens NSSavePanel. Accepting or cancelling that
out-of-process chooser requires a separate unlocked-Mac UI walkthrough.
"""
from workspace_ui_navigation import reveal
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import signal
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def check(lib):
    source = lib.root / "source"
    source.mkdir()
    (source / "choice.txt").write_text("baseline\n")
    (source / "binary").write_bytes(bytes(range(256)))
    def git(path, *args):
        subprocess.run(["git", "-C", path, *args], check=True, capture_output=True)
    git(source, "init", "-q")
    git(source, "add", ".")
    git(source, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "Baseline")
    (source / "choice.txt").write_text("personal unsaved-to-git edit\n")

    def cli_json(*args):
        result = lib.cli(*args)
        result.check_returncode()
        return json.loads(result.stdout)
    baseline = cli_json("project", "preview", source, "HEAD")["baseline"]
    cli_json("project", "save", source, "HEAD", baseline)
    key = lib.root / "agent.key"
    cli_json("workspace", "pair", "Same harness", "native-compare", key, baseline)
    a = lib.rpc(key, "acquire", project="native-compare", request_id="a", conversation="same-chat", profile="offline", ttl_seconds=900)

    def state(s):
        return lib.rpc(key, "reconnect", session=s["session"], run=s["run"])["workspace"]
    def ready(s):
        result = until(lambda: state(s), lambda v: v["phase"] not in ("queued", "preparing"))
        assert result["phase"] == "ready", result
        return result
    a = ready(a)
    b = ready(lib.rpc(key, "acquire", project="native-compare", request_id="b", conversation="same-chat", profile="offline", ttl_seconds=900,
        from_baseline_of={k: a[k] for k in ("session", "run", "version")}))
    assert a["baseline"] == b["baseline"] == baseline

    def command(s, operation, script, human=False):
        current = state(s)
        scope = dict(session=s["session"], version=current["version"], operation=operation, argv=["sh", "-c", script], timeout=30)
        if not human:
            scope["run"] = s["run"]
        return lib.rpc(None if human else key, "exec", **scope)
    assert command(a, "approach-a-check", "printf 'approach A\\n' > choice.txt; exit 7")["exit_code"] == 7
    assert command(b, "approach-b-check", "printf 'approach B\\n' > choice.txt; printf '\\000\\377' > binary; printf 'B only' > 'new B'")["exit_code"] == 0

    def ui(action="inspect", *, denied=False, **fields):
        response = cli_json("workspace-ui", json.dumps(dict(action=action, **fields)))
        assert response["ok"] != denied, response
        return response if denied else response["result"]
    def press(s, action):
        reveal(ui, action, s["session"])
        view = until(ui, lambda v: any(x["session"] == s["session"] and x["action"] == action and x["enabled"] for x in v["actions"]))
        target = next(x for x in view["actions"] if x["session"] == s["session"] and x["action"] == action and x["enabled"])
        ui("press", tag=target["tag"])
    def modal(button):
        return until(ui, lambda v: v["modal"] and button in v["modal"]["buttons"])["modal"]
    def answer(button):
        view = modal(button)
        ui("answer", window=view["window"], button=button)
    def take(s):
        press(s, "take")
        return until(lambda: state(s), lambda v: v["owner"] == "human")
    def give_back(s):
        current = state(s)
        return lib.rpc(None, "return", session=s["session"], version=current["version"], note="Continue")
    def compare():
        press(a, "compare")
        choice = modal("Compare snapshots")
        assert "same starting files" in "\n".join(choice["text"])
        ui("field", window=choice["window"], tag=2101, choice=0)
        answer("Compare snapshots")
        return modal("Save A patch…")
    def export_displayed(button, path, *, denied=False):
        # Apple forbids programmatic NSSavePanel OK. Close the native comparison
        # and export its displayed digest separately via the real owner API.
        view = modal(button)
        candidates = [t for t in view["text"] if re.match(r"\d+ changed files\nReview [0-9a-f]{64}\n", t)]
        selected = b if button == "Save B patch…" else a
        if button == "Save patch…":
            patch = next(t for t in view["text"] if t.startswith("diff --git"))
            digest = __import__("hashlib").sha256(patch.encode()).hexdigest()
        else:
            digest = re.search(r"\nReview ([0-9a-f]{64})\n", candidates[1 if button == "Save B patch…" else 0])[1]
        version = state(selected)["version"]
        answer("Close")
        until(ui, lambda v: v["modal"] is None)
        if path:
            assert not path.exists()
            return lib.rpc(None, "export", session=selected["session"], version=version,
                review=digest, path=str(path), denied=denied)
    def compare_rpc(**overrides):
        fields = dict(left=a["session"], left_version=state(a)["version"], right=b["session"], right_version=state(b)["version"])
        fields.update(overrides)
        return lib.rpc(None, "compare", **fields)

    lib.cli("activity").check_returncode()
    take(a)
    press(a, "compare")
    assert "Take control of another workspace" in "\n".join(modal("OK")["text"])
    answer("OK")
    take(b)
    error = lib.rpc(None, "compare", left=a["session"], left_version=state(a)["version"], right=a["session"], right_version=state(a)["version"], denied=True)
    assert "distinct copies" in error
    press(a, "compare")
    modal("Compare snapshots")
    give_back(b)
    answer("Compare snapshots")
    assert "Control changed" in "\n".join(modal("OK")["text"])
    answer("OK")
    take(b)

    first = compare()
    text = "\n".join(first["text"])
    assert "Two snapshots captured" in text and "Operation outcomes are not test verdicts" in text
    assert a["session"] in text and b["session"] in text and a["run"] in text and b["run"] in text
    assert "approach-a-check · exited · exit 7" in text and "approach-b-check · exited · exit 0" in text
    assert "+approach A" in text and "+approach B" in text
    chosen = lib.root / "chosen B.patch"
    assert export_displayed("Save B patch…", chosen)["bytes"] == chosen.stat().st_size
    target = lib.root / "applied-B"
    subprocess.run(["git", "clone", "-q", "--no-local", source, target], check=True)
    git(target, "apply", "--check", chosen)
    git(target, "apply", chosen)
    assert (target / "choice.txt").read_text() == "approach B\n"
    assert (target / "binary").read_bytes() == bytes([0, 255])
    assert (target / "new B").read_text() == "B only"
    assert (source / "choice.txt").read_text() == "personal unsaved-to-git edit\n"
    print("PASS: native compare checks both human leases and displays distinct IDs and prior outcomes; owner API exports displayed B, which alone applies in a fresh checkout", flush=True)

    # Repeated captures must not mistake their own success for a harness result.
    again = compare()
    assert "approach-a-check · exited · exit 7" in "\n".join(again["text"])
    give_back(b)
    answer("Save B patch…")
    assert "Control changed or the workspace ended" in "\n".join(modal("OK")["text"])
    answer("OK")
    take(b)
    compare()
    export_displayed("Save A patch…", None)
    until(ui, lambda v: v["modal"] is None)

    compare()
    command(a, "human-newer", "printf 'newer A\\n' > choice.txt", human=True)
    current = state(a)
    lib.rpc(None, "review", session=a["session"], version=current["version"])
    stale = lib.root / "stale.patch"
    assert "differs from the selected review" in export_displayed("Save A patch…", stale, denied=True)
    assert not stale.exists()
    print("PASS: repeated review preserves harness outcome, handback invalidates a displayed review, closing review writes nothing and replacement review cannot silently replace the selected patch", flush=True)

    command(b, "human-bad-file", "ln -s /etc/passwd bad-link", human=True)
    partial = compare()
    text = "\n".join(partial["text"])
    assert "Comparison incomplete" in text and "Capture unavailable" in text
    assert "regular files" in text and "+newer A" in text
    ui("answer", window=partial["window"], button="Save B patch…", denied=True)
    partial_path = lib.root / "preserved A.patch"
    export_displayed("Save A patch…", partial_path)
    assert "+newer A" in partial_path.read_text() and "approach B" not in partial_path.read_text()
    command(b, "restore-baseline", "rm bad-link 'new B'; printf 'baseline\\n' > choice.txt; python3 -c 'open(\"binary\",\"wb\").write(bytes(range(256)))'", human=True)
    unchanged = compare()
    assert "Two snapshots captured" in "\n".join(unchanged["text"])
    assert "No changes from the approved baseline" in "\n".join(unchanged["text"])
    ui("answer", window=unchanged["window"], button="Save B patch…", denied=True)
    answer("Close")
    print("PASS: one-sided capture failure preserves A and disables B export; an unchanged B is a successful empty review", flush=True)

    # The pre-existing single-workspace modal uses the same deferred scheduling.
    press(a, "review")
    review = modal("Save patch…")
    assert "+newer A" in "\n".join(review["text"])
    single = lib.root / "single.patch"
    export_displayed("Save patch…", single)
    assert single.read_bytes() == partial_path.read_bytes()
    press(a, "exec")
    dialog = modal("Run")
    ui("answer", window=dialog["window"], button="Run", text="printf native-result")
    assert "native-result" in "\n".join(modal("OK")["text"])
    answer("OK")
    print("PASS: native single-review and human command-result modals remain responsive; its displayed patch exports through the owner API", flush=True)

    # Hold only our own VM worker to make a lease change occur during capture.
    children = subprocess.check_output(["/usr/bin/pgrep", "-P", str(lib.process.pid)], text=True).split()
    worker = next(int(pid) for pid in children if subprocess.check_output(
        ["/bin/ps", "-p", pid, "-o", "command="], text=True).strip().endswith("workspace worker " + a["session"]))
    os.kill(worker, signal.SIGSTOP)
    try:
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(compare_rpc)
            try:
                until(lambda: state(a), lambda s: (s["active"] or "").startswith("review-"))
                give_back(b)
            finally:
                os.kill(worker, signal.SIGCONT)
            raced = pending.result(timeout=45)
    finally:
        try:
            os.kill(worker, signal.SIGCONT)
        except ProcessLookupError:
            pass
    assert not raced["complete"] and "review" in raced["left"] and "review" not in raced["right"]
    assert "Control changed" in raced["right"]["error"]
    kept = lib.root / "race-A.patch"
    lib.rpc(None, "export", session=a["session"], version=state(a)["version"], review=raced["left"]["review"]["review"], path=str(kept))
    assert kept.read_bytes() == single.read_bytes()
    print("PASS: changing B's lease during A's paused real capture removes B's patch while A remains exportable", flush=True)

    take(b)
    command(b, "human-race-result", "printf 'B captured result\\n' > choice.txt", human=True)
    worker_b = next(int(pid) for pid in children if subprocess.check_output(
        ["/bin/ps", "-p", pid, "-o", "command="], text=True).strip().endswith("workspace worker " + b["session"]))
    os.kill(worker_b, signal.SIGSTOP)
    try:
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(compare_rpc)
            try:
                until(lambda: state(b), lambda s: (s["active"] or "").startswith("review-"))
                # A has already finished capture; final validation must remove it.
                assert state(a)["active"] is None
                give_back(a)
            finally:
                os.kill(worker_b, signal.SIGCONT)
            raced_after = pending.result(timeout=45)
    finally:
        try:
            os.kill(worker_b, signal.SIGCONT)
        except ProcessLookupError:
            pass
    assert not raced_after["complete"] and "review" not in raced_after["left"] and "review" in raced_after["right"]
    assert "Control changed" in raced_after["left"]["error"]
    kept_b = lib.root / "race-B.patch"
    lib.rpc(None, "export", session=b["session"], version=state(b)["version"], review=raced_after["right"]["review"]["review"], path=str(kept_b))
    assert "+B captured result" in kept_b.read_text() and "newer A" not in kept_b.read_text()
    take(a)
    delayed = compare_rpc()
    assert delayed["complete"]
    give_back(a)
    ui("present_comparison", captured=delayed)
    late_view = modal("Save B patch…")
    late_text = "\n".join(late_view["text"])
    assert "Comparison incomplete" in late_text and "+B captured result" in late_text
    assert "+newer A" not in late_text and a["session"] not in late_text
    ui("answer", window=late_view["window"], button="Save A patch…", denied=True)
    answer("Close")
    take(a)
    print("PASS: final validation removes already captured A after handback; deferred native presentation also redacts A and preserves B", flush=True)

    current = state(b)
    lib.rpc(None, "end", session=b["session"], version=current["version"])
    # Check compatibility through the actual broker, including clients with the
    # same display name/project, a different approved tree and no baseline.
    (source / "choice.txt").write_text("different baseline\n")
    changed = cli_json("project", "preview", source, "WORKTREE")["baseline"]
    cli_json("project", "save", source, "WORKTREE", changed)
    (source / "choice.txt").write_text("personal unsaved-to-git edit\n")
    for index, base in enumerate([baseline, changed, None]):
        other_key = lib.root / f"other-{index}.key"
        cli_json("workspace", "pair", "Same harness", "native-compare", other_key, *([base] if base else []))
        other = lib.rpc(other_key, "acquire", project="native-compare", request_id="other", conversation="same-chat", profile="offline", ttl_seconds=120)
        other = until(lambda: lib.rpc(other_key, "reconnect", session=other["session"], run=other["run"])["workspace"], lambda s: s["phase"] not in ("queued", "preparing"))
        assert other["phase"] == "ready"
        other = lib.rpc(None, "take", session=other["session"], version=other["version"])
        error = lib.rpc(None, "compare", left=a["session"], left_version=state(a)["version"], right=other["session"], right_version=other["version"], denied=True)
        assert "same approved project" in error
        lib.rpc(None, "end", session=other["session"], version=other["version"])
    print("PASS: broker rejects foreign-client comparisons with identical, different and missing baselines", flush=True)

    press(a, "review")
    answer("Save patch…")
    native_panel = until(ui, lambda v: v["modal"] and v["modal"].get("save_panel"))["modal"]
    assert native_panel["save_panel"]["name"] == f"workspace-{a['session'][:8]}.patch"
    print("PASS: Save patch opens the real macOS chooser. Chooser acceptance/cancellation is NOT verified on this locked host.", flush=True)
    for s in (a,):
        current = state(s)
        lib.rpc(None, "end", session=s["session"], version=current["version"])
    assert (source / "choice.txt").read_text() == "personal unsaved-to-git edit\n"
    assert not list(chosen.parent.glob(".deskvm-export-*"))
    # No VMs remain. Terminate only this fixture's UI, since the locked-host
    # native chooser needs real user input before an ordinary quit can finish.
    lib.stop(crash=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-native-compare-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            check(lib)
        finally:
            failed = __import__("sys").exc_info()[0] is not None
            try:
                lib.stop()
            except Exception:
                if lib.process is not None and lib.process.poll() is None:
                    lib.process.kill()
                    lib.process.wait(timeout=15)
                if not failed:
                    raise
            finally:
                lib.log.close()
