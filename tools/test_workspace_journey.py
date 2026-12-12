"""Exercise the chat → native review → owner → same guest loop on a local sample."""
import argparse
import base64
import json
import subprocess
from pathlib import Path
import runpy
import shutil
import tempfile
import time

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
until = fixture["until"]


def exercise(lib, capture, page):
    def agent(action, deny=False, **args):
        p = lib.cli("agent", "call", action, "--conversation", "Monthly report", data=args)
        if deny:
            assert p.returncode != 0, action
            return
        assert p.returncode == 0, (action, p.stderr)
        return json.loads(p.stdout)

    def ui(action="inspect", **args):
        data = json.loads(lib.cli("workspace-ui", json.dumps(dict(action=action, **args))).stdout)
        assert data["ok"], data
        return data["result"]

    def shot(name, browser=False):
        if not capture:
            return
        time.sleep(.45)
        lib.cli("snap").check_returncode()
        src = lib.root / (f".snap-workspace-{session}.png" if browser else ".snap-manager.png")
        shutil.copy(src, capture / (name + ".png"))

    setup = dict(name="Billing", guidance=dict(purpose="Monthly reports", use_when="Working with sample invoices",
                                               stop_when="The report needs a reviewer"))
    request = dict(source="preview", setup=setup, request_id="statement", ttl_seconds=600)
    lib.cli("personal", "manage").check_returncode()
    shot("start")
    info = agent("acquire_workspace", **request)
    session = info["session"]
    ids = dict(session=session, run=info["run"])

    def status():
        return agent("workspace_status", workspace=ids)["workspace"]

    ready = until(status, lambda s: s["phase"] == "ready", 135)
    lease = dict(**ids, version=ready["version"])
    assert ready["project"] == setup["name"]
    print("PASS agent created a named workspace", flush=True)
    time.sleep(.8)
    shot("running")
    agent("write_workspace_file", lease=lease, operation="prepare", path="index.html",
          content_base64=base64.b64encode(page).decode())
    boot = ["cat", "/proc/sys/kernel/random/boot_id"]
    first = agent("execute_in_workspace", lease=lease, operation="boot", argv=boot)["stdout"]

    def picture(live=lease):
        return agent("observe_workspace_window", lease=live)

    original = until(picture, lambda r: r.get("title", "").startswith("Review required"), 45)
    window = original["window"]
    prompt = "Choose the sample account for the November report, then return control."
    agent("ask_workspace_human", lease=lease, operation="account", question=prompt)
    until(status, lambda s: s["owner"] == "waiting")
    lib.cli("personal", "manage").check_returncode()
    until(ui, lambda v: v["page"] == "home" and v["workspace_shortcuts"])
    shot("review")
    ui("switch_shortcut", **ids)
    target = until(ui, lambda v: any(a["action"] == "take" for a in v["actions"]))
    shot("question")
    button = next(a for a in target["actions"] if a["action"] == "take" and a["session"] == session)
    ui("press", tag=button["tag"])
    held = until(status, lambda s: s["owner"] == "human")
    owner = dict(session=session, version=held["version"])
    old = dict(**ids, version=held["version"])
    for stale in (old, lease):
        agent("observe_workspace_window", deny=True, lease=stale)
        agent("execute_in_workspace", deny=True, lease=stale, operation="blocked", argv=["true"])
        agent("click_workspace_window", deny=True, lease=stale, operation="blocked", window=window, x=1, y=1)
    print("PASS agent view, commands and input blocked during owner control", flush=True)
    time.sleep(1)
    shot("human", True)
    lib.rpc(None, "window_input", **owner, operation="choose", window=window,
            event=dict(type="click", x=280, y=345))
    until(lambda:lib.rpc(None, "window_observe", **owner), lambda r:r["title"].startswith("Account selected"))
    time.sleep(.8)
    shot("selected", True)
    lib.rpc(None, "return", **owner, note="Continue with this account")
    accepted = agent("workspace_decision", workspace=ids, request_id="account")
    assert accepted["outcome"] == "ready" and accepted["decision"]["kind"] == "returned"
    renewed = accepted["lease"]
    assert renewed["version"] > old["version"] and renewed["run"] == ids["run"]
    agent("observe_workspace_window", deny=True, lease=lease)
    returned = until(lambda:picture(renewed), lambda r:r.get("title","").startswith("Account selected"))
    assert returned["window"] == window
    time.sleep(.8)
    shot("returned", True)
    agent("click_workspace_window", lease=renewed, operation="create", window=window, x=280, y=345)
    report = until(lambda:picture(renewed), lambda r:r.get("title","").startswith("November | 3 invoices | 4280"))
    assert report["window"] == window
    assert agent("execute_in_workspace", lease=renewed, operation="again", argv=boot)["stdout"] == first
    time.sleep(.8)
    shot("result", True)
    agent("report_workspace_task", lease=renewed, revision=1, state="completed",
          summary="November report ready. Three invoices, $4,280 total.")
    agent("release_workspace", lease=renewed)
    lib.cli("personal", "manage").check_returncode()
    time.sleep(.8)
    shot("closed")
    print("PASS same boot, window, selected account and correct November total, then release", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    parser.add_argument("--capture", type=Path)
    parser.add_argument("--desktop-template", type=Path, required=True)
    args = parser.parse_args()
    if args.capture:
        args.capture.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="dvm-journey-", dir="/private/tmp") as tmp:
        lib = fixture["Library"](args, Path(tmp))
        lib.env["HOME"] = tmp
        try:
            subprocess.run(["cp","-c",args.desktop_template,lib.root/".cache/deskvm-debian13-desktop-v2-arm64.qcow2"],check=True)
            lib.start()
            exercise(lib, args.capture, Path(__file__).with_name("fixtures").joinpath("invoices.html").read_bytes())
        finally:
            if lib.process and lib.process.poll() is None:
                for running in lib.rpc(None, "activity"):
                    if running["phase"] not in ("ended", "expired", "finalized"):
                        lib.rpc(None, "end", session=running["session"], version=running["version"])
                lib.stop()
            lib.log.close()
