"""Measure real browser openings and check workspace disk attribution in a fresh owner root."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time


def wait(read, ready, timeout=100):
    start = time.monotonic()
    while time.monotonic()-start < timeout:
        value = read()
        if ready(value):
            return value
        time.sleep(.09)
    raise AssertionError("Timed out waiting for the isolated app: " + str(value)[:140])


def check(app, image, capture, root):
    env = dict(os.environ, HOME=str(root/"testhome"), DESKVM_ROOT=str(root))
    Path(env["HOME"]).mkdir()
    cache = root/".cache"
    cache.mkdir()
    subprocess.run(["cp", "-c", image, cache/"deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
    if capture:
        capture.mkdir(parents=True, exist_ok=True)

    def call(*args, fail=False):
        r = subprocess.run([app, *args], capture_output=True, env=env, timeout=220, text=True)
        assert bool(r.returncode) == fail, (args, r.stderr[:120])
        return r.stdout.strip()

    def ctl(text):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(12)
            s.connect(str(root/".deskvm.sock"))
            s.sendall((text+"\n").encode())
            s.shutdown(socket.SHUT_WR)
            return s.makefile().read().strip()

    def shot(name):
        if capture:
            time.sleep(.7)
            ctl("snap")
            shutil.copy(root/".snap-manager.png",capture/(name+".png"))

    def storage(vm):
        return json.loads(call("workspaces","storage",vm))

    def windows(vm):
        return ctl("apps "+vm)

    def open_browser(vm):
        start=time.monotonic()
        call("personal","open",vm)
        wait(lambda:windows(vm), lambda w: "Firefox" in w and "surface" in w)
        return round(time.monotonic()-start,3)

    def stop(vm):
        ctl("stop "+vm)
        wait(lambda:ctl("status "+vm),lambda s:"stopped" in s.lower(),45)

    t=time.monotonic()
    call("personal","browser","first","Research")
    print("Cold disk preparation",round(time.monotonic()-t,3))
    pin=storage("first")["workspace_id"]
    t=time.monotonic()
    call("workspaces","new","second",pin)
    print("Fresh instance creation",round(time.monotonic()-t,3))
    profile=root/"tools.json"
    profile.write_text(call("profile","terminal","Tools"))
    call("personal","create","shell",profile,call("profile","review",profile).split()[-1])
    first,second,shell=map(storage,["first","second","shell"])
    assert first["origin"]["kind"]=="firefox" and second["origin"]==first["origin"]
    assert first["origin"]["recipe"]==next((cache/"prepared-app-firefox-v1").glob("*/disk")).parent.name
    assert first["same_base"]==["second"] and second["same_base"]==["first"]
    assert first["parent_vm"] is None and shell["origin"]["kind"]=="desktop" and not shell["same_base"]
    assert (root/"first/machine-id").read_bytes()!=(root/"second/machine-id").read_bytes()
    assert (root/"first/ssh_key.pub").read_bytes()!=(root/"second/ssh_key.pub").read_bytes()
    snapshot=json.loads(call("api","workspaces","storage","second"))
    assert snapshot["exit_code"]==0 and snapshot["output"]["vm"]=="second"
    call("workspaces","storage","../missing",fail=True)
    print("PASS two clean forks, independent identities, exact base, separate terminal and owner API")
    print("Unopened disk", second["disk"])
    with (root/"trial.log").open("w") as log:
        process=subprocess.Popen([app,"gui","--from-mac-app"],env=env,cwd=root,stdout=log,stderr=log)
        try:
            wait(lambda:(root/".deskvm.sock").exists(),bool)
            call("personal","manage")
            shot("workspaces")
            ctl("select first")
            ctl("tab 2")
            shot("storage")
            print("Cold open to Firefox surface",open_browser("first"))
            stop("first")
            after=storage("first")["disk"]
            print("After first boot",after)
            if after["private_bytes"] is not None and second["disk"]["private_bytes"] is not None:
                assert 0<=second["disk"]["private_bytes"]<after["private_bytes"]<=after["allocated_bytes"]
            assert storage("second")["disk"]==second["disk"]
            assert "error" in ctl("workspace-warm second old").lower()
            assert "stopped" in ctl("status second").lower()
            start=time.monotonic()
            result=json.loads(call("api","workspaces","warm","second"))
            assert result["exit_code"]==0 and result["output"]["state"]=="starting",result
            wait(lambda:json.loads(call("workspaces","show",pin)),
                 lambda w:any(i["id"]=="second" and i["app_ready"] for i in w["instances"]))
            print("Background preparation",round(time.monotonic()-start,3))
            assert json.loads(call("workspaces","warm","second"))["state"]=="ready"
            assert "Firefox" not in windows("second")
            print("Prepared open to Firefox surface",open_browser("second"))
            assert "stopped" in ctl("status first").lower()
            assert "Firefox" not in windows("first")
            stop("second")
            print("PASS owner-selected preparation, no early Firefox, isolated warm and cold opens")
        finally:
            if process.poll() is None and (root/".deskvm.sock").exists():
                ctl("quit")
            process.wait(timeout=60)
    receipt=root/"second/.disk-origin-v1.json"
    receipt.write_bytes((root/"first/.disk-origin-v1.json").read_bytes())
    assert storage("second")["origin"]["kind"]=="unknown"
    receipt.unlink()
    assert storage("second")["origin"]["kind"]=="unknown"
    assert not storage("first")["same_base"]
    assert storage("first")["same_definition"]==["second"]
    assert not storage("shell")["same_definition"]
    print("PASS unrecorded and mismatched origins stay unknown")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",type=Path)
    parser.add_argument("--image",type=Path,required=True)
    parser.add_argument("--capture",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-origin-",dir="/private/tmp") as tmp:
        check(args.binary.resolve(strict=True),args.image.resolve(strict=True),args.capture,Path(tmp))
