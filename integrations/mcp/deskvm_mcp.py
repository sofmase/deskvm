"""Serve DeskVM disposable and paired retained workspace tools over MCP stdio."""
import argparse
import asyncio
import json
from pathlib import Path
from typing import Annotated, Any

import anyio
from mcp.server.fastmcp import Context, FastMCP
from pydantic import Field


def server(binary: Path, *, client_key: Path | None = None, conversation: str | None = None,
           project: str | None = None) -> FastMCP:
    executable = binary.resolve(strict=True)
    if conversation is not None and client_key is None:
        raise ValueError("Conversation attribution requires a paired client key.")
    key = client_key.resolve(strict=True) if client_key is not None else None
    app = FastMCP("DeskVM")
    if project is not None and (key is None or not project):
        raise ValueError("Retained workspace tools require a paired key and project.")

    def conversation_for(ctx):
        meta = ctx.request_context.meta
        fields = (meta.model_extra or {}) if meta is not None else {}
        chat = fields.get("io.deskvm/conversation", conversation)
        if chat is not None or "io.deskvm/conversation" in fields:
            if not isinstance(chat, str) or not chat or len(chat.encode()) > 128 or any(ord(c) < 32 for c in chat):
                raise ValueError("The conversation reference must contain 1–128 printable bytes.")
        return chat

    @app.tool(structured_output=True)
    async def run_in_vm(argv: list[str], ctx: Context, timeout: Annotated[int, Field(ge=1, le=600)] | None = None) -> dict[str, Any]:
        """Run one self-contained command in a fresh offline Debian VM. Its workspace starts empty and expires on exit. Use a retained workspace for project files or follow-up work."""
        if not argv or not argv[0] or any("\0" in arg for arg in argv):
            raise ValueError("Pass the program and its arguments as separate strings.")
        if len("\0".join(argv).encode()) > 128 * 1024:
            raise ValueError("Command arguments exceed 128 KiB.")
        scope = []
        if timeout is not None:
            scope.extend(["--timeout", str(timeout)])
        if key is not None:
            scope.extend(["--client-key", str(key), "--call-id", str(ctx.request_id)])
            chat = conversation_for(ctx)
            if chat is not None:
                scope.extend(["--conversation", chat])
        proc = await asyncio.create_subprocess_exec(
            executable, "sandbox", "run", "--json", "--cancel-on-stdin-close",
            *scope, "--", *argv,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        # Keep stdin open for the duration of the call. Kernel EOF also cancels
        # the guest if the MCP server is forcibly terminated.
        read = asyncio.gather(proc.stdout.read(), proc.stderr.read(), proc.wait())
        try:
            stdout, stderr, _ = await asyncio.shield(read)
        finally:
            # Let DeskVM stop Virtualization.framework and dispose of its guest disk.
            if proc.returncode is None:
                with anyio.CancelScope(shield=True):
                    try:
                        proc.terminate()
                    except ProcessLookupError:
                        pass
                    try:
                        await asyncio.wait_for(asyncio.shield(read), timeout=10)
                    except TimeoutError:
                        if proc.returncode is None:
                            try:
                                proc.kill()
                            except ProcessLookupError:
                                pass
                        await read
        try:
            result = json.loads(stdout)
        except (ValueError, UnicodeDecodeError) as error:
            raise RuntimeError(stderr.decode(errors="replace")[-512:] or "DeskVM returned no result.") from error
        for stream in ("stdout", "stderr"):
            value = result.get(stream, "")
            if len(value) > 8192:
                result[stream] = value[:8192]
                result[stream + "_truncated"] = True
        return result

    if project is not None:
        from deskvm_workspaces import register
        register(app, executable, key, project, conversation_for)
    return app


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path, help="Path to the trusted DeskVM executable.")
    parser.add_argument("--client-key", type=Path, help="Key file issued by the DeskVM owner.")
    parser.add_argument("--conversation", help="Optional reference for calls from this chat.")
    parser.add_argument("--project", help="Enable retained tools for this paired project.")
    args = parser.parse_args()
    server(args.binary, client_key=args.client_key, conversation=args.conversation, project=args.project).run(transport="stdio")
