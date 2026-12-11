"""Run with a paired test client and the Deep Agents SDK installed."""
import argparse
import json
import subprocess
import uuid
from pathlib import Path

from deepagents import create_deep_agent
from langchain_core.language_models.fake_chat_models import FakeMessagesListChatModel
from langchain_core.messages import AIMessage, ToolMessage

from deskvm_backend import Client, DeskVMToolCalls, tool_operation


class ScriptedModel(FakeMessagesListChatModel):
    def bind_tools(self, tools, **kwargs):
        return self


def check_network(client, session, run):
    from deskvm_backend import DeskVMSandbox
    state = client.call("reconnect", session=session, run=run)["workspace"]
    workspace = DeskVMSandbox(client, state)
    def call(name, args, call_id):
        return AIMessage(content="", tool_calls=[dict(name=name, args=args, id=call_id, type="tool_call")])
    def turn(responses, messages):
        graph = create_deep_agent(model=ScriptedModel(responses=responses),
                                  backend=workspace, middleware=[DeskVMToolCalls()],
                                  tools=workspace.https_tools(), subagents=[])
        return graph.invoke({"messages":messages})["messages"]
    ask = call("request_https_access", {"host":"example.com"}, "ask-origin")
    history = turn([ask], [("user", "Read the approved text from example.com.")])
    assert isinstance(history[-1], ToolMessage) and history[-1].name == "request_https_access"
    request_id = json.loads(history[-1].content)["request"]
    decision = dict(action="network_decision", session=session, version=state["version"],
                    request=request_id, decision="allow")
    proc = subprocess.run([client.binary,"workspace","owner"], input=json.dumps(decision),
                          text=True,capture_output=True,check=True)
    assert json.loads(proc.stdout)["result"]["state"] == "approved"
    assert workspace.await_https_decision(request_id,timeout=3)["state"] == "approved"
    read = call("fetch_approved_text", {"request_id":request_id, "path":"/model"}, "read-origin")
    result = turn([read, AIMessage(content="Received the text.")], history + [("user", "Approval received.")])
    assert isinstance(result[-2], ToolMessage) and result[-2].tool_call_id == "read-origin"
    reply=json.loads(result[-2].content)
    assert reply["exit_code"] == 0 and reply["stdout"] == "approved bytes",reply
    print("PASS: external Deep Agents graph yielded for a Mac HTTPS approval and read the approved response in the same VM.")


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
        ask = AIMessage(content="",tool_calls=[dict(name="ask_human",args={"question":"Choose a layout"},id="ask-layout",type="tool_call")])
        graph = create_deep_agent(model=ScriptedModel(responses=[ask]),backend=workspace,
                                  middleware=[DeskVMToolCalls()],tools=[workspace.human_help_tool()],subagents=[])
        history = graph.invoke({"messages":result["messages"]+[("user","Ask me about the layout.")]})["messages"]
        assert isinstance(history[-1],ToolMessage) and history[-1].name=="ask_human"
        waiting=json.loads(history[-1].content)
        def owner(action, **kwargs):
            payload=dict(action=action,session=workspace.id,**kwargs)
            call=subprocess.run([client.binary,"workspace","owner"],input=json.dumps(payload),capture_output=True,text=True,check=True)
            return json.loads(call.stdout)["result"]
        human=owner("take",version=waiting["version"])
        owner("exec",version=human["version"],operation="choose-layout",argv=["sh","-c","echo compact > layout"],timeout=10)
        owner("return",version=human["version"],note="Use compact")
        workspace,decision=workspace.await_decision(waiting["request"],timeout=3)
        assert decision["data"]["note"]=="Use compact"
        verify=AIMessage(content="",tool_calls=[dict(name="execute",args={"command":"cat layout"},id="read-layout",type="tool_call")])
        graph=create_deep_agent(model=ScriptedModel(responses=[verify,AIMessage(content="Layout selected")]),
                                backend=workspace,middleware=[DeskVMToolCalls()],subagents=[])
        resumed=graph.invoke({"messages":history+[("user",decision["data"]["note"])]})["messages"]
        assert "compact" in str(resumed[-2].content) and resumed[-2].tool_call_id=="read-layout"
        print("PASS: graph yielded at ask_human, consumed the matching decision and resumed its conversation in the same guest.")
        print("PASS: real Deep Agents graph invoked write_file, read_file and execute in one Linux VM.")
        print("PASS: binary and empty files, chunked upload retry, missing file and invalid path.")
    finally:
        workspace.release()


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("key", type=Path)
    parser.add_argument("project")
    parser.add_argument("--network-session",nargs=3,metavar=("CONVERSATION","SESSION","RUN"))
    args=parser.parse_args()
    conversation = args.network_session[0] if args.network_session else "backend-test"
    client = Client(args.binary.resolve(),args.key.resolve(),args.project,conversation)
    if args.network_session:
        check_network(client, *args.network_session[1:])
    else:
        check(client)
