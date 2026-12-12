"""Start one Claude Code or Codex CLI session with the DeskVM app's MCP adapter."""
import argparse
import json
import os
from pathlib import Path
import sys
import uuid


def server_options(app, key, project, conversation):
    binary = app / "Contents/MacOS/deskvm"
    adapter = app / "Contents/Resources/integrations/mcp/deskvm_mcp.py"
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("Choose a DeskVM app with the bundled MCP adapter using --app.")
    if key is None and project is None and conversation is None:
        return dict(command=str(binary), args=["mcp"])
    if not adapter.is_file():
        raise ValueError("Choose a DeskVM app with the paired Python adapter.")
    # Use the caller's virtual environment. Ignore user site packages and PYTHONPATH
    # while keeping the trusted adapter directory importable for its sibling modules.
    args = ["-B", "-E", "-s", str(adapter), "--binary", str(binary)]
    if any(item is not None for item in (key, project, conversation)):
        if not key or not project or not conversation:
            raise ValueError("Paired access needs --client-key, --project and --conversation together.")
        if not key.is_absolute() or not key.is_file():
            raise ValueError("Use the absolute path of the paired client key.")
        for value in (project, conversation):
            if not value.isprintable() or len(value.encode()) > 128 or value == "YOUR_CHAT_ID":
                raise ValueError("Use a project and a distinct chat reference of 1–128 printable bytes.")
        args.extend(["--client-key", str(key), "--project=" + project, "--conversation=" + conversation])
    return dict(command=sys.executable, args=args)


def launch_args(host, server, resume=None):
    if host == "claude":
        config = {"mcpServers": {"deskvm": server}}
        return ["claude", "--mcp-config", json.dumps(config)] + (["--resume", str(resume)] if resume else [])
    # One TOML table override. Quoted string and string-array values are valid
    # JSON and TOML. Never interpolate paths or IDs into shell commands.
    values = [name + "=" + json.dumps(value, ensure_ascii=False) for name, value in server.items()]
    if "DESKVM_ROOT" in os.environ:
        values.append('env_vars=["DESKVM_ROOT"]')
    values.append("tool_timeout_sec=660")
    command = ["codex", "-c", "mcp_servers.deskvm={" + ", ".join(values) + "}"]
    return command + (["resume", str(resume)] if resume else [])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=("claude", "codex"))
    parser.add_argument("--app", type=Path, default=Path("/Applications/deskvm.app"))
    parser.add_argument("--client-key", type=Path, help="Absolute path from DeskVM Connections.")
    parser.add_argument("--project", help="Project name from the same connection.")
    parser.add_argument("--conversation", help="Opaque ID unique to this conversation. Reuse only for its resume.")
    parser.add_argument("--resume", type=uuid.UUID, help="Resume this Claude Code or Codex session UUID.")
    args = parser.parse_args()
    try:
        if args.client_key:
            import mcp.server.fastmcp  # noqa: F401
    except ImportError:
        parser.error("Run this script with a Python environment containing mcp==1.30.0.")
    try:
        server = server_options(args.app.resolve(), args.client_key, args.project, args.conversation)
        argv = launch_args(args.host, server, args.resume)
        os.execvp(argv[0], argv)
    except (ValueError, OSError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
