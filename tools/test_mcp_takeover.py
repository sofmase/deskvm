"""Cancel a real MCP upload across human takeover without modifying human files."""
import argparse
import asyncio
import base64
import hashlib
import json
from pathlib import Path
import sys
import tempfile

from mcp import types
from mcp.client.stdio import stdio_client
from mcp.shared.message import SessionMessage

from test_retained_mcp import Library, connect, lease, scope, settings, wait_state


# Delay only these fixture operations before the real CLI receives them. All
# authorization, cancellation, guest execution and responses come from DeskVM.
# The product and its ownership checks have no test bypass.
GATE = '''
import json, subprocess, sys, time
from pathlib import Path
root = Path(__file__).parent
config = json.loads((root / 'config.json').read_text())
raw = sys.stdin.buffer.read()
request = json.loads(raw)
label = config['operations'].get(request.get('operation'))
target = request.get('session') == config['session']
if target and label and request['action'] == 'exec':
    (root / (label + '.entered')).touch()
    deadline = time.monotonic() + 25
    while not (root / (label + '.release')).exists():
        if time.monotonic() >= deadline:
            sys.exit('fixture gate was not released: ' + label)
        time.sleep(.01)
result = subprocess.run([config['binary'], *sys.argv[1:]], input=raw,
                        capture_output=True, timeout=125)
if target and label and request['action'] in ('exec', 'cancel'):
    destination = root / (label + '.' + request['action'] + '.result')
    temporary = destination.with_suffix('.pending')
    temporary.write_bytes(result.stdout)
    temporary.replace(destination)
sys.stdout.buffer.write(result.stdout)
sys.stderr.buffer.write(result.stderr)
sys.exit(result.returncode)
'''


async def wait_file(path):
    async with asyncio.timeout(8):
        while not path.exists():
            await asyncio.sleep(.01)


async def check(lib):
    key, _ = lib.pair("MCP takeover")
    config = settings(lib, key, "project-a")
    async with connect(config) as harness:
        state = await harness.ready(await harness.call(
            "acquire_workspace", request_id="takeover", ttl_seconds=180))
        await harness.call("write_workspace_file", lease=lease(state), operation="seed",
                           path="destination.bin", content_base64=base64.b64encode(b"original").decode())

    operation = "takeover-upload"
    staging_id = hashlib.sha256(operation.encode()).hexdigest()
    staging = ".deskvm-upload-" + staging_id
    second_chunk = hashlib.sha256(f"{operation}:{72 * 1024}".encode()).hexdigest()
    cleanup = hashlib.sha256(f"{operation}:abort".encode()).hexdigest()
    gate = lib.root / "transport-gate"
    gate.mkdir()
    wrapper = gate / "deskvm-gate"
    wrapper.write_text(f"#!{sys.executable}\n" + GATE)
    wrapper.chmod(0o700)
    (gate / "config.json").write_text(json.dumps(dict(
        binary=str(lib.binary), session=state["session"],
        operations={second_chunk: "chunk", cleanup: "cleanup"})))
    gated = config.model_copy(deep=True)
    gated.args[gated.args.index("--binary") + 1] = str(wrapper)

    async def human_exec(control, op, program):
        result = await asyncio.to_thread(lib.rpc, None, "exec", session=state["session"],
                    version=control["version"], operation=op,
                    argv=["python3", "-I", "-c", program, staging], timeout=5)
        assert result["outcome"] == "exited" and result["exit_code"] == 0, result
        return result

    async with stdio_client(gated) as (reader, writer):
        async def send(method, params, request_id=None):
            envelope = dict(jsonrpc="2.0", method=method, params=params)
            if request_id is not None:
                envelope["id"] = request_id
            await writer.send(SessionMessage(types.JSONRPCMessage.model_validate(envelope)))

        try:
            await send("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                clientInfo=dict(name="MCP takeover fixture", version="1")), 1)
            async with asyncio.timeout(10):
                assert (await reader.receive()).message.root.id == 1
            await send("notifications/initialized", {})
            await send("tools/call", dict(name="write_workspace_file", arguments=dict(
                lease=lease(state), operation=operation, path="destination.bin",
                content_base64=base64.b64encode(b"x" * (4 * 1024 * 1024)).decode())), 2)
            # Exactly one chunk has finished when the next command reaches this
            # gate. Cancellation must be journaled before that command is sent.
            await wait_file(gate / "chunk.entered")
            await send("notifications/cancelled", dict(requestId=2, reason="Stop upload"))
            await wait_file(gate / "chunk.cancel.result")
            cancellation = json.loads((gate / "chunk.cancel.result").read_text())
            assert cancellation["ok"] and cancellation["result"]["outcome"] == "canceled_before_start", cancellation
            (gate / "chunk.release").touch()
            await wait_file(gate / "cleanup.entered")
            canceled = json.loads((gate / "chunk.exec.result").read_text())
            assert canceled["ok"] and canceled["result"]["outcome"] == "canceled", canceled

            control = await asyncio.to_thread(lib.rpc, None, "take",
                session=state["session"], version=state["version"])
            assert control["owner"] == "human" and control["version"] > state["version"], control
            await human_exec(control, "human-edit", """
import sys
from pathlib import Path
target, staged = Path('destination.bin'), Path(sys.argv[1])
assert target.read_bytes() == b'original'
assert staged.read_bytes() == b'x' * (72 * 1024)
target.write_bytes(b'human destination')
staged.write_bytes(b'human staging')
""")
            # The delayed cleanup now reaches the unchanged broker with its
            # original agent lease, after a person has edited both files.
            (gate / "cleanup.release").touch()
            async with asyncio.timeout(15):
                reply = (await reader.receive()).message.root
            assert isinstance(reply, types.JSONRPCError) and reply.id == 2, reply
            await wait_file(gate / "cleanup.exec.result")
            rejected = json.loads((gate / "cleanup.exec.result").read_text())
            assert rejected["ok"] is False and "Control" in rejected["error"], rejected
            current = await wait_state(lib, key, state, lambda s: s["active"] is None)
            assert current["phase"] == "ready" and current["owner"] == "human"
            assert current["version"] == control["version"]
            verify = """
import sys
from pathlib import Path
assert Path('destination.bin').read_bytes() == b'human destination'
assert Path(sys.argv[1]).read_bytes() == b'human staging'
"""
            await human_exec(control, "human-verify", verify)
            status = await asyncio.to_thread(lib.rpc, key, "reconnect", **scope(state))
            assert not any(e["kind"] in ("operation_started", "operation_finished")
                           and e["data"].get("operation") == cleanup for e in status["events"])
        finally:
            # Unblock only this fixture's children on an assertion or timeout.
            for name in ("chunk", "cleanup"):
                (gate / (name + ".release")).touch()

    returned = await asyncio.to_thread(lib.rpc, None, "return",
        session=state["session"], version=control["version"], note="Keep my files")
    current = await wait_state(lib, key, state, lambda s: s["owner"] == "agent")
    assert current["version"] == returned["version"] > control["version"]
    async with connect(config) as harness:
        # Returning control must not revive the obsolete cleanup lease.
        sys.path.append(str(Path(__file__).resolve().parents[1] / "integrations"))
        from deskvm_files import ABORT
        await harness.command(state, cleanup,
                              ["python3", "-I", "-c", ABORT, "destination.bin", staging_id], denied=True)
        assert (await harness.command(current, "after-return",
                    ["python3", "-I", "-c", verify, staging]))["exit_code"] == 0
        fresh = await harness.call("write_workspace_file", lease=lease(current), operation="fresh-upload",
            path="destination.bin", content_base64=base64.b64encode(b"new agent result").decode())
        assert fresh["bytes"] == len(b"new agent result")
        read = await harness.call("read_workspace_file", lease=lease(current), operation="read-fresh", path="destination.bin")
        assert base64.b64decode(read["content_base64"]) == b"new agent result"
        assert (await harness.command(current, "staging-still-owned",
            ["python3", "-I", "-c", "import sys; from pathlib import Path; assert Path(sys.argv[1]).read_bytes() == b'human staging'", staging]))["exit_code"] == 0
        await harness.call("release_workspace", lease=lease(current))
    assert not (lib.root / ".workspaces" / state["session"]).exists()
    print("PASS: protocol cancellation stops a delayed chunk; takeover denies cleanup; human edits survive; old cleanup stays denied after handback; fresh work succeeds and release removes the VM", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "template"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-mcp-takeover-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            asyncio.run(check(lib))
        finally:
            lib.stop()
            lib.log.close()
