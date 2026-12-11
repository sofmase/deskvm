"""Exercise the public MCP client/server transport with a cached Debian fixture."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters, types
from mcp.client.stdio import stdio_client
from mcp.shared.message import SessionMessage


async def check_server_loss(settings, root):
    process = await asyncio.create_subprocess_exec(
        settings.command, *settings.args, env={**os.environ, **settings.env},
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
    )
    async def send(method, params, request_id=None):
        message=dict(jsonrpc="2.0",method=method,params=params)
        if request_id is not None:
            message["id"]=request_id
        process.stdin.write(json.dumps(message).encode()+b"\n")
        await process.stdin.drain()
    try:
        async with asyncio.timeout(20):
            await send("initialize",dict(protocolVersion="2025-11-25",capabilities={},
                                         clientInfo=dict(name="DeskVM interruption check",version="1")),1)
            assert json.loads(await process.stdout.readline())["id"] == 1
            await send("notifications/initialized",{})
            await send("tools/call",dict(name="run_in_vm",arguments=dict(argv=["sleep","90"],timeout=110)),2)
            while not list((root/".sandboxes").glob("run-*")):
                await asyncio.sleep(.1)
            process.kill()
            await process.wait()
            while list((root/".sandboxes").glob("run-*")):
                await asyncio.sleep(.1)
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


async def check_cancel(settings, root):
    # Use wire request IDs selected by this client to cancel the exact running tool.
    async with stdio_client(settings) as (reader, writer):
        async def send(method, params, request_id=None):
            envelope = dict(jsonrpc="2.0", method=method, params=params)
            if request_id is not None:
                envelope["id"] = request_id
            await writer.send(SessionMessage(types.JSONRPCMessage.model_validate(envelope)))
        await send("initialize",dict(protocolVersion="2025-11-25",capabilities={},
                                     clientInfo=dict(name="DeskVM cancellation check",version="1")),1)
        assert (await reader.receive()).message.root.id == 1
        await send("notifications/initialized",{})
        await send("tools/call",dict(name="run_in_vm",arguments=dict(argv=["sleep","90"],timeout=110)),2)
        async with asyncio.timeout(15):
            while not list((root/".sandboxes").glob("run-*")):
                await asyncio.sleep(.1)
        await send("notifications/cancelled",dict(requestId=2, reason="User canceled the run"))
        async with asyncio.timeout(15):
            reply = (await reader.receive()).message.root
            assert isinstance(reply, types.JSONRPCError) and reply.id == 2, reply
            while list((root/".sandboxes").glob("run-*")):
                await asyncio.sleep(.1)


async def check(binary, template, prepared=False):
    with tempfile.TemporaryDirectory(prefix="dvm-mcp-") as directory:
        root = Path(directory)
        cache = root / ".cache"
        cache.mkdir()
        subprocess.run(["cp", "-c", template, cache/"deskvm-debian13-base-arm64.qcow2"], check=True)
        settings = StdioServerParameters(command=sys.executable, env={"DESKVM_ROOT":directory,
                                         "DESKVM_PREPARED_OS":"1" if prepared else "0"},
                                         args=[str(Path(__file__).with_name("deskvm_mcp.py")), "--binary",str(binary)])
        if prepared:
            # Exercise cancellation before the first prepared cache exists too.
            await check_cancel(settings, root)
        async with stdio_client(settings) as (reader, writer), ClientSession(reader, writer) as session:
            await session.initialize()
            discovery = await session.list_tools()
            assert [t.name for t in discovery.tools] == ["run_in_vm"]
            assert set(discovery.tools[0].inputSchema["properties"]) == {"argv", "timeout"}
            async def call(argv, timeout=30):
                tool = await session.call_tool("run_in_vm", {"argv":argv,"timeout":timeout})
                assert not tool.isError,tool
                return tool.structuredContent
            first, second = await asyncio.gather(
                call(["sh","-c","printf a > held; uname -sm; cat held"]),
                call(["sh","-c","test ! -e held && echo second >&2; exit 125"]),
            )
            assert first["stdout"] == "Linux aarch64\na" and first["exit_code"] == 0, first
            assert second["stderr"] == "second\n" and second["exit_code"] == 125, second
            assert first["invocation_id"] != second["invocation_id"]
            expired = await call(["sleep","20"], timeout=1)
            assert expired["outcome"] == "runtime_error" and "deadline" in expired["error"]
            invalid = await session.call_tool("run_in_vm", {"argv":[]})
            assert invalid.isError
            assert not list((root/".sandboxes").glob("run-*"))
        await check_cancel(settings, root)
        await check_server_loss(settings, root)
        print("PASS: MCP discovery, independent real Debian calls, guest exit versus timeout, invalid input and cleanup after cancellation or server crash.")


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",required=True,type=Path)
    parser.add_argument("--template",required=True,type=Path)
    parser.add_argument("--prepared-os",action="store_true")
    args=parser.parse_args()
    asyncio.run(check(args.binary.resolve(strict=True),args.template.resolve(strict=True),args.prepared_os))
