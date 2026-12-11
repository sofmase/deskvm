"""One-slot project comparison with durable owner-only results and real Debian guests."""
from workspace_ui_navigation import reveal
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import tempfile
import threading
import time

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def check(lib):
    def cli(*args):
        p = lib.cli(*args)
        p.check_returncode()
        return json.loads(p.stdout)

    def sql(statement, parameters=()):
        with sqlite3.connect(lib.root / ".workspaces/workspaces.sqlite") as db:
            return db.execute(statement, parameters).fetchall()

    source = lib.root / "source"
    source.mkdir()
    (source / "choice.txt").write_text("baseline\n")
    (source / "binary").write_bytes(bytes(range(256)))

    def git(path, *args):
        subprocess.run(["git", "-C", path, *args], check=True, capture_output=True)

    git(source, "init", "-q")
    git(source, "add", ".")
    git(source, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "baseline")
    (source / "choice.txt").write_text("personal working edit\n")
    baseline = cli("project", "preview", source, "HEAD")["baseline"]
    cli("project", "save", source, "HEAD", baseline)
    key = lib.root / "client.key"
    client = cli("workspace", "pair", "Harness", "consecutive", key, baseline)["client"]
    lib.rpc(None, "capacity", limits={"max_vms": 1, "memory_gib": 2})

    def acquire(name):
        return lib.rpc(key, "acquire", request_id=name, conversation=name, project="consecutive", profile="offline", ttl_seconds=600)

    def state(s):
        return next(x for x in lib.rpc(None, "activity") if x["session"] == s["session"])

    def ready(s):
        result = until(lambda: state(s), lambda x: x["phase"] not in ("queued", "preparing"))
        assert result["phase"] == "ready", result
        return result

    def human(s):
        s = state(s)
        return lib.rpc(None, "take", session=s["session"], version=s["version"])

    def command(s, op, script, owner=False, denied=False):
        s = state(s)
        args = dict(session=s["session"], version=s["version"], operation=op, argv=["sh", "-c", script], timeout=15)
        if not owner:
            args["run"] = s["run"]
        return lib.rpc(None if owner else key, "exec", denied=denied, **args)

    def capture(s):
        s = state(s)
        return lib.rpc(None, "review", session=s["session"], version=s["version"])

    def finish_args(s, review):
        return dict(session=s["session"], version=s["version"], capture=review["capture"], review=review["review"], retention_seconds=3600)

    def finish(s, review, **kwargs):
        return lib.rpc(None, "finalize", **finish_args(s, review), **kwargs)

    def ui(action="inspect", **fields):
        result = cli("workspace-ui", json.dumps(dict(action=action, **fields)))
        assert result["ok"], result
        return result["result"]

    def modal(button):
        return until(ui, lambda x: x["modal"] and button in x["modal"]["buttons"])["modal"]

    def answer(button):
        dialog = modal(button)
        ui("answer", window=dialog["window"], button=button)

    def press(s, action):
        reveal(ui, action, s)
        choices = until(ui, lambda x: any(a["session"] == s and a["action"] == action and a["enabled"] for a in x["actions"]))
        item = next(a for a in choices["actions"] if a["session"] == s and a["action"] == action and a["enabled"])
        ui("press", tag=item["tag"])

    a = ready(acquire("approach-a"))
    b = acquire("approach-b")
    assert state(b)["phase"] == "queued"
    assert command(a, "a-check", "printf 'A private result\\n' > choice.txt; exit 7")["exit_code"] == 7
    markers=["Private review notice for A","Private latest status for A"]
    for revision, task, summary, notice in [(1,"ready_for_review",markers[0],1),(2,"working",markers[1],None)]:
        lib.rpc(key,"report_task",session=a["session"],run=a["run"],version=a["version"],
                revision=revision,state=task,summary=summary,review_revision=notice)
    a = human(a)
    first = capture(a)
    second = capture(a)
    assert first["review"] == second["review"] and first["capture"] != second["capture"]
    assert "capture differs" in finish(a, first, denied=True)
    assert state(a)["phase"] == "ready" and state(b)["phase"] == "queued"
    lib.cli("activity").check_returncode()
    press(a["session"], "review")
    dialog = modal("Keep reviewed result & stop…")
    assert "Later changes and browser/runtime state will be discarded" in "\n".join(dialog["text"])
    answer("Keep reviewed result & stop…")
    dialog = modal("Keep result & stop")
    assert "cannot resume" in "\n".join(dialog["text"])
    answer("Cancel")
    assert state(a)["phase"] == "ready" and state(b)["phase"] == "queued"

    press(a["session"], "review")
    answer("Keep reviewed result & stop…")
    dialog = modal("Keep result & stop")
    ui("field", window=dialog["window"], tag=2401, choice=0)
    answer("Keep result & stop")
    assert "Result kept" in "\n".join(modal("OK")["text"])
    answer("OK")
    assert state(a)["phase"] == "finalized"
    b = ready(b)
    assert not (lib.root / ".workspaces" / a["session"]).exists()
    kept = lib.rpc(None, "saved_results")
    assert len(kept) == 1 and "patch" not in kept[0]["review"]
    aid = kept[0]["saved_result"]
    afull = lib.rpc(None, "saved_result", result=aid)
    assert all(marker not in json.dumps([kept,afull]) for marker in markers)
    assert "+A private result" in afull["review"]["patch"]
    assert afull["last_harness_result"]["exit_code"] == 7
    assert afull["workspace"]["run"] == a["run"]
    final_args_a = finish_args(a, afull["review"])
    assert lib.rpc(None, "finalize", **final_args_a)["result"] == aid
    assert lib.rpc(key, "release", session=a["session"], run=a["run"], version=a["version"])["phase"] == "finalized"
    assert "A private result" not in json.dumps(lib.rpc(key, "reconnect", session=a["session"], run=a["run"]))
    for action in ("saved_results", "saved_result", "finalize"):
        rejected = lib.cli("workspace", "call", key, data={"action": action, "result": aid})
        assert rejected.returncode, rejected.stdout
    assert "ready" in command(a, "late", "true", owner=True, denied=True) or state(a)["phase"] == "finalized"
    print("PASS: native cancel preserves A and queue; keeping exact A frees the sole slot for B, records provenance and denies harness access to saved content", flush=True)

    assert command(b, "b-check", "printf 'B selected result\\n' > choice.txt; printf '\\000\\377' > binary; printf 'only B' > new-file")["exit_code"] == 0
    b = human(b)
    breview = capture(b)
    with ThreadPoolExecutor(max_workers=1) as pool:
        busy = pool.submit(command, b, "busy-before-finalize", "sleep 1", True)
        until(lambda: state(b), lambda s: s["active"] == "busy-before-finalize")
        assert "in progress" in finish(b, breview, denied=True)
        assert busy.result(timeout=20)["exit_code"] == 0
    # Explicitly keep a displayed capture even if later guest files have changed.
    command(b, "later-edit", "printf 'later discarded edit\\n' > choice.txt", owner=True)
    # Force only this fixture's working-disk cleanup to fail after the result commit.
    diskdir = lib.root / ".workspaces" / b["session"]
    diskdir.chmod(0o500)
    try:
        bkept = finish(b, breview)
        assert bkept["cleanup_pending"], bkept
        lib.stop(crash=True)
    finally:
        diskdir.chmod(0o700)
    lib.start()
    until(lambda: diskdir.exists(), lambda x: not x)
    bid = bkept["result"]
    assert state(b)["phase"] == "finalized"
    assert finish(b, breview)["result"] == bid
    assert "different parameters" in lib.rpc(None, "finalize", **dict(finish_args(b, breview), retention_seconds=7200), denied=True)
    lib.rpc(None, "revoke", client=client)
    retained_after_revocation=[lib.rpc(None,"saved_results"),lib.rpc(None,"saved_result",result=aid)]
    assert all(marker not in json.dumps(retained_after_revocation) for marker in markers)
    comparison = lib.rpc(None, "compare_saved", left=aid, right=bid)
    assert comparison["complete"] and "+B selected result" in comparison["right"]["review"]["patch"]
    assert "later discarded edit" not in comparison["right"]["review"]["patch"]
    assert "distinct" in lib.rpc(None, "compare_saved", left=aid, right=aid, denied=True)
    lib.cli("activity").check_returncode()
    press("", "saved_results")
    select = modal("Compare A and B")
    ui("field", window=select["window"], tag=2402, choice=1)
    ui("field", window=select["window"], tag=2403, choice=0)
    answer("Compare A and B")
    view = modal("Save B patch…")
    text = "\n".join(view["text"])
    assert "+A private result" in text and "+B selected result" in text
    assert "a-check · exited · exit 7" in text and "b-check · exited · exit 0" in text
    assert "Kept until" in text
    answer("Close")
    output = lib.root / "chosen.patch"
    exported = lib.rpc(None, "export_result", result=bid, review=breview["review"], path=str(output))
    assert exported["bytes"] == output.stat().st_size
    applied = lib.root / "applied"
    subprocess.run(["git", "clone", "-q", "--no-local", source, applied], check=True)
    git(applied, "apply", "--check", output)
    git(applied, "apply", output)
    assert (applied / "choice.txt").read_text() == "B selected result\n"
    assert (applied / "binary").read_bytes() == bytes([0, 255])
    assert (applied / "new-file").read_text() == "only B"
    assert (source / "choice.txt").read_text() == "personal working edit\n"
    lib.rpc(None, "export_result", result=bid, review=breview["review"], path=str(output), denied=True)
    print("PASS: capture survives VM cleanup failure, broker crash/restart and revocation; native saved comparison and selected binary patch export work with zero live VMs", flush=True)

    # Expire A between response and deferred native presentation; preserve B.
    sql("UPDATE saved_reviews SET expires=unixepoch()-1 WHERE id=?", (aid,))
    ui("present_comparison", captured=comparison)
    view = modal("Save B patch…")
    text = "\n".join(view["text"])
    assert "Comparison incomplete" in text and "+B selected result" in text
    assert "A private result" not in text and a["session"] not in text
    answer("Close")
    assert lib.rpc(None, "finalize", **final_args_a)["state"] == "expired"
    lib.rpc(None, "export_result", result=aid, review=afull["review"]["review"], path=str(lib.root / "expired.patch"), denied=True)
    assert not (lib.root / "expired.patch").exists()
    press("", "saved_results")
    answer("Review A")
    view = modal("Save patch…")
    assert "+B selected result" in "\n".join(view["text"])
    answer("Close")
    press("", "saved_results")
    answer("Delete A…")
    answer("Delete result")
    until(lambda: lib.rpc(None, "saved_results"), lambda rows: not rows)
    assert finish(b, breview)["state"] == "deleted"
    assert sql("SELECT body FROM saved_reviews WHERE id IN (?,?)", (aid, bid)) == [(None,), (None,)]
    print("PASS: deferred presentation redacts expired A only; native review/delete, retention deadlines and tombstone retries never restore removed content", flush=True)

    # New independent pairing for races, after prior pairing has been revoked.
    key = lib.root / "races.key"
    client = cli("workspace", "pair", "Harness", "consecutive", key, baseline)["client"]
    for index, competing in enumerate(("end", "exec", "review", "return", "revoke")):
        s = human(ready(acquire(f"race-{index}")))
        command(s, "private", "printf race-result > choice.txt", owner=True)
        r = capture(s)
        barrier = threading.Barrier(2)

        def race(action):
            barrier.wait(timeout=10)
            if action == "finalize":
                p = lib.cli("workspace", "owner", data=dict(action="finalize", **finish_args(s, r)))
            else:
                data = dict(action=action, session=s["session"], version=s["version"])
                if action == "exec":
                    data.update(operation="competing", argv=["sh", "-c", "printf late > choice.txt"], timeout=10)
                if action == "return":
                    data["note"] = "Continue"
                if action == "revoke":
                    data = dict(action="revoke", client=client)
                p = lib.cli("workspace", "owner", data=data)
            return p.returncode, json.loads(p.stdout)

        with ThreadPoolExecutor(max_workers=2) as pool:
            f = pool.submit(race, "finalize")
            other = pool.submit(race, competing)
            final, raced = f.result(timeout=40), other.result(timeout=40)
        if final[0] == 0:
            saved = lib.rpc(None, "saved_result", result=final[1]["result"]["result"])
            assert "race-result" in saved["review"]["patch"] and "late" not in saved["review"]["patch"]
            assert state(s)["phase"] == "finalized"
            # Revoke may complete after finalization; other actions require the old live lease.
            assert competing in ("revoke", "exec") or raced[0] != 0
        else:
            assert raced[0] == 0, (competing, final, raced)
            assert not sql("SELECT id FROM saved_reviews WHERE session=?", (s["session"],))
            current = state(s)
            if current["phase"] not in ("ended", "expired"):
                lib.rpc(None, "end", session=s["session"], version=current["version"])
    print("PASS: finalization races with End, commands, replacement capture, handback and revocation preserve an exact result or the competing action", flush=True)
    assert not list(lib.root.glob(".deskvm-export-*"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-saved-results-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            check(lib)
        finally:
            try:
                lib.stop()
            finally:
                if lib.process is not None and lib.process.poll() is None:
                    lib.process.kill()
                    lib.process.wait(timeout=15)
                lib.log.close()
