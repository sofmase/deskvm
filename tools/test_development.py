"""Exercise the Development copy without an account, network, GUI or VM."""
import argparse
import gzip
import json
import os
from pathlib import Path
import subprocess
import tempfile


def sample(repo):
    repo.mkdir(parents=True)
    (repo / "file").write_text(repo.name)
    (repo / "link").symlink_to("file")
    for args in (["init", "-q"], ["add", "."]):
        git(repo, *args)
    git(repo, "commit", "-qm", "first")
    (repo / "file").write_text("local edit")
    (repo / ".env").write_text("untracked fixture")


def git(repo, *args):
    subprocess.run(["/usr/bin/git", "-C", repo, "-c", "user.name=Fixture",
                    "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false",
                    *args], check=True, capture_output=True)


def check(binary, root):
    a, b, c = root / "front end", root / "api", root / "sibling" / "API"
    for path in (a, b, c):
        sample(path)
    store = root / "library" / ".project-baselines"

    def cli(*args, deny=False):
        reply = subprocess.run([binary, *args], env=dict(os.environ, DESKVM_ROOT=str(store.parent)),
                               capture_output=True, text=True, timeout=20)
        if deny:
            assert reply.returncode, args
            return
        assert reply.returncode == 0, reply.stderr
        obj = json.loads(reply.stdout)
        if args[0] == "api":
            assert obj["exit_code"] == 0, obj
            return obj["output"]
        return obj

    def preview(*roots, **kwargs):
        return cli("project", "bundle-preview", *roots, **kwargs)

    first = preview(a, b)
    assert cli("api", "project", "bundle-preview", b, a) == first
    assert [f["path"] for f in first["files"]] == ["api/file", "front end/file"]
    assert len(first["skipped"]) == 2 and len(first["sources"]) == 2
    assert not store.exists()
    sub = a / "sub"
    sub.mkdir()
    for invalid in ([], [a] * 13, [a, a], [b, c], [sub], [root]):
        preview(*invalid, deny=True)
    git(b, "commit", "-qm", "new revision", "--allow-empty")
    old = first["baseline"]
    cli("project", "bundle-save", old, a, b, deny=True)
    assert not store.exists()
    pin = preview(b, a)["baseline"]
    assert pin != old
    cli("project", "bundle-save", pin, a, deny=True)
    assert cli("api", "project", "bundle-save", pin, a, b)["baseline"] == pin
    packed, = (p for p in store.rglob("*") if p.is_file())
    raw = gzip.decompress(packed.read_bytes())
    assert raw.startswith(b"DVMBASE1") and b"api/file" in raw and b"front end/file" in raw
    assert all(s not in raw for s in (b"local edit", b"untracked fixture", b".git", b"link"))
    print("PASS Development: reviewed commits, changed pin, duplicate names, exclusions, owner API")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    with tempfile.TemporaryDirectory(prefix="dvm-dev-") as tmp:
        check(parser.parse_args().binary.resolve(), Path(tmp))
