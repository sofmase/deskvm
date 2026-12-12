"""Exercise retained MCP tools against real isolated Debian and Firefox workspaces."""
import argparse
import asyncio
import base64
from contextlib import asynccontextmanager
import hashlib
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import time

from mcp import ClientSession, StdioServerParameters, types
from mcp.client.stdio import stdio_client
from mcp.shared.message import SessionMessage
from check_workspace_browser import prepare_browser_project
from workspace_browser_fixture import button_visible

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library = fixture["Library"]
SERVER = Path(__file__).resolve().parents[1] / "integrations/mcp/deskvm_mcp.py"


def scope(state):
    return {k: state[k] for k in ("session", "run")}


def lease(state):
    return {**scope(state), "version": state["version"]}


def settings(lib, key, project="web"):
    return StdioServerParameters(command=sys.executable, env=lib.env,
                                 args=[str(SERVER), "--binary", str(lib.binary),
                                       "--client-key", str(key), "--project", project,
                                       "--conversation", "alpha"])


class Harness:
    def __init__(self, client):
        self.client = client

    async def call(self, name, *, chat="alpha", denied=False, **arguments):
        result = await self.client.call_tool(name, arguments, meta={"io.deskvm/conversation": chat})
        assert result.isError == denied, result
        return result if denied else result.structuredContent

    async def ready(self, state, chat="alpha"):
        deadline = time.monotonic() + 90
        while state["phase"] in ("queued", "preparing") and time.monotonic() < deadline:
            await asyncio.sleep(.1)
            state = (await self.call("workspace_status", workspace=scope(state), chat=chat))["workspace"]
        assert state["phase"] == "ready", state
        return state

    async def command(self, state, operation, argv, **kwargs):
        return await self.call("execute_in_workspace", lease=lease(state), operation=operation, argv=argv, **kwargs)


@asynccontextmanager
async def connect(config):
    async with stdio_client(config) as (reader, writer), ClientSession(reader, writer) as client:
        await client.initialize()
        yield Harness(client)


async def wait_state(lib, key, state, predicate):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        value = await asyncio.to_thread(lib.rpc, key, "reconnect", **scope(state))
        if predicate(value["workspace"]):
            return value["workspace"]
        await asyncio.sleep(.05)
    raise AssertionError(value)


async def protocol_cancel(config, lib, key, state, upload=None):
    arguments = upload or dict(lease=lease(state), operation="protocol-cancel",
                              argv=["sleep", "90"], timeout=110)
    tool = "write_workspace_file" if upload else "execute_in_workspace"
    async with stdio_client(config) as (reader, writer):
        async def send(method, params, request_id=None):
            envelope = dict(jsonrpc="2.0", method=method, params=params)
            if request_id is not None:
                envelope["id"] = request_id
            await writer.send(SessionMessage(types.JSONRPCMessage.model_validate(envelope)))
        await send("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                                     clientInfo=dict(name="Retained MCP cancellation", version="1")), 1)
        assert (await reader.receive()).message.root.id == 1
        await send("notifications/initialized", {})
        await send("tools/call", dict(name=tool, arguments=arguments), 2)
        if upload:
            first_chunk = hashlib.sha256(f"{upload['operation']}:0".encode()).hexdigest()
            async with asyncio.timeout(20):
                while True:
                    status = await asyncio.to_thread(lib.rpc, key, "reconnect", **scope(state))
                    if any(e["kind"] == "operation_finished" and e["data"]["operation"] == first_chunk
                           for e in status["events"]):
                        break
                    await asyncio.sleep(.01)
        else:
            await wait_state(lib, key, state, lambda s: s["active"] == "protocol-cancel")
        await send("notifications/cancelled", dict(requestId=2, reason="Stop this command"))
        async with asyncio.timeout(20):
            reply = (await reader.receive()).message.root
            assert isinstance(reply, types.JSONRPCError) and reply.id == 2, reply
        await wait_state(lib, key, state, lambda s: s["active"] is None)
    return arguments


async def server_loss(config, lib, key, state):
    arguments = dict(lease=lease(state), operation="server-loss",
                     argv=["sh", "-c", "echo once >> surviving-command; sleep 2; cat surviving-command"], timeout=10)
    process = await asyncio.create_subprocess_exec(config.command, *config.args, env=config.env,
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
    async def send(method, params, request_id=None):
        envelope = dict(jsonrpc="2.0", method=method, params=params)
        if request_id is not None:
            envelope["id"] = request_id
        process.stdin.write(json.dumps(envelope).encode() + b"\n")
        await process.stdin.drain()
    try:
        await send("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                                     clientInfo=dict(name="Retained MCP recovery", version="1")), 1)
        assert json.loads(await process.stdout.readline())["id"] == 1
        await send("notifications/initialized", {})
        await send("tools/call", dict(name="execute_in_workspace", arguments=arguments), 2)
        await wait_state(lib, key, state, lambda s: s["active"] == "server-loss")
        process.kill()
        await process.wait()
        await wait_state(lib, key, state, lambda s: s["active"] is None)
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
    return arguments


async def check(lib):
    key, _ = prepare_browser_project(lib)
    config = settings(lib, key)
    unpaired = StdioServerParameters(command=sys.executable, env=lib.env,
                                    args=[str(SERVER), "--binary", str(lib.binary)])
    async with connect(unpaired) as fresh:
        assert "workspace_profile" not in {t.name for t in (await fresh.client.list_tools()).tools}
    async with connect(settings(lib, key, project="different")) as mismatch:
        await mismatch.call("workspace_profile", denied=True)
    async with connect(config) as harness:
        job = await harness.call("workspace_profile")
        assert job["project"] == "web" and "guidance" not in job["policy"]
        assert not lib.rpc(None, "activity")
        print("PASS: discovery excluded on disposable server, refused wrong project and returned legacy limits before launch", flush=True)
        tools = (await harness.client.list_tools()).tools
        names = {tool.name for tool in tools}
        assert len(names) == 25 and {"request_workspace_resource", "fetch_workspace_resource", "workspace_profile", "workspace_command_output", "report_workspace_task", "acquire_workspace", "ask_workspace_human", "observe_workspace_window", "offered_workspaces", "accept_workspace_offer", "park_workspace", "resume_workspace", "cancel_workspace_resume"} <= names
        assert not any("owner" in name or "pair" in name for name in names)
        assert all("key" not in tool.inputSchema.get("properties", {}) for tool in tools)
        first, second = await asyncio.gather(
            harness.call("acquire_workspace", request_id="same-request", ttl_seconds=600),
            harness.call("acquire_workspace", request_id="same-request", ttl_seconds=600, chat="beta"),
        )
        first, second = await asyncio.gather(harness.ready(first), harness.ready(second, "beta"))
        assert first["session"] != second["session"]
        repeat = await harness.call("acquire_workspace", request_id="same-request", ttl_seconds=600)
        assert scope(first) == scope(repeat)
        await harness.call("acquire_workspace", request_id="same-request", ttl_seconds=601, denied=True)
        await harness.call("workspace_status", workspace=scope(first), chat="beta", denied=True)
        await harness.call("workspace_status", workspace={**scope(first), "run": second["run"]}, denied=True)
        await harness.call("execute_in_workspace", lease={**lease(first), "owner":True}, operation="owner", argv=["true"], denied=True)
        payload = bytes(range(256)) * 800
        encoded = base64.b64encode(payload).decode()
        args = dict(lease=lease(first), operation="binary-upload", path="binary.dat", content_base64=encoded)
        assert (await harness.call("write_workspace_file", **args))["bytes"] == len(payload)
        assert await harness.call("write_workspace_file", **args) == dict(operation="binary-upload", path="binary.dat", bytes=len(payload))
        read = await harness.call("read_workspace_file", lease=lease(first), operation="binary-read", path="binary.dat")
        assert base64.b64decode(read["content_base64"]) == payload
        invalid = await harness.call("read_workspace_file", lease=lease(first), operation="bad-path", path="/etc/passwd")
        assert invalid["exit_code"] != 0
        once = ["sh", "-c", "echo one >> count; cat count"]
        result = await harness.command(first, "once", once)
        assert result["stdout"] == "one\n" and result == await harness.command(first, "once", once)
        await harness.command(first, "once", ["false"], denied=True)
        assert (await harness.call("cancel_workspace_command", lease=lease(first), operation="early"))["outcome"] == "canceled_before_start"
        assert (await harness.command(first, "early", ["sh", "-c", "touch should-not-exist"]))["outcome"] == "canceled"
        assert (await harness.command(first, "check-early", ["test", "!", "-e", "should-not-exist"]))["exit_code"] == 0
        assert (await harness.command(second, "sibling", ["test", "!", "-e", "binary.dat"], chat="beta"))["exit_code"] == 0
        before_park = first
        await harness.call("park_workspace", lease=lease(first), request_id="save", chat="beta", denied=True)
        await harness.call("park_workspace", lease=lease(first), request_id="save")
        deadline = time.monotonic() + 180
        while True:
            first = (await harness.call("workspace_status", workspace=scope(first)))["workspace"]
            if first["phase"] == "parked":
                break
            assert first["phase"] == "parking" and time.monotonic() < deadline, first
            await asyncio.sleep(.1)
        assert first["expires"] == before_park["expires"]
        assert (await harness.call("park_workspace", lease=lease(before_park), request_id="save"))["transition"]["status"] == "succeeded"
        limits = lib.rpc(None, "capacity", limits=None)["limits"]
        lib.rpc(None, "capacity", limits=dict(max_vms=1, memory_gib=2))
        queued = (await harness.call("resume_workspace", lease=lease(first), request_id="resume-cancel"))["workspace"]
        assert queued["phase"] == "resume_queued"
        first = (await harness.call("cancel_workspace_resume", lease=lease(queued), request_id="cancel"))["workspace"]
        assert first["phase"] == "parked"
        await harness.call("release_workspace", lease=lease(second), chat="beta")
        await harness.call("resume_workspace", lease=lease(first), request_id="resume")
        deadline = time.monotonic() + 180
        while True:
            first = (await harness.call("workspace_status", workspace=scope(first)))["workspace"]
            if first["phase"] == "ready":
                break
            assert first["phase"] in ("resume_queued", "restoring") and time.monotonic() < deadline, first
            await asyncio.sleep(.1)
        await harness.command(before_park, "stale-after-resume", ["true"], denied=True)
        read = await harness.call("read_workspace_file", lease=lease(first), operation="read-after-resume", path="binary.dat")
        assert base64.b64decode(read["content_base64"]) == payload
        lib.rpc(None, "capacity", limits=limits)
        print("PASS: retained MCP park/resume/cancel, unchanged deadline, chat binding, request replay and fresh lease", flush=True)
        fork = await harness.ready(await harness.call("acquire_workspace", request_id="fork", ttl_seconds=600, from_baseline_of=lease(first)))
        assert fork["parent"] == first["session"]
        assert (await harness.command(fork, "fork-baseline", ["sh", "-c", "test -f index.html && test ! -e binary.dat"]))["exit_code"] == 0
        # A valid browser frame can precede both the document and the first paint.
        # Only repeat observations. The click and keystroke must each happen once.
        async def painted(expected, window=None):
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                observed = await harness.client.call_tool("observe_workspace_window", dict(lease=lease(first)))
                assert not observed.isError
                view = observed.structuredContent
                if window is None:
                    window = view["window"]
                assert window == view["window"] and window > 0
                pixels = next(item.data for item in observed.content if item.type == "image")
                if expected in view["title"] and button_visible(pixels, view["width"], view["height"]):
                    return view
                await asyncio.sleep(.08)
            raise AssertionError("The expected page and control did not appear in the same window")

        page = await painted("|0|")
        window = page["window"]
        await harness.call("click_workspace_window", lease=lease(first), operation="click", window=window, x=170, y=200)
        for pressed in (True, False):
            await harness.call("key_workspace_window", lease=lease(first), operation=f"key-{pressed}", window=window, code=35, pressed=pressed)
        await painted(page["title"].split("|")[0] + "|1|h", window)
        answers = await asyncio.gather(*[
            harness.call("ask_workspace_human", lease=lease(s), operation="same-question", question="Choose this layout")
            for s in (first, fork)
        ])
        assert answers[0]["activity_url"] != answers[1]["activity_url"]
        updated = []
        for state, answer in reversed(list(zip((first, fork), answers))):
            await harness.call("observe_workspace_window", lease=lease(state), denied=True)
            await harness.call("cancel_workspace_command", lease=lease(state), operation="wrong-owner", denied=True)
            control = await asyncio.to_thread(lib.rpc, None, "take", session=state["session"], version=answer["version"])
            await harness.call("workspace_activity_link", workspace=scope(state))
            note = state["session"][:8]
            control = await asyncio.to_thread(lib.rpc, None, "return", session=state["session"], version=control["version"], note=note)
            status = await harness.call("workspace_status", workspace=scope(state))
            decision = next(e for e in reversed(status["events"]) if e["kind"] == "returned")
            assert decision["data"]["request"] == "same-question" and decision["data"]["note"] == note
            assert decision["data"]["version"] == control["version"]
            ready = await harness.call("workspace_decision", workspace=scope(state), request_id="same-question")
            assert ready["outcome"] == "ready" and ready["lease"] == lease(status["workspace"])
            updated.append(status["workspace"])
        fork, first = updated
        await harness.call("release_workspace", lease=lease(fork))
        next_ask = await harness.call("ask_workspace_human", lease=lease(first), operation="new-question", question="Confirm again")
        control = lib.rpc(None, "take", session=first["session"], version=next_ask["version"])
        lib.rpc(None, "return", session=first["session"], version=control["version"], note="Confirmed")
        first = (await harness.call("workspace_status", workspace=scope(first)))["workspace"]
        old = await harness.call("workspace_decision", workspace=scope(first), request_id="same-question")
        assert old["outcome"] == "superseded" and "lease" not in old
        assert (await harness.call("workspace_decision", workspace=scope(first), request_id="new-question"))["lease"] == lease(first)
        stale = dict(lease(first), version=1)
        await harness.call("cancel_workspace_command", lease=stale, operation="late", denied=True)
        assert (await harness.command(first, "seed-cancel", ["sh", "-c", "echo kept > cancellation-marker"]))["exit_code"] == 0
        await harness.call("write_workspace_file", lease=lease(first), operation="seed-upload", path="upload-cancel.bin",
                           content_base64=base64.b64encode(b"original").decode())
        print("PASS: retained MCP discovery, scoped conversations, binary files, idempotent commands, baseline fork, images, input and reverse-order human decisions", flush=True)

    canceled = await protocol_cancel(config, lib, key, first)
    lost = await server_loss(config, lib, key, first)
    upload = dict(lease=lease(first), operation="upload-cancel", path="upload-cancel.bin",
                  content_base64=base64.b64encode(b"x" * (4 * 1024 * 1024)).decode())
    await protocol_cancel(config, lib, key, first, upload)
    async with connect(config) as harness:
        original = await harness.call("read_workspace_file", lease=lease(first), operation="read-interrupted", path="upload-cancel.bin")
        assert base64.b64decode(original["content_base64"]) == b"original"
        staging = ".deskvm-upload-" + hashlib.sha256(upload["operation"].encode()).hexdigest()
        assert (await harness.command(first, "staging-cleaned", ["test", "!", "-e", staging]))["exit_code"] == 0
        complete = await harness.call("write_workspace_file", **dict(upload, operation="upload-restart"))
        assert complete["bytes"] == 4 * 1024 * 1024
        read = await harness.call("read_workspace_file", lease=lease(first), operation="read-restarted", path="upload-cancel.bin")
        assert read["content_base64"] == upload["content_base64"]
        assert (await harness.call("execute_in_workspace", **canceled))["outcome"] == "canceled"
        assert (await harness.command(first, "after-cancel", ["cat", "cancellation-marker"]))["stdout"] == "kept\n"
        recovered = await harness.call("execute_in_workspace", **lost)
        assert recovered["stdout"] == "once\n"
        assert (await harness.command(first, "count-after-reconnect", ["cat", "surviving-command"]))["stdout"] == "once\n"
        assert (await harness.call("cancel_workspace_command", lease=lease(first), operation="server-loss"))["outcome"] == "finished"
        await harness.call("request_workspace_https", lease=lease(first), request_id="offline", operation="get", host="example.com", denied=True)
        await harness.call("release_workspace", lease=lease(first))
        await harness.command(first, "ended", ["true"], denied=True)
    print("PASS: MCP protocol cancellation preserves files, reconnect after server death replays once, stale control and offline grants are rejected, release ends access", flush=True)
    print("PASS: canceled multipart upload preserves its destination, a new operation restarts it, and obsolete human answers return no usable lease", flush=True)


async def check_network(lib):
    from check_workspace_network import HOST, proxy
    with proxy(lib.root) as (port, pem, seen, _, _):
        policy = lib.root / "mcp-network.json"
        policy.write_text(json.dumps(dict(max_command_seconds=10, read_only=True,
                            outbound=dict(hosts=[HOST], proxy=f"127.0.0.1:{port}", trusted_ca=pem))))
        key = lib.root / "mcp-network.key"
        lib.cli("workspace", "pair", "MCP network", "pkg", key, "-", policy).check_returncode()
        async with connect(settings(lib, key, "pkg")) as harness:
            state = await harness.ready(await harness.call("acquire_workspace", request_id="network", profile="approved_https", ttl_seconds=120))
            assert state["policy"]["read_only"] and state["policy"]["max_command_seconds"] == 10
            denied = await harness.call("write_workspace_file", lease=lease(state), operation="read-only", path="file", content_base64="eA==")
            assert denied["exit_code"] != 0
            request = dict(lease=lease(state), request_id="get", operation="read", host=HOST)
            grant = await harness.call("request_workspace_https", **request)
            assert grant["state"] == "requested"
            command = dict(lease=lease(state), operation="read", network_grant="get", argv=["deskvm-get", f"https://{HOST}/mcp"])
            await harness.call("execute_in_workspace", **command, denied=True)
            lib.rpc(None, "network_decision", session=state["session"], version=state["version"], request="get", decision="allow")
            result = await harness.call("execute_in_workspace", **command)
            assert result["stdout"] == "approved bytes" and seen == ["/mcp"]
            assert await harness.call("execute_in_workspace", **command) == result and seen == ["/mcp"]
            await harness.call("release_workspace", lease=lease(state))
    print("PASS: retained MCP respects paired read-only and timeout limits and consumes one owner-approved HTTPS grant", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "template", "desktop-template", "browser-pack"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    args.activity_png = None
    with tempfile.TemporaryDirectory(prefix="dvm-retained-mcp-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            asyncio.run(check(lib))
            asyncio.run(check_network(lib))
        finally:
            lib.stop()
            lib.log.close()
