"""Check the packaged AppKit controls and owner API in an isolated, short Library path."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time


def check(binary, image):
    root = Path(tempfile.mkdtemp(dir="/private/tmp", prefix="dv-ui-"))
    (root / "home").mkdir()
    env = dict(os.environ, HOME=str(root / "home"), DESKVM_ROOT=str(root), DESKVM_UI_TEST="1")

    def command(*args, ok=True):
        r = subprocess.run([binary, *args], cwd=root, capture_output=True, env=env, text=True, timeout=120)
        assert (r.returncode == 0) == ok, (args, r.returncode, r.stderr, r.stdout)
        return r.stdout

    def api(*args, ok=True):
        r = json.loads(command("api", *args, ok=ok))
        assert (r["exit_code"] == 0) == ok, r
        return r["output"]

    def ui(action, **kw):
        r = json.loads(command("workspace-ui", json.dumps(dict(action=action, **kw))))
        assert r["ok"], r
        return r["result"]

    proc = subprocess.Popen([binary, "gui", "--from-mac-app"], cwd=root, env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(150):
            if (root / ".deskvm.sock").exists() and (root / ".workspaces/broker.sock").exists():
                break
            assert proc.poll() is None
            time.sleep(.1)
        def menu(action):
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
                sock.settimeout(10)
                sock.connect(str(root / ".deskvm.sock"))
                sock.sendall((action + "\n").encode())
                sock.shutdown(socket.SHUT_WR)
                return sock.makefile().read()

        main_menu = menu("menu")
        assert "Install Debian Image…" in main_menu
        assert "Workspaces…" in main_menu and "Agent workspaces…" not in main_menu and "My Workspaces…" not in main_menu
        quick = menu("quickmenu")
        for name in ("Quick Launch", "Manage Workspaces…", "New Dedicated Browser…", "Terminal", "Firefox"):
            assert name in quick, quick
        print("PASS offline installer menu and existing Quick Launch entries", flush=True)
        command("activity")
        ui("section", index=2)
        view = ui("inspect")
        assert view["page"] == "connections"
        enabled = {b["action"] for b in view["actions"] if b["enabled"]}
        assert {"agent_setup", "starter_prompts", "connect", "more_actions"} <= enabled, enabled
        assert {"capacity", "feature_guide", "install_browser", "parking_storage"}.isdisjoint(enabled), enabled
        print("PASS native Agent projects controls, advanced settings collapsed, no owner decision sent", flush=True)
        assert "error" in json.loads(command("api", "workspace", "owner", ok=False))
        api("hardware", "Absent", ok=False)
        assert api("login").endswith("off")
        assert api("certs") == ""
        assert api("workspace", "template", "list") == []
        print("PASS isolated login, certificate and template discovery", flush=True)
        if image:
            choices = api("debian-image", "list")
            assert len(choices) == 2
            bad = root / "incomplete"
            bad.write_bytes(b"fixture")
            api("debian-image", "import", bad, ok=False)
            assert api("debian-image", "import", image) == choices[1]
            assert json.loads(command("debian-image", "import", image)) == choices[1]
            name = "InterfaceTest"
            api("create", name, "--distro", "debian", "--disk", "20", "--cpus", "1", "--memory", "2")
            assert name in api("list")
            assert api("hardware", name)["cpus"] == 1
            api("hardware", name, "0", "2", ok=False)
            assert api("hardware", name, "2", "3")["memory_gib"] == 3
            assert json.loads(command("hardware", name))["cpus"] == 2
            assert api("ports", name, "off")["autoforward"] is False
            assert json.loads(command("ports", name, "on"))["autoforward"] is True
            assert "VM console" in api("logs", name)["logs"]
            # The packaged network helper selects WARP by default for general-purpose VMs.
            network = api("network", name)
            assert network.splitlines()[0] in ("mode=warp", "mode=off"), network
            assert "state=vm not running" in network, network
            assert api("display", name, "fast") == "saved"
            assert api("hardware", name)["display_scale"] == 1
            assert api("display", name, "sharp") == "saved"
            assert api("hardware", name)["display_scale"] == 2
            assert api("audio", name) in ("VirtIO audio", "Waiting for the guest sound session")
            assert api("snapshots", name) == ""
            folder = root / "home" / "Example"
            folder.mkdir()
            share = api("share", name, str(folder), "--ro")
            assert share.startswith("shared as /mnt/mac/"), share
            assert api("unshare", name, share.rsplit("/", 1)[1]) == "ok"
            assert "cloned" in api("clone", name, "TestCopy")
            assert "TestCopy" in api("list")
            source = api("workspaces", "storage", name)
            copy = api("workspaces", "storage", "TestCopy")
            assert source["direct_clones"] == ["TestCopy"] and copy["parent_vm"] == name
            assert copy["origin"]["kind"] == "clone" and not copy["same_base"]
            print("PASS display settings, audio/network state, snapshots, read-only folder and disk clone", flush=True)
            assert "firefox" in api("mac-options", name)
            api("mac-options", "Absent", ok=False)
            api("mac-idle", name, "invalid", ok=False)
            assert "ok" in api("mac-idle", name, "on")
            assert "ok" in api("mac-idle", name, "off")
            print("PASS new Debian VM, list, hardware, ports, logs, Mac app discovery and idle settings", flush=True)
    finally:
        if proc.poll() is None:
            command("quit")
        proc.wait(timeout=30)
        shutil.rmtree(root)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--image", type=Path, help="Pinned Debian desktop image for the stopped VM checks")
    args = parser.parse_args()
    check(args.binary.resolve(strict=True), args.image)
