"""Verify chat-to-run navigation, native URL delivery and current access in private Mac libraries."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve()
REPO = HERE.parents[1]
fixture = runpy.run_path(str(HERE.with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def scenario(lib):
    # Reopening a running library still delivers the regular show action and exits.
    lib.cli("gui").check_returncode()
    rpc = lib.rpc
    key, client = lib.pair("Layout agent")
    other, _ = lib.pair("Separate client")
    request = dict(conversation="same-chat", project="project-a", profile="offline", ttl_seconds=180)

    def acquire(id):
        return rpc(key, "acquire", request_id=id, **request)

    with ThreadPoolExecutor(max_workers=2) as pool:
        first, second = pool.map(acquire, ("compact", "spacious"))
    a, b = [{k: value[k] for k in ("session", "run")} for value in (first, second)]
    for scope in (a, b):
        until(lambda: rpc(key, "reconnect", **scope)["workspace"], lambda s: s["phase"] == "ready")
    link_a, link_b = [rpc(key, "activity_link", **scope)["url"] for scope in (a, b)]
    assert link_a != link_b
    assert all(len(link.split("/")) == 5 for link in (link_a, link_b))
    assert "Unknown workspace" in rpc(other, "activity_link", denied=True, **a)
    assert "Unknown workspace" in rpc(key, "activity_link", denied=True, session=a["session"], run=b["run"])
    assert "Owner permission" in rpc(key, "owner", denied=True,
                                     command=dict(action="resolve_link", url=link_a))

    first_ask = rpc(key, "ask", **a, version=1, operation="pick", question="Choose the compact layout")
    second_ask = rpc(key, "ask", **b, version=1, operation="pick", question="Choose the spacious layout")
    assert first_ask["activity_url"] == link_a and second_ask["activity_url"] == link_b
    assert rpc(key, "ask", **a, version=1, operation="pick", question="Choose the compact layout") == first_ask

    def digest():
        return hashlib.sha256((lib.root / ".snap-activity.png").read_bytes()).hexdigest()

    def snap(name):
        assert lib.cli("snap").returncode == 0
        if lib.args.screenshots:
            shutil.copyfile(lib.root / ".snap-activity.png", lib.args.screenshots / (name + ".png"))
        return digest()

    def open_native(url):
        # Launch a new copy deliberately. It must deliver the URL to this existing library.
        log = lib.root / "url-launch.log"
        subprocess.run(["/usr/bin/open", "-n", "-a", lib.args.app,
                        "--env", "DESKVM_ROOT=" + str(lib.root), "--env", "DESKVM_UI_TEST=1",
                        "--stdout", log, "--stderr", log, url], check=True)

    lib.cli("activity").check_returncode()
    all_rows = snap("all")
    assert lib.cli("open-workspace", link_a).stdout == "ok\n"
    focused_a = snap("compact")
    assert focused_a != all_rows
    assert rpc(None, "resolve_link", url=link_a)["owner"] == "waiting"
    assert rpc(None, "resolve_link", url=link_a)["session"] == a["session"]
    assert rpc(None, "resolve_link", url=link_b)["session"] == b["session"]
    open_native(link_b)
    until(lambda: snap("spacious"), lambda picture: picture not in (focused_a, all_rows), seconds=15)
    assert rpc(None, "resolve_link", url=link_b)["owner"] == "waiting"

    # A valid link can be reopened after the person returns control. It resolves current state.
    take = rpc(None, "take", session=b["session"], version=second_ask["version"])
    returned = rpc(None, "return", session=b["session"], version=take["version"], note="Use spacious")
    assert lib.cli("open-workspace", link_b).stdout == "ok\n"
    assert rpc(None, "resolve_link", url=link_b)["version"] == returned["version"]
    assert rpc(None, "resolve_link", url=link_b)["owner"] == "agent"
    assert rpc(key, "exec", **b, version=returned["version"], operation="continued",
               argv=["printf", "continued in spacious"], timeout=10)["stdout"] == "continued in spacious"

    bad = link_a.replace(a["run"], b["run"])
    failures = [bad, link_a + "?take=true", link_a + "#private", "deskvm://workspace/" + "../.."]
    for url in failures:
        error = rpc(None, "resolve_link", url=url, denied=True)
        assert error == "Workspace unavailable. Open Activity to choose an available run."
        assert "same-chat" not in error and a["session"] not in error
    assert "unavailable" in lib.cli("open-workspace", bad).stdout
    unavailable = snap("unavailable")
    assert unavailable not in (focused_a, all_rows)
    lib.cli("open-workspace", link_a).check_returncode()
    rpc(None, "end", session=a["session"], version=first_ask["version"])
    until(lambda: snap("ended"), lambda picture: picture == unavailable, seconds=8)
    assert "unavailable" in rpc(None, "resolve_link", url=link_a, denied=True)

    lib.cli("open-workspace", link_b).check_returncode()
    rpc(None, "revoke", client=client)
    until(lambda: snap("revoked"), lambda picture: picture == unavailable, seconds=8)
    assert "unavailable" in rpc(None, "resolve_link", url=link_b, denied=True)
    assert "Unpaired" in rpc(key, "activity_link", denied=True, **b)

    # An active but expired row must be refused before the expiry worker next reconciles it.
    short = rpc(other, "acquire", request_id="short", **dict(request, ttl_seconds=10))
    scope = {k: short[k] for k in ("session", "run")}
    link_short = rpc(other, "activity_link", **scope)["url"]
    lib.cli("open-workspace", link_short).check_returncode()
    until(lambda: rpc(None, "resolve_link", url=link_short, denied=True)
          if int(time.time()) >= short["expires"] else "", bool, seconds=15)
    until(lambda: snap("expired"), lambda picture: picture == unavailable, seconds=8)
    print("PASS: canonical run links, paired scope, current ownership, duplicate chat and question IDs, native delivery, expiry and revocation", flush=True)

    # SDK entry point must surface the host-generated link without giving tools owner access.
    program = """
from pathlib import Path
from deskvm_backend import Client
import sys
c = Client(Path(sys.argv[1]), Path(sys.argv[2]), "project-a", "sdk-chat")
vm = c.acquire("sdk-link", ttl_seconds=30)
url = vm.activity_url()
request = vm.human_help_tool().invoke({"question": "Open this exact run"})
assert request["activity_url"] == url
assert url.endswith("/" + vm._scope["run"])
print(url)
"""
    check = subprocess.run([lib.args.deepagents_python, "-c", program, lib.binary, other],
                           env=dict(lib.env, PYTHONPATH=str(REPO / "integrations/langchain")),
                           check=True, text=True, capture_output=True)
    sdk_url = check.stdout.strip()
    assert rpc(None, "resolve_link", url=sdk_url)["conversation"] == "sdk-chat"
    print("PASS: Deep Agents backend and ask_human return the same host-authorized navigation link", flush=True)
    return sdk_url


def other_library(args, foreign_url):
    with tempfile.TemporaryDirectory(prefix="dvm-url-other-") as directory:
        lib = Library(args, Path(directory))
        log = lib.root / "launch.log"
        try:
            # A cold URL launch owns its own library. The URL carries no filesystem selector.
            subprocess.run(["/usr/bin/open", "-n", "-a", args.app,
                            "--env", "DESKVM_ROOT=" + directory, "--env", "DESKVM_UI_TEST=1", "--stdout", log, "--stderr", log,
                            foreign_url], check=True)
            until(lambda: lib.cli("workspace", "owner", data=dict(action="activity")).returncode == 0,
                  bool, seconds=15)
            assert "unavailable" in lib.rpc(None, "resolve_link", url=foreign_url, denied=True)
            assert lib.rpc(None, "activity") == []
            def captured():
                lib.cli("snap").check_returncode()
                return (lib.root / ".snap-activity.png").exists()
            until(captured, bool, seconds=10)
            if args.screenshots:
                shutil.copyfile(lib.root / ".snap-activity.png", args.screenshots / "other-library.png")
            assert not list(lib.root.glob(".sandboxes/run-*"))
            key, _ = lib.pair("Local owner")
            session = lib.rpc(key, "acquire", request_id="local", conversation="local-chat",
                              project="project-a", profile="offline", ttl_seconds=60)
            scope = {k: session[k] for k in ("session", "run")}
            until(lambda: lib.rpc(key, "reconnect", **scope)["workspace"], lambda s: s["phase"] == "ready")
            request = lib.rpc(key, "ask", **scope, version=1, operation="local-choice",
                              question="This run belongs to the second library")
            original = (lib.root / ".snap-activity.png").read_bytes()
            subprocess.run(["/usr/bin/open", "-a", args.app, request["activity_url"]], check=True)
            def changed():
                lib.cli("snap").check_returncode()
                return (lib.root / ".snap-activity.png").read_bytes() != original
            until(changed, bool, seconds=10)
            assert lib.rpc(None, "resolve_link", url=request["activity_url"])["owner"] == "waiting"
            if args.screenshots:
                shutil.copyfile(lib.root / ".snap-activity.png", args.screenshots / "native-warm.png")
            print("PASS: cold macOS URL launch refuses a foreign run and warm URL delivery opens the local run", flush=True)
        finally:
            lib.cli("quit")
            lib.log.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "template", "app", "deepagents-python"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    args.app = args.app.resolve(strict=True)
    args.activity_png = None
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="dvm-url-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            url = scenario(lib)
            other_library(args, url)
        finally:
            lib.stop()
            lib.log.close()
