"""Verify the main library and scoped handoff routes against two real isolated VMs."""
import argparse
import json
from pathlib import Path
import runpy
import tempfile
import time
from workspace_ui_navigation import reveal

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]

def check(lib):
    def ui(action="inspect", **fields):
        raw=lib.cli("workspace-ui", json.dumps(dict(action=action, **fields)))
        response=json.loads(raw.stdout)
        assert response["ok"], response
        return response["result"]
    def visible(s):
        return "\n".join(s["activity_text"])
    def rpc(action, **kw):
        return lib.rpc(None, action, **kw)
    def click(action, session):
        reveal(ui, action, session)
        row=until(ui,lambda v:any(x["session"]==session and x["action"]==action and x["enabled"] for x in v["actions"]))
        target=next(x for x in row["actions"] if x["session"]==session and x["action"]==action and x["enabled"])
        ui("press",tag=target["tag"])
        return target["tag"]
    def link(url):
        lib.cli("open-workspace",url).check_returncode()
    def home():
        lib.cli("personal","manage").check_returncode()
        return until(ui,lambda s:s["page"]=="home" and s["sidebar_visible"])
    def shortcuts(s):
        return [v["id"] for v in s["workspace_shortcuts"]]
    assert not shortcuts(home())
    assert not rpc("activity")
    ui("section",index=2)
    assert ui()["page"]=="connections"
    ui("section",index=0)
    assert ui()["page"]=="live"
    home()
    key,_=lib.pair("Receipt harness")
    def make(chat):
        s=lib.rpc(key,"acquire",project="project-a",conversation=chat,request_id=chat,ttl_seconds=300,profile="offline")
        scope={k:s[k] for k in ("session","run")}
        until(lambda:lib.rpc(key,"reconnect",**scope)["workspace"],lambda r:r["phase"]=="ready")
        return scope,lib.rpc(key,"activity_link",**scope)["url"]
    a,la=make("receipt-a"); b,lb=make("receipt-b")
    ask=lib.rpc(key,"ask",**b,version=1,operation="pick",question="Question only for receipt B")
    # The home must not request control, even if a question is pending.
    ids = [f"{entry['session']}/{entry['run']}" for entry in (b, a)]
    assert shortcuts(home())==ids
    ui("switch_shortcut",**a,hold=True)
    ui("home_filter",index=1)
    assert shortcuts(ui())==ids[:1]
    ui("deliver_shortcut")
    assert ui()["page"]=="home"
    ui("home_filter",index=2)
    assert shortcuts(ui())==ids
    ui("home_filter",index=1)
    assert shortcuts(ui())==ids[:1]
    ui("switch_shortcut",**b)
    detail=until(ui,lambda s:s["selected_workspace"]==b["session"])
    assert "Question only for receipt B" in visible(detail)
    assert lib.rpc(key,"reconnect",**a)["workspace"]["owner"]=="agent"
    before = lib.rpc(key,"reconnect",**b)["workspace"]
    assert before["version"]==ask["version"] and before["owner"]=="waiting"
    click("back_home","")
    restored=until(ui,lambda s:s["page"]=="home")
    assert shortcuts(restored)==ids[:1] and not restored["activity_text"]
    ui("home_filter",index=0)
    ui("switch_shortcut",**a,hold=True)
    link(lb)
    until(ui,lambda s:s["scoped"])
    ui("deliver_shortcut")
    assert ui()["scoped"] and not shortcuts(ui()) and "receipt-a" not in visible(ui())
    denied=json.loads(lib.cli("workspace-ui",json.dumps({"action":"home_filter","index":0})).stdout)
    assert not denied["ok"] and ui()["scoped"]
    print("PASS: native unified home, stable identity, filter, scoped link, stale clicks and unchanged control")
    lib.cli("activity").check_returncode()
    live=until(ui,lambda s:"Question only for receipt B" in visible(s))
    rows=[x for x in live["actions"] if x["action"]=="open_detail"]
    assert [r["session"] for r in rows]==[b["session"],a["session"]]
    assert live["sidebar_visible"] and not any(x["action"] in ("end","disconnect","capacity") for x in live["actions"])
    retired=rows[0]["tag"]
    reveal(ui,"show_detail",a["session"])
    response=json.loads(lib.cli("workspace-ui",json.dumps(dict(action="press",tag=retired))).stdout)
    assert not response["ok"] and "Stale" in response["error"]
    click("take",a["session"])
    until(lambda:lib.rpc(key,"reconnect",**a)["workspace"],lambda s:s["owner"]=="human")
    click("exec",a["session"])
    form=until(ui,lambda s:s["modal"] and "Run" in s["modal"]["buttons"])["modal"]
    ui("answer",window=form["window"],button="Run",text="sleep 3; printf receipt-a-private-result")
    until(lambda:lib.rpc(key,"reconnect",**a)["workspace"],lambda s:s["active"] is not None)
    link(lb)
    def private_b(s):return s["scoped"] and not s["sidebar_visible"] and "Question only for receipt B" in visible(s)
    scoped=until(ui,private_b)
    assert "receipt-a" not in visible(scoped)
    assert {x["session"] for x in scoped["actions"]} <= {"",b["session"]}
    until(lambda:lib.rpc(key,"reconnect",**a)["workspace"],lambda s:s["active"] is None)
    for _ in range(8):
        s=ui();assert private_b(s) and s["modal"] is None
        time.sleep(.1)
    rpc("end",session=b["session"],version=ask["version"])
    gone=until(ui,lambda s:"Workspace unavailable" in visible(s))
    assert not gone["sidebar_visible"] and all(x["action"]=="back_live" for x in gone["actions"])
    assert "receipt-" not in visible(gone)
    click("back_live","")
    until(ui,lambda s:s["page"]=="live")
    ui("section",index=1)
    assert "receipt-b" in visible(ui()) and "receipt-a" not in visible(ui())
    ui("section",index=2)
    assert "Receipt harness" in visible(ui()) and not any(x["action"]=="open_detail" for x in ui()["actions"])
    link(la)
    click("exec",a["session"])
    form=until(ui,lambda s:s["modal"] and "Run" in s["modal"]["buttons"])["modal"]
    ui("answer",window=form["window"],button="Run",text="sleep 3; printf expired-private-result")
    running=until(lambda:lib.rpc(key,"reconnect",**a)["workspace"],lambda s:s["active"] is not None)
    rpc("end",session=a["session"],version=running["version"])
    until(ui,lambda s:"Workspace unavailable" in visible(s))
    for _ in range(20):
        v=ui();assert v["modal"] is None and not v["sidebar_visible"] and "receipt-a" not in visible(v)
        time.sleep(.15)
    assert not shortcuts(home())
    assert not ui()["activity_text"]
    print("PASS: attention order, actual sections, retired tags, warm scoped link during an in-flight command, suppressed foreign result, ended-link privacy, History and Agent projects")

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary",type=Path,required=True)
    p.add_argument("--template",type=Path,required=True)
    args=p.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-nav-") as directory:
        lib=Library(args,Path(directory))
        try:
            lib.start();check(lib)
        finally:
            if lib.process and lib.process.poll() is None:
                for s in lib.rpc(None,"activity"):
                    if s["phase"] not in ("ended","expired","finalized"):
                        lib.rpc(None,"end",session=s["session"],version=s["version"])
                lib.stop()
            lib.log.close()
