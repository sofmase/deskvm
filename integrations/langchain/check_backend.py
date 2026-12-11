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


def check_browser(client, session, run):
    """Exercise actual graph tool messages against two Firefox VMs in one conversation."""
    import base64
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
    from workspace_browser_fixture import button_visible
    from deskvm_backend import DeskVMSandbox
    current = client.call("reconnect", session=session, run=run)["workspace"]
    parent = DeskVMSandbox(client, current)
    child = parent.fork_baseline(client.conversation, "same-chat-copy", ttl_seconds=240)

    def observe(vm, expected):
        # The first Firefox frame can be visible before the project page finishes loading.
        import time
        deadline=time.monotonic()+15
        while True:
            view=vm.client.call("window_observe",**vm._scope,version=vm._version,image=True)
            if expected in view["title"] and button_visible(view["png"]):
                break
            if time.monotonic()>=deadline:
                raise AssertionError(("project preview not loaded",view["title"],expected))
            time.sleep(.1)
        call = AIMessage(content="", tool_calls=[dict(name="observe_window", args={},
                         id="see-"+uuid.uuid4().hex, type="tool_call")])
        graph = create_deep_agent(model=ScriptedModel(responses=[call, AIMessage(content="Observed")]),
                                  backend=vm, middleware=[DeskVMToolCalls()],
                                  tools=vm.browser_tools(), subagents=[])
        out = graph.invoke({"messages":[("user","Inspect my Linux preview.")]})["messages"][-2]
        assert isinstance(out, ToolMessage) and isinstance(out.content,list), out.name
        view = json.loads(out.content[0]["text"])
        picture = out.content[1]
        assert expected in view["title"] and picture["mime_type"]=="image/png"
        assert base64.b64decode(picture["base64"],validate=True).startswith(b"\x89PNG")
        return view

    def call_owner(vm, action, **fields):
        payload = dict(action=action,session=vm.id,**fields)
        r = subprocess.run([client.binary,"workspace","owner"], input=json.dumps(payload),
                           capture_output=True,text=True,check=True)
        return json.loads(r.stdout)["result"]

    def ask(vm):
        # Identical tool call IDs and questions in the same chat must be scoped to their runs.
        call = AIMessage(content="",tool_calls=[dict(name="ask_human",args={"question":"Keep this layout?"},
                         id="confirm-layout",type="tool_call")])
        graph = create_deep_agent(model=ScriptedModel(responses=[call]),backend=vm,
                                  middleware=[DeskVMToolCalls()],tools=[vm.human_help_tool()],subagents=[])
        out = graph.invoke({"messages":[("user","Ask me to choose.")]})["messages"][-1]
        return json.loads(out.content)

    try:
        a=observe(parent,"|3|h")
        b=observe(child,"|0|")
        assert a["title"].split("|")[0]!=b["title"].split("|")[0] and parent.id!=child.id
        steps=[("click_window",dict(window=b["window"],x=180.0,y=150.0)),
               ("key_window",dict(window=b["window"],code=35,pressed=True)),
               ("key_window",dict(window=b["window"],code=35,pressed=False))]
        calls=[AIMessage(content="",tool_calls=[dict(name=name,args=args,id=f"browser-{i}",type="tool_call")])
               for i,(name,args) in enumerate(steps)]
        graph=create_deep_agent(model=ScriptedModel(responses=[*calls,AIMessage(content="Done")]),
                                backend=child,middleware=[DeskVMToolCalls()],tools=child.browser_tools(),subagents=[])
        history=graph.invoke({"messages":[("user","Click and type h in my guest preview.")]})["messages"]
        replies=[json.loads(msg.content) for msg in history if isinstance(msg,ToolMessage)]
        assert len(replies)==3 and all(r["status"]=="delivered" for r in replies)
        observe(child,"|1|h")
        first, second = ask(parent), ask(child)
        assert first["request"]==second["request"]
        assert first["activity_url"]==parent.activity_url() and second["activity_url"]==child.activity_url()
        assert first["activity_url"]!=second["activity_url"]
        for vm, pending, answer in [(child,second,"Keep wide"),(parent,first,"Keep compact")]:
            opened=subprocess.run([client.binary,"open-workspace",pending["activity_url"]],
                                  capture_output=True,text=True,check=True)
            assert opened.stdout=="ok\n"
            assert vm.status()["workspace"]["owner"]=="waiting"
            held=call_owner(vm,"take",version=pending["version"])
            call_owner(vm,"return",version=held["version"],note=answer)
            resumed,event=vm.await_decision(pending["request"],timeout=3)
            assert event["data"]["note"]==answer
            history=vm.status()["events"]
            assert [e["data"]["note"] for e in history if e["kind"]=="returned"][-1]==answer
            if vm is child:
                child=resumed
                assert parent.status()["workspace"]["owner"]=="waiting"
                assert child.execute("printf sibling").output=="sibling"
        try:
            parent.await_decision("pick",timeout=.5)
        except RuntimeError as error:
            assert "earlier controller" in str(error)
        else:
            raise AssertionError("A historical handback resumed a later control version.")
        print("PASS: graph clicked and typed into Firefox, then rejected a historical handback after control changed.",flush=True)
        print("PASS: two real Firefox VMs in one chat, graph received PNG tool messages and distinct run links, identical request IDs answered in reverse order, independent sibling command.",flush=True)
    finally:
        # Only fixtures created in this test.
        call_owner(child,"end",version=child.status()["workspace"]["version"])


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
    parser.add_argument("--browser-session",nargs=3,metavar=("CONVERSATION","SESSION","RUN"))
    args=parser.parse_args()
    scope = args.network_session or args.browser_session
    conversation = scope[0] if scope else "backend-test"
    client = Client(args.binary.resolve(),args.key.resolve(),args.project,conversation)
    if args.browser_session:
        check_browser(client,*args.browser_session[1:])
    elif args.network_session:
        check_network(client, *args.network_session[1:])
    else:
        check(client)
