"""Verify the external Deep Agents backend's explicit parking and fresh-lease contract."""
import sys
import time
from pathlib import Path
from deskvm_backend import Client, tool_operation

binary, key, project, conversation = sys.argv[1:]
client = Client(Path(binary), Path(key), project, conversation)
backend = client.acquire("deepagents-parking", ttl_seconds=600)
assert backend.execute("echo retained > deepagents-marker").exit_code == 0
before = backend.status()["workspace"]


def wait(expected):
    deadline = time.monotonic() + 180
    while True:
        state = backend.status()["workspace"]
        if state["phase"] == expected:
            return state
        assert state["phase"] in ("parking", "resume_queued", "restoring"), state
        assert time.monotonic() < deadline, state
        time.sleep(.15)


with tool_operation("save-call"):
    result = backend.parking_tool().invoke({})
assert result["transition"]["status"] == "pending"
parked = wait("parked")
assert parked["expires"] == before["expires"]
with tool_operation("save-call"):
    assert backend.parking_tool().invoke({})["transition"]["status"] == "succeeded"
try:
    backend.resume()
    raise AssertionError("Parked VM unexpectedly admitted guest tools")
except RuntimeError:
    pass
backend.resume_workspace("resume-call", parked["version"])
ready = wait("ready")
fresh = backend.resume()
assert ready["expires"] == before["expires"]
try:
    backend.execute("touch stale-lease")
    raise AssertionError("Old backend regained control")
except RuntimeError:
    pass
assert fresh.execute("cat deepagents-marker; test ! -e stale-lease").output == "retained\n"
fresh.release()
print("PASS: Deep Agents parking tool, replay, explicit resume, original deadline and refreshed backend", flush=True)
