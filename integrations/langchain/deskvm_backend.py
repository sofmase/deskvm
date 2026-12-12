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
import sys
import time
import uuid
from typing import Literal

from deepagents.backends.protocol import ExecuteResponse, FileDownloadResponse, FileUploadResponse
from deepagents.backends.sandbox import BaseSandbox
from langchain.agents.middleware import AgentMiddleware
from langchain_core.tools import tool

# Source checkouts keep the common helper one directory above the adapter.
sys.path.append(str(Path(__file__).resolve().parent.parent))
from deskvm_files import FILE as _FILE, resource_command


class RunStopped(RuntimeError):
    """The person retained the workspace. There is no lease to hand back."""

    def __init__(self, workspace):
        self.workspace = workspace
        self.reason = workspace["run_stopped"]
        self.request = workspace.get("stopped_request")
        super().__init__(f"Agent access ended ({self.reason}). The remaining workspace is private.")


class WorkspacePending(RuntimeError):
    """A retained workspace is not ready; reconnect without launching a replacement."""
    def __init__(self, workspace):
        self.workspace = workspace
        phase = workspace["phase"]
        if phase == "parked":
            next_step = "Explicitly request resume before using guest tools."
        elif phase in ("parking", "recovery_pending"):
            next_step = "Reconnect to check the saved-state transition."
        else:
            next_step = "It may still start; reconnect or explicitly cancel."
        super().__init__(f"Workspace {workspace['session']}/{workspace['run']} is {phase}. {next_step} Its original deadline is unchanged.")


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

    def workspace_profile(self):
        """Inspect only this project's paired limits. Guidance is context and never authorizes an action."""
        return self.call("workspace_profile", project=self.project)

    def offers(self):
        """Metadata only; accepting the intended offer is a separate action."""
        return self.call("offers", project=self.project, conversation=self.conversation)["offers"]

    def accept_offer(self, offer):
        result = self.call("accept_offer", offer=offer, project=self.project, conversation=self.conversation)
        if result["outcome"] != "ready":
            raise RuntimeError("This acceptance was superseded. Reconnect and check current control; it does not grant control again.")
        return DeskVMSandbox(self, result["workspace"])

    def acquire(self, request_id, ttl_seconds=None, startup_timeout=120, *, from_baseline_of=None, profile="offline", run_seconds=None):
        workspace = self.call("acquire", project=self.project, conversation=self.conversation,
                              request_id=request_id, profile=profile, ttl_seconds=ttl_seconds,
                              **({"run_seconds": run_seconds} if run_seconds is not None else {}),
                              from_baseline_of=from_baseline_of)
        backend = DeskVMSandbox(self, workspace)
        deadline = time.monotonic() + startup_timeout
        while workspace["phase"] in ("queued", "preparing") and time.monotonic() < deadline:
            time.sleep(.15)
            workspace = backend.status()["workspace"]
        if workspace["phase"] in ("queued", "preparing"):
            raise WorkspacePending(workspace)
        if workspace["phase"] == "retained":
            raise RunStopped(workspace)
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




class DeskVMSandbox(BaseSandbox):
    def __init__(self, client, workspace):
        if workspace["project"] != client.project or workspace["conversation"] != client.conversation:
            raise ValueError("This workspace belongs to another conversation or project.")
        if workspace.get("phase") == "retained":
            raise RunStopped(workspace)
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

    def start_command(self, operation, argv, *, timeout=None, network_grant=None):
        """Start a streamed command. Retain the operation ID across reconnects."""
        return self.client.call("exec", **self._scope, version=self._version,
                                operation=operation, argv=argv, stream=True,
                                timeout=self._default_timeout if timeout is None else timeout,
                                network_grant=network_grant)

    def command_output(self, operation, cursor=None):
        """Read both streams. Save next_cursor after consumption and continue until done."""
        return self.client.call("command_output", **self._scope, version=self._version,
                                operation=operation, cursor=cursor)

    def cancel_command(self, operation):
        """Stop one operation and keep the workspace available."""
        return self.client.call("cancel", **self._scope, version=self._version, operation=operation)

    def report_task(self, revision, state, summary="", review_revision=None):
        """Send a run-scoped task update. A new review uses its report revision as its notice ID."""
        return self.client.call("report_task", **self._scope, version=self._version,
                                revision=revision, state=state, summary=summary,
                                review_revision=review_revision)

    def task_status_tool(self):
        @tool
        def report_workspace_task(revision: int, state: Literal["working", "ready_for_review", "completed", "failed", "disconnected"],
                                  summary: str = "", review_revision: int | None = None) -> dict:
            """Report task progress to the Mac owner. Start at revision 1 and increment by one. Use the current revision as review_revision for a new result and reuse that review_revision for the same result."""
            return self.report_task(revision, state, summary, review_revision)
        return report_workspace_task

    def resume(self):
        """Trusted harness calls this after observing the user's explicit handback."""
        state = self.status()["workspace"]
        if state["owner"] != "agent" or state["phase"] != "ready":
            raise RuntimeError("Waiting for control of this workspace.")
        return DeskVMSandbox(self.client, state)

    def park_workspace(self, request_id):
        """Save an idle offline VM and free its capacity after retirement. Poll status;
        this does not extend the original deadline or transfer human ownership.
        Replay with this same backend/request ID after an ambiguous response.
        """
        return self.client.call("lifecycle", **self._scope, version=self._version,
                                request_id=request_id, operation="park")

    def resume_workspace(self, request_id, version):
        """Queue the saved VM using the explicit version observed in status.
        Poll through resume_queued/restoring, then use resume() for a fresh usable
        backend. An accepted request is not proof the VM is ready.
        """
        return self.client.call("lifecycle", **self._scope, version=version,
                                request_id=request_id, operation="resume")

    def cancel_resume(self, request_id, version):
        """Cancel queued/active restoration, retaining the unconsumed checkpoint.
        Poll until parked or a terminal outcome; the original deadline remains.
        """
        return self.client.call("lifecycle", **self._scope, version=version,
                                request_id=request_id, operation="cancel_resume")

    def parking_tool(self):
        @tool(return_direct=True)
        def park_workspace() -> dict:
            """Save this idle offline VM to free capacity. Yield the run; the harness
            must check status and explicitly resume it before using guest tools again.
            The original deletion deadline remains unchanged.
            """
            return self.park_workspace(operation_id())
        return park_workspace

    def fork_baseline(self, conversation, request_id, ttl_seconds=None):
        """Start an independent guest using the source files the Mac owner approved."""
        client = replace(self.client, conversation=conversation)
        return client.acquire(request_id, ttl_seconds,
                              from_baseline_of=dict(self._scope, version=self._version),profile=self.profile)

    def request_resource(self, request_id, operation, resource, seconds=120):
        """Ask for one reviewed resource by its name in this workspace."""
        return self.client.call("request_network", **self._scope, version=self._version,
                                request_id=request_id, operation=operation, resource=resource, seconds=seconds)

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
            """Ask the Mac owner to allow one HTTPS GET to this exact profile destination, including /deskvm/v1/NAME if present."""
            request_id = operation_id()
            operation = hashlib.sha256(f"deskvm-get:{request_id}".encode()).hexdigest()
            return self.request_https(request_id, operation, host)

        @tool
        def fetch_approved_text(request_id: str, path: str) -> dict:
            """Fetch text from an approved host. Supply its request ID. For a named resource pass the exact /deskvm/v1/NAME path."""
            grant = self.status()["workspace"].get("network")
            if grant is None or grant["request"] != request_id:
                raise ValueError("No matching network request in this workspace.")
            host, _, fixed = grant["host"].partition("/")
            if fixed and path != "/" + fixed:
                raise ValueError("Use the exact approved resource path.")
            if not path.startswith("/") or path.startswith("//") or "#" in path:
                raise ValueError("Choose an absolute path on the approved host.")
            return self.run_approved(request_id, grant["operation"],
                                     ["/usr/local/bin/deskvm-get", f"https://{host}{path}"])

        @tool
        def fetch_workspace_resource(request_id: str, sha256: str) -> dict:
            """Stage a named resource in guest /tmp after approval. Use its reviewed SHA-256."""
            grant = self.status()["workspace"].get("network")
            argv = resource_command(grant, request_id, sha256)
            return self.run_approved(request_id, grant["operation"], argv)

        @tool(return_direct=True)
        def request_workspace_resource(resource: str) -> dict:
            """Request one read by workspace resource name. Wait for the owner before continuing."""
            request_id = operation_id()
            return self.request_resource(request_id, operation_id(), resource)

        return [request_https_access, fetch_approved_text, fetch_workspace_resource, request_workspace_resource]

    def browser_tools(self):
        """Expose only this workspace's managed Firefox window to the harness."""
        if not self.browser_enabled:
            return []

        @tool
        def observe_window() -> list:
            """View Firefox. The first view starts it in a Light browser workspace. Use its window ID and logical dimensions for input."""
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
            if state["phase"] == "retained":
                raise RunStopped(state)
            if state["phase"] in ("parking", "parked", "resume_queued", "restoring", "recovery_pending"):
                raise WorkspacePending(state)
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
        def ask_human(question: str, help_seconds: int | None = None) -> dict:
            """Ask the person to act in this VM. Optional help_seconds ends agent access on timeout. Yield until the harness receives the decision."""
            return self.client.call("ask", **self._scope, version=self._version,
                                    operation=operation_id(), question=question,
                                    **({"help_seconds": help_seconds} if help_seconds is not None else {}))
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
