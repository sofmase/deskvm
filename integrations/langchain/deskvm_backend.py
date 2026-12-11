"""Deep Agents backend for a paired, retained DeskVM Linux workspace."""
import base64
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass, replace
import hashlib
import itertools
import json
from pathlib import Path
import subprocess
import time
import uuid

from deepagents.backends.protocol import ExecuteResponse, FileDownloadResponse, FileUploadResponse
from deepagents.backends.sandbox import BaseSandbox
from langchain.agents.middleware import AgentMiddleware
from langchain_core.tools import tool


@dataclass(frozen=True)
class Client:
    """Trusted harness configuration, outside the model's tool schema."""
    binary: Path
    key_file: Path
    project: str
    conversation: str

    def call(self, action, **fields):
        request = json.dumps(dict(action=action, **fields))
        reply = subprocess.run(
            [self.binary, "workspace", "call", self.key_file],
            input=request, capture_output=True, text=True, timeout=710,
        )
        try:
            envelope = json.loads(reply.stdout)
        except ValueError as error:
            raise RuntimeError("DeskVM is unavailable. Reconnect to check the operation.") from error
        if not envelope["ok"]:
            raise RuntimeError(envelope["error"])
        return envelope["result"]

    def acquire(self, request_id, ttl_seconds=1800, startup_timeout=120, *, from_baseline_of=None, profile="offline"):
        workspace = self.call("acquire", project=self.project, conversation=self.conversation,
                              request_id=request_id, profile=profile, ttl_seconds=ttl_seconds,
                              from_baseline_of=from_baseline_of)
        backend = DeskVMSandbox(self, workspace)
        deadline = time.monotonic() + startup_timeout
        while workspace["phase"] == "preparing" and time.monotonic() < deadline:
            time.sleep(.15)
            workspace = backend.status()["workspace"]
        if workspace["phase"] != "ready" or workspace["owner"] != "agent":
            raise RuntimeError(workspace["detail"] or f"Workspace is {workspace['phase']}, controlled by {workspace['owner']}.")
        return backend


# A command can comprise multiple backend calls, such as checking a file before
# writing it. Stable child IDs let the journal replay each call independently.
_current_call = ContextVar("deskvm_tool_call", default=None)


@contextmanager
def tool_operation(call_id):
    token = _current_call.set((call_id, itertools.count()))
    try:
        yield
    finally:
        _current_call.reset(token)


def operation_id():
    call = _current_call.get()
    if call is None:
        return uuid.uuid4().hex
    return hashlib.sha256(f"{call[0]}:{next(call[1])}".encode()).hexdigest()


class DeskVMToolCalls(AgentMiddleware):
    def wrap_tool_call(self, request, handler):
        with tool_operation(request.tool_call["id"]):
            return handler(request)

    async def awrap_tool_call(self, request, handler):
        with tool_operation(request.tool_call["id"]):
            return await handler(request)


# Runs solely in the VM, under the workspace user. Put staged chunks in the
# destination's directory so publishing the completed file is one atomic rename.
_FILE = """
import base64, os, stat, sys
from pathlib import Path
action, name = sys.argv[1:3]
root = Path('/workspace')
path = root / name
if not path.resolve().is_relative_to(root) or path.resolve() == root or path.is_symlink():
    sys.exit('invalid_path')
if action == 'read':
    if not path.exists(): sys.exit('file_not_found')
    if not path.is_file(): sys.exit('invalid_path')
    with path.open('rb') as f: data = f.read(4 * 1024 * 1024 + 1)
    if len(data) > 4 * 1024 * 1024: sys.exit('File exceeds the 4 MiB download limit.')
    print(base64.b64encode(data).decode())
else:
    staging_id, offset, encoded, last = sys.argv[3:]
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / ('.deskvm-upload-' + staging_id)
    flags = os.O_WRONLY | os.O_NOFOLLOW
    flags |= os.O_CREAT | os.O_EXCL if int(offset) == 0 else 0
    with os.fdopen(os.open(tmp, flags, 0o600),'wb') as f:
        if f.seek(0,2) != int(offset): sys.exit('Upload interrupted.')
        f.write(base64.b64decode(encoded,validate=True))
        f.flush()
        if last == 'yes':
            if path.exists(): os.fchmod(f.fileno(), stat.S_IMODE(path.stat().st_mode) & 0o777)
            os.fsync(f.fileno())
    if last == 'yes': os.replace(tmp, path)
"""


class DeskVMSandbox(BaseSandbox):
    def __init__(self, client, workspace):
        if workspace["project"] != client.project or workspace["conversation"] != client.conversation:
            raise ValueError("This workspace belongs to another conversation or project.")
        self.client = client
        self._scope = {k: workspace[k] for k in ("session", "run")}
        self.profile = workspace.get("profile","offline")
        self.browser_enabled = bool(workspace.get("policy", {}).get("browser"))
        self._version = workspace["version"]
        self._default_timeout=min(60,workspace.get("policy",{}).get("max_command_seconds",60))

    @property
    def id(self):
        return self._scope["session"]

    def activity_url(self):
        """Get a navigation link for this run. The receiving Mac rechecks owner access."""
        return self.client.call("activity_link", **self._scope)["url"]

    def status(self, after=0):
        return self.client.call("reconnect", **self._scope, after=after)

    def resume(self):
        """Trusted harness calls this after observing the user's explicit handback."""
        state = self.status()["workspace"]
        if state["owner"] != "agent" or state["phase"] != "ready":
            raise RuntimeError("Waiting for control of this workspace.")
        return DeskVMSandbox(self.client, state)

    def fork_baseline(self, conversation, request_id, ttl_seconds=1800):
        """Start an independent guest using the source files the Mac owner approved."""
        client = replace(self.client, conversation=conversation)
        return client.acquire(request_id, ttl_seconds,
                              from_baseline_of=dict(self._scope, version=self._version),profile=self.profile)

    def request_https(self, request_id, operation, host, seconds=120):
        """Request one guest HTTPS GET within the paired project policy."""
        return self.client.call("request_network", **self._scope, version=self._version,
                                request_id=request_id, operation=operation, host=host, seconds=seconds)

    def run_approved(self, request_id, operation, argv, timeout=None):
        """Retry with the same operation ID to recover the journaled outcome."""
        return self.client.call("exec", **self._scope, version=self._version, operation=operation,
                                network_grant=request_id, argv=argv,
                                timeout=self._default_timeout if timeout is None else timeout)

    def await_https_decision(self, request_id, *, timeout=300):
        """The harness resumes the originating conversation when the owner decides."""
        deadline = time.monotonic() + timeout
        while True:
            state = self.status()["workspace"]
            grant = state.get("network")
            if state["phase"] != "ready" or state["version"] != self._version:
                raise RuntimeError("The workspace ended or changed controller.")
            if grant is None or grant["request"] != request_id:
                raise RuntimeError("This network request is no longer current.")
            if grant["state"] != "requested":
                return grant
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("The network decision is still pending.")
            time.sleep(min(.25, remaining))

    def https_tools(self):
        """Expose destination approval only on sessions configured for this capability."""
        if self.profile != "approved_https":
            return []

        @tool(return_direct=True)
        def request_https_access(host: str) -> dict:
            """Ask the Mac owner to allow one HTTPS GET to this exact public hostname."""
            request_id = operation_id()
            operation = hashlib.sha256(f"deskvm-get:{request_id}".encode()).hexdigest()
            return self.request_https(request_id, operation, host)

        @tool
        def fetch_approved_text(request_id: str, path: str) -> dict:
            """Fetch text from an approved host. Supply an absolute path and its request ID."""
            grant = self.status()["workspace"].get("network")
            if grant is None or grant["request"] != request_id:
                raise ValueError("No matching network request in this workspace.")
            if not path.startswith("/") or path.startswith("//") or "#" in path:
                raise ValueError("Choose an absolute path on the approved host.")
            return self.run_approved(request_id, grant["operation"],
                                     ["/usr/local/bin/deskvm-get", f"https://{grant['host']}{path}"])

        return [request_https_access, fetch_approved_text]

    def browser_tools(self):
        """Expose only this workspace's managed Firefox window to the harness."""
        if not self.browser_enabled:
            return []

        @tool
        def observe_window() -> list:
            """See the current Firefox window. Use its window ID and logical dimensions for input."""
            view = self.client.call("window_observe", **self._scope, version=self._version,
                                    image=True)
            pixels = view.pop("png")
            return [{"type": "text", "text": json.dumps(view)},
                    {"type": "image", "base64": pixels, "mime_type": "image/png"}]

        def send_input(window, event):
            return self.client.call("window_input", **self._scope, version=self._version,
                                    operation=operation_id(), window=window, event=event)

        @tool
        def click_window(window: int, x: float, y: float) -> dict:
            """Click at x and y measured from the upper-left corner of the observed window."""
            return send_input(window, dict(type="click", x=x, y=y))

        @tool
        def key_window(window: int, code: int, pressed: bool) -> dict:
            """Press or release a Linux evdev key in the observed window. Send both events."""
            return send_input(window, dict(type="key", code=code, pressed=pressed))

        return [observe_window, click_window, key_window]

    def release(self):
        return self.client.call("release", **self._scope, version=self._version)

    def await_decision(self, request_id, *, after=0, timeout=300):
        """Wait for this request in this conversation. Rebind the next turn after handback."""
        deadline = time.monotonic() + timeout
        while True:
            update = self.status(after=after)
            state = update["workspace"]
            if state["phase"] != "ready":
                raise RuntimeError(f"The workspace is {state['phase']}.")
            events = update["events"]
            for event in events:
                after = event["seq"]
                if event["kind"] in ("returned","declined") and event["data"]["request"] == request_id:
                    if state["owner"] != "agent" or event["data"].get("version") != state["version"]:
                        raise RuntimeError("This decision belongs to an earlier controller. Reconnect to the current run.")
                    return DeskVMSandbox(self.client, state), event
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("The human decision is still pending.")
            if len(events) < 100:
                time.sleep(min(.25, remaining))

    def human_help_tool(self):
        @tool(return_direct=True)
        def ask_human(question: str) -> dict:
            """Ask the person to act in this VM. Yield until the harness receives the decision."""
            return self.client.call("ask", **self._scope, version=self._version,
                                    operation=operation_id(), question=question)
        return ask_human

    def _run(self, argv, timeout=None):
        if timeout is None:
            timeout=self._default_timeout
        result = self.client.call("exec", **self._scope, version=self._version,
                                  operation=operation_id(), argv=argv, timeout=timeout)
        if result["outcome"] != "exited":
            raise RuntimeError(f"DeskVM operation {result['operation']} is {result['outcome']}.")
        return result

    def execute(self, command: str, *, timeout: int | None = None) -> ExecuteResponse:
        reply = self._run(["/bin/sh", "-c", command], timeout=timeout)
        return ExecuteResponse(output=reply["stdout"] + reply["stderr"], exit_code=reply["exit_code"])

    def upload_files(self, files):
        responses = []
        for path, data in files:
            if len(data) > 4 * 1024 * 1024:
                responses.append(FileUploadResponse(path=path, error="File exceeds the 4 MiB upload limit."))
                continue
            staging = operation_id()
            error = None
            chunk_size = 72 * 1024
            for offset in range(0, max(1, len(data)), chunk_size):
                chunk = data[offset:offset + chunk_size]
                result = self._run(["python3", "-I", "-c", _FILE, "write", path, staging, str(offset),
                                    base64.b64encode(chunk).decode(),
                                    "yes" if offset + len(chunk) == len(data) else "no"])
                if result["exit_code"]:
                    error = result["stderr"].strip() or "Upload failed."
                    break
            responses.append(FileUploadResponse(path=path, error=error))
        return responses

    def download_files(self, paths):
        responses = []
        for path in paths:
            result = self._run(["python3", "-I", "-c", _FILE, "read", path])
            if result["exit_code"]:
                responses.append(FileDownloadResponse(path=path, error=result["stderr"].strip()))
            else:
                contents = base64.b64decode(result["stdout"].strip(), validate=True)
                responses.append(FileDownloadResponse(path=path, content=contents))
        return responses
