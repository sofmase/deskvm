"""A one-shot DeskVM tool for a local LangChain or Deep Agents harness."""
import json
from pathlib import Path
import subprocess
from typing import Annotated

from langchain_core.messages import ToolMessage
from langchain_core.tools import InjectedToolCallId, tool


def make_run_in_vm(deskvm: Path, *, client_key: Path | None = None, conversation: str | None = None):
    """Configure the trusted DeskVM executable once when the harness starts."""
    executable = deskvm.resolve(strict=True)

    if conversation is not None and client_key is None:
        raise ValueError("Conversation attribution requires a paired client key.")
    key = client_key.resolve(strict=True) if client_key is not None else None

    @tool
    def run_in_vm(argv: list[str], tool_call_id: Annotated[str, InjectedToolCallId],
                  timeout: int | None = None) -> ToolMessage:
        """Run one self-contained command in a fresh offline Debian VM. Its workspace starts empty and expires on exit. Use a retained workspace for project files or follow-up work."""
        if not argv or not argv[0] or any("\0" in item for item in argv):
            raise ValueError("Pass the program and each argument as a separate string.")
        if timeout is not None and not 1 <= timeout <= 600:
            raise ValueError("Timeout must be between 1 and 600 seconds.")
        scope = []
        if timeout is not None:
            scope.extend(["--timeout", str(timeout)])
        if key is not None:
            scope.extend(["--client-key", str(key), "--call-id", tool_call_id])
            if conversation is not None:
                scope.extend(["--conversation", conversation])
        completed = subprocess.run(
            [executable, "sandbox", "run", "--json", *scope, "--", *argv],
            stdin=subprocess.DEVNULL, capture_output=True, check=False,
        )
        try:
            result = json.loads(completed.stdout)
        except (ValueError, UnicodeDecodeError) as error:
            diagnostic = completed.stderr.decode(errors="replace")[-1000:]
            raise RuntimeError(f"DeskVM returned no tool result (status {completed.returncode}). {diagnostic}") from error
        # Keep complete text in the artifact. Bound the text added to the model conversation.
        content = dict(result)
        for stream in ("stdout", "stderr"):
            if len(content.get(stream, "")) > 8192:
                content[stream] = content[stream][:8192]
                content[stream + "_truncated"] = True
        return ToolMessage(name="run_in_vm", tool_call_id=tool_call_id, artifact=result,
                           status="success" if result.get("exit_code") == 0 else "error",
                           content=json.dumps(content, ensure_ascii=False))

    return run_in_vm
