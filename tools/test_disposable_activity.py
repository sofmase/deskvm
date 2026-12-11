"""Exercise disposable Activity with real MCP and LangChain calls on an Apple silicon Mac."""
import argparse
import asyncio
import fcntl
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve()
REPO = HERE.parents[1]
fixture = runpy.run_path(str(HERE.with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]
PRIVATE = "disposable-activity-private-fixture"


def sdk_call(kind, binary, key):
    # Both calls carry the same displayed client label and produce different results.
    script = f"test $(nproc) = 1 && ! touch forbidden && sleep 12 && printf %s {PRIVATE} && exit "
    argv = ["sh", "-c", script + ("125" if kind == "mcp" else "0")]
    if kind == "mcp":
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client

        async def run():
            settings = StdioServerParameters(
                command=sys.executable, env={"DESKVM_ROOT": os.environ["DESKVM_ROOT"]},
                args=[str(REPO / "integrations/mcp/deskvm_mcp.py"), "--binary", str(binary),
                      "--client-key", str(key), "--conversation", "server-default"],
            )
            async with stdio_client(settings) as streams, ClientSession(*streams) as session:
                await session.initialize()
                schema = (await session.list_tools()).tools[0].inputSchema
                assert set(schema["properties"]) == {"argv", "timeout"}
                result = await session.call_tool("run_in_vm", dict(argv=argv, timeout=40),
                                                 meta={"io.deskvm/conversation": "mac-check"})
                assert not result.isError, result
                return result.structuredContent
        return asyncio.run(run())

    sys.path.insert(0, str(REPO / "integrations/langchain"))
    from deskvm_tool import make_run_in_vm
    tool = make_run_in_vm(binary, client_key=key, conversation="linux-check")
    assert set(tool.tool_call_schema.model_json_schema()["properties"]) == {"argv", "timeout"}
    message = tool.invoke(dict(type="tool_call", id="2", name="run_in_vm", args=dict(argv=argv, timeout=40)))
    assert message.tool_call_id == "2"
    return message.artifact


def scenario(lib):
    def rows():
        snapshot = lib.rpc(None, "activity", include_disposable=True)
        assert snapshot["workspaces"] == []
        return snapshot["disposable"]

    def call(chat):
        return until(rows, lambda items: any(r["conversation"] == chat and r["state"] == "running" for r in items))

    def start(key, chat):
        return subprocess.Popen(
            [lib.binary, "sandbox", "run", "--json", "--client-key", key, "--conversation", chat,
             "--timeout", "40", "--", "sleep", "35"],
            env=lib.env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )

    def result(proc):
        stdout, stderr = proc.communicate(timeout=60)
        assert stdout.strip(), stderr
        return json.loads(stdout)

    def cli(*options):
        reply = lib.cli("sandbox", "run", "--json", *options, "--", "true")
        return json.loads(reply.stdout)

    keys, ids = [], []
    policy = lib.root / "policy.json"
    policy.write_text(json.dumps(dict(cpus=1, read_only=True, max_command_seconds=45)))
    for i in range(2):
        key = lib.root / f"client-{i}.key"
        paired = lib.cli("workspace", "pair", "Build agent", "test", key, "-", policy)
        paired.check_returncode()
        keys.append(key)
        ids.append(json.loads(paired.stdout)["client"])
    assert cli("--client-key", keys[0], "--timeout", "46")["outcome"] == "runtime_error"
    assert "paired" in cli("--conversation", "forged")["error"]
    assert "read" in cli("--client-key", lib.root / "missing")["error"]
    assert lib.rpc(None, "activity") == [] and rows() == []
    calls = []
    try:
        for python, kind, key in zip((lib.args.mcp_python, lib.args.langchain_python), ("mcp", "langchain"), keys):
            calls.append(subprocess.Popen([python, HERE, kind, lib.binary, key], env=lib.env,
                                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True))
        active = until(rows, lambda items: len(items) == 2 and all(r["state"] == "running" for r in items))
        by_chat = {r["conversation"]: r for r in active}
        assert by_chat["mac-check"]["client"] == ids[0] and by_chat["linux-check"]["client"] == ids[1]
        assert {r["label"] for r in active} == {"Build agent"}
        assert {r["call_id"] for r in active} == {"2"}, active
        assert len({r["invocation_id"] for r in active}) == 2
        assert "Owner permission" in lib.rpc(keys[0], "owner", denied=True, command=dict(
            action="stop_disposable", invocation_id=by_chat["linux-check"]["invocation_id"]))
        lib.snapshot()
        lib.stop(crash=True)
        lib.start()
        restored = {r["invocation_id"] for r in rows() if r["finished"] is None}
        assert restored == {r["invocation_id"] for r in active}
        for proc, chat, status in zip(calls, ("mac-check", "linux-check"), (125, 0)):
            reply = result(proc)
            assert reply["outcome"] == "exited" and reply["exit_code"] == status, reply
            assert reply["stdout"] == PRIVATE and reply["invocation_id"] == by_chat[chat]["invocation_id"]
        done = rows()
        assert {r["exit_code"] for r in done} == {0, 125}
        assert all(r["finished"] and r["state"] == "exited" for r in done)
        print("PASS: paired SDK callers, duplicate names and tool IDs, scoped guest policy, GUI restart and independent results", flush=True)

        for i, key in enumerate(keys):
            calls.append(start(key, f"stop-{i}"))
        call("stop-0")
        live = call("stop-1")
        active_ids = {r["conversation"]: r["invocation_id"] for r in live if r["finished"] is None}
        lib.rpc(None, "stop_disposable", invocation_id=active_ids["stop-0"])
        assert result(calls[-2])["error"] == "canceled"
        assert any(r["invocation_id"] == active_ids["stop-1"] and r["finished"] is None for r in rows())
        lib.rpc(None, "revoke", client=ids[1])
        assert result(calls[-1])["error"] == "canceled"
        assert "Unpaired" in cli("--client-key", keys[1], "--timeout", "10")["error"]
        assert len([r for r in rows() if r["state"] == "canceled"]) == 2
        assert "running" in lib.rpc(None, "stop_disposable", invocation_id=active_ids["stop-0"], denied=True)

        # Hold this fixture's template until Stop has targeted the starting invocation.
        template_lock, = (lib.root / ".cache/template-disks-v1").glob("*/lock")
        with template_lock.open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            calls.append(start(keys[0], "preparing"))
            seen = until(rows, lambda items: any(r["conversation"] == "preparing" for r in items))
            preparing = next(r for r in seen if r["conversation"] == "preparing")
            assert preparing["state"] == "starting"
            lib.rpc(None, "stop_disposable", invocation_id=preparing["invocation_id"])
        assert result(calls[-1])["error"] == "canceled"

        calls.append(start(keys[0], "crashed"))
        call("crashed")
        calls[-1].kill()
        calls[-1].wait(timeout=10)
        after = rows()
        assert next(r for r in after if r["conversation"] == "crashed")["state"] == "interrupted"
        assert not list((lib.root / ".sandboxes").glob("run-*"))
        lib.stop()
        assert cli("--timeout", "20")["exit_code"] == 0
        timed = lib.cli("sandbox", "run", "--json", "--timeout", "1", "--", "sleep", "20")
        assert "deadline" in json.loads(timed.stdout)["error"]
        lib.start()
        after = rows()
        unpaired = [r for r in after if not r["client"]]
        assert {r["state"] for r in unpaired} == {"exited", "timed_out"}
        assert all(r["label"] is None and r["call_id"] is None and r["conversation"] is None for r in unpaired)
        assert PRIVATE not in json.dumps(after) and not list((lib.root / ".sandboxes").glob("run-*"))
        for path in (lib.root / ".workspaces").glob("workspaces.sqlite*"):
            assert PRIVATE.encode() not in path.read_bytes()
        print("PASS: scoped owner stop, live revocation, abrupt caller loss, slot reuse, headless legacy calls, deadlines and private history", flush=True)

        # Seed disposable history in this private fixture only. Exercise the real retention path.
        with sqlite3.connect(lib.root / ".workspaces/workspaces.sqlite") as db:
            db.executemany("INSERT INTO disposable_calls (id,slot,started,finished,state) VALUES (?,0,1,1,'exited')",
                           [(f"test-{i:027d}",) for i in range(108)])
        assert cli("--timeout", "20")["exit_code"] == 0
        assert len(rows()) == 100
        print("PASS: history retains the latest 100 finished invocations", flush=True)
    finally:
        for proc in calls:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=15)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] in ("mcp", "langchain"):
        print(json.dumps(sdk_call(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))))
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        for option in ("binary", "template", "mcp-python", "langchain-python"):
            parser.add_argument("--" + option, type=Path, required=True)
        parser.add_argument("--activity-png", type=Path)
        args = parser.parse_args()
        with tempfile.TemporaryDirectory(prefix="dvm-calls-") as path:
            lib = Library(args, Path(path))
            try:
                lib.start()
                scenario(lib)
            finally:
                lib.stop()
                lib.log.close()
