"""Drive the real Activity buttons and AppKit viewer events through an isolated Firefox handoff."""
from workspace_ui_navigation import reveal
import argparse
import json
from pathlib import Path
import runpy
import shutil
import tempfile
import time

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]
from check_workspace_browser import prepare_browser_project

HTML = """<!doctype html><meta charset=utf-8><style>
html,body{margin:0}input{position:fixed;inset:0;width:100%;height:100%;font:36px sans-serif;border:0;padding:30px;box-sizing:border-box}
</style><input id=t autocomplete=off><script>
let clicks=0;function update(){document.title='native|'+JSON.stringify({value:t.value,clicks})}
t.addEventListener('input',update);t.addEventListener('pointerdown',()=>{clicks++;update()});update();
</script>"""


def scenario(lib):
    key, _ = prepare_browser_project(lib, HTML)
    session = lib.rpc(key, "acquire", project="web", request_id="native",
                      conversation="native-chat", ttl_seconds=300, profile="offline")
    scope = {k: session[k] for k in ("session", "run")}

    def state():
        return lib.rpc(key, "reconnect", **scope)["workspace"]

    def ui(action="inspect", **fields):
        result = lib.cli("workspace-ui", json.dumps(dict(action=action, **fields)))
        reply = json.loads(result.stdout)
        assert reply["ok"], reply
        return reply["result"]

    def press(action):
        reveal(ui, action, session["session"])
        version = state()["version"]
        available = until(ui, lambda view: any(b["session"] == session["session"] and
                          b["action"] == action and b["enabled"] and b["version"] == version
                          for b in view["actions"]))
        button = next(b for b in available["actions"] if b["session"] == session["session"] and b["action"] == action)
        ui("press", tag=button["tag"])

    def answer(button, text=None):
        view = until(ui, lambda v: v["modal"] is not None and button in v["modal"]["buttons"])
        ui("answer", window=view["modal"]["window"], button=button, text=text)

    def view():
        items = ui()["browsers"]
        return next((b for b in items if b["session"] == session["session"]), {})

    def page(human=True):
        current = state()
        args = {"session": session["session"]} if human else scope
        result = lib.rpc(None if human else key, "window_observe", **args,
                         version=current["version"], image=False)
        title = result.get("title", "")
        return json.JSONDecoder().raw_decode(title[7:])[0] if title.startswith("native|") else {}

    def input(kind, **fields):
        return ui("input", session=session["session"], event=dict(kind=kind, **fields))

    def keypress(code=4, flags=0, **fields):
        for down in (True, False):
            input("key", code=code, down=down, flags=flags, **fields)

    def text(value, human=True):
        return until(lambda: page(human), lambda p: p.get("value") == value)

    until(state, lambda s: s["phase"] == "ready")
    ask = lib.rpc(key, "ask", **scope, version=1, operation="choose", question="Type a capital and choose the layout")
    assert lib.cli("open-workspace", ask["activity_url"]).stdout == "ok\n"
    press("take")
    until(state, lambda s: s["owner"] == "human")
    press("browser")
    native = until(view, lambda v: v.get("human") and v.get("sequence") is not None and "native|" in v["title"])
    input("click", x=native["width"]/2, y=native["height"]/2)
    until(page, lambda p: p.get("clicks") == 1)
    keypress()
    text("h")
    shift = (1 << 17) | 0x02
    input("modifiers", flags=shift)
    keypress(flags=shift)
    text("hH")
    input("modifiers", flags=0)
    keypress()
    text("hHh")
    right = (1 << 17) | 0x04
    input("modifiers", flags=right)
    keypress(flags=right)
    text("hHhH")
    # Simulate a missed flagsChanged release. The next ordinary key carries the true state.
    keypress()
    text("hHhHh")
    command = (1 << 20) | 0x08
    shortcut = input("shortcut", code=0, flags=command)
    if not shortcut["accepted"]:
        assert shortcut["key_window"] is False, shortcut
        # A locked Mac supplies no key window. Exercise the same native key handler,
        # and preserve the guard on actual menu-equivalent dispatch.
        keypress(code=0, flags=command)
        print("Verified locked-window shortcut rejection. Command translation exercised through keyDown.", flush=True)
    input("modifiers", flags=0)
    keypress()
    text("h")
    input("modifiers", flags=shift)
    input("blur")
    keypress()
    text("hh")
    input("modifiers", flags=shift)
    input("close")
    until(view, lambda v: v.get("visible") is False)
    press("browser")
    until(view, lambda v: v.get("visible") and v.get("human"))
    keypress()
    text("hhh")
    old_timestamp = view()["enabled_at"]
    if lib.args.native_png:
        lib.cli("snap").check_returncode()
        shutil.copyfile(lib.root / f".snap-workspace-{session['session']}.png", lib.args.native_png)
    press("return")
    answer("Send", "Use the native choice")
    current = until(state, lambda s: s["owner"] == "agent")
    assert lib.rpc(key, "reconnect", **scope)["events"][-1]["data"]["note"] == "Use the native choice"
    assert text("hhh", human=False)["clicks"] == 1
    keypress()
    time.sleep(.3)
    assert page(False)["value"] == "hhh"
    ask = lib.rpc(key, "ask", **scope, version=current["version"], operation="second", question="Try once more")
    press("take")
    current = until(state, lambda s: s["owner"] == "human")
    until(view, lambda v: v.get("human") and v.get("version") == current["version"])
    keypress(timestamp=old_timestamp)
    time.sleep(.3)
    assert page()["value"] == "hhh"
    keypress()
    text("hhhh")
    input("modifiers", flags=shift)
    failed_reset = ui("check_reset", session=session["session"])
    assert view()["input_paused"]
    keypress()
    time.sleep(.3)
    assert page()["value"] == "hhhh"
    input("close")
    press("browser")
    until(view, lambda v: v.get("visible") and v.get("human"))
    assert view()["input_paused"]
    press("return")
    answer("Send", "Continue")
    current = until(state, lambda s: s["owner"] == "agent")
    text("hhhh", human=False)
    lib.rpc(key, "ask", **scope, version=current["version"], operation="after-reset", question="Continue after recovery")
    press("take")
    current = until(state, lambda s: s["owner"] == "human")
    until(view, lambda v: v.get("human") and v.get("version") == current["version"] and not v["input_paused"])
    input("modifiers", flags=shift)
    ui("reset_reply", session=session["session"], **failed_reset)
    keypress(flags=shift)
    text("hhhhH")
    input("modifiers", flags=0)
    input("close")
    press("end")
    answer("End run")
    until(state, lambda s: s["phase"] == "ended")
    until(ui, lambda v: all(b["session"] != session["session"] for b in v["browsers"]))
    time.sleep(.5)
    assert all(b["session"] != session["session"] for b in ui()["browsers"])
    print("PASS: native Activity Take, Open Firefox, Return with a note and End controls", flush=True)
    print("PASS: native mouse, both Shift keys, Command-A, missed modifier release, focus release and stale-event rejection across handoff", flush=True)
    print("PASS: failed reset survives close/reopen, new ownership recovers, stale reset preserves current modifiers and ended viewers retire", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "template", "desktop-template", "browser-pack"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--native-png", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-native-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            scenario(lib)
        finally:
            lib.stop()
            lib.log.close()
