#!/usr/bin/env python3
"""Build and validate offline clean app forks on a disposable APFS root."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time


def check(binary, image, root):
    cache = root / ".cache"
    cache.mkdir()
    source = cache / "deskvm-debian13-desktop-v2-arm64.qcow2"
    subprocess.run(["cp", "-c", image, source], check=True)
    env = dict(os.environ, DESKVM_ROOT=str(root), HOME=str(root))

    def cli(*args, fail=False):
        p = subprocess.run([binary, *args], env=env, stdin=subprocess.DEVNULL, capture_output=True,
                           text=True, timeout=210)
        assert (p.returncode != 0) == fail, (args, p.stdout, p.stderr)
        return p.stderr if fail else p.stdout.strip()

    def build(name):
        started = time.monotonic()
        link = Path(cli("personal", "browser", name, "Test " + name))
        assert root in link.parents and link.is_dir()
        return round(time.monotonic() - started, 3)

    def base(kind):
        folder = cache / f"prepared-app-{kind}-v1"
        disks = list(folder.glob("*/disk"))
        assert len(disks) == 1
        disk, = disks
        assert not disk.stat().st_mode & 0o222
        assert not list(folder.glob("build-*"))
        assert {p.name for p in disk.parent.iterdir()} == {"disk", "receipt.json"}
        receipt = json.loads((disk.parent / "receipt.json").read_text())
        assert receipt["recipe"] == disk.parent.name
        assert receipt["identity"]["ino"] == disk.stat().st_ino
        return disk

    with ThreadPoolExecutor(2) as pool:
        print("Concurrent cold creates (seconds)", list(pool.map(build, ("one", "two"))))
    desktop = base("desktop")
    browser = base("firefox")
    assert not desktop.samefile(browser)
    initial = browser.stat()
    print("Warm create including shortcut (seconds)", build("three"))
    assert base("firefox").stat().st_ino == initial.st_ino
    assert browser.stat().st_mtime_ns == initial.st_mtime_ns
    profile = root / "shell.json"
    profile.write_text(cli("profile", "terminal", "Command line"))
    pin = cli("profile", "review", profile).split()[-1]
    cli("profile", "add", profile, pin)
    cli("profile", "create", "shell", pin)
    workspaces = json.loads(cli("workspaces", "list"))
    assert not workspaces["live"]
    workspace, = [r for r in workspaces["workspaces"] if r["id"] == pin]
    assert workspace["saved"] and len(workspace["instances"]) == 1
    new = json.loads(cli("api","workspaces", "new", "shell2", pin))
    assert new["exit_code"]==0 and new["output"]["instance"]=="shell2"
    cli("workspaces","new","shell2", pin,fail=True)
    cli("workspaces","new","wrong", "0"*64,fail=True)
    assert not (root/"wrong").exists()
    cli("profile","remove",pin)
    definition=json.loads(cli("workspaces","show",pin))
    assert not definition["saved"]
    one,two=definition["instances"]
    assert one["run"]!=two["run"] and {one["id"],two["id"]}=={"shell","shell2"}
    assert not (root/"shell/disk").samefile(root/"shell2/disk")
    cli("workspaces","new","shell3",pin)
    print("PASS same definition, independent instances and offline owner API after profile removal")
    assert desktop.samefile(base("desktop"))
    vms = [root / n for n in ("one", "two", "three", "shell")]
    for name in ("machine-id", "ssh_key.pub", "seed.iso"):
        assert len({(d / name).read_bytes() for d in vms}) == len(vms)
    disks = [v / "disk" for v in vms] + [browser, desktop]
    assert len({d.stat().st_ino for d in disks}) == len(disks)
    assert [(d / ".first-app").read_text() for d in vms] == ["firefox"] * 3 + ["foot"]
    # No VM has booted. Mutate a single throwaway copy and verify that
    # neither its siblings nor the two read-only sources can observe it.
    marker = b"DESKVM-DISK-TEST"
    before = [d.open("rb").read(len(marker)) for d in disks]
    assert marker not in before
    with disks[0].open("r+b") as fp:
        fp.write(marker)
    assert [d.open("rb").read(len(marker)) for d in disks] == [marker] + before[1:]
    print("PASS one clean base per kind, private disks, first-use markers and unique identities")
    browser.chmod(0o600)
    with browser.open("r+b") as fp:
        fp.write(marker)
    error = cli("personal", "browser", "bad", "Bad", fail=True)
    assert "checksum changed" in error and not (root / "bad").exists(), error
    assert disks[1].open("rb").read(len(marker)) == before[1]
    source.write_bytes(b"invalid replacement")
    error = cli("personal", "browser", "changed", "Changed", fail=True)
    assert "SHA-256" in error and not (root / "changed").exists(), error
    print("PASS corrupted prepared disk and replaced Debian input rejected, previous VMs preserved")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--image", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix="prepared-app-") as tmp:
        check(args.binary.resolve(), args.image.resolve(), Path(tmp))
