"""Run only with disposable VMs. No vault accounts, provider tools or remote test targets."""
import argparse
import asyncio
from contextlib import nullcontext
from test_retained_mcp import settings, connect
from test_workspace_tools import registry
from check_workspace_network import proxy
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import socket
import subprocess
import tempfile

from test_development_direct import Library, dump, project, until
from workspace_ui_navigation import reveal


def exercise(lib, fixture, package):
    def cli(*args):
        r = lib.cli(*args)
        assert r.returncode == 0, r.stderr
        return json.loads(r.stdout)

    def ui(action="inspect", **kw):
        obj = cli("workspace-ui", json.dumps(dict(action=action, **kw)))
        assert obj["ok"], obj
        return obj["result"]

    def answer(button):
        modal = until(ui, lambda v: v["modal"] and button in v["modal"]["buttons"], seconds=8)["modal"]
        assert state["run"] in str(modal["text"])
        ui("answer", window=modal["window"], button=button)

    def press(key):
        reveal(ui, key, state["session"])
        def find():
            return next((b for b in ui()["actions"] if b["action"] == key and
                         b["session"] == state["session"] and b["enabled"]), None)
        ui("press", tag=until(find, bool, seconds=10)["tag"])

    def current():
        return lib.rpc(key, "reconnect", **scope)["workspace"]

    def command(op, argv):
        r = lib.rpc(key, "exec", **lease, operation=op, argv=argv, timeout=45)
        assert "deskvm-sample-only" not in json.dumps(r)
        return r

    marker = hashlib.sha256(b"deskvm-sample-only").hexdigest()
    code = f"""import hashlib, os, pathlib, sys
if sys.argv[1] == 'env':
    value=os.environ['TEST_TOKEN']
else:
    value=pathlib.Path(os.environ['TEST_PATH']).read_text()
assert hashlib.sha256(value.encode()).hexdigest()=='{marker}'
print('received')
"""
    files = {"check.py": code.encode()}
    if not fixture:
        # Exercise the standalone terminal helper with real Linux subprocesses.
        # This is a test copy of the helper, never a user's vault or personal VM.
        guest = Path(__file__).resolve().parents[1] / "guest/personal-vault"
        for name in ("channel.py", "receive.py"):
            files[name] = (guest / name).read_bytes()
        files["consumer.py"] = b"""import os, pathlib, sys
from pathlib import Path
mode = sys.argv[1]
if mode == "stdin":
    value = sys.stdin.read()
elif mode == "env":
    value = os.environ["TEST_ONLY"]
else:
    target = Path.home() / ".example"
    assert target.stat().st_mode & 0o777 == 0o600
    value = target.read_text()
    Path("last-home").write_text(str(Path.home()))
assert value == "terminal-fixture"
print("consumed", mode)
"""
        files["terminal.py"] = b"""from pathlib import Path
from unittest.mock import patch
import os, receive
for mode, prompt in (("stdin", []), ("env", [":env TEST_ONLY"]), ("file", [":file .example"])):
    with patch("builtins.input", side_effect=prompt+["python3 consumer.py "+mode, "run"]):
        receive.terminal({"password": "terminal-fixture"})
assert not Path(Path("last-home").read_text()).exists()
assert "TEST_ONLY" not in os.environ
with patch("builtins.input", side_effect=["touch unapproved", ""]):
    receive.terminal({"password": "terminal-fixture"})
assert not Path("unapproved").exists()
"""
    if fixture:
        meta = json.loads(package["metadata"])["versions"]["1.0.0"]["dist"]
        files["package.json"] = dump(dict(name="web", private=True, dependencies={"private-widget": "1.0.0"}))
        files["yarn.lock"] = ('# yarn lockfile v1\n\nprivate-widget@1.0.0:\n  version "1.0.0"\n'
            f'  resolved "{meta["tarball"]}#{meta["shasum"]}"\n  integrity {meta["integrity"]}\n').encode()
    repo = project(lib.root, "demo", files)
    pin = cli("project", "preview", repo, "HEAD")["baseline"]
    cli("project", "save", repo, "HEAD", pin)
    host = "vault.deskvm.invalid/deskvm/v1/demo"
    env = ["python3", "check.py", "env"]
    file = ["python3", "check.py", "file"]
    route = dict(hosts=[host], bindings=[dict(name="example", destination=host)], local_vault=True,
                 proxy=None, tools=[
                     dict(argv=env, approval="automatic", direct=[dict(resource="example", env="TEST_TOKEN")]),
                     dict(argv=file, approval="ask", direct=[dict(resource="example", file=".auth", path_env="TEST_PATH")])])
    if fixture:
        port, pem, requests, _, _ = fixture
        tools = {}
        for name in ("node", "yarn"):
            p = getattr(lib.args, name).resolve(strict=True)
            sha = hashlib.sha256(p.read_bytes()).hexdigest()
            tools[name] = cli("workspace", "template", "import-tool", p, sha)["sha256"]
        route.update(proxy=f"127.0.0.1:{port}", trusted_ca=pem)
        route["hosts"].append("example.org")
        route["tools"].append(dict(argv=["yarn", "install"], approval="automatic", connect=["example.org"],
            binaries=tools, direct=[dict(resource="example", file=".npmrc",
                template="registry=https://example.org/\n//example.org/:_authToken={{secret}}\nalways-auth=true\n")]))
    recipe = lib.root / "project.json"
    recipe.write_bytes(dump(dict(name="Example", environment="Debian arm64", ceiling=dict(outbound=route),
                                 profiles=[dict(name="dev", https_hosts=route["hosts"])])))
    version = cli("workspace", "template", "preview", pin, recipe)["version"]
    cli("workspace", "template", "save", pin, recipe, version)
    key = lib.root / "paired.key"
    cli("workspace", "template", "pair", version, "dev", "Developer", "feature", key)
    assert lib.rpc(key, "workspace_profile", project="feature")["policy"]["local_vault"] is True
    state = lib.rpc(key, "acquire", project="feature", request_id="start", conversation="alpha",
                    profile="approved_https", ttl_seconds=600)
    scope = {k: state[k] for k in ("session", "run")}
    ready = until(current, lambda w: w["phase"] not in ("queued", "preparing"))
    assert ready["phase"] == "ready", ready["detail"]
    lease = dict(scope, version=ready["version"])
    assert ready["local_vault_connected"] is False
    if not fixture:
        terminal = command("terminal", ["python3", "terminal.py"])
        assert terminal["exit_code"] == 0 and terminal["stdout"].count("Command exit code 0") == 3, terminal
        assert "terminal-fixture" not in json.dumps(terminal)
        print("PASS standalone Linux terminal helper, stdin, env, private file, cleanup and cancel")
    assert "Direct commands" in lib.rpc(key, "request_network", **lease, request_id="read",
                                         operation="raw", host=host, seconds=20, denied=True)
    assert command("too-early", env)["exit_code"] != 0
    assert command("intact", ["printf", "intact"])["stdout"] == "intact"
    assert lib.cli("personal", "vaults", "--run", state["session"], str(ready["version"]+1)).returncode != 0
    args = ("personal", "vaults", "--run", state["session"], str(ready["version"]))
    print("Opening the owner chooser")
    lib.cli("api", *args).check_returncode()
    answer("Cancel")
    assert current()["local_vault_connected"] is False
    assert not (lib.root / "deskvm-vault").exists()
    print("PASS paired discovery, missing activation, continued use, stale lease and canceled owner handoff")
    lib.cli("activity").check_returncode()
    press("vault_on")
    answer("Use sample data")
    print("Starting the dedicated sample vault VM")
    until(current, lambda w: w.get("local_vault_connected"), seconds=260)
    print("Sample connection ready")
    if fixture:
        async def install():
            params = settings(lib, key, "feature")
            params.args[0] = str(lib.binary.parents[1] / "Resources/integrations/mcp/deskvm_mcp.py")
            async with connect(params) as client:
                assert (await client.call("workspace_profile"))["policy"]["local_vault"] is True
                assert (await client.call("workspace_status", workspace=scope))["workspace"]["local_vault_connected"]
                result = await client.call("execute_in_workspace", lease=lease, operation="install",
                                           argv=["yarn", "install"], timeout=35)
                assert "deskvm-sample-only" not in json.dumps(result)
                assert result["exit_code"] == 0, result
        assert requests == []
        asyncio.run(install())
        assert requests == ["/releases/blob.tgz"], requests
        assert command("feature", ["node", "-p", "require('private-widget')"])["stdout"].strip() == "42"
        print("PASS paired MCP yarn install, one authenticated TLS archive, no gateway")

    assert command("auto", env)["stdout"].strip() == "received"
    assert command("auto", env)["stdout"].strip() == "received"
    assert command("clean", ["printenv", "TEST_TOKEN", "TEST_PATH"])["stdout"] == ""
    with ThreadPoolExecutor(1) as pool:
        for decision in ("deny", "allow"):
            job = pool.submit(command, decision, file)
            waiting = until(current, lambda w: (w.get("network") or {}).get("state") == "requested", seconds=12)
            lib.rpc(None, "network_decision", session=scope["session"], version=lease["version"],
                    request=waiting["network"]["request"], decision=decision)
            result = job.result(timeout=50)
            assert (result["exit_code"] == 0) == (decision == "allow"), result
    print("PASS encrypted local delivery, env, replay, file, deny and allow")
    if fixture:
        asked = lib.rpc(key, "ask", **lease, operation="handoff", question="Review sample")
        held = lib.rpc(None, "take", session=scope["session"], version=asked["version"])
        resumed = lib.rpc(None, "return", session=scope["session"], version=held["version"], note="Continue")
        lease["version"] = resumed["version"]
        print("PASS synthetic change of control")
    else:
        with ThreadPoolExecutor(1) as pool:
            job = pool.submit(command, "disconnect-pending", file)
            waiting = until(current, lambda w: (w.get("network") or {}).get("state") == "requested", seconds=12)
            assert waiting["network"]["request"].startswith("direct-1-")
            press("vault_off")
            assert job.result(timeout=12)["exit_code"] != 0
            lib.rpc(None, "network_decision", session=scope["session"], version=lease["version"],
                    request=waiting["network"]["request"], decision="allow", denied=True)
            print("PASS pending disconnect and stale approval refusal")
    until(current, lambda w: not w["local_vault_connected"], seconds=12)
    assert command("after", env)["exit_code"] != 0
    assert command("alive", ["printf", "ok"])["stdout"] == "ok"
    lib.rpc(None, "end", session=scope["session"], version=lease["version"])
    print("PASS disconnect and refusal without losing the workspace")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "template", "desktop-template"):
        parser.add_argument("--" + arg, type=Path, required=True)
    for arg in ("node", "yarn"):
        parser.add_argument("--" + arg, type=Path)
    args = parser.parse_args()
    assert bool(args.node) == bool(args.yarn)
    with tempfile.TemporaryDirectory(prefix="dvm-local-", dir="/private/tmp") as root:
        lib = Library(args, Path(root))
        print("Isolated root", root)
        subprocess.run(["cp", "-c", args.desktop_template, lib.root/".cache/deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
        try:
            lib.start()
            package = registry()
            def handle(host, path, headers):
                assert host == "example.org" and path == "/releases/blob.tgz"
                assert headers.get("authorization") == "Bearer deskvm-sample-only"
                return package["blob"]
            with (proxy(lib.root, handler=handle) if args.node else nullcontext()) as fixture:
                exercise(lib, fixture, package)
        finally:
            if lib.process and lib.process.poll() is None:
                try:
                    for row in lib.rpc(None, "activity"):
                        if row["phase"] not in ("ended", "expired", "finalized"):
                            lib.rpc(None, "end", session=row["session"], version=row["version"])
                    if (lib.root / "deskvm-vault").is_dir():
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as ctl:
                            ctl.settimeout(12)
                            ctl.connect(str(lib.root / ".deskvm.sock"))
                            ctl.sendall(b"kill deskvm-vault\n")
                            ctl.shutdown(socket.SHUT_WR)
                            ctl.recv(512)
                finally:
                    lib.stop()
            lib.log.close()
