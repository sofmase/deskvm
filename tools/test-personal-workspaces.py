#!/usr/bin/env python3
"""Check a built app and optionally create two stopped VMs with an existing Debian image."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def check(app, image, root):
    env = dict(os.environ, DESKVM_ROOT=str(root))

    def cli(*args, fail=False):
        result = subprocess.run([app, *args], capture_output=True, text=True, env=env, timeout=180)
        assert (result.returncode != 0) == fail, (args, result.stdout, result.stderr)
        return result.stdout

    assert not cli("list").strip()
    assert json.loads(cli("personal", "list")) == []
    body = cli("skill", "show")
    skills = root / "skills"
    path = Path(cli("skill", "install", "--dir", skills).strip().removeprefix("Installed "))
    assert path == skills / "deskvm" / "SKILL.md"
    assert body.strip() == path.read_text().strip()
    assert "deskvm personal vaults NAME" in body
    assert "vaults" in cli("personal", "help")
    cli("personal", "vaults", "missing", fail=True)
    cli("personal", "vaults", "first", "unexpected", fail=True)
    cli("skill", "install", "--dir", skills)
    path.write_text("personal edits")
    cli("skill", "install", "--dir", skills, fail=True)
    assert path.read_text() == "personal edits"
    assert json.loads(cli("api", "profile", "list"))["output"] == []
    assert json.loads(cli("profile", "list")) == []
    profile = root / "profile.json"
    profile.write_text(cli("profile", "browser", "Admin", "gitlab.example.org"))
    old = profile.read_text()
    assert "guidance" not in json.loads(old)
    enriched = cli("profile", "describe", profile, "Account updates", "Admin request", "Sign out")
    assert json.loads(enriched)["guidance"]["use_when"] == "Admin request"
    profile.write_text(enriched)
    ident = cli("profile", "review", profile).split()[-1]
    assert len(ident) == 64
    profile.write_text(old)
    cli("profile", "add", profile, ident, fail=True)
    profile.write_text(enriched)
    for _ in range(2):
        assert cli("profile", "add", profile, ident).strip() == ident
    assert "Sign out" in cli("profile", "show", ident)
    assert cli("profile", "export", ident) == enriched
    assert [x["sha256"] for x in json.loads(cli("profile", "list"))] == [ident]
    cli("profile", "show", "../bad", fail=True)
    cli("profile", "describe", profile, "bad", "x", "", fail=True)
    cli("profile", "remove", ident)
    cli("profile", "create", "absent", ident, fail=True)
    assert not (root / "absent").exists()
    template = root / "browser.json"
    definition = cli("personal", "template", "browser", "Admin", "gitlab.example.org")
    template.write_text(definition)
    pin = cli("personal", "review", template).split()[-1]
    for value in [dict(json.loads(definition), revision=2), dict(json.loads(definition), key="synthetic")]:
        template.write_text(json.dumps(value))
        cli("personal", "create", "first", template, pin, fail=True)
        assert not (root / "first").exists()
    template.write_text(json.dumps(dict(json.loads(definition), vault="synthetic")))
    cli("personal", "review", template, fail=True)
    template.write_text(definition)
    check = json.loads(cli("personal", "template", "check", "Monitor", "monitor", "staging"))
    assert check["check"] == {"share": "staging", "alias": "monitor"}
    cli("personal", "browser", "first", "Admin", "https://example.org/?private", fail=True)
    cache = root / ".cache"
    cache.mkdir(exist_ok=True)
    dest = cache / "deskvm-debian13-desktop-v2-arm64.qcow2"
    dest.write_text("invalid image")
    cli("personal", "create", "first", template, pin, fail=True)
    assert not (root / "first").exists()
    if not image:
        return
    dest.unlink()
    subprocess.run(["cp", "-c", image, dest], check=True)
    for name, label in [("first", "Admin"), ("second", "Admin (2)")]:
        if name == "second":
            cli("profile", "add", template, pin)
            link = Path(cli("profile", "create", name, pin).strip())
            cli("profile", "remove", pin)
        else:
            link = Path(cli("personal", "create", name, template, pin).strip())
        assert link.name == label + ".app" and root in link.parents
        assert Path(cli("personal", "shortcut", name).strip()) == link
        assert cli("personal", "export", name) == definition
        subprocess.run(["codesign", "--verify", "--strict", link], check=True)
        config = (root / name / "vm.conf").read_text().splitlines()
        assert {"autoforward=0", "shares=", "overlay=", "autostart=0"}.issubset(config)
        cli("export", name, root / "bad.deskvm", fail=True)
    for file in ("machine-id", "ssh_key.pub"):
        assert (root / "first" / file).read_bytes() != (root / "second" / file).read_bytes()
    rows = json.loads(cli("personal", "list"))
    assert {r["name"] for r in rows} == {"first", "second"}
    assert all(r["current_image"] and r["revision"] == 1 for r in rows)
    revision = root / "revision.json"
    revision.write_text(cli("personal", "revise", "first"))
    assert json.loads(revision.read_text())["revision"] == 2
    changed = cli("personal", "compare", "first", revision)
    assert "revision" in changed and "Reviewed SHA-256" in changed
    cli("personal", "compare", "first", template, fail=True)
    cli("personal", "create", "third", revision, pin, fail=True)
    assert not (root / "third").exists()
    assert cli("personal", "export", "first") == definition
    (root / "second" / ".personal-v1").unlink()
    cli("personal", "status", "second", fail=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="deskvm executable in the built app")
    parser.add_argument("--image", type=Path, help="local Debian desktop qcow2 for stopped-VM checks")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dwp.", dir="/private/tmp") as tmp:
        check(args.app.resolve(), args.image, Path(tmp))
    print("Personal workspace checks passed.")
