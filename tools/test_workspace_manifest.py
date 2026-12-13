"""Isolated template, values, owner review, AppKit and real Linux smoke tests."""
import argparse
import copy
import json
import hashlib
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def check(lib):
    def cli(*args, deny=False):
        result = lib.cli(*args)
        if deny:
            assert result.returncode, args
            return
        assert not result.returncode, (args, result.stderr[:200])
        return json.loads(result.stdout)

    def manifest(*args, **kwargs):
        return cli("workspaces", "manifest", *args, **kwargs)

    root = lib.root
    examples = Path(__file__).resolve().parents[1] / "docs/examples/manifest"
    offline = manifest("render", examples/"workspace.json")
    assert offline["resolved"]["policy"]["outbound"] is None
    connected = manifest("render", examples/"workspace.json", examples/"values.json")
    assert connected["resolved"]["policy"]["vault_provider"] == "keeper"
    assert connected["resolved"]["policy"]["max_ttl_seconds"] == 600
    setup, values = root / "workspace.json", root / "values.json"
    repo = root / "source"
    repo.mkdir()
    (repo / "feature.txt").write_text("original")
    for args in (["init", "-q"], ["add", "."],
                 ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                  "commit", "-qm", "Initial"]):
        subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True)
    pin = cli("project", "preview", repo, "WORKTREE")["baseline"]
    cli("project", "save", repo, "WORKTREE", pin)
    m = manifest("init", "agent", "Feature")
    a = m["template"]["agent"]
    project = a["project"]
    project["ceiling"].update(lightweight=True, env={"APP_STAGE": "dev"})
    a["choices"] = {"APP_STAGE": ["dev", "test"]}
    setup.write_text(json.dumps(m))
    v = dict(name="task", profile="inspect", baseline=pin, cpus=1, memory_gib=1,
             max_ttl_seconds=300, env={"APP_STAGE": "test"})
    values.write_text(json.dumps(v))
    preview = manifest("render", setup, values)
    api = cli("api", "workspaces", "manifest", "render", setup, values)
    assert api["exit_code"] == 0 and api["output"] == preview
    p = preview["resolved"]["policy"]
    assert p["read_only"] and p["env"] == v["env"] and p["cpus"] == p["memory_gib"] == 1
    assert p["outbound"] is None and p["max_ttl_seconds"] == 300
    for change in (dict(profile="admin"), dict(cpus=3), dict(read_only=False),
                   dict(max_ttl_seconds=3601), dict(offline=False), dict(env={"PATH": "x"}),
                   dict(env={"APP_STAGE": "prod"}), dict(secret="synthetic"),
                   dict(vault_provider="keeper"), dict(baseline="x")):
        values.write_text(json.dumps({**v, **change}))
        manifest("render", setup, values, deny=True)
    values.write_text('{"name":"task","profile":"inspect","env":{"APP_STAGE":"dev","APP_STAGE":"test"}}')
    manifest("render", setup, values, deny=True)
    values.write_text(json.dumps(dict(v, name="other")))
    manifest("apply", setup, values, preview["sha256"], deny=True)
    values.write_text(json.dumps(v))
    changed = copy.deepcopy(m)
    changed["template"]["agent"]["project"]["name"] = "different"
    setup.write_text(json.dumps(changed))
    manifest("apply", setup, values, preview["sha256"], deny=True)
    assert not cli("workspace", "template", "list")
    setup.write_text(json.dumps(m))
    saved = manifest("apply", setup, values, preview["sha256"])
    assert not saved["granted"] and saved["profile"] == "inspect"
    assert len(cli("workspace", "template", "list")) == 1
    exported = manifest("show", saved["version"])
    assert exported["values"]["baseline"] == pin
    key = root / "project.key"
    cli("workspace", "template", "pair", saved["version"], "work", "Owner", "task", key, deny=True)
    assert not key.exists()
    print("PASS template, separate values, owner API, narrowed profile, duplicate and changed inputs denied")
    # No account, gateway, external host or real credential is contacted.
    direct = manifest("init", "agent", "Reports")
    route = "vault.deskvm.invalid/deskvm/v1/report"
    project = direct["template"]["agent"]["project"]
    project["ceiling"].update(vault_provider="keeper", outbound=dict(
        hosts=[route], local_vault=True, bindings=[dict(name="report", destination=route)],
        tools=[dict(argv=["python3", "report.py"], approval="ask",
                    direct=[dict(resource="report", env="APP_ACCESS")])]))
    project["profiles"][1]["https_hosts"] = [route]
    for provider in ("keeper", "bitwarden"):
        project["ceiling"]["vault_provider"] = provider
        setup.write_text(json.dumps(direct))
        r = manifest("render", setup)["resolved"]["policy"]
        assert r["vault_provider"] == provider and r["outbound"]["tools"][0]["approval"] == "ask"
        values.write_text(json.dumps(dict(name="narrow", profile="work", offline=True)))
        narrow = manifest("render", setup, values)["resolved"]["policy"]
        assert not narrow["outbound"] and "vault_provider" not in narrow
    for change in (dict(vault_provider="invented"), dict(env={"APP_ACCESS":"shadow"}),
                   dict(env={"APP_PASSWORD":"literal"}), dict(env={"LD_PRELOAD":"invalid"})):
        bad = copy.deepcopy(direct)
        bad["template"]["agent"]["project"]["ceiling"].update(change)
        setup.write_text(json.dumps(bad))
        manifest("render", setup, deny=True)
    print("PASS external references, provider pin, secret collisions, offline removal")
    t = manifest("init", "terminal", "Console")
    setup.write_text(json.dumps(t))
    values.write_text(json.dumps(dict(name="shell", cpus=1, memory_gib=2)))
    review = manifest("render", setup, values)
    applied = manifest("apply", setup, values, review["sha256"])
    row = manifest("show", applied["workspace"])
    assert row["template"]["app"]["cpus"] == 1
    manifest("apply", setup, values, review["sha256"], deny=True)
    print("PASS private instance created stopped, smaller VM, no replacement")
    lib.start()
    test_ui(lib)
    cli("workspace", "template", "pair", saved["version"], "inspect", "Owner", "task", key)
    api = lib.rpc(key, "workspace_profile", project="task")
    assert "APP_STAGE" not in json.dumps(api)
    assert not lib.rpc(None, "activity")
    run = lib.rpc(key, "acquire", request_id="one", conversation="test", project="task",
                  profile="offline", ttl_seconds=240)
    scope = {k: run[k] for k in ("session", "run")}
    live = until(lambda: lib.rpc(key, "reconnect", **scope)["workspace"],
                 lambda s: s["phase"] not in ("queued", "preparing"), seconds=100)
    assert live["phase"] == "ready", live["phase"]
    result = lib.rpc(key, "exec", **scope, version=1, operation="check",
                     argv=["sh", "-c", 'printf "%s:" "$APP_STAGE"; cat feature.txt; test ! -w feature.txt'], timeout=20)
    assert result["stdout"] == "test:original" and result["exit_code"] == 0, result
    assert lib.rpc(key, "release", **scope, version=1)["phase"] == "ended"
    print("PASS real Light guest, public value delivered, reviewed read-only files, scoped discovery and release")
    direct["values"].update(baseline=pin, name="reports")
    project["ceiling"].update(vault_provider="keeper", env={"APP_REGION": "local"})
    setup.write_text(json.dumps(direct))
    preview = manifest("render", setup)
    saved = manifest("apply", setup, preview["sha256"])
    key = root / "reports.key"
    grant = cli("workspace", "template", "pair", saved["version"], "work", "Owner", "reports", key)
    data = json.dumps(["deskvm.agent", grant["client"], "reports", None], separators=(",", ":"))
    owner = manifest("show", hashlib.sha256(data.encode()).hexdigest())
    assert owner["template"]["agent"]["project"]["ceiling"]["vault_provider"] == "keeper"
    assert "client_key" not in str(owner) and str(root) not in str(owner)
    run = lib.rpc(key, "acquire", request_id="two", conversation="test", project="reports",
                  profile="approved_https", ttl_seconds=300)
    scope = {k: run[k] for k in ("session", "run")}
    live = until(lambda: lib.rpc(key, "reconnect", **scope)["workspace"],
                 lambda s: s["phase"] not in ("queued", "preparing"), seconds=100)
    assert live["phase"] == "ready", live["detail"]
    result = lib.rpc(key, "exec", **scope, version=1, operation="region",
                     argv=["printenv", "APP_REGION"], timeout=20)
    assert result["stdout"] == "local\n", result
    lib.cli("personal", "vaults", "--run", scope["session"], "1").check_returncode()
    def dialog():
        return cli("workspace-ui", json.dumps(dict(action="inspect")))["result"]["modal"]
    picker = until(dialog, lambda d: d and "Keeper" in d["buttons"], seconds=8)
    assert not {"Bitwarden", "Use sample data"}.intersection(picker["buttons"])
    assert cli("workspace-ui", json.dumps(dict(action="answer", window=picker["window"], button="Cancel")))["ok"]
    assert not (root / "deskvm-vault").exists()
    assert lib.rpc(key, "release", **scope, version=1)["phase"] == "ended"
    print("PASS real standard guest, saved setup discovery and Keeper-only chooser canceled before sign-in")


def test_ui(lib):
    def ui(action="inspect", **fields):
        reply = json.loads(lib.cli("workspace-ui", json.dumps(dict(action=action, **fields))).stdout)
        assert reply["ok"], reply
        return reply["result"]

    def modal(button):
        return until(ui, lambda r: r["modal"] and button in r["modal"]["buttons"], seconds=8)["modal"]

    def answer(button):
        ui("answer", window=modal(button)["window"], button=button)

    lib.cli("personal", "manage").check_returncode()
    time.sleep(.4)
    ui("draft_setup")
    time.sleep(.4)
    ui("draft_setup")
    dialog = modal("Create draft")
    ui("field", window=dialog["window"], tag=2071, value="Project")
    answer("Create draft")
    review = modal("Values…")
    for i in [1, 2, 0]:
        ui("field", window=review["window"], tag=2060, choice=i)
        assert modal("Values…")["review_page"] == f"review-{i}"
    answer("Values…")
    instance = modal("Load values…")
    ui("field", window=instance["window"], tag=2080, value="feature-12")
    ui("field", window=instance["window"], tag=2090, choice=0)
    answer("Review changes")
    text = "\n".join(modal("Values…")["text"])
    assert "feature-12" in text and "Read-only copy" in text
    answer("Edit JSON…")
    assert "deskvm/v1" in "\n".join(modal("Review changes")["text"])
    answer("Cancel")
    answer("Close")
    print("PASS native draft, overview, code, resolved settings, profile and name edits, canceled before grant")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "template", "desktop-template"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-manifest-", dir="/private/tmp") as folder:
        lib = Library(args, Path(folder))
        home = lib.root / "home"
        home.mkdir()
        lib.env["HOME"] = str(home)
        subprocess.run(["cp", "-c", args.desktop_template,
                        lib.root / ".cache/deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
        try:
            check(lib)
        finally:
            if lib.process and lib.process.poll() is None:
                for row in lib.rpc(None, "activity"):
                    if row["phase"] not in ("ended", "expired", "finalized"):
                        lib.rpc(None, "end", session=row["session"], version=row["version"])
            lib.stop()
            lib.log.close()

