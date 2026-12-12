"""Isolated end-to-end check. Two committed projects, locked packages and a separate API.
All upstream endpoints, principals, data and credentials are synthetic.
"""
import argparse
import asyncio
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from check_workspace_network import HOST, proxy
from test_retained_mcp import connect, settings
from test_workspace_tools import Library, dump, registry, until


def project(root, name, files):
    folder = root / name
    folder.mkdir()
    for filename, data in files.items():
        (folder / filename).write_bytes(data)
    for argv in (["init", "-q"], ["add", "."], ["-c", "user.name=Fixture", "-c",
                 "user.email=fixture@example.invalid", "commit", "-qm", name]):
        subprocess.run(["git", "-C", folder, *argv], check=True, capture_output=True)
    return folder


def run(lib):
    resources = lib.binary.parents[1] / "Resources" / "integrations"
    sys.path.insert(0, str(resources / "access"))
    import deskvm_development as dev

    def cli(*args):
        result = lib.cli(*args)
        assert result.returncode == 0, result.stderr
        return json.loads(result.stdout)

    files = registry()
    dist = json.loads(files["metadata"])["versions"]["1.0.0"]["dist"]
    lock = ('# yarn lockfile v1\n\nprivate-widget@1.0.0:\n  version "1.0.0"\n'
            f'  resolved "{dist["tarball"]}#{dist["shasum"]}"\n  integrity {dist["integrity"]}\n').encode()
    web = project(lib.root, "web", {
        "package.json": dump(dict(name="web", version="1.0.0", private=True,
                                  dependencies={"private-widget": "1.0.0"})),
        "yarn.lock": lock,
        "test.js": b"console.log('initial dashboard')\n"})
    service = project(lib.root, "service", {
        "feature.json": dump({"limit": 10}),
        "read.py": b"""from pathlib import Path
import os, urllib.request
assert not (Path.home()/'.npmrc').exists() and not os.environ.get('npm_config_userconfig')
r=urllib.request.Request('https://example.org/dev/status', headers={'Authorization': 'Bearer '+os.environ['DEV_ACCESS']})
with urllib.request.urlopen(r, timeout=10) as response:
    assert response.read()==b'3'
print('3 ready')
print(Path.home())
"""})
    original = cli("project", "bundle-preview", web, service)
    pin = original["baseline"]
    assert {s["folder"] for s in original["sources"]} == {"web", "service"}
    cli("project", "bundle-save", pin, web, service)
    (web / "local-only.txt").write_text("outside the review")
    tools = {}
    for name in ("node", "yarn"):
        p = getattr(lib.args, name).resolve(strict=True)
        sha = hashlib.sha256(p.read_bytes()).hexdigest()
        tools[name] = cli("workspace", "template", "import-tool", p, sha)["sha256"]

    operator = lib.root / "operator"
    operator.mkdir(mode=0o700)
    values = {name: "test-fixture-only-" + name for name in ("registry", "status", "unused")}
    reads = []

    def synthetic(_, record):
        reads.append(record)
        return values[record]

    for alias in values:
        path = operator / (alias + ".json")
        path.write_bytes(dump(dict(version=3, mode="direct", actors=["tester"], source="test",
                                   record=alias, expires_at=int(time.time()) + 900)))
        path.chmod(0o600)
    app = dev.application(operator, sources={"test": synthetic}, allow_direct=True)

    def handle(host, path, headers):
        if host == HOST:
            assert "authorization" not in headers
            status = []
            body = b"".join(app(dict(REMOTE_USER="tester", REQUEST_METHOD="GET", PATH_INFO=path,
                                     HTTP_DESKVM_RECIPIENT=headers["deskvm-recipient"]),
                                lambda code, _: status.append(code)))
            assert status == ["200 OK"] and not any(v.encode() in body for v in values.values())
            return body
        assert host == "example.org"
        alias = "status" if path == "/dev/status" else "registry"
        assert headers.get("authorization") == "Bearer " + values[alias]
        return {"/releases/blob.tgz": files["blob"], "/dev/status": b"3"}[path]

    install = ["yarn", "--cwd", "web", "install", "--frozen-lockfile"]
    check = ["python3", "service/read.py"]
    bindings = [dict(name=name, destination=HOST + dev.PREFIX + name) for name in ("registry", "status")]
    hosts = [b["destination"] for b in bindings] + ["example.org"]
    rules = [
        dict(argv=install, binaries=tools, approval="automatic", connect=["example.org"],
             direct=[dict(resource="registry", file=".npmrc", path_env="npm_config_userconfig",
                          template="registry=https://example.org/\n//example.org/:_authToken={{secret}}\nalways-auth=true\n")]),
        dict(argv=check, approval="ask", connect=["example.org"],
             direct=[dict(resource="status", env="DEV_ACCESS")]),
    ]
    with proxy(lib.root, handler=handle) as (port, pem, requests, _, _):
        route = dict(hosts=hosts, bindings=bindings, tools=rules, proxy=f"127.0.0.1:{port}", trusted_ca=pem)
        recipe = lib.root / "project.json"
        recipe.write_bytes(dump(dict(name="Feature", environment="Debian arm64", ceiling=dict(outbound=route),
                                     profiles=[dict(name="dev", https_hosts=hosts)])))
        version = cli("workspace", "template", "preview", pin, recipe)["version"]
        cli("workspace", "template", "save", pin, recipe, version)
        key = lib.root / "paired.key"
        cli("workspace", "template", "pair", version, "dev", "Developer", "feature", key)
        state = lib.rpc(key, "acquire", project="feature", request_id="start", conversation="alpha",
                        profile="approved_https", ttl_seconds=360)
        scope = {k: state[k] for k in ("session", "run")}

        def current():
            return lib.rpc(key, "reconnect", **scope)["workspace"]

        ready = until(current, lambda w: w["phase"] not in ("queued", "preparing"))
        assert ready["phase"] == "ready"
        lease = dict(scope, version=ready["version"])
        assert not reads and not requests

        def clean(response):
            assert not any(value in json.dumps(response) for value in values.values())
            return response

        def command(op, argv):
            return clean(lib.rpc(key, "exec", **lease, operation=op, argv=argv, timeout=30))

        async def install_from_chat():
            params = settings(lib, key, "feature")
            params.args[0] = str(resources / "mcp/deskvm_mcp.py")
            async with connect(params) as client:
                profile = clean(await client.call("workspace_profile"))
                assert [t["argv"] for t in profile["policy"]["tools"]] == [install, check]
                assert not reads and not requests
                result = clean(await client.call("execute_in_workspace", lease=lease, operation="install",
                                                 argv=install, timeout=30))
                assert result["exit_code"] == 0, result
                # The feature change is confined to both guest copies. It needs no further access.
                edits = {
                    "service/feature.json": dump({"limit": 42}),
                    "web/test.js": b"""const assert = require('assert')
assert.equal(require('private-widget'),require('../service/feature.json').limit)
assert(!process.env.DEV_ACCESS && !process.env.npm_config_userconfig)
console.log('feature works')
""",
                }
                for n, (path, data) in enumerate(edits.items()):
                    ack = clean(await client.call("write_workspace_file", lease=lease, operation=f"edit-{n}",
                                                  path=path, content_base64=base64.b64encode(data).decode()))
                    assert ack["bytes"] == len(data)
                return result

        assert command("unreviewed", ["test", "!", "-e", "web/local-only.txt"])["exit_code"] == 0
        first = asyncio.run(install_from_chat())
        assert reads == ["registry"] and requests == [dev.PREFIX + "registry", "/releases/blob.tgz"], requests
        assert command("install", install)["stdout"] == first["stdout"]
        assert command("feature", ["node", "web/test.js"])["stdout"].strip() == "feature works"
        assert command("lock", ["cat", "web/yarn.lock"])["stdout"].encode() == lock
        assert not (web / "node_modules").exists() and reads == ["registry"]
        print("PASS two pinned Git roots, frozen Yarn lock, TLS registry, ordinary cross-project test and replay", flush=True)

        with ThreadPoolExecutor(1) as pool:
            for decision in ("deny", "allow"):
                job = pool.submit(command, decision, check)
                waiting = until(current, lambda w: (w.get("network") or {}).get("state") == "requested", seconds=15)
                assert reads == ["registry"] and "/dev/status" not in requests
                lib.rpc(None, "network_decision", session=scope["session"], version=lease["version"],
                        request=waiting["network"]["request"], decision=decision)
                result = job.result(timeout=35)
                assert (result["exit_code"] == 0) == (decision == "allow"), result
        lines = result["stdout"].splitlines()
        assert lines[0] == "3 ready" and lines[1].startswith("/tmp/")
        assert command("allow", check)["stdout"] == result["stdout"]
        assert command("home-gone", ["test", "!", "-e", lines[1]])["exit_code"] == 0
        assert command("env-gone", ["printenv", "DEV_ACCESS", "npm_config_userconfig"])["stdout"] == ""
        assert reads == ["registry", "status"]
        assert requests == [dev.PREFIX + "registry", "/releases/blob.tgz", dev.PREFIX + "status", "/dev/status"]
        clean((operator / "reads.jsonl").read_text())
        assert cli("project", "bundle-preview", web, service)["baseline"] == pin
        assert (service / "feature.json").read_bytes() == dump({"limit": 10})
        assert (web / "test.js").read_bytes() == b"console.log('initial dashboard')\n"
        assert not (web / ".npmrc").exists()
        lib.rpc(None, "end", session=scope["session"], version=lease["version"])
        until(lambda: (lib.root / ".workspaces" / scope["session"]).exists(), lambda exists: not exists)
        print("PASS separate API after owner approval, no lookup on denial or replay, no unrelated secret, cleanup", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "template", "node", "yarn"):
        parser.add_argument("--" + arg, type=Path, required=True)
    with tempfile.TemporaryDirectory(prefix="dvm-feature-", dir="/private/tmp") as root:
        lib = Library(parser.parse_args(), Path(root))
        try:
            lib.start()
            run(lib)
        finally:
            if lib.process and lib.process.poll() is None:
                try:
                    for row in lib.rpc(None, "activity"):
                        if row["phase"] not in ("ended", "expired", "finalized"):
                            lib.rpc(None, "end", session=row["session"], version=row["version"])
                finally:
                    lib.stop()
            lib.log.close()
