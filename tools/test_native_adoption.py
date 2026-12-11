"""Native human copies, private browser bootstrap and explicit chat-bound harness adoption."""
from workspace_ui_navigation import reveal
import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import runpy
import signal
import sqlite3
import subprocess
import tempfile
import time
import threading

from check_workspace_browser import prepare_browser_project
from test_retained_mcp import connect, settings, scope, lease

fixture=runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library,until=fixture["Library"],fixture["until"]


def check(lib):
    key,_=prepare_browser_project(lib)
    rpc=lib.rpc
    with sqlite3.connect(lib.root/".workspaces/workspaces.sqlite") as db:
        client=db.execute("SELECT id FROM clients WHERE key_digest=?",(hashlib.sha256(key.read_bytes().strip()).hexdigest(),)).fetchone()[0]
    def all_states(): return rpc(None,"activity")
    def state(s): return next(v for v in all_states() if v["session"]==s["session"])
    def ready(s):
        value=until(lambda:state(s),lambda v:v["phase"] not in ("queued","preparing"),seconds=90)
        assert value["phase"]=="ready",value
        return value
    def end(s):
        current=state(s);return rpc(None,"end",session=s["session"],version=current["version"])
    def ui(action="inspect",**fields):
        result=lib.cli("workspace-ui",json.dumps(dict(action=action,**fields)))
        value=json.loads(result.stdout);assert value["ok"],value;return value["result"]
    def press(action,identity="",deadline=None):
        reveal(ui, action, identity)
        # An API handoff may precede the next native render. Wait for the button
        # from that exact lease instead of scheduling an older human control.
        deadline=deadline if deadline is not None else time.monotonic()+45
        def attempt():
            current=next((s for s in all_states() if s["session"]==identity),None)
            button=next((b for b in ui()["actions"] if b["action"]==action and
                         b["session"]==identity and b["enabled"] and
                         (current is None or b["version"]==current["version"])),None)
            if button is None:return None
            response=lib.cli("workspace-ui",json.dumps(dict(action="press",tag=button["tag"])))
            value=json.loads(response.stdout)
            if not value["ok"] and value["error"]=="Stale Activity control.":
                return None  # The hook rejected it before scheduling any action.
            assert value["ok"],value
            return button
        remaining=deadline-time.monotonic()
        assert remaining>0,"Timed out opening a current Activity control"
        return until(attempt,bool,seconds=remaining)
    def modal(button):return until(ui,lambda v:v["modal"] and button in v["modal"]["buttons"])["modal"]
    def answer(button,text=None):
        view=modal(button);ui("answer",window=view["window"],button=button,text=text)
    def native_create(action="copies",identity=None,second="Approach B"):
        before={s["session"] for s in all_states()}
        deadline=time.monotonic()+45
        selected=press(action,identity or client,deadline=deadline)
        def form():
            nonlocal selected
            view=ui()
            if view["modal"]:
                assert "Create copies" in view["modal"]["buttons"],view["modal"]
                return view["modal"]
            replacement=any(b["action"]==action and b["session"]==(identity or client) and
                            b["enabled"] and b["tag"]!=selected["tag"] for b in view["actions"])
            if replacement and not any(b["tag"]==selected["tag"] for b in view["actions"]):
                # Press is deferred through the AppKit loop. A render can retire
                # its tag before delivery, which production correctly rejects.
                # Reopen only the form after proven tag retirement; never replay
                # the Create copies confirmation or a mutation with unknown result.
                selected=press(action,identity or client,deadline=deadline)
            return None
        remaining=deadline-time.monotonic()
        assert remaining>0,"Timed out opening the copy form"
        view=until(form,bool,seconds=remaining)
        text="\n".join(view["text"])
        assert "index.html" in text and "revocation ends these copies" in text
        assert "Network:" in text and "Command limit:" in text
        if action=="fork_copy":assert "The source stays running" in text and "source deadline:" in text and "selected lifetime is a maximum" in text
        ui("field",window=view["window"],tag=2302,value=second)
        ui("answer",window=view["window"],button="Create copies")
        expected=2 if second else 1
        added=until(all_states,lambda rows:len([s for s in rows if s["session"] not in before])==expected)
        return [s for s in added if s["session"] not in before]
    def human(s,operation,script):
        current=state(s)
        return rpc(None,"exec",session=s["session"],version=current["version"],operation=operation,
                   argv=["sh","-c",script],timeout=15)
    def offer(s,chat="alpha",seconds=300):
        return rpc(None,"offer",session=s["session"],version=state(s)["version"],conversation=chat,seconds=seconds)["offer"]
    def accept(id,chat="alpha",denied=False):
        return rpc(key,"accept_offer",offer=id,conversation=chat,project="web",denied=denied)
    def private(s):
        assert "Unknown" in rpc(key,"reconnect",**scope(s),denied=True)
        rpc(key,"exec",**lease(s),operation="steal",argv=["cat","index.html"],timeout=10,denied=True)
        rpc(key,"window_observe",**lease(s),image=True,denied=True)
    lib.cli("activity").check_returncode()
    press("copies",client);modal("Create copies");answer("Cancel");assert all_states()==[]
    a,b=map(ready,native_create())
    assert a["owner"]==b["owner"]=="human" and a["conversation"]==b["conversation"]==""
    assert not a["origin"]["adopted"] and a["baseline"]==b["baseline"]
    for s in (a,b):
        private(s)
        assert "explicit" in rpc(None,"return",session=s["session"],version=s["version"],note="bypass",denied=True)
    assert "Me" in lib.cli("dump").stdout or ui()["actions"]
    human(a,"private-edit","echo human-edit > private.txt")
    press("browser",a["session"])
    until(ui,lambda v:any(p["session"]==a["session"] and p["human"] for p in v["browsers"]))
    picture=rpc(None,"window_observe",session=a["session"],version=1,image=True)
    assert picture["png"] and picture["window"]
    press("offer",a["session"])
    dialog=modal("Offer copy")
    assert "current files and Firefox state" in "\n".join(dialog["text"])
    answer("Offer copy","alpha")
    first_offer=until(lambda:state(a),lambda s:s["origin"]["offer"] is not None)["origin"]["offer"]["id"]
    private(a)
    press("cancel_offer",a["session"])
    until(lambda:state(a),lambda s:s["origin"]["offer"]["state"]=="canceled")
    accept(first_offer,denied=True)
    old=offer(a)
    human(a,"edit-again","echo later >> private.txt")
    accept(old,denied=True)
    old=offer(a)
    rpc(None,"window_input",session=a["session"],version=1,operation="human-click",window=picture["window"],event=dict(type="click",x=100,y=100))
    accept(old,denied=True)
    # Keep a real human modifier held across adoption. The nobody fence must
    # release it before the new agent types in the same Firefox page.
    rpc(None,"window_input",session=a["session"],version=1,operation="held-shift",window=picture["window"],event=dict(type="key",code=42,pressed=True))
    replaced=offer(a);chosen=offer(a)
    accept(replaced,denied=True)
    offer_b=offer(b,"beta")
    other,_=lib.pair("Other harness")
    rpc(other,"accept_offer",offer=chosen,project="web",conversation="alpha",denied=True)
    print("PASS: native one/two copy form, private human browser bootstrap, explicit consent, cancellation and mutation invalidation",flush=True)

    async def harness_journey():
        async with connect(settings(lib,key)) as harness:
            alpha=await harness.call("offered_workspaces")
            beta=await harness.call("offered_workspaces",chat="beta")
            assert [o["offer"] for o in alpha["offers"]]==[chosen]
            assert [o["offer"] for o in beta["offers"]]==[offer_b]
            assert set(alpha["offers"][0])=={"offer","label","expires"}
            await harness.call("accept_workspace_offer",offer=chosen,chat="beta",denied=True)
            result=await harness.call("accept_workspace_offer",offer=chosen)
            assert result["outcome"]=="ready"
            # Replaying without a state change must be byte-for-byte equivalent.
            assert (await harness.call("accept_workspace_offer", offer=chosen)) == result
            adopted=result["workspace"]
            assert adopted["version"]==3 and adopted["origin"]["adopted"] and adopted["conversation"]=="alpha"
            rpc(None,"window_input",session=a["session"],version=1,operation="late-human",window=picture["window"],event=dict(type="key",code=35,pressed=True),denied=True)
            for down in (True,False):
                await harness.call("key_workspace_window",lease=lease(adopted),operation=f"agent-h-{down}",window=picture["window"],code=35,pressed=down)
            until(lambda:rpc(key,"window_observe",**lease(adopted)),lambda p:p["title"].endswith("|h") or "|h —" in p["title"])
            read=await harness.command(adopted,"read-human",["cat","private.txt"])
            assert read["stdout"]=="human-edit\nlater\n"
            await harness.call("workspace_status",workspace=scope(adopted),chat="beta",denied=True)
            await harness.command(adopted,"stale-human",["true"],chat="beta",denied=True)
            # Acceptance returns the current workspace. Only the last command
            # changed. In particular, a retry cannot replace or renew the lease.
            last = dict(operation="read-human", outcome="exited", exit_code=0)
            expected = {**result, "workspace": {**adopted, "last_command": last}}
            replay = await harness.call("accept_workspace_offer", offer=chosen)
            assert replay == expected, (replay, expected)
            held=rpc(None,"take",session=adopted["session"],version=adopted["version"])
            replay=await harness.call("accept_workspace_offer",offer=chosen)
            assert replay["outcome"]=="superseded" and state(a)["version"]==held["version"]
            returned=rpc(None,"return",session=a["session"],version=held["version"],note="Continue")
            assert (await harness.call("accept_workspace_offer",offer=chosen))["outcome"]=="superseded"
            await harness.command(returned,"read-again",["cat","private.txt"])
    asyncio.run(harness_journey())
    if lib.args.deepagents_python:
        program="""
import sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client
client=Client(Path(sys.argv[2]),Path(sys.argv[3]),'web','beta')
offers=client.offers();assert len(offers)==1 and offers[0]['offer']==sys.argv[4]
backend=client.accept_offer(sys.argv[4]);assert backend.execute('printf adopted-beta').output=='adopted-beta'
assert client.accept_offer(sys.argv[4]).id==backend.id
"""
        result=subprocess.run([lib.args.deepagents_python,"-c",program,str(Path(__file__).resolve().parents[1]/"integrations/langchain"),lib.binary,key,offer_b],env=lib.env,text=True,capture_output=True,timeout=45)
        assert result.returncode==0,result.stderr
    else: accept(offer_b,"beta")
    rpc(None,"take",session=a["session"],version=state(a)["version"])
    end(b)
    child=ready(native_create("fork_copy",a["session"],second="")[0])
    assert child["parent"]==a["session"] and child["baseline"]==a["baseline"] and child["owner"]=="human"
    assert human(child,"baseline-only","test ! -e private.txt")["exit_code"]==0
    private(child)
    comparison=rpc(None,"compare",left=a["session"],left_version=state(a)["version"],right=child["session"],right_version=child["version"])
    assert comparison["complete"] and comparison["right"]["review"]["bytes"]==0
    assert "private.txt" in comparison["left"]["review"]["files"]
    end(child);end(a)
    print("PASS: exact-chat MCP and Deep Agents acceptance, replay without regrant, native baseline fork and human comparison",flush=True)

    short=ready(rpc(None,"create_copies",request_id="short-source",client=client,names=["Short source"],ttl_seconds=30)[0])
    short_child=native_create("fork_copy",short["session"],second="")[0]
    assert short_child["expires"]<=short["expires"] and short_child["expires"]-time.time()<=10
    end(short_child);end(short)
    print("PASS: short-parent native preview discloses effective deletion deadline and bounded lifetime",flush=True)

    net_key=lib.root/"network.key";net_policy=lib.root/"network.json"
    net_policy.write_text(json.dumps(dict(max_command_seconds=17,outbound=dict(hosts=["example.com"],proxy="127.0.0.1:9",trusted_ca=""))))
    paired=lib.cli("workspace","pair","Network preview","web",net_key,a["baseline"],net_policy);paired.check_returncode()
    net=rpc(net_key,"acquire",request_id="network-preview",project="web",conversation="net",profile="approved_https",ttl_seconds=180)
    net=ready(net);net=rpc(None,"take",session=net["session"],version=net["version"])
    press("fork_copy",net["session"]);view=modal("Create copies")
    preview="\n".join(view["text"])
    assert "HTTPS GET by owner approval" in preview and "example.com" in preview and "Command limit: 17 seconds" in preview
    answer("Cancel")
    end(net)
    print("PASS: native source-copy preview names inherited HTTPS scope and command limit",flush=True)

    rpc(None,"capacity",limits=dict(max_vms=1,memory_gib=2))
    request=dict(request_id="lost-response",client=client,names=["Queued A","Queued B"],ttl_seconds=300)
    before=len(all_states())
    rpc(None,"create_copies",**dict(request,names=["Valid",""]),denied=True)
    assert len(all_states())==before
    created=rpc(None,"create_copies",**request)
    assert [s["session"] for s in rpc(None,"create_copies",**request)]==[s["session"] for s in created]
    rpc(None,"create_copies",**dict(request,names=["Changed"]),denied=True)
    first=ready(created[0]);queued=state(created[1]);assert queued["phase"]=="queued"
    for s in created:private(s)
    lib.stop(crash=True);lib.start()
    replay=rpc(None,"create_copies",**request)
    assert [(s["session"],s["expires"]) for s in replay]==[(s["session"],s["expires"]) for s in created]
    assert state(first)["phase"]=="lost"
    queued=ready(queued);private(queued)
    assert queued["owner"]=="human"
    expires=offer(queued,seconds=10)
    time.sleep(10.1);accept(expires,denied=True)
    assert state(queued)["owner"]=="human"
    print("PASS: atomic creation, lost-response replay, queued privacy across restart and offer expiry",flush=True)

    # Freeze only this fixture's worker, so the real guest cannot acknowledge
    # the initial fence. The broker must fail closed and withdraw its offer.
    def worker_pid(s):
        children=subprocess.run(["/usr/bin/pgrep","-P",str(lib.process.pid)],text=True,capture_output=True).stdout.split()
        for pid in children:
            command=subprocess.check_output(["/bin/ps","-p",pid,"-o","command="],text=True).strip()
            if command==f"{lib.binary} workspace worker {s['session']}":return int(pid)
        raise AssertionError("Fixture worker not found")
    interrupted=offer(queued)
    pid=worker_pid(queued);os.kill(pid,signal.SIGSTOP)
    try:
        error=accept(interrupted,denied=True)
        assert "acknowledge" in error,error
    finally:
        try:os.kill(pid,signal.SIGCONT)
        except ProcessLookupError:pass
    assert state(queued)["phase"]=="lost" and not state(queued)["origin"]["adopted"]
    private(queued)
    crash=ready(rpc(None,"create_copies",request_id="adoption-crash",client=client,names=["Crash boundary"],ttl_seconds=180)[0])
    crash_offer=offer(crash);pid=worker_pid(crash);os.kill(pid,signal.SIGSTOP)
    try:
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending=pool.submit(lib.cli,"workspace","call",key,data=dict(action="accept_offer",offer=crash_offer,project="web",conversation="alpha"))
            def durable_owner():
                with sqlite3.connect(lib.root/".workspaces/workspaces.sqlite") as db:
                    return db.execute("SELECT owner FROM sessions WHERE id=?",(crash["session"],)).fetchone()[0]
            until(durable_owner,lambda v:v=="adopting",seconds=2)
            lib.stop(crash=True)
            assert pending.result(timeout=10).returncode
        lib.start()
        assert state(crash)["phase"]=="lost" and not state(crash)["origin"]["adopted"]
        private(crash);accept(crash_offer,denied=True)
    finally:
        try:os.kill(pid,signal.SIGCONT)
        except ProcessLookupError:pass
    print("PASS: broker crash during durable adopting state never reveals or grants the private copy",flush=True)

    for mutation in ("cancel_offer","exec","offer","end"):
        item=ready(rpc(None,"create_copies",request_id="race-"+mutation,client=client,names=["Race "+mutation],ttl_seconds=180)[0])
        token=offer(item)
        owner=dict(action=mutation,session=item["session"],version=item["version"])
        if mutation=="exec":owner.update(operation="race-write",argv=["sh","-c","echo raced > race.txt"],timeout=10)
        if mutation=="offer":owner.update(conversation="beta",seconds=300)
        barrier=threading.Barrier(2)
        def race(args,data):
            barrier.wait()
            response=lib.cli("workspace",*args,data=data)
            return json.loads(response.stdout)
        with ThreadPoolExecutor(max_workers=2) as pool:
            adoption=pool.submit(race,("call",key),dict(action="accept_offer",offer=token,project="web",conversation="alpha"))
            change=pool.submit(race,("owner",),owner)
            results=[adoption.result(timeout=30),change.result(timeout=30)]
        assert sum(r["ok"] for r in results)==1,(mutation,results)
        if state(item)["phase"]!="ended":end(item)
    print("PASS: acceptance races cancellation, human command, replacement offer and End with exactly one winner",flush=True)

    last=ready(rpc(None,"create_copies",request_id="revocation",client=client,names=["Private revocation"],ttl_seconds=120)[0])
    pending=offer(last)
    rpc(None,"revoke",client=client)
    assert state(last)["phase"]=="ended"
    rpc(key,"accept_offer",offer=pending,project="web",conversation="alpha",denied=True)
    assert (lib.root/"web-project/index.html").exists()
    print("PASS: missing real guest fence fails closed; revoked human copy and offer end without adoption",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for option in ("binary","template","desktop-template","browser-pack"):
        parser.add_argument("--"+option,type=Path,required=True)
    parser.add_argument("--deepagents-python",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-adopt-") as directory:
        lib=Library(args,Path(directory))
        try:lib.start();check(lib)
        finally:
            if lib.process and lib.process.poll() is None:
                for s in lib.rpc(None,"activity"):
                    if s["phase"] not in ("ended","expired"):lib.rpc(None,"end",session=s["session"],version=s["version"])
            lib.stop(crash=True)
