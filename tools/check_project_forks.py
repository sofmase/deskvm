"""Real-VM exercise for copy-on-write Debian guests from one reviewed Git tree."""
import json
from pathlib import Path
import subprocess
import time


def check(lib):
    project = lib.root / "sample"
    project.mkdir()
    def git(*args):
        subprocess.run(["git","-C",project,*args],capture_output=True,check=True)
    git("init", "--quiet")
    data = bytes(range(256)) * 16
    (project/"hello").write_text("baseline\n")
    (project/"private").write_text("exclude this tracked file\n")
    (project/"binary").write_bytes(data)
    (project/"script").write_text("#!/bin/sh\necho prepared\n")
    (project/"script").chmod(0o755)
    (project/"link").symlink_to("private")
    git("add","--","hello","private","binary","script","link")
    git("-c","user.name=Fixture","-c","user.email=fixture@example.invalid","-c","commit.gpgsign=false",
        "commit","--quiet","-m","Fixture")
    (project/"hello").write_text("uncommitted personal edit\n")
    (project/"local-only").write_text("untracked\n")

    def cmd(*args):
        result = lib.cli(*args)
        result.check_returncode()
        return json.loads(result.stdout)
    all_files = cmd("project","preview",project,"HEAD")
    assert all_files["skipped"] == ["link"]
    dirty=cmd("project","preview",project,"WORKTREE")
    assert "local-only" not in {f["path"] for f in dirty["files"]}
    chosen_dirty=cmd("project","preview",project,"WORKTREE","hello","local-only")
    assert {f["path"] for f in chosen_dirty["files"]} == {"hello","local-only"}
    assert chosen_dirty["baseline"] != all_files["baseline"]
    (project/"local-only").write_text("new edit")
    assert lib.cli("project","save",project,"WORKTREE",chosen_dirty["baseline"],"hello","local-only").returncode
    selected = ["hello","script","binary"]
    review = cmd("project","preview",project,"HEAD",*selected)
    assert {f["path"] for f in review["files"]} == set(selected)
    assert lib.cli("project","save",project,"HEAD",review["baseline"]).returncode != 0
    saved = cmd("project","save",project,"HEAD",review["baseline"],*selected)
    assert review == saved
    key = lib.root / "project.key"
    cmd("workspace","pair","Build agent","sample",key,saved["baseline"])

    def wait_ready(s):
        deadline = time.monotonic() + 75
        while s["phase"] == "preparing" and time.monotonic() < deadline:
            time.sleep(.15)
            s = lib.rpc(key,"reconnect",session=s["session"],run=s["run"])["workspace"]
        assert s["phase"] == "ready", s
        return s

    acquire = dict(request_id="original",conversation="source-chat",ttl_seconds=180,project="sample",profile="offline")
    parent=wait_ready(lib.rpc(key,"acquire",**acquire))
    def run(s,op,script):
        result = lib.rpc(key,"exec",session=s["session"],run=s["run"],version=s["version"],
                         operation=op,argv=["sh","-c",script],timeout=15)
        assert result["exit_code"]==0,result
        return result["stdout"]
    assert run(parent,"check","test ! -e .git && test ! -e private && test ! -e local-only && cat hello && ./script")=="baseline\nprepared\n"
    run(parent,"change","echo parent > hello")
    source = {k:parent[k] for k in ("session","run","version")}
    request=dict(acquire,request_id="fork-a",conversation="fork-chat",from_baseline_of=source)
    child=wait_ready(lib.rpc(key,"acquire",**request))
    assert child["parent"]==parent["session"] and child["baseline"]==parent["baseline"]==review["baseline"]
    assert child["expires"]<=parent["expires"]
    assert lib.rpc(key,"acquire",**request)["session"]==child["session"]
    assert run(child,"check","cat hello && sha256sum binary").startswith("baseline\n")
    run(child,"change","echo child > hello")
    assert run(parent,"verify","cat hello")=="parent\n"
    assert (project/"hello").read_text()=="uncommitted personal edit\n"
    run(child,"extra","chmod -x script; rm binary; printf 'new file' > 'new name'; printf '\\000\\377' > blob")
    h=lib.rpc(None,"take",session=child["session"],version=child["version"])
    reviewed=lib.rpc(None,"review",session=h["session"],version=h["version"])
    assert set(reviewed["files"])=={"hello","script","binary","blob","new name"},reviewed["files"]
    patch=lib.root/"chosen.patch"
    fields=dict(session=h["session"],version=h["version"],path=str(patch))
    assert "differs" in lib.rpc(None,"export",denied=True,review="incorrect",**fields)
    assert not patch.exists()
    result=lib.rpc(None,"export",review=reviewed["review"],**fields)
    assert result["bytes"]==patch.stat().st_size
    assert lib.rpc(None,"export",denied=True,review=reviewed["review"],**fields)
    # Check applicability in a fresh fixture clone. Never apply to the source working tree.
    target=lib.root/"verify-patch"
    subprocess.run(["git","clone","-q","--no-local",project,target],check=True)
    subprocess.run(["git","-C",target,"apply","--check",patch],check=True)
    subprocess.run(["git","-C",target,"apply",patch],check=True)
    assert (target/"hello").read_text()=="child\n" and not (target/"binary").exists()
    assert (target/"blob").read_bytes()==bytes([0,255]) and (target/"new name").read_bytes()==b"new file"
    assert not ((target/"script").stat().st_mode & 0o111)
    assert (project/"hello").read_text()=="uncommitted personal edit\n"
    child=lib.rpc(None,"return",session=h["session"],version=h["version"],note="Patch verified")
    assert "Control" in lib.rpc(None,"export",denied=True,review=reviewed["review"],**fields)
    print("PASS: reviewed export reproduced binary changes, deletion, filename with a space and executable mode in a fresh checkout",flush=True)
    for s in [child,parent]:
        lib.rpc(key,"release",session=s["session"],run=s["run"],version=s["version"])
    print("PASS: reviewed Git selection, omitted files, preserved personal edits, verified import, independent baseline fork and bounded expiry",flush=True)
