"""Run with a paired test client and the Deep Agents SDK installed."""
import argparse
import uuid
from pathlib import Path

from deepagents import create_deep_agent
from langchain_core.language_models.fake_chat_models import FakeMessagesListChatModel
from langchain_core.messages import AIMessage, ToolMessage

from deskvm_backend import Client, DeskVMToolCalls, tool_operation


class ScriptedModel(FakeMessagesListChatModel):
    def bind_tools(self, tools, **kwargs):
        return self


def check(client):
    workspace = client.acquire(uuid.uuid4().hex, ttl_seconds=180)
    try:
        # The model is scripted. Tool binding, graph execution, file tools,
        # middleware, shell, and guest filesystem all use their real implementations.
        calls = [
            ("write_file", dict(file_path="/workspace/greeting.txt", content="Hello from Linux")),
            ("read_file", dict(file_path="/workspace/greeting.txt")),
            ("execute", dict(command="cat greeting.txt && uname -sm")),
        ]
        responses = [AIMessage(content="", tool_calls=[
            dict(name=name,args=args,id=f"fixture-{i}",type="tool_call")
        ]) for i,(name,args) in enumerate(calls)]
        responses.append(AIMessage(content="Done"))
        graph = create_deep_agent(model=ScriptedModel(responses=responses),
                                  backend=workspace, middleware=[DeskVMToolCalls()],
                                  tools=[workspace.human_help_tool()], subagents=[])
        result = graph.invoke({"messages":[{"role":"user","content":"Create and read a greeting in Linux."}]})
        replies = [m for m in result["messages"] if isinstance(m,ToolMessage)]
        assert [m.name for m in replies] == [x[0] for x in calls], replies
        assert all(m.status == "success" for m in replies), replies
        assert "Hello from Linux" in str(replies[1].content), replies[1]
        assert "Linux aarch64" in str(replies[2].content), replies[2]
        data = bytes(range(256)) * 901
        for _ in range(2):
            with tool_operation("retry-binary-upload"):
                reply = workspace.upload_files([("/workspace/bytes",data),("empty",b"")])
            assert all(r.error is None for r in reply),reply
        copies = workspace.download_files(["/workspace/bytes","empty","missing"])
        assert copies[0].content == data and copies[1].content == b"", copies[:1]
        assert copies[2].error == "file_not_found", copies[2]
        denied=workspace.upload_files([("/outside-workspace",b"denied")])
        assert denied[0].error == "invalid_path",denied
        print("PASS: real Deep Agents graph invoked write_file, read_file and execute in one Linux VM.")
        print("PASS: binary and empty files, chunked upload retry, missing file and invalid path.")
    finally:
        workspace.release()


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("key", type=Path)
    parser.add_argument("project")
    args=parser.parse_args()
    check(Client(args.binary.resolve(),args.key.resolve(),args.project,"backend-test"))
