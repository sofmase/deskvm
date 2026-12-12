"""Verify that a retained workspace presents the same Firefox document across control transfers."""
import base64
import json
from pathlib import Path
import subprocess
import time
from workspace_browser_fixture import button_visible


def prepare_browser_project(lib, html=None, *, lightweight=False, memory_gib=2):
    def cli(*args):
        result=lib.cli(*args)
        if result.returncode:
            raise RuntimeError(result.stderr.strip() or result.stdout.strip())
        return result.stdout

    cache=lib.root/".cache"
    subprocess.run(["cp","-c",lib.args.desktop_template,cache/"deskvm-debian13-desktop-v2-arm64.qcow2"],check=True)
    prepare_start=time.monotonic()
    cli("workspace","install-browser-runtime",lib.args.browser_pack)
    prepare_seconds=time.monotonic()-prepare_start
    src=lib.root/"web-project"
    src.mkdir()
    page=src/"index.html"
    page.write_text(html if html is not None else """<!doctype html><meta charset=utf-8><style>body{font:36px sans-serif}button{position:fixed;inset:0;width:100%;height:100%;font:inherit;background:#244271;color:white}</style>
<button id=b>Layout</button><script>let clicks=0,keys='',id=crypto.randomUUID();function show(){document.title=id+'|'+clicks+'|'+keys;b.textContent='Choice '+clicks+' '+keys}document.onclick=()=>{clicks++;show()};document.onkeydown=e=>{if(e.key.length===1){keys+=e.key;show()}};show()</script>""")
    def git(*args):
        subprocess.run(["git","-C",src,*args],check=True,capture_output=True)
    git("init","-q")
    git("add","index.html")
    git("-c","user.name=Fixture","-c","user.email=fixture@example.invalid","commit","-qm","Fixture")
    baseline=json.loads(cli("project","preview",src,"HEAD"))["baseline"]
    cli("project","save",src,"HEAD",baseline)
    key=lib.root/"browser.key"
    policy=lib.root/"policy.json"
    config = {"browser": True, "memory_gib": memory_gib}
    if lightweight:
        config["lightweight"] = True
    policy.write_text(json.dumps(config))
    cli("workspace","pair","Browser harness","web",key,baseline,policy)
    return key, prepare_seconds


def check(lib, until):
    key, _ = prepare_browser_project(lib)
    request=dict(project="web",request_id="browser",conversation="web-chat",ttl_seconds=420,profile="offline")
    started=time.monotonic()
    sess=lib.rpc(key,"acquire",**request)
    scope={k:sess[k] for k in ("session","run")}
    target={"session":sess["session"]}
    def status():return lib.rpc(key,"reconnect",**scope)["workspace"]
    ready=until(status,lambda s:s["phase"] not in ("queued", "preparing"),seconds=155)
    assert ready["phase"]=="ready",ready
    def look(key_or_owner,version,**kw):
        return lib.rpc(key_or_owner,"window_observe",version=version,**(scope if key_or_owner else target),**kw)
    def enter(key_or_owner,version,op,window,event,**kw):
        return lib.rpc(key_or_owner,"window_input",version=version,operation=op,window=window,event=event,**(scope if key_or_owner else target),**kw)
    first=until(lambda:look(key,1,image=True),lambda w:"|0|" in w["title"] and button_visible(w["png"], w["width"], w["height"]),seconds=20)
    assert base64.b64decode(first["png"],validate=True).startswith(b"\x89PNG\r\n\x1a\n")
    token=first["title"].split("|")[0]
    win=first["window"]
    click=dict(type="click",x=170,y=200)
    def expect(key_or_owner,epoch,suffix):
        view=until(lambda:look(key_or_owner,epoch),lambda w:token+suffix in w["title"],seconds=12)
        assert view["window"]==win
    ack=enter(key,1,"agent-1",win,click)
    assert ack==enter(key,1,"agent-1",win,click)
    expect(key,1,"|1|")
    print(f"Acquisition to first confirmed Firefox click: {time.monotonic()-started:.2f} s",flush=True)
    req=lib.rpc(key,"ask",**scope,version=1,operation="pick",question="Which layout?")
    look(key,req["version"],denied=True)
    assert lib.cli("open-workspace",req["activity_url"]).stdout=="ok\n"
    resolved=lib.rpc(None,"resolve_link",url=req["activity_url"])
    assert resolved["session"]==sess["session"] and resolved["run"]==sess["run"]
    assert resolved["owner"]=="waiting"
    held=lib.rpc(None,"take",**target,version=req["version"])
    epoch=held["version"]
    assert lib.cli("activity",sess["session"]).stdout.strip()=="ok"
    shot=lib.root/(".snap-workspace-"+sess["session"]+".png")
    def native_frame():
        lib.cli("snap").check_returncode()
        return shot.exists() and shot.stat().st_size>3000
    until(native_frame,bool,seconds=12)
    if lib.args.browser_png:
        import shutil
        shutil.copyfile(shot,lib.args.browser_png)
    enter(key,1,"late-agent",win,click,denied=True)
    enter(None,epoch,"human-click",win,click)
    for state in (True,False):
        enter(None,epoch,"human-h-"+str(state),win,dict(type="key",code=35,pressed=state))
    expect(None,epoch,"|2|h")
    next_state=lib.rpc(None,"return",**target,version=epoch,note="Use my choice")
    enter(None,epoch,"late-human",win,click,denied=True)
    epoch=next_state["version"]
    enter(key,epoch,"agent-2",win,click)
    expect(key,epoch,"|3|h")
    assert lib.rpc(key,"reconnect",**scope)["workspace"]["owner"]=="agent"
    if lib.args.deepagents_python:
        script=Path(__file__).resolve().parents[1]/"integrations/langchain/check_backend.py"
        subprocess.run([lib.args.deepagents_python,script,lib.binary,key,"web","--browser-session",
                        "web-chat",scope["session"],scope["run"]],env=lib.env,check=True)
        epoch=status()["version"]
    assert lib.rpc(key,"release",**scope,version=epoch)["phase"]=="ended"
    print("PASS: authenticated Firefox pixels and input, same page through agent → human → agent, denied agent observations during handoff, stale input from either controller, and duplicate-click replay.",flush=True)
