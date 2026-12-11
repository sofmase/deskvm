"""Reconnect real harnesses to bounded output from isolated retained Debian guests."""
import argparse
import asyncio
import json
from pathlib import Path
import subprocess
import tempfile

from test_retained_mcp import Library, connect, lease, scope, settings, wait_state


async def read_until(harness, state, op, cursor=None, *, until_done=True):
    stdout, stderr = [], []
    async with asyncio.timeout(30):
        while True:
            page = await harness.call("workspace_command_output", lease=lease(state),
                                      operation=op, cursor=cursor)
            assert page["operation"] == op
            assert max(len(page["stdout"]), len(page["stderr"])) <= 8192
            stdout.append(page["stdout"])
            stderr.append(page["stderr"])
            cursor = page["next_cursor"]
            if page["done"] or (not until_done and any(stdout) and any(stderr)):
                return "".join(stdout), "".join(stderr), page
            if not page["stdout"] and not page["stderr"]:
                await asyncio.sleep(.1)


async def check(lib):
    key, client = lib.pair("Streaming")
    other, _ = lib.pair("Sibling")
    config = settings(lib, key, "project-a")
    adapters = Path(config.args[0]).parents[1]
    if lib.binary.parent.name == "MacOS":
        adapters = lib.binary.parents[1] / "Resources/integrations"
        config.args[:1] = ["-B", str(adapters / "mcp/deskvm_mcp.py")]
    script = """import os, time
with open('calls','a') as f: f.write('once\\n')
os.write(1,b'first\\n'+bytes([240,159]))
os.write(2,b'early error\\n')
time.sleep(4)
os.write(1,bytes([154,128])+b'a'*8187+'🌐'.encode()+b'b'*16000)
os.write(2,b'z'*9500+b'\\n')
raise SystemExit(7)"""
    argv = ["python3", "-c", script]
    async with connect(config) as harness:
        state = await harness.ready(await harness.call("acquire_workspace", request_id="create"))
        started = await harness.command(state, "watch", argv, stream=True, timeout=30)
        assert started["outcome"] == "pending", started
        first, early, page = await read_until(harness, state, "watch", until_done=False)
        assert first == "first\n" and early == "early error\n" and not page["done"], page
        cursor = page["next_cursor"]
        assert cursor["stdout"] == 6
        assert (await harness.command(state, "watch", argv, stream=True, timeout=30)) == started
        await harness.command(state, "watch", ["false"], stream=True, denied=True)
        await harness.call("workspace_command_output", lease=lease(state), operation="watch",
                           chat="beta", denied=True)
        lib.rpc(other, "command_output", **lease(state), operation="watch", denied=True)
        assert lib.rpc(key, "reconnect", **scope(state))["workspace"]["active"] == "watch"
    # The first server exited while the command was still in flight.
    async with connect(config) as harness:
        rest, err, last = await read_until(harness, state, "watch", cursor)
        assert rest == "🚀" + "a"*8187 + "🌐" + "b"*16000 and err == "z"*9500 + "\n"
        assert last["exit_code"] == 7 and last["outcome"] == "exited"
        repeat = await harness.command(state, "watch", argv, stream=True, timeout=30)
        assert repeat == dict(operation="watch", outcome="exited", exit_code=7), repeat
        assert (await harness.command(state, "calls", ["cat", "calls"]))["stdout"] == "once\n"
        assert (await read_until(harness, state, "watch", cursor))[:2] == (rest, err)
        assert (await read_until(harness, state, "watch", last["next_cursor"]))[:2] == ("", "")
        await harness.call("workspace_command_output", lease=lease(state), operation="watch",
                           cursor=dict(cursor, stderr=999999), denied=True)
        await harness.call("workspace_command_output", lease=lease(state), operation="calls", denied=True)
        print("PASS: live split UTF-8, separate stderr, bounded pages, disconnect, exact cursor replay and one execution")

        running = ["sh", "-c", "echo visible; echo err >&2; sleep 25"]
        await harness.command(state, "stop", running, stream=True)
        _, _, page = await read_until(harness, state, "stop", until_done=False)
        assert not page["done"]
        await harness.call("workspace_command_output", lease=lease(state), operation="stop",
                           cursor=cursor, denied=True)
        await harness.call("cancel_workspace_command", lease=lease(state), operation="stop")
        assert (await read_until(harness, state, "stop", page["next_cursor"]))[2]["outcome"] == "canceled"
        assert (await harness.command(state, "still-ready", ["true"]))["exit_code"] == 0
        print("PASS: cancel during output, reject crossed cursors, keep the same VM available")

        await harness.command(state, "handoff", running, stream=True)
        await read_until(harness, state, "handoff", until_done=False)
        owner = dict(session=state["session"], version=state["version"])
        lib.rpc(None, "take", **owner)
        await harness.call("workspace_command_output", lease=lease(state), operation="handoff", denied=True)
        human = await wait_state(lib, key, state, lambda s: s["owner"] == "human")
        owner["version"] = human["version"]
        private = lib.rpc(None, "exec", **owner, operation="private", timeout=10,
                          argv=["printf", "human-only-marker"])
        assert private["stdout"] == "human-only-marker"
        resumed = lib.rpc(None, "return", **owner, note="Continue")
        for op in ("watch", "handoff", "private"):
            await harness.call("workspace_command_output", lease=lease(resumed), operation=op, denied=True)
        await harness.command(state, "watch", argv, stream=True, timeout=30, denied=True)
        assert "human-only-marker" not in json.dumps(lib.rpc(key, "reconnect", **scope(state)))
        print("PASS: takeover drains the command and denies the original stream, stale lease and private owner output")

        await harness.call("cancel_workspace_command", lease=lease(resumed), operation="early")
        early = await harness.command(resumed, "early", ["touch", "never"], stream=True)
        assert early["outcome"] == "canceled"
        assert (await harness.command(resumed, "early-check", ["test", "!", "-e", "never"]))["exit_code"] == 0
        await harness.command(resumed, "empty", ["true"], stream=True)
        empty = await read_until(harness, resumed, "empty")
        assert empty[:2] == ("", "") and empty[2]["exit_code"] == 0
        print("PASS: cancellation before submission and terminal empty output")

    if lib.args.harness_python:
        subprocess.run([lib.args.harness_python, "-B", "-c", DEEP_AGENTS,
                        str(adapters / "langchain"), str(lib.binary), str(key)],
                       check=True, env=lib.env, timeout=120)
    crash = dict(**lease(resumed), operation="crash", stream=True, argv=running, timeout=40)
    lib.rpc(key, "exec", **crash)
    await wait_state(lib, key, resumed, lambda s: s["active"] == "crash")
    lib.stop(crash=True)
    lib.start()
    assert lib.rpc(key, "exec", **crash)["outcome"] == "unknown"
    lib.rpc(key, "command_output", **lease(resumed), operation="crash", denied=True)
    lib.rpc(None, "revoke", client=client)
    lib.rpc(key, "command_output", **lease(resumed), operation="watch", denied=True)
    print("PASS: broker loss records unknown, blocks reexecution and revocation ends access")
    await check_limits(lib)


async def check_limits(lib):
    key, client = lib.pair("Stream limits")
    for fault in ("end", "expiry", "timeout", "limit", "revoke"):
        work = lib.rpc(key, "acquire", request_id=fault, project="project-a",
                       conversation="limits", profile="offline", ttl_seconds=15 if fault == "expiry" else 120)
        ready = await wait_state(lib, key, work, lambda s: s["phase"] == "ready")
        command = "echo start; sleep 30"
        if fault == "limit":
            command = "echo start; sleep 1; head -c 16777216 /dev/zero"
        args = dict(**lease(ready), operation=fault, argv=["sh", "-c", command],
                    stream=True, timeout=2 if fault == "timeout" else 45)
        read = dict(**lease(ready), operation=fault)
        assert lib.rpc(key, "exec", **args)["outcome"] == "pending"
        async with asyncio.timeout(8):
            while not lib.rpc(key, "command_output", **read)["stdout"]:
                await asyncio.sleep(.05)
        if fault == "end":
            lib.rpc(None, "end", session=ready["session"], version=ready["version"])
        elif fault == "expiry":
            await wait_state(lib, key, ready, lambda s: s["phase"] == "expired")
        elif fault == "revoke":
            lib.rpc(None, "revoke", client=client)
        else:
            failed = await wait_state(lib, key, ready, lambda s: s["phase"] == "lost")
            expected = "deadline" if fault == "timeout" else "output limit"
            assert expected in failed["detail"], failed["detail"]
            assert lib.rpc(key, "exec", **args)["outcome"] == "unknown"
        lib.rpc(key, "command_output", **read, denied=True)
        print(f"PASS: {fault} stops further access to an active stream")


DEEP_AGENTS = """
from pathlib import Path
import sys, time
sys.path.insert(0, sys.argv[1])
from deskvm_backend import Client
client = Client(Path(sys.argv[2]), Path(sys.argv[3]), 'project-a', 'deep-agents')
backend = client.acquire('watch')
try:
    result = backend.start_command('long', ['sh', '-c', 'echo started; sleep 25'])
    assert result['outcome'] == 'pending'
    deadline = time.monotonic() + 15
    while True:
        page = backend.command_output('long')
        if page['stdout']:
            break
        assert not page['done'] and time.monotonic() < deadline
        time.sleep(.1)
    assert page['stdout'] == 'started\\n' and not page['done']
    backend = client.acquire('watch')
    backend.cancel_command('long')
    while not page['done']:
        assert time.monotonic() < deadline
        time.sleep(.1)
        page = backend.command_output('long', page['next_cursor'])
    assert page['outcome'] == 'canceled'
    print('PASS: Deep Agents start, incremental read, reacquire, cancellation and final status')
finally:
    backend.release()
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    parser.add_argument("--harness-python", type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-output-") as scratch:
        library = Library(options, Path(scratch))
        try:
            library.start()
            asyncio.run(check(library))
        finally:
            library.stop()
            library.log.close()
