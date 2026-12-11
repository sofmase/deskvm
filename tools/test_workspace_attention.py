"""Verify task reports, independent review notices and real Mac menu routing in a private VM library."""
import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import runpy
import socket
import sqlite3
import subprocess
import tempfile
from test_retained_mcp import connect, settings, lease, scope

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


async def check(lib):
    key, _ = lib.pair("Private harness name")
    other, _ = lib.pair("Other harness")
    def state(s):
        return lib.rpc(key, "reconnect", **scope(s))["workspace"]
    def ui(action="inspect", **fields):
        response=json.loads(lib.cli("workspace-ui",json.dumps(dict(action=action,**fields))).stdout)
        assert response["ok"],response
        return response["result"]
    def native(command):
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(15)
            sock.connect(str(lib.root/".deskvm.sock"))
            sock.sendall((command+"\n").encode())
            return sock.makefile("rb").read().decode().strip()
    def panel(action, title=""):
        return native(f"panel {action} {title}")
    def signals():
        raw=panel("inspect")
        counts=re.search(r"workspace_requests=(\d+) workspace_signals=(\d+)",raw)
        assert counts,raw
        return int(counts[1]),int(counts[2]),raw
    def inbox():
        return lib.rpc(None,"attention")
    def label(kind,s):
        return f"{kind} · VM {s['session'][:8]}"
    def click(button):
        match=until(ui,lambda v:any(a["action"]==button and a["enabled"] for a in v["actions"]))
        ui("press",tag=next(a["tag"] for a in match["actions"] if a["action"]==button and a["enabled"]))
    def has_text(v,needle):
        return needle in "\n".join(v["activity_text"])
    async with connect(settings(lib,key,"project-a")) as harness:
        async def report(s,rev,task,text="",review=None,**options):
            return await harness.call("report_workspace_task",lease=lease(s),revision=rev,state=task,summary=text,
                                      review_revision=review,**options)
        a,b=await asyncio.gather(*[harness.call("acquire_workspace",request_id=r,ttl_seconds=500) for r in ("a","b")])
        a,b=await asyncio.gather(harness.ready(a),harness.ready(b))
        assert a["conversation"]==b["conversation"] and a["session"]!=b["session"]
        assert "task" not in state(a)
        assert not ui("close_library")["library_visible"]
        before=signals()[1]
        with ThreadPoolExecutor(max_workers=1) as pool:
            work=pool.submit(lib.rpc,key,"exec",**lease(a),operation="host-observed",argv=["sh","-c","sleep 4; printf worked"],timeout=10)
            until(lambda:state(a),lambda s:s["active"]=="host-observed")
            first=await report(a,1,"working","Private A progress")
            assert first["fresh"] and first["reported_at"]>0 and not first["pending_review"]
            assert await report(a,1,"working","Private A progress")==first
            assert (await report(a,1,"failed",denied=True)).isError
            assert (await report(a,3,"completed",denied=True)).isError
            assert (await report(a,2,"completed",chat="unrelated",denied=True)).isError
            assert "Unknown workspace" in lib.rpc(other,"report_task",**lease(a),revision=2,state="failed",denied=True)
            assert work.result()["stdout"]=="worked"
        assert signals()[:2]==(0,before)
        # Force only the QA clock field across the freshness boundary while the live row is visible.
        lib.cli("activity").check_returncode()
        until(ui,lambda v:has_text(v,"Private A progress"))
        rail=until(ui,lambda v:len(v["workspace_shortcuts"])==2)["workspace_shortcuts"]
        assert {r["id"] for r in rail}=={f"{s['session']}/{s['run']}" for s in (a,b)}
        assert all(f"VM {r['id'][:8]}" in r["label"] and "Private harness name" in r["label"] for r in rail)
        for target in (a,b):
            ui("switch_shortcut",**scope(target))
            until(ui,lambda v:v["selected_workspace"]==target["session"])
        assert not has_text(ui(),"Private A progress")
        click("back_live")
        with sqlite3.connect(lib.root/".workspaces/workspaces.sqlite") as db:
            db.execute("UPDATE task_reports SET reported_at=unixepoch()-125 WHERE session=?",(a["session"],))
        until(ui,lambda v:has_text(v,"Status unknown") and has_text(v,"Private A progress"))
        assert has_text(ui(),"Last confirmed command result · host-observed · exit 0")
        assert state(a)["last_command"]=={"operation":"host-observed","outcome":"exited","exit_code":0}
        assert not state(a)["task"]["fresh"]
        assert not (await report(a,1,"working","Private A progress"))["fresh"]
        assert not ui("close_library")["library_visible"]
        review=await report(a,2,"ready_for_review","Private A review",2)
        assert review["pending_review"]["revision"]==2
        n,sig,diag=until(signals,lambda v:v[:2]==(1,before+1))
        assert "1 pending request" in diag and not ui()["library_visible"]
        assert "Private" not in diag
        assert await report(a,2,"ready_for_review","Private A review",2)==review
        await report(a,3,"ready_for_review","Same result, still ready",2)
        assert (await report(a,4,"working","Later task"))["pending_review"]["summary"]=="Private A review"
        assert signals()[:2]==(1,before+1)
        settled=until(signals,lambda v:"workspace_tooltip=DeskVM · 1 pending request" in v[2])
        old_image=re.search(r"status_image=(\w+)",settled[2])[1]
        lib.cli("activity").check_returncode()
        until(ui,lambda v:has_text(v,"Review requested"))
        ui("switch_shortcut",**scope(b),hold=True)
        assert panel("status",label("Result ready for review",a))=="ok"
        ui("deliver_shortcut")
        first_review=until(ui,lambda v:v["scoped"] and has_text(v,"Private A review"))
        assert first_review["workspace_shortcuts"] == []
        assert any(action["label"]=="Take control to review" for action in first_review["actions"])
        assert panel("hold-inbox-item",label("Result ready for review",a))=="ok"
        await report(a,5,"ready_for_review","Private replacement",5)
        updated=until(signals,lambda v:v[0]==1 and "workspace_tooltip=DeskVM · New request" in v[2])
        assert re.search(r"status_image=(\w+)",updated[2])[1]!=old_image
        assert panel("deliver-inbox-item")=="ok"
        old=until(ui,lambda v:v["scoped"] and has_text(v,"Workspace unavailable"))
        assert not old["sidebar_visible"] and not has_text(old,"Private")
        until(signals,lambda v:v[0]==1 and v[1]>sig)
        assert lib.rpc(None,"acknowledge_review",**scope(a),review_revision=2,denied=True)
        # Two concurrent writers race the next revision for the same run.
        def contender(summary):
            return lib.cli("workspace","call",key,data=dict(action="report_task",**lease(b),revision=1,state="working",summary=summary))
        with ThreadPoolExecutor(max_workers=2) as pool:
            outcomes=list(pool.map(contender,("writer one","writer two")))
        assert sorted(json.loads(o.stdout)["ok"] for o in outcomes)==[False,True]
        await report(b,2,"disconnected","Transport closed")
        assert state(b)["task"]["state"]=="disconnected" and state(b)["phase"]=="ready"
        await report(b,3,"ready_for_review","Private B material",3)
        assert native("resize 920 560")=="ok"
        question=("Private question for A. "+"Please review the checkout details. "*60)[:2048]
        assert len(question.encode())==2048
        ask=await harness.call("ask_workspace_human",lease=lease(a),operation="question-private",question=question)
        assert (await report(a,6,"completed",denied=True)).isError
        a_wait=state(a)
        assert (await report(a_wait,6,"completed",denied=True)).isError
        assert sorted((i["session"],i["kind"]) for i in inbox())==sorted([(a["session"],"review"),(a["session"],"help"),(b["session"],"review")])
        until(signals,lambda v:v[0]==3)
        assert panel("status",label("Result ready for review",a))=="ok"
        v=until(ui,lambda v:v["scoped"] and has_text(v,"Private replacement"))
        assert not v["sidebar_visible"] and not has_text(v,"Private B material")
        assert has_text(v,"Review requested") and has_text(v,"Private question for A")
        click("ack_review")
        until(inbox,lambda entries:len(entries)==2)
        assert sorted((i["session"],i["kind"]) for i in inbox())==sorted([(a["session"],"help"),(b["session"],"review")])
        current=state(a)
        assert current["version"]==ask["version"] and current["expires"]==a["expires"] and current["owner"]=="waiting"
        assert not current["task"]["pending_review"]
        help_view=until(ui,lambda v:has_text(v,"Your input is needed") and has_text(v,question))
        assert any(action["action"]=="take" and action["in_view"] for action in help_view["actions"])
        assert help_view["activity_text"].count(question)==1
        print("PASS: direct switching between identically named VMs, retired sidebar click on a scoped view, and independent review and help actions",flush=True)
        assert panel("hold-inbox-item",label("Result ready for review",b))=="ok"
        lib.rpc(None,"end",session=b["session"],version=b["version"])
        assert panel("deliver-inbox-item")=="ok"
        v=until(ui,lambda v:has_text(v,"Workspace unavailable"))
        assert not v["sidebar_visible"] and not has_text(v,"Private")
        assert state(b)["task"]["summary"]=="" and not state(b)["task"]["pending_review"]
        assert (await report(b,2,"working",denied=True)).isError
        print("PASS: MCP live reports during execution, quiet retries, stale timestamps and chat/lease scope",flush=True)
        print("PASS: closed-library menu signal, independent help/review inbox, stale native menu callback, owner acknowledgment and ended-run redaction",flush=True)
        if lib.args.harness_python:
            lib.rpc(None,"take",session=a["session"],version=current["version"])
            owned=until(lambda:state(a),lambda v:v["owner"]=="human")
            lib.rpc(None,"return",session=a["session"],version=owned["version"],note="Continue")
            program="""import json,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client, DeskVMSandbox
c=Client(Path(sys.argv[2]),Path(sys.argv[3]),'project-a','alpha')
s=c.call('reconnect',session=sys.argv[4],run=sys.argv[5])['workspace']
r=DeskVMSandbox(c,s).task_status_tool().invoke({'revision':6,'state':'completed','summary':'Deep Agents completed'})
assert r['state']=='completed' and r['fresh'] and r['pending_review'] is None
"""
            subprocess.run([lib.args.harness_python,"-c",program,str(Path(__file__).resolve().parents[1]/"integrations/langchain"),
                            str(lib.binary),str(key),a["session"],a["run"]],env=lib.env,check=True,timeout=40)
            assert state(a)["phase"]=="ready" and state(a)["task"]["state"]=="completed"
            print("PASS: real Deep Agents tool reports completion and the guest stays ready for another command",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--template",type=Path,required=True)
    parser.add_argument("--harness-python",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-attn-") as directory:
        lib=Library(args,Path(directory))
        try:
            lib.start();asyncio.run(check(lib))
        finally:
            if lib.process and lib.process.poll() is None:
                for s in lib.rpc(None,"activity"):
                    if s["phase"] not in ("ended","expired","finalized"):
                        lib.rpc(None,"end",session=s["session"],version=s["version"])
                lib.stop()
            lib.log.close()
