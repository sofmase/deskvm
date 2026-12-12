"""Test reviewed versions, profile enforcement and fresh grants on disposable VMs."""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile

from check_workspace_network import HOST, proxy

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def check(lib):
    repo = lib.root / "source"
    repo.mkdir()
    (repo / "requirements.txt").write_text("fixture==1.2\n")
    (repo / "Cargo.lock").write_text("version = 4\n")
    (repo / "intro").write_text("original")
    for args in (["init", "-q"], ["add", "."], ["-c", "user.name=Fixture",
                 "-c", "user.email=fixture@example.invalid", "commit", "-qm", "Sample"]):
        subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True)

    def cli(*args, fail=None):
        result = lib.cli(*args)
        if fail:
            assert result.returncode != 0 and fail.lower() in result.stderr.lower(), (args, result.stderr)
            return
        assert result.returncode == 0, (args, result.stderr)
        return json.loads(result.stdout)

    def capture():
        baseline = cli("project", "preview", repo, "WORKTREE")["baseline"]
        cli("project", "save", repo, "WORKTREE", baseline)
        return baseline

    def template(*args, **kwargs):
        return cli("workspace", "template", *args, **kwargs)

    b = capture()
    recipe = lib.root / "spec.json"
    with proxy(lib.root) as (port, pem, seen, _, _):
        advice = dict(purpose="Review checkout", use_when="Local tests suffice", stop_when="A credential is needed")
        fetch_advice = dict(advice, purpose="Check package availability")
        spec = dict(name="Demo", environment="Debian 13 • recipe v1",
                    ceiling=dict(cpus=2, memory_gib=3, max_command_seconds=40, max_ttl_seconds=600,
                                 outbound=dict(hosts=[HOST, "example.org"], proxy=f"127.0.0.1:{port}", trusted_ca=pem)),
                    dependencies=[dict(path="requirements.txt", version="fixture 1.2")],
                    profiles=[dict(name="inspect", guidance=advice, read_only=True, cpus=1, memory_gib=2,
                                   max_command_seconds=15, max_ttl_seconds=240),
                              dict(name="fetch", guidance=fetch_advice, https_hosts=[HOST], memory_gib=2)])
        recipe.write_text(json.dumps(spec))
        preview = template("preview", b, recipe)
        version = preview["version"]
        assert template("list") == []
        assert set(f["path"] for f in preview["files"]) == {"requirements.txt", "intro", "Cargo.lock"}
        assert len(preview["dependencies"]) == 2
        for dep in preview["dependencies"]:
            assert dep["sha256"] == hashlib.sha256((repo / dep["path"]).read_bytes()).hexdigest()
        assert preview["profiles"][0]["policy"]["outbound"] is None
        assert preview["profiles"][1]["policy"]["outbound"]["hosts"] == [HOST]
        assert preview["profiles"][0]["policy"]["cpus"] == 1
        assert preview["profiles"][0]["policy"]["guidance"] == advice
        changed = copy.deepcopy(spec)
        changed["profiles"][0]["guidance"]["stop_when"] = "Use the old review"
        recipe.write_text(json.dumps(changed))
        template("save", b, recipe, version, fail="changed")
        changed = copy.deepcopy(spec)
        changed["profiles"][0]["max_command_seconds"] = 14
        recipe.write_text(json.dumps(changed))
        template("save", b, recipe, version, fail="changed")
        assert template("preview", b, recipe)["version"] != version
        for bad, reason in [
            (dict(dependencies=[dict(path="missing", version="1")]), "dependency"),
            (dict(profiles=[dict(name="offline", cpus=3)]), "exceeds"),
            (dict(profiles=[dict(name="outside", https_hosts=["example.net"])]), "hosts"),
            (dict(ceiling=dict(read_only=True), profiles=[dict(name="work", read_only=False)]), "read-only"),
            (dict(ceiling=dict(browser=True), profiles=[dict(name="browser")]), "Firefox runtime"),
            (dict(prepare=["echo", "unexpected"]), "unknown field"),
        ]:
            recipe.write_text(json.dumps({**spec, **bad}))
            template("preview", b, recipe, fail=reason)
        assert template("list") == []
        recipe.write_text(json.dumps(spec))
        assert template("save", b, recipe, version) == preview
        assert template("save", b, recipe, version) == preview
        assert template("show", version) == preview
        assert len(template("list")) == 2
        print("PASS: declared and automatic dependency hashes, changed policy, denied preparation and exact review")

        (repo / "intro").write_text("modified")
        new_b = capture()
        assert new_b != b
        template("save", new_b, recipe, version, fail="changed")
        replacement = template("preview", new_b, recipe)["version"]
        assert replacement != version
        template("save", new_b, recipe, replacement)
        assert len(template("list")) == 4
        (repo / "intro").write_text("later")
        index = lib.root / ".workspace-templates" / f"{version}.json"
        assert index.stat().st_mode & 0o777 == 0o600
        assert index.parent.stat().st_mode & 0o777 == 0o700
        path = lib.root / "probe.key"
        params = ("pair", version, "inspect", "Client", "demo", path)
        template("pair", version, "absent", "Client", "demo", path, fail="unknown template profile")
        saved = index.read_bytes()
        index.write_bytes(saved + b" ")
        template(*params, fail="checksum changed")
        index.write_bytes(saved)
        source = lib.root / ".project-baselines" / b
        old = source.read_bytes()
        source.write_bytes(b"invalid")
        template(*params, fail="checksum changed")
        source.write_bytes(old)
        assert not path.exists()
        print("PASS: coexisting project versions, integrity checks and refusal without creating a key")

        inspect = template(*params)
        network_key = lib.root / "fetch.key"
        fetch = template("pair", version, "fetch", "Client", "demo", network_key)
        assert inspect["client"] != fetch["client"] and path.read_bytes() != network_key.read_bytes()
        assert inspect["available_profiles"] == ["offline"]
        assert fetch["available_profiles"] == ["offline", "approved_https"]
        assert inspect["policy"]["template"]["version"] == fetch["policy"]["template"]["version"] == version
        assert inspect["policy"]["template"]["profile"] == "inspect"
        assert inspect["policy"]["template"]["dependencies"] == preview["dependencies"]
        assert inspect["baseline"] == b and fetch["baseline"] == b
        # Two grants use exactly the same project and connection names. Neither
        # can enumerate the other, change the selected profile or read proxy data.
        def describe(key):
            return lib.rpc(key, "workspace_profile", project="demo")
        public = describe(path)
        network = describe(network_key)
        assert cli("workspace", "profile", "demo", path) == {"ok": True, "result": public}
        cli("workspace", "profile", "elsewhere", path, fail="outside")
        assert public["policy"]["guidance"] == advice and network["policy"]["guidance"] == fetch_advice
        assert set(public) == {"project", "policy"} and public["project"] == "demo"
        assert public["policy"]["template"] == dict(name="Demo", profile="inspect", version=version)
        assert public["policy"]["https_destinations"] is None and network["policy"]["https_destinations"] == [HOST]
        assert not any(s in json.dumps([public, network]) for s in (
            "proxy", "trusted_ca", "127.0.0.1", "CERTIFICATE", "requirements.txt", "Cargo.lock",
            "example.org", "client_key", "baseline", "dependencies", "lease"))
        assert "grant" in lib.rpc(path, "workspace_profile", project="other", denied=True)
        invalid = lib.cli("workspace", "call", path, data=dict(action="workspace_profile", project="demo", profile="fetch"))
        assert invalid.returncode != 0 and "unknown field" in invalid.stderr.lower(), invalid.stderr
        assert not lib.rpc(None, "activity")
        print("PASS: paired project discovery before boot, sibling isolation and redacted connection data")
        recipe.write_text(json.dumps(inspect["policy"]))
        cli("workspace", "pair", "Client", "demo", lib.root / "unreviewed.key", b, recipe, fail="template pair")
        assert not (lib.root / "unreviewed.key").exists()
        lib.stop()
        lib.start()
        request = dict(request_id="first", project="demo", conversation="a", profile="approved_https", ttl_seconds=240)
        assert "grant" in lib.rpc(path, "acquire", **request, denied=True)
        assert "grant" in lib.rpc(path, "acquire", **dict(request, profile="offline", ttl_seconds=241), denied=True)
        print("PASS: restart, fresh client identities, blocked metadata injection, network and TTL ceilings")

        def start(**req):
            s = lib.rpc(network_key, "acquire", **req)
            scope = dict(session=s["session"], run=s["run"])
            s = until(lambda: lib.rpc(network_key, "reconnect", **scope)["workspace"],
                      lambda x: x["phase"] not in ("preparing", "queued"), seconds=115)
            assert s["phase"] == "ready" and s["network"] is None, s.get("detail")
            assert s["policy"]["template"] == fetch["policy"]["template"]
            assert s["policy"]["https_destinations"] == [HOST]
            assert "trusted_ca" not in json.dumps(s) and "proxy" not in json.dumps(s)
            return dict(scope, version=s["version"])

        def cmd(lease, op, script, grant=None, **kwargs):
            return lib.rpc(network_key, "exec", **lease, operation=op, argv=["sh", "-c", script],
                           timeout=15, network_grant=grant, **kwargs)

        parent = start(**request)
        assert cmd(parent, "edit", "cat intro && echo edit > intro")["stdout"] == "original"
        grant = dict(request_id="download", operation="read", seconds=100)
        assert "outside" in lib.rpc(network_key, "request_network", **parent, **grant,
                                    host="example.org", denied=True)
        assert lib.rpc(network_key, "request_network", **parent, **grant, host=HOST)["state"] == "requested"
        assert lib.rpc(None, "network_decision", session=parent["session"], version=parent["version"],
                       request="download", decision="allow")["state"] == "approved"
        child = start(**dict(request, request_id="second", conversation="b", from_baseline_of=parent))
        assert parent["session"] != child["session"] and parent["run"] != child["run"]
        assert cmd(child, "source", "cat intro")["stdout"] == "original"
        get = f"deskvm-get https://{HOST}/pkg"
        assert "grant" in cmd(child, "read", get, "download", denied=True)
        assert seen == []
        assert cmd(parent, "read", get, "download")["stdout"] == "approved bytes"
        assert seen == ["/pkg"]
        for lease in (child, parent):
            lib.rpc(network_key, "release", **lease)
        until(lambda: lib.rpc(None, "capacity"), lambda r: r["used_vms"] == 0)
        print("PASS: isolated real-VM fork, scoped destination, one approved GET and no inherited ticket")

        assert template("remove", version)["connections_revoked"] is False
        assert all(r["version"] == replacement for r in template("list"))
        assert describe(path) == public and describe(network_key) == network
        lib.rpc(None, "revoke", client=fetch["client"])
        assert "Unpaired" in lib.rpc(network_key, "workspace_profile", project="demo", denied=True)
        assert describe(path) == public
        template("pair", version, "inspect", "Client", "demo", lib.root / "late.key", fail="cannot open")
        assert not (lib.root / "late.key").exists()
        # Removing the catalog entry is separate from revoking an issued connection.
        program = """
import sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client
binary,key,version,baseline = sys.argv[2:]
def connect():
    client = Client(Path(binary),Path(key),"demo","chat")
    job = client.workspace_profile()
    assert job["policy"]["guidance"]["purpose"] == "Review checkout"
    assert job["policy"]["template"]["version"] == version
    return client.acquire("reuse")
backend=connect()
assert backend.execute("cat intro").output=="original"
reopened=connect()
assert reopened.id==backend.id
state=reopened.status()["workspace"]
assert state["baseline"]==baseline and state["policy"]["template"]["version"]==version
assert state["policy"]["template"]["profile"]=="inspect" and state["network"] is None
assert state["policy"]["max_command_seconds"]==15 and state["policy"]["cpus"]==1
assert reopened.execute("touch late").exit_code!=0
fork=reopened.fork_baseline("copy","independent")
assert fork.status()["workspace"]["policy"]["template"]==state["policy"]["template"]
assert fork.status()["workspace"]["policy"]["guidance"]==state["policy"]["guidance"]
assert fork.execute("cat intro").output=="original"
for vm in (fork,reopened):
    vm.client.call("release",**vm._scope,version=vm._version)
"""
        subprocess.run([lib.args.deepagents_python, "-B", "-c", program,
                        str(lib.binary.parents[1] / "Resources/integrations/langchain"),
                        str(lib.binary), str(path), version, b], env=lib.env, check=True, timeout=300)
        until(lambda: lib.rpc(None, "capacity"), lambda r: r["used_vms"] == 0)
        assert (repo / "intro").read_text() == "later"
        print("PASS: independent removal, frozen connection, Deep Agents reconnect, read-only fork and cleanup")


def check_development(lib):
    import sys
    from test_development import sample
    sys.path.insert(0, str(lib.binary.parents[1] / "Resources/integrations/access"))
    import deskvm_development as dev
    service = lib.root / "operator"
    service.mkdir(mode=0o700)
    spec_path = service / "sample.json"
    spec_path.write_text(json.dumps(dict(
        version=2, actors=["tester"], expires_at=int(dev.time.time()) + 600,
        target="https://example.org/asset",
        headers=[dict(name="X-Read-Key", source="testVault", record="demo", style="raw")],
        output=dict(sha256=hashlib.sha256(dev.FIXTURE).hexdigest()))))
    spec_path.chmod(0o600)
    looked_up = []

    def lookup(_, record):
        looked_up.append(record)
        return "synthetic-marker"

    def origin(_, config, auth):
        assert auth == {"X-Read-Key": "synthetic-marker"}
        return dev.FIXTURE

    app = dev.application(service, sources={"testVault": lookup}, get=origin)

    def resource(path):
        status = []
        body = app({"REMOTE_USER": "tester", "REQUEST_METHOD": "GET", "PATH_INFO": path},
                   lambda code, _: status.append(code))
        assert status == ["200 OK"]
        return b"".join(body)

    def cli(*args):
        p = lib.cli(*args)
        assert p.returncode == 0, p.stderr
        return json.loads(p.stdout)

    roots = [lib.root / "api", lib.root / "web"]
    for repo in roots:
        sample(repo)
    pin = cli("project", "bundle-preview", *roots)["baseline"]
    cli("project", "bundle-save", pin, *roots)
    guide = (Path(__file__).resolve().parents[1] / "docs/DEVELOPMENT.md").read_text()
    spec = lib.root / "feature.json"
    spec.write_text(guide.split("```json\n", 1)[1].split("\n```", 1)[0])
    version = cli("workspace", "template", "preview", pin, spec)["version"]
    cli("workspace", "template", "save", pin, spec, version)
    example = cli("workspace", "template", "pair", version, "work", "Editor", "feature", lib.root / "feature.key")
    route = example["policy"]["outbound"]
    assert len(route["hosts"]) == 2
    assert route["bindings"] == [
        {"name": "packages", "destination": "gateway.example.org/deskvm/v1/ui-kit"},
        {"name": "status", "destination": "gateway.example.org/deskvm/v1/dev-ready"},
    ]
    lib.rpc(None, "revoke", client=example["client"])
    assert not looked_up
    with proxy(lib.root, resource) as (port, pem, seen, _, _):
        dest = HOST + dev.PREFIX + "sample"
        route = dict(hosts=[dest, HOST + dev.PREFIX + "unrelated"],
                     bindings=[dict(name="input", destination=dest),
                               dict(name="other", destination=HOST + dev.PREFIX + "unrelated")],
                     proxy=f"127.0.0.1:{port}", trusted_ca=pem)
        recipe = lib.root / "development.json"
        recipe.write_text(json.dumps(dict(name="Build", environment="Debian 13",
                              ceiling=dict(outbound=route), profiles=[dict(name="dev", https_hosts=[dest])])))
        version = cli("workspace", "template", "preview", pin, recipe)["version"]
        cli("workspace", "template", "save", pin, recipe, version)
        key = lib.root / "dev.key"
        cli("workspace", "template", "pair", version, "dev", "Developer", "feature", key)
        public = lib.rpc(key, "workspace_profile", project="feature")["policy"]
        assert public["https_destinations"] == [dest]
        assert public["resources"] == [{"name": "input", "destination": dest}]
        assert all(term not in json.dumps(public) for term in
                   ("unrelated", "testVault", "X-Read-Key", "synthetic-marker", "https://example.org/asset"))
        s = lib.rpc(key, "acquire", project="feature", request_id="start", conversation="alpha",
                    profile="approved_https", ttl_seconds=240)
        scope = dict(session=s["session"], run=s["run"])
        s = until(lambda: lib.rpc(key, "reconnect", **scope)["workspace"],
                  lambda x: x["phase"] not in ("preparing", "queued"), seconds=115)
        assert s["phase"] == "ready", s.get("detail")
        scope["version"] = s["version"]

        def command(op, script, grant=None):
            return lib.rpc(key, "exec", **scope, operation=op, argv=["sh", "-c", script],
                           timeout=20, network_grant=grant)

        assert command("files", "cat api/file web/file")["stdout"] == "apiweb"
        assert not seen and not looked_up
        for i, suffix in enumerate(["-sibling", "?extra", ""]):
            op = f"get{i}"
            grant = f"req{i}"
            req = dict(**scope, request_id=grant, operation=op, seconds=90)
            assert "outside" in lib.rpc(key, "request_network", host=HOST, denied=True, **req)
            assert lib.rpc(key, "request_network", host=dest, **req)["state"] == "requested"
            assert lib.rpc(None, "network_decision", session=s["session"], version=s["version"],
                           request=grant, decision="allow")["state"] == "approved"
            assert not seen and not looked_up
            result = command(op, f"deskvm-get https://{dest}{suffix}", grant)
            if suffix:
                assert result["exit_code"] != 0 and not seen and not looked_up, result
                # Mismatches stop before any GET. Explicitly retire the unused grant.
                assert lib.rpc(None, "network_decision", session=s["session"], version=s["version"],
                               request=grant, decision="revoke")["state"] == "revoked"
            else:
                assert result["stdout"] == dev.FIXTURE.decode(), result
                assert seen == [dev.PREFIX + "sample"] and looked_up == ["demo"]
                assert "synthetic-marker" not in json.dumps(result)
        async def mcp_read():
            from test_retained_mcp import connect, settings
            params = settings(lib, key, "feature")
            params.args[0] = str(lib.binary.parents[1] / "Resources/integrations/mcp/deskvm_mcp.py")
            async with connect(params) as harness:
                args = dict(lease=scope, request_id="file", sha256=hashlib.sha256(dev.FIXTURE).hexdigest())
                await harness.call("fetch_workspace_resource", **args, denied=True)
                req = dict(lease=scope, request_id="file", operation="stage")
                await harness.call("request_workspace_resource", **req, resource="other", denied=True)
                await harness.call("request_workspace_resource", **req, resource="input", chat="other", denied=True)
                assert "one resource" in lib.rpc(key, "request_network", **scope, resource="input",
                    request_id="file", operation="stage", host=dest, seconds=100, denied=True)
                for _ in range(2):
                    result = await harness.call("request_workspace_resource", **req, resource="input")
                    assert result["state"] == "requested"
                pending = (await harness.call("workspace_status", workspace={k: scope[k] for k in ("session", "run")}))["workspace"]
                assert pending["network"]["host"] == dest and pending["policy"]["resources"] == public["resources"]
                await harness.call("fetch_workspace_resource", **args, denied=True)
                assert len(looked_up) == 1
                lib.rpc(None, "network_decision", session=s["session"], version=s["version"],
                        request="file", decision="allow")
                fetched = await harness.call("fetch_workspace_resource", **args)
                assert fetched["exit_code"] == 0, fetched
                info = json.loads(fetched["stdout"])
                assert info["sha256"] == args["sha256"] and info["bytes"] == len(dev.FIXTURE)
                assert info["path"].startswith("/tmp/deskvm-resource-")
                assert dev.FIXTURE.decode().strip() not in json.dumps(fetched)
                assert await harness.call("fetch_workspace_resource", **args) == fetched
                assert len(looked_up) == 2

        import asyncio
        asyncio.run(mcp_read())
        lib.rpc(key, "release", **scope)
        until(lambda: lib.rpc(None, "capacity"), lambda r: r["used_vms"] == 0)
        print("PASS: approved MCP staging, metadata-only result and replay without a second lookup")
        print("PASS: two repositories, immutable review, exact path, one lazy lookup, projected output")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "template", "deepagents-python"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-templates-", dir="/tmp") as root:
        lib = Library(args, Path(root))
        try:
            lib.start()
            check(lib)
            check_development(lib)
        finally:
            if lib.process and lib.process.poll() is None:
                try:
                    for row in lib.rpc(None, "activity"):
                        if row["phase"] not in ("ended", "expired", "finalized"):
                            lib.rpc(None, "end", session=row["session"], version=row["version"])
                finally:
                    lib.stop()
            lib.log.close()
