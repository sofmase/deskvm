"""Real Linux ARM64 Node + Yarn Classic. All operator inputs and the registry are synthetic."""
import argparse
import asyncio
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tarfile
import tempfile
import time

from check_workspace_network import HOST, proxy

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def dump(value):
    return json.dumps(value, separators=(",", ":")).encode()


def registry():
    name = "private-widget"
    pkg = dict(name=name, version="1.0.0", main="index.js")
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for file, content in [("package.json", dump(pkg)), ("index.js", b"module.exports = 42\n")]:
            entry = tarfile.TarInfo("package/" + file)
            entry.size = len(content)
            tar.addfile(entry, io.BytesIO(content))
    blob = buf.getvalue()
    pkg["dist"] = dict(tarball="https://example.org/releases/blob.tgz",
                       integrity="sha512-" + base64.b64encode(hashlib.sha512(blob).digest()).decode(),
                       shasum=hashlib.sha1(blob).hexdigest())
    return {"metadata": dump({"name": name, "dist-tags": {"latest": "1.0.0"},
                              "versions": {"1.0.0": pkg}}), "blob": blob, "check": b"42"}


def run(lib):
    sys.path.insert(0, str(lib.binary.parents[1] / "Resources/integrations/access"))
    import deskvm_development as dev
    seen_refs = []
    files = registry()
    marker = "synthetic-only-not-a-token"
    service = lib.root / "operator"
    service.mkdir(mode=0o700)
    direct = lib.args.direct
    for alias, body in files.items():
        policy = service / (alias + ".json")
        policy.write_bytes(dump(dict(version=2, actors=["tester"], expires_at=int(time.time())+900,
                                     target="https://example.org/"+alias,
                                     headers=[dict(name="Authorization", source="test", record=alias, style="bearer")],
                                     output=dict(sha256=hashlib.sha256(body).hexdigest()))))
        policy.chmod(0o600)

    def origin(_, config, auth):
        assert auth == {"Authorization": "Bearer " + marker}
        return files[config["target"].rsplit("/", 1)[-1]]

    app = dev.application(service, sources={"test": lambda _, ref: seen_refs.append(ref) or marker}, get=origin)

    if direct:
        import deskvm_channel
        source = {"test": lambda _, ref: seen_refs.append(ref) or marker}
        record = service / "access.json"
        record.write_bytes(dump(dict(version=3, mode="direct", actors=["tester"],
                                     source="test", record="token", expires_at=int(time.time())+900)))
        record.chmod(0o600)
        app = dev.application(service, sources=source, allow_direct=True)
        pub = deskvm_channel.Recipient({"purpose":"deskvm-direct-v1", "alias":"access"}).public
        for who, public, endpoint in (("other", pub, app), ("tester", "", app), ("tester", "0"*64, app),
                                      ("tester", pub, dev.application(service, sources=source))):
            status = []
            list(endpoint(dict(REMOTE_USER=who, REQUEST_METHOD="GET", PATH_INFO=dev.PREFIX+"access",
                               HTTP_DESKVM_RECIPIENT=public), lambda code, _: status.append(code)))
            assert status != ["200 OK"] and not seen_refs

    def origin_request(host, path, headers):
        if host == HOST:
            assert path == dev.PREFIX+"access" and "authorization" not in headers
            status = []
            body = b"".join(app(dict(REMOTE_USER="tester", REQUEST_METHOD="GET", PATH_INFO=path,
                                     HTTP_DESKVM_RECIPIENT=headers["deskvm-recipient"]),
                                 lambda code, _: status.append(code)))
            assert status == ["200 OK"] and marker.encode() not in body and len(body)==8312
            return body
        assert host=="example.org" and headers.get("authorization") == "Bearer "+marker
        return files[{"/private-widget":"metadata", "/releases/blob.tgz":"blob"}[path]]

    def resource(path):
        status = []
        body = app({"REMOTE_USER": "tester", "REQUEST_METHOD": "GET", "PATH_INFO": path},
                   lambda code, _: status.append(code))
        assert status == ["200 OK"]
        return b"".join(body)

    def cli(*args):
        resp = lib.cli(*args)
        assert resp.returncode == 0, resp.stderr
        return json.loads(resp.stdout)

    repo = lib.root / "example"
    repo.mkdir()
    (repo / "package.json").write_bytes(dump(dict(name="demo", version="1.0.0", private=True,
                                                  dependencies={"private-widget": "1.0.0"})))
    (repo / "check.py").write_text("""import os
import urllib.request
url = os.environ["SERVICE"]
first = urllib.request.urlopen(url).read()
assert urllib.request.urlopen(url).read() == first
print(first.decode())
""")
    (repo / "fail.py").write_text("""import os
import urllib.request
import urllib.error
try:
    urllib.request.urlopen(os.environ["SERVICE"] + "/other")
except urllib.error.HTTPError as err:
    assert err.code == 403
    raise SystemExit(7)
raise SystemExit(8)
""")
    if direct:
        (repo / "check.py").write_text("""import os, pathlib
key = os.environ["TEST_TOKEN"]
assert key and not (pathlib.Path.home()/".npmrc").exists()
print(key)
print(pathlib.Path.home())
""")
    for args in (["init", "-q"], ["add", "."], ["-c", "user.name=Fixture", "-c",
                 "user.email=fixture@example.invalid", "commit", "-qm", "Example"]):
        subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True)
    pin = cli("project", "preview", repo, "WORKTREE")["baseline"]
    cli("project", "save", repo, "WORKTREE", pin)
    tools = {}
    for name in ("node", "yarn"):
        file = getattr(lib.args, name).resolve(strict=True)
        digest = hashlib.sha256(file.read_bytes()).hexdigest()
        bad = lib.cli("workspace", "template", "import-tool", file, "0"*64)
        assert bad.returncode != 0
        tools[name] = cli("workspace", "template", "import-tool", file, digest)["sha256"]
        if name == "yarn":
            assert cli("api","workspace","template","import-tool",file,digest)["exit_code"] == 0
    with proxy(lib.root, resource, handler=origin_request if direct else None) as (port, pem, requests, _, _):
        bindings = [dict(name=k, destination=HOST+dev.PREFIX+k) for k in files]
        hosts = [b["destination"] for b in bindings]
        check = ["python3", "check.py"]
        rules = [
            dict(argv=["yarn", "install"], binaries=tools, approval="automatic",
                 endpoints={"YARN_REGISTRY": "/", "npm_config_registry": "/"},
                 routes={"/private-widget": "metadata", "/blob.tgz": "blob"},
                 json_links={"/private-widget": {"https://example.org/releases/blob.tgz": "/blob.tgz"}}),
            dict(argv=check, approval="ask", endpoints={"SERVICE": "/read"}, routes={"/read": "check"}),
            dict(argv=["python3","fail.py"], approval="automatic",
                 endpoints={"SERVICE":"/read"},routes={"/read":"check"}),
            dict(argv=["printenv", "SERVICE"], approval="automatic",
                 endpoints={"SERVICE": "/read"}, routes={"/read": "check"}),
        ]
        if direct:
            hosts = [HOST+dev.PREFIX+"access", "example.org"]
            bindings = [dict(name="registry", destination=hosts[0])]
            rules = [
                dict(argv=["yarn","install"], binaries=tools, approval="automatic", connect=["example.org"],
                     direct=[dict(resource="registry", file=".npmrc", path_env="npm_config_userconfig",
                                  template="registry=https://example.org/\n//example.org/:_authToken={{secret}}\nalways-auth=true\n")]),
                dict(argv=check, approval="ask", direct=[dict(resource="registry", env="TEST_TOKEN")]),
            ]
        route = dict(hosts=hosts, bindings=bindings, tools=rules, proxy=f"127.0.0.1:{port}", trusted_ca=pem)
        recipe = lib.root / "tools.json"
        recipe.write_bytes(dump(dict(name="Development", environment="Debian arm64",
                              ceiling=dict(outbound=route), profiles=[dict(name="dev", https_hosts=hosts)])))
        version = cli("workspace", "template", "preview", pin, recipe)["version"]
        cli("workspace", "template", "save", pin, recipe, version)
        key = lib.root / "paired.key"
        cli("workspace", "template", "pair", version, "dev", "Developer", "feature", key)
        public = lib.rpc(key, "workspace_profile", project="feature")["policy"]
        expected = [dict(argv=t["argv"], approval=t["approval"]) for t in rules]
        if direct:
            for row, rule in zip(expected, rules):
                row.update(mode="direct", connect=rule.get("connect", []))
        assert public["tools"] == expected
        s = lib.rpc(key, "acquire", project="feature", request_id="start", conversation="alpha",
                    profile="approved_https", ttl_seconds=360)
        scope = dict(session=s["session"], run=s["run"])
        def current():
            return lib.rpc(key, "reconnect", session=scope["session"], run=scope["run"])["workspace"]
        s = until(current, lambda x: x["phase"] not in ("preparing", "queued"), seconds=115)
        assert s["phase"] == "ready", s.get("detail")
        scope["version"] = s["version"]
        def command(op, argv):
            r = lib.rpc(key, "exec", **scope, operation=op, argv=argv, timeout=30)
            assert marker not in json.dumps(r)
            return r
        if not direct:
            assert command("failed",rules[2]["argv"])["exit_code"]==7
            assert command("env", rules[3]["argv"])["stdout"].strip() == "http://127.0.0.1:4873/read"
        assert command("other", ["printenv", "SERVICE", "YARN_REGISTRY"])["exit_code"] != 0
        assert not requests and not seen_refs
        assert not lib.rpc(key, "reconnect", session=scope["session"],run=scope["run"])["workspace"].get("network")
        print("PASS unused and unknown paths, command failure, no lookup on discovery or boot")
        async def via_mcp():
            from test_retained_mcp import connect, settings
            params = settings(lib, key, "feature")
            params.args[0] = str(lib.binary.parents[1] / "Resources/integrations/mcp/deskvm_mcp.py")
            async with connect(params) as harness:
                discovered = await harness.call("workspace_profile")
                assert discovered["policy"]["tools"] == public["tools"]
                args = dict(lease=scope, operation="install", argv=["yarn","install"], timeout=30)
                await harness.call("execute_in_workspace", chat="different", denied=True, **args)
                assert seen_refs == (["token"] if direct else [])
                result = await harness.call("execute_in_workspace", **args)
                assert marker not in json.dumps(result)
                return result
        if direct:
            with ThreadPoolExecutor(1) as pool:
                for decision in ("deny", "cancel", "allow"):
                    job = pool.submit(command, decision, check)
                    pending = until(current, lambda w: (w.get("network") or {}).get("state")=="requested", seconds=15)
                    assert not seen_refs
                    req = pending["network"]["request"]
                    assert req.startswith("direct-")
                    if decision == "cancel":
                        lib.rpc(key, "cancel", **scope, operation=decision)
                        job.result(timeout=25)
                        continue
                    lib.rpc(None,"network_decision",session=s["session"],version=s["version"],request=req,decision=decision)
                    result=job.result(timeout=25)
                    assert (result["exit_code"]==0)==(decision=="allow"), result
            assert seen_refs == ["token"]
            lines = result["stdout"].strip().splitlines()
            assert lines[0]=="[redacted]" and lines[1].startswith("/tmp/")
            assert command("absent", ["test","!","-e",lines[1]])["exit_code"]==0
            assert command("clean", ["printenv","TEST_TOKEN"])["exit_code"]!=0
            print("PASS Direct env, deny, cancel, explicit use, literal redaction and cleanup")
        install = asyncio.run(via_mcp())
        print("Yarn outcome", install["exit_code"], "reads", seen_refs)
        if direct:
            assert install["exit_code"] == 0, install
            assert requests[-2:] == ["/private-widget","/releases/blob.tgz"]
            assert seen_refs == ["token","token"]
            assert command("install",["yarn","install"])["stdout"]==install["stdout"]
            assert seen_refs == ["token","token"]
            assert command("result", ["cat", "node_modules/private-widget/index.js"])["stdout"].strip()=="module.exports = 42"
            assert command("cleanup", ["sh","-c",'test ! -e .npmrc && test -z "$npm_config_userconfig"'])["exit_code"]==0
            assert marker not in (service/"reads.jsonl").read_text()
            assert not (repo/"node_modules").exists()
            print("PASS Direct Yarn over TLS with temporary .npmrc, no package paths in policy, no second delivery on replay")
            lib.rpc(None,"end",session=s["session"],version=s["version"])
            return
        assert install["exit_code"] == 0 and seen_refs == ["metadata", "blob"], install
        assert command("install", ["yarn", "install"])["stdout"] == install["stdout"]
        assert command("use", ["node","-p","require('private-widget')"])["stdout"].strip()=="42"
        assert command("result", ["cat", "node_modules/private-widget/index.js"])["stdout"].strip() == "module.exports = 42"
        assert command("cleanup", ["sh", "-c", "test -z \"$YARN_REGISTRY\" && test ! -e .npmrc && test ! -e .yarnrc && ! curl -sf http://127.0.0.1:4873/private-widget"])["exit_code"] == 0
        assert not (repo / "node_modules").exists()
        print("PASS ordinary yarn install, synthetic metadata and private tarball, no token handoff, no extra read on replay")
        with ThreadPoolExecutor(1) as pool:
            for decision in ("deny", "cancel", "allow"):
                job = pool.submit(command, decision, check)
                pending = until(current, lambda w: (w.get("network") or {}).get("state") == "requested", seconds=12)
                assert seen_refs == ["metadata", "blob"]
                if decision == "cancel":
                    lib.rpc(key,"cancel",**scope,operation=decision)
                    job.result(timeout=25)
                    assert not current().get("active")
                    assert not seen_refs[2:]
                    continue
                lib.rpc(None, "network_decision", session=s["session"], version=s["version"],
                        request=pending["network"]["request"], decision=decision)
                result = job.result(timeout=25)
                assert (result["exit_code"] == 0) == (decision == "allow"), result
                if decision == "allow":
                    assert result["stdout"].strip() == "42"
        assert seen_refs == ["metadata","blob","check"]
        print("PASS second tool waits on first use, deny and cancel before lookup, one lookup for two reads")
        # Exercise the native Run command wire format after a real ownership transition.
        target=dict(session=s["session"])
        owner=lib.rpc(None,"take",version=s["version"],**target)
        target["version"]=owner["version"]
        with ThreadPoolExecutor(1) as pool:
            job=pool.submit(lib.rpc,None,"exec",**target,operation="owner-check",
                            argv=["/bin/sh","-c","python3 check.py"],timeout=30)
            def inspect():
                return next(row for row in lib.rpc(None,"activity") if row["session"]==s["session"])
            pending=until(inspect,lambda w:(w.get("network") or {}).get("state")=="requested",seconds=12)
            req=pending["network"]["request"]
            assert req.startswith("owner-tool-") and seen_refs==["metadata","blob","check"]
            lib.rpc(None,"network_decision",**target,request=req,decision="allow")
            assert job.result(timeout=25)["stdout"].strip()=="42"
        assert seen_refs == ["metadata","blob","check","check"]
        print("PASS owner Run command through the same rule after taking control")
        lib.rpc(None, "end", **target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--direct", action="store_true")
    for arg in ("binary", "template", "node", "yarn"):
        parser.add_argument("--" + arg, type=Path, required=True)
    with tempfile.TemporaryDirectory(prefix="dvm-tools-", dir="/private/tmp") as root:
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
