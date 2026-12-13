"""Exercise the installed native MCP server and CLI. No owner inputs or personal VMs."""
import argparse
import asyncio
import base64
import fcntl
import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from mcp import ClientSession, StdioServerParameters, types
from mcp.shared.message import SessionMessage
from mcp.client.stdio import stdio_client


async def check(binary, env, source, observe):
    chat = uuid.uuid4().hex
    params = StdioServerParameters(command=str(binary), args=["mcp", "--conversation", chat], env=env)

    def cli(*args, data=None, check=True):
        return subprocess.run([binary, *args], input=json.dumps(data), text=True, capture_output=True,
                              check=check, env=env, timeout=30)

    async with stdio_client(params) as pipes, ClientSession(*pipes) as s:
        info = await s.initialize()
        assert info.serverInfo.name == "DeskVM"
        tools = {t.name for t in (await s.list_tools()).tools}
        assert tools == {t["name"] for t in json.loads(cli("agent", "tools").stdout)}
        assert {"workspace_status", "acquire_workspace", "workspace_decision", "ask_workspace_human"} <= tools
        assert not ({"owner", "workspace_profile", "approve", "pair", "take", "return"} & tools)

        async def tool(name, **args):
            result = await s.call_tool(name, args)
            assert not result.isError, (name, result.content)
            return result.structuredContent

        assert "workspace_manifest" in tools
        for malformed in ({"workspace_id":"new"}, {"workspace_id":"new","expected_revision":"-","manifest_json":"{}"},
                          {"workspace_id":"a"*64,"approve":True},{"workspace_id":"/tmp/invalid"},
                          {"workspace_id":"a"*64,"manifest_json":"{}"}):
            assert (await s.call_tool("workspace_manifest",malformed)).isError
        catalog = await tool("deskvm_capabilities")
        assert catalog == json.loads(cli("capabilities").stdout)
        profile = await tool("deskvm_capabilities", feature="profile")
        assert profile["authority"] == "paired" and "workspace_profile" not in catalog["tools"]
        assert (await tool("deskvm_capabilities", feature="light"))["id"] == "light"
        acquire = next(t for t in (await s.list_tools()).tools if t.name == "acquire_workspace")
        assert "development" in acquire.inputSchema["properties"]["source"]["enum"]
        assert (await tool("deskvm_capabilities", feature="development-reads"))["authority"] == "paired"
        for arg in [{"source": "development", "roots": ["/"]}, {"source": "development", "approve": True},
                    {"profile": "approved_https"}, {"approve": True}, {"path": "/"}, {"ttl_seconds": 0}]:
            assert (await s.call_tool("acquire_workspace", {"request_id": "blocked", **arg})).isError
        assert not (Path(env["DESKVM_ROOT"]) / ".workspaces").exists()
        print(f"PASS discovery, {len(tools)} tools, {len(catalog['features'])} capabilities, no setup writes", flush=True)
        if not source:
            return
        start = time.monotonic()
        setup = dict(name="Statements", guidance=dict(purpose="Build the monthly report", use_when="An offline copy is enough", stop_when="A record is missing"))
        request = dict(request_id="first", source=source, ttl_seconds=600, run_seconds=480, setup=setup)
        for invalid in [{"setup": {"name": " "}}, {"setup": {**setup, "token": "denied"}},
                        {"reuse": "absent"}, {"setup": {**setup, "read_only": "false"}}]:
            assert (await s.call_tool("acquire_workspace", {**request, **invalid})).isError
        state = await tool("acquire_workspace", **request)
        ids = {k: state[k] for k in ("session", "run")}
        print("Acquired", source, state["phase"], flush=True)
        while state["phase"] in ("queued", "preparing") and time.monotonic() - start < 180:
            await asyncio.sleep(.25)
            state = (await tool("workspace_status", workspace=ids))["workspace"]
        assert state["phase"] == "ready" and state["owner"] == "agent", state
        assert state["profile"] == "offline" and state["policy"]["lightweight"]
        assert state["policy"]["browser"] == (source == "demo")
        assert state["policy"]["memory_gib"] == state["policy"]["cpus"] == 1
        lease = dict(**ids, version=state["version"])
        print(f"PASS ready in {time.monotonic()-start:.2f}s, offline Light", flush=True)
        assert (await tool("acquire_workspace", **request))["run"] == ids["run"]
        assert (await s.call_tool("acquire_workspace", {**request, "source": "preview"})).isError
        assert cli("agent", "call", "workspace_status", "--conversation", "wrong",
                   data={"workspace": ids}, check=False).returncode != 0
        assert json.loads(cli("agent", "call", "workspace_status", "--conversation", chat,
                              data={"workspace": ids}).stdout)["workspace"]["run"] == ids["run"]
        boot = ["sh", "-ec", "uname -sm; test ! -e /run/deskvm-browser-ready; cat /proc/sys/kernel/random/boot_id"]
        before = await tool("execute_in_workspace", lease=lease, operation="identify", argv=boot)
        assert before["exit_code"] == 0 and before["stdout"].startswith("Linux aarch64\n"), before
        print("PASS Linux, inactive browser, same-chat replay and foreign-chat denial", flush=True)
        link = await tool("workspace_activity_link", workspace=ids)
        assert link["url"] == "deskvm://workspace/{session}/{run}".format(**ids)
        missing = await tool("workspace_decision", workspace=ids, request_id="never-issued")
        assert missing["outcome"] == "pending" and "lease" not in missing
        if source == "empty":
            await tool("execute_in_workspace", lease=lease, operation="stop", stream=True,
                       argv=["sh", "-c", "echo visible; sleep 30"])
            cursor = {}
            seen = False
            async with asyncio.timeout(15):
                while True:
                    page = await tool("workspace_command_output", lease=lease, operation="stop", **cursor)
                    cursor = dict(cursor=page["next_cursor"])
                    if "visible" in page["stdout"] and not seen:
                        seen = True
                        await tool("cancel_workspace_command", lease=lease, operation="stop")
                    if page["done"]:
                        assert seen and page["outcome"] == "canceled", page
                        break
                    await asyncio.sleep(.1)

            # A separate transport for the same chat exercises cancellation of an in-flight MCP request.
            async with stdio_client(params) as (reader, writer), asyncio.timeout(20):
                async def send(method, body, id=None):
                    request = dict(jsonrpc="2.0", method=method, params=body)
                    if id is not None:
                        request["id"] = id
                    await writer.send(SessionMessage(types.JSONRPCMessage.model_validate(request)))
                await send("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                                              clientInfo=dict(name="cancel-check", version="1")), 1)
                assert (await reader.receive()).message.root.id == 1
                await send("notifications/initialized", {})
                args = dict(lease=lease, operation="interrupt", argv=["sleep", "30"])
                await send("tools/call", dict(name="execute_in_workspace", arguments=args), 2)
                while (await tool("workspace_status", workspace=ids))["workspace"]["active"] != "interrupt":
                    await asyncio.sleep(.1)
                await send("notifications/cancelled", dict(requestId=2, reason="Stop this command"))
                while (await tool("workspace_status", workspace=ids))["workspace"]["active"] is not None:
                    await asyncio.sleep(.1)
                assert (await tool("execute_in_workspace", **args))["outcome"] == "canceled"
            print("PASS stream, explicit and transport cancellation, reconnect, no lease for a missing decision", flush=True)
        if source == "demo":
            r = await tool("read_workspace_file", lease=lease, operation="baseline", path="receipt.txt")
            assert base64.b64decode(r["content_base64"]) == b"Waiting for input\n"
        payload = base64.b64encode(os.urandom(80000)).decode()
        result = await tool("write_workspace_file", lease=lease, operation="put", path="test.bin",
                            content_base64=payload)
        assert result.get("bytes") == 80000, result
        result = await tool("read_workspace_file", lease=lease, operation="get", path="test.bin")
        assert result["content_base64"] == payload
        after = await tool("execute_in_workspace", lease=lease, operation="verify", argv=boot)
        assert after["stdout"] == before["stdout"] and after["exit_code"] == 0
        print("PASS 80 KB atomic transfer, readback and boot continuity", flush=True)
        if observe:
            frame = await s.call_tool("observe_workspace_window", {"lease": lease})
            assert not frame.isError and any(c.type == "image" and base64.b64decode(c.data).startswith(b"\x89PNG")
                                             for c in frame.content), frame.content[0]
            print("PASS on-demand guest Firefox image, no input sent", flush=True)
        await tool("report_workspace_task", lease=lease, state="completed", revision=1, summary="Isolated check complete")
        await tool("release_workspace", lease=lease)
        print("PASS task report and isolated guest cleanup", flush=True)
        reuse = dict(**{**request, "request_id": "second"}, reuse="first")
        assert (await s.call_tool("acquire_workspace", {**reuse, "setup": {**setup, "name":"Other"}})).isError
        assert cli("agent","call","acquire_workspace","--conversation","other",data=reuse,check=False).returncode
        next_state = await tool("acquire_workspace", **reuse)
        fresh = {k:next_state[k] for k in ("session","run")}
        assert fresh["session"] != ids["session"] and fresh["run"] != ids["run"]
        until = time.monotonic()+90
        while next_state["phase"] in ("queued","preparing") and time.monotonic()<until:
            await asyncio.sleep(.25)
            next_state = (await tool("workspace_status", workspace=fresh))["workspace"]
        assert next_state["phase"]=="ready" and next_state["project"]=="Statements", next_state
        inv=json.loads(cli("workspaces","list").stdout)
        assert inv["live"] and not inv["unavailable"]
        w, = [w for w in inv["workspaces"] if w["name"] == "Statements"]
        assert w["saved"] and w["instances"][0]["run"]==fresh["run"]
        assert "client_key" not in str(inv) and "monthly report" not in str(inv)
        fresh_lease=dict(**fresh,version=next_state["version"])
        verify=await tool("execute_in_workspace",lease=fresh_lease,operation="fresh",argv=boot)
        assert verify["stdout"] != before["stdout"]
        await tool("release_workspace",lease=fresh_lease)
        print("PASS saved definition, fresh guest, immutable source, isolated chats and owner inventory",flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--live", choices=["demo", "empty"])
    parser.add_argument("--image", type=Path)
    parser.add_argument("--observe", action="store_true", help="Open Firefox on an independent demo test, never send input")
    options = parser.parse_args()
    binary = options.binary.resolve(strict=True)
    if options.observe and options.live != "demo":
        parser.error("--observe needs --live demo")
    scratch = Path(tempfile.mkdtemp(prefix="dv-agent-", dir="/private/tmp"))
    env = dict(os.environ, DESKVM_ROOT=str(scratch), HOME=str(scratch / "home"))
    Path(env["HOME"]).mkdir()
    try:
        if options.image:
            assets = json.loads(subprocess.check_output([binary, "debian-image", "list"], env=env))
            result = json.loads(subprocess.check_output(
                [binary, "api", "debian-image", "import", options.image], env=env, timeout=60))
            assert result["exit_code"] == 0 and result["output"] in assets, result
            image = result["output"]["file"]
            if options.live:
                assert ("desktop" in image) == (options.live == "demo"), "Use desktop for demo or base for empty"
            assert (scratch / ".cache" / image).is_file()
            print("PASS installed official Debian image through the owner API", flush=True)
        asyncio.run(check(binary, env, options.live, options.observe))
    finally:
        # AppKit can leave a stale socket inode. Wait on the actual Library
        # exclusion lock and verify the worker directories retired.
        if (scratch / ".deskvm.sock").exists():
            subprocess.run([binary, "quit"], check=True, env=env, timeout=30)
        lock = scratch / ".workspaces/owner.lock"
        if lock.exists():
            with lock.open("rb") as guard:
                for _ in range(300):
                    try:
                        fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        break
                    except BlockingIOError:
                        time.sleep(.1)
                else:
                    raise RuntimeError(f"Library still running in {scratch}")
                if any((scratch / ".workspaces").glob("*/launched")):
                    raise RuntimeError(f"Check guest cleanup in {scratch}")
                shutil.rmtree(scratch)
        elif not (scratch / ".deskvm.sock").exists():
            shutil.rmtree(scratch)


if __name__ == "__main__":
    main()
