"""Pair and revoke a harness through native Activity, then use its real Debian tools."""
from workspace_ui_navigation import reveal
import argparse
import asyncio
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

from mcp import StdioServerParameters
from test_retained_mcp import connect, lease, scope

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


def check(lib):
    repo = lib.root / "source"
    repo.mkdir()
    nested = repo / "web"
    nested.mkdir()
    (nested / "page.txt").write_text("committed")
    (repo / "sibling.txt").write_text("also included")
    (repo / "index.html").write_text("<!doctype html><title>Native pairing</title><h1>Native pairing</h1>")
    (repo / "link").symlink_to("/etc/passwd")
    (repo / ".gitignore").write_text("ignored.txt\n")
    def git(*args):
        subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True)
    git("init", "-q")
    git("add", ".")
    git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "Fixture")
    (nested / "page.txt").write_text("edited01")
    (repo / "ignored.txt").write_text("private ignored")
    (repo / "untracked.txt").write_text("private untracked")

    def ui(action="inspect", *, denied=False, **fields):
        result = lib.cli("workspace-ui", json.dumps(dict(action=action, **fields)))
        reply = json.loads(result.stdout)
        assert reply["ok"] != denied, reply
        return reply if denied else reply["result"]

    def press(action, client=""):
        reveal(ui, action, client)
        view = until(ui, lambda v: any(b["session"] == client and b["action"] == action and b["enabled"] for b in v["actions"]))
        button = next(b for b in view["actions"] if b["session"] == client and b["action"] == action and b["enabled"])
        ui("press", tag=button["tag"])

    def modal(button):
        return until(ui, lambda v: v["modal"] and button in v["modal"]["buttons"])["modal"]

    def answer(button):
        view = modal(button)
        ui("answer", window=view["window"], button=button)

    def fill(source=0, browser=False, short=0, light=False):
        press("connect")
        form = modal("Review files")
        assert "Advanced…" in form["buttons"]
        assert not any(f["tag"] in range(2007,2011) for f in form["fields"])
        answer("Advanced…")
        view = modal("Hide advanced")
        for tag, value in ((2001, "Identical harness"), (2002, "native-project"), (2003, str(nested))):
            ui("field", window=view["window"], tag=tag, value=value)
        # Firefox is not offered until the pinned runtime is installed.
        if not browser:
            ui("field", window=view["window"], tag=2006, choice=2, denied=True)
        if browser or light:
            ui("field", window=view["window"], tag=2006, choice=3 if browser and light else 1)
        for tag, choice in ((2004, source), (2005, 1), (2007, 0), (2009, short), (2010, short)):
            ui("field", window=view["window"], tag=tag, choice=choice)
        answer("Review files")
        review = modal("Grant access")
        text = "\n".join(review["text"])
        assert f"Repository: {repo.resolve()}\n" in text and "sibling.txt" in text and "web/page.txt" in text, text
        assert "private ignored" not in text and "untracked.txt" not in text and "ignored.txt  (" not in text
        assert f"Read-only files; 1 CPUs; {1 if light else 2} GiB RAM" in text
        if light:
            assert "Light · commands and files" in text
            assert ("Firefox on first view" if browser else "no browser") in text
        assert f"Command limit: {[10,30][short]} seconds. VM lifetime ceiling: {[300,900][short]} seconds." in text
        assert "Skipped paths:\nlink" in text
        assert ("saved tracked files" if source == 0 else "latest commit (HEAD)") in text
        return review

    guidance = dict(purpose="Review local checkout changes",
                    use_when="All tests use fixtures", stop_when="A test needs an account")

    def set_guidance(notes, button="Add guidance…"):
        answer(button)
        form = modal("Review changes")
        for tag, name in enumerate(("purpose", "use_when", "stop_when"), 2012):
            ui("field", window=form["window"], tag=tag, value=notes.get(name, ""))
        answer("Review changes")
        return modal("Grant access")

    def no_grant():
        assert not list((lib.root / ".workspaces/clients").glob("*.key"))
        assert not any(b["action"] == "connection" for b in ui()["actions"])

    def connection_settings():
        intro = modal("Connection settings…")
        assert "paired MCP" in "\n".join(intro["text"]) and not any(t.startswith("{\n") for t in intro["text"])
        answer("Connection settings…")
        dialog = modal("Done")
        config = next(json.loads(t) for t in dialog["text"] if t.startswith("{\n"))
        assert "YOUR_CHAT_ID" in config["mcp_args"]
        script = Path(config["mcp_script"])
        assert script.is_absolute() and script.is_file()
        if lib.binary.parent.name == "MacOS":
            assert script.is_relative_to(lib.binary.parents[1] / "Resources")
        assert "io.deskvm/conversation" in "\n".join(dialog["text"])
        answer("Done")
        return config

    def displayed_mcp(config):
        arguments = ["alpha" if value == "YOUR_CHAT_ID" else value for value in config["mcp_args"]]
        return StdioServerParameters(command=sys.executable,
            args=["-B", config["mcp_script"], *arguments], env=dict(os.environ, DESKVM_ROOT=config["DESKVM_ROOT"]))

    lib.cli("activity").check_returncode()
    press("starter_prompts")
    prompts = "\n".join(modal("Done")["text"])
    assert all(expected in prompts for expected in (
        "DeskVM handoff demo", "wait until I return control",
        "reusable DeskVM workspace", "choose the Git folders",
    )), prompts
    answer("Done")
    no_grant()
    press("connect")
    simple=modal("Review files")
    ui("field", window=simple["window"], tag=2003, value=str(nested))
    answer("Advanced…")
    advanced=modal("Hide advanced")
    ui("field", window=advanced["window"], tag=2010, choice=1)
    answer("Hide advanced")
    assert {f["tag"]:f.get("value") for f in modal("Review files")["fields"]}[2003]==str(nested)
    answer("Review files")
    summary=modal("Grant access")
    assert "VM lifetime ceiling: 900 seconds" in "\n".join(summary["text"])
    assert summary["review_page"]=="review-0" and "15 minutes per run" in "\n".join(summary["text"])
    assert 'deskvm/v1' in '\n'.join(summary['text'])
    for choice in (1,2,3,0):
        ui("field",window=summary["window"],tag=2060,choice=choice)
        assert modal("Grant access")["review_page"]==f"review-{choice}"
    no_grant()
    answer("Cancel")
    print("PASS chat prompts, simple project form, advanced limit survives collapse and cancel")
    no_grant()
    press("connect")
    setup = modal("Review files")
    ui("field", window=setup["window"], tag=2003, value=str(nested))
    answer("Set up secrets and network")
    answer("Review files")
    access = modal("Review resources")
    assert {"Add Direct…", "Add Brokered…"}.issubset(access["buttons"])
    answer("Cancel")
    assert {f["tag"]: f.get("value") for f in modal("Review files")["fields"]}[2003] == str(nested)
    answer("Cancel")
    no_grant()
    print("PASS optional access setup, cancel without a grant and preserve selected files")
    assert "Tool access…" not in fill(light=True)["buttons"]
    answer("Cancel")
    no_grant()
    bare = fill(source=1)
    assert "Tool access…" in bare["buttons"]
    answer("Tool access…")
    modal("Review resources")
    answer("Cancel")
    assert "Offline" in "\n".join(modal("Grant access")["text"])
    tools = json.dumps([dict(argv=["yarn","install"], endpoints={"REGISTRY":"/"}, routes={"/file":"deps"}, approval="automatic")])
    for names, expected in [(("gw.example.org", "deps=package,repo", "8642", tools), True),
                            (("", "", "", ""), False)]:
        answer("Tool access…")
        entry = modal("Review resources")
        ui("field", window=entry["window"], tag=2040, choice=0)
        answer("Advanced…")
        entry = modal("Import executable…")
        for tag, val in enumerate(names, 2015):
            ui("field", window=entry["window"], tag=tag, value=val)
        answer("Review resources")
        text = "\n".join(modal("Grant access")["text"])
        for term in ("Resource deps", "Resource repo", "https://gw.example.org/deskvm/v1/package", "https://gw.example.org/deskvm/v1/repo",
                     "127.0.0.1:8642", "Automatic reads · no prompt", "yarn install", "GET /file → deps"):
            assert (term in text) == expected, text
    answer("Tool access…")
    entry = modal("Add Direct…")
    ui("field", window=entry["window"], tag=2040, choice=1)
    ui("field", window=entry["window"], tag=2016, value="local,private")
    answer("Add Direct…")
    entry = modal("Add rule")
    for tag, val in ((2021,"python3 tool.py"),(2023,"LOCAL_INPUT")):
        ui("field", window=entry["window"], tag=tag, value=val)
    answer("Add rule")
    answer("Add Brokered…")
    entry=modal("Add rule")
    ui("field",window=entry["window"],tag=2020,choice=1)
    ui("field",window=entry["window"],tag=2040,choice=1)
    for tag,val in ((2021,"python3 read.py"),(2023,"APP_KEY"),(2025,"example.org"),(2042,"SERVICE_URL")):
        ui("field",window=entry["window"],tag=tag,value=val)
    answer("Add rule")
    answer("Review resources")
    local_text = "\n".join(modal("Grant access")["text"])
    assert "Local vault" in local_text and "Built-in transport" in local_text and "LOCAL_INPUT" in local_text, local_text
    assert "https://vault.deskvm" not in local_text
    assert all(term in local_text for term in ("BROKERED","GET https://example.org","api_key","SERVICE_URL","APP_KEY","Confirm each GET")),local_text
    print("PASS native Direct and Brokered rules, exact service, approval and review")
    answer("Tool access…")
    entry = modal("Add Direct…")
    ui("field", window=entry["window"], tag=2040, choice=0)
    answer("Advanced…")
    entry = modal("Review resources")
    ui("field", window=entry["window"], tag=2018, value="")
    answer("Basic")
    entry = modal("Add Direct…")
    for tag, val in enumerate(("gw.example.org", "private", "8642"), 2015):
        ui("field", window=entry["window"], tag=tag, value=val)
    answer("Add Direct…")
    entry = modal("Add rule")
    # Hidden file options must never be applied to a variable delivery.
    ui("field", window=entry["window"], tag=2022, choice=1)
    ui("field", window=entry["window"], tag=2024, value="ignored={{secret}}")
    ui("field", window=entry["window"], tag=2027, value="HIDDEN_PATH")
    ui("field", window=entry["window"], tag=2022, choice=0)
    for tag, val in ((2021,"python3 test.py"),(2023,"TEST_TOKEN")):
        ui("field", window=entry["window"], tag=tag, value=val)
    answer("Add rule")
    modal("Review resources")
    answer("Review resources")
    text = "\n".join(modal("Grant access")["text"])
    assert "HIDDEN_PATH" not in text and "ignored=" not in text, text
    assert "DIRECT · python3 test.py" in text and "environment TEST_TOKEN" in text and "Confirm each credential" in text, text
    answer("Tool access…")
    answer("Add Direct…")
    entry = modal("Add rule")
    ui("field", window=entry["window"], tag=2022, choice=1)
    for tag, val in ((2021, "build install"), (2023, ".configrc"),
                     (2024, r"access={{secret}}\n"), (2027, "HOME"), (2025, "example.org")):
        ui("field", window=entry["window"], tag=tag, value=val)
    answer("Guest tools…")
    modal("Add tool")
    answer("Cancel")
    assert "Guest tools…" in modal("Add rule")["buttons"]
    answer("Guest tools…")
    pin = modal("Add tool")
    ui("field", window=pin["window"], tag=2040, value="build")
    ui("field", window=pin["window"], tag=2041, value="bad-pin")
    answer("Add tool")
    assert "SHA-256" in "\n".join(modal("OK")["text"])
    answer("OK")
    pin = modal("Add tool")
    digest = "b" * 64
    ui("field", window=pin["window"], tag=2041, value=digest)
    answer("Add tool")
    assert "Guest tools (1)…" in modal("Add rule")["buttons"]
    answer("Add rule")
    assert "safe credential" in "\n".join(modal("OK")["text"])
    answer("OK")
    entry = modal("Add rule")
    ui("field", window=entry["window"], tag=2027, value="TOOL_CONFIG")
    answer("Add rule")
    basic = modal("Review resources")
    assert "Import executable…" in basic["buttons"] and "Advanced…" in basic["buttons"]
    answer("Review resources")
    text = "\n".join(modal("Grant access")["text"])
    for term in ("DIRECT · python3 test.py", "environment TEST_TOKEN", "DIRECT · build install",
                 "temporary ~/.configrc · path in TOOL_CONFIG", "CONNECT example.org:443",
                 "Guest tool build · SHA-256 " + digest, "workspace-wide", "access={{secret}}"):
        assert term in text, text
    answer("Cancel")
    no_grant()
    print("PASS native Direct env and file, path variable and guest tool pin, invalid choices, owner review and cancellation", flush=True)
    fill()
    (nested / "page.txt").write_text("edited02")  # Same size, different reviewed bytes.
    answer("Grant access")
    rejected = modal("OK")
    assert "selected files changed" in "\n".join(rejected["text"])
    answer("OK")
    no_grant()

    # Save by itself must never issue credentials. The client and the reviewed
    # working tree can change before a new template-backed connection is made.
    (repo / "Cargo.lock").write_text("version = 4\n")
    git("add", "Cargo.lock")
    view = fill()
    initial = "\n".join(view["text"])
    answer("Add guidance…")
    modal("Review changes")
    answer("Cancel")
    assert "Add guidance…" in modal("Grant access")["buttons"]
    view = set_guidance(guidance)
    with_notes = "\n".join(view["text"])
    assert all(term in with_notes for term in guidance.values())
    assert initial.split("Version: ")[-1][:64] != with_notes.split("Version: ")[-1][:64]
    cleared = set_guidance({}, "Edit guidance…")
    assert "\n".join(cleared["text"]) == initial
    view = set_guidance(guidance)
    assert "\n".join(view["text"]) == with_notes
    no_grant()
    assert "Save template" in view["buttons"] and "Cargo.lock · sha256:" in "\n".join(view["text"])
    answer("Save template")
    assert "Template saved" in "\n".join(modal("OK")["text"])
    answer("OK")
    no_grant()
    rows = json.loads(lib.cli("workspace", "template", "list").stdout)
    assert len(rows) == 1 and rows[0]["profile"] == "inspect"
    template_id = rows[0]["version"]
    (nested / "page.txt").write_text("new source")

    def use_template(version=template_id, seconds=10):
        press("connect")
        answer("Advanced…")
        form = modal("Hide advanced")
        for tag, value in ((2001, "Template harness"), (2002, "native-project")):
            ui("field", window=form["window"], tag=tag, value=value)
        answer("Use template…")
        picker = modal("Review template")
        assert {"Export setup…","Compare…"}<=set(picker["buttons"])
        if not getattr(use_template,"checked",False):
            answer("Export setup…")
            preview=modal("Choose file…")
            assert "stop_when" in str(preview["text"])
            answer("Cancel")
            picker=modal("Review template")
            use_template.checked=True
        choices = json.loads(lib.cli("workspace", "template", "list").stdout)
        selected = next(i for i, row in enumerate(choices) if row["version"] == version)
        ui("field", window=picker["window"], tag=2011, choice=selected)
        answer("Review template")
        view = modal("Grant access")
        assert "Save template" not in view["buttons"]
        text = "\n".join(view["text"])
        assert version in text and "inspect" in text and "Cargo.lock" in text
        assert "Offline;" in text and "Read-only files" in text and f"{seconds} seconds" in text
        return text

    assert guidance["stop_when"] in use_template()
    assert not {"Edit guidance…", "Add guidance…"} & set(modal("Grant access")["buttons"])
    answer("Cancel")
    no_grant()
    use_template()
    answer("Grant access")
    saved = connection_settings()
    assert saved["policy"]["guidance"] == guidance
    assert saved["policy"]["template"]["version"] == template_id
    assert saved["policy"]["template"]["profile"] == "inspect"
    assert saved["policy"]["template"]["baseline"] == saved["baseline"]

    press("copies", saved["client"])
    preview = "\n".join(modal("Create copies")["text"])
    assert all(value in preview for value in guidance.values())
    assert template_id in preview and "inspect" in preview and "Dependency: Cargo.lock" in preview
    assert "read-only project" in preview and "Network: Offline" in preview
    answer("Cancel")
    assert not lib.rpc(None, "activity")

    async def reopen():
        async with connect(displayed_mcp(saved)) as h:
            tools = (await h.client.list_tools()).tools
            profile = next(t for t in tools if t.name == "workspace_profile")
            assert not profile.inputSchema.get("properties")
            before = await h.call("workspace_profile")
            assert before["policy"]["guidance"] == guidance and before["project"] == "native-project"
            assert set(before["policy"]["template"]) == {"name", "profile", "version"}
            assert not lib.rpc(None, "activity")
            print("PASS: native profile edit, cancel, clear, pinned reuse, scoped MCP discovery with zero VMs", flush=True)
            state = await h.ready(await h.call("acquire_workspace", request_id="reuse"))
        async with connect(displayed_mcp(saved)) as h:
            current = (await h.call("workspace_status", workspace=scope(state)))["workspace"]
            assert current["policy"]["template"] == saved["policy"]["template"]
            assert current["policy"]["guidance"] == guidance
            assert await h.call("workspace_profile") == before
            lib.cli("activity").check_returncode()
            until(ui, lambda v: any(item["id"] == f"{state['session']}/{state['run']}" for item in v["workspace_shortcuts"]))
            ui("switch_shortcut", **scope(state))
            detail = until(ui, lambda v: v["selected_workspace"] == state["session"])
            assert all(value in "\n".join(detail["activity_text"]) for value in guidance.values())
            press("back_live")
            print("PASS: native run detail shows the paired job, use condition and stop condition", flush=True)
            assert current["network"] is None and current["policy"]["read_only"]
            assert (await h.command(current, "pinned", ["cat", "web/page.txt"]))["stdout"] == "edited02"
            assert (await h.command(current, "locked", ["touch", "new"]))["exit_code"] != 0
            await h.call("release_workspace", lease=lease(current))
    asyncio.run(reopen())
    assert (nested / "page.txt").read_text() == "new source"
    print("PASS: save without granting, cancel reuse, grant the pinned version, MCP reconnect and read-only guest", flush=True)
    (nested / "page.txt").write_text("edited02")
    fill()
    answer("Grant access")
    config = connection_settings()
    assert config["client"] != saved["client"] and config["client_key"] != saved["client_key"]
    assert "template" not in config["policy"]
    key = Path(config["client_key"])
    assert key.stat().st_mode & 0o777 == 0o600
    assert key.parent.stat().st_mode & 0o777 == 0o700
    assert key.name == config["client"] + ".key"
    assert config["project"] == "native-project" and config["DESKVM_ROOT"] == str(lib.root)
    assert config["policy"]["max_command_seconds"] == 10
    assert config["policy"]["max_ttl_seconds"] == 300
    assert config["policy"]["read_only"] and config["policy"]["outbound"] is None
    baseline = config["baseline"]
    (nested / "page.txt").write_text("later source change")
    lib.stop()
    lib.start()
    lib.cli("activity").check_returncode()
    press("connection", config["client"])
    reopened = connection_settings()
    assert reopened == config
    print("PASS: native cancel, HEAD and worktree root disclosure, same-size stale preview rejection, private key, policy, chat setup and restart discovery", flush=True)

    async def first_calls():
        async with connect(displayed_mcp(config)) as harness:
            state = await harness.ready(await harness.call("acquire_workspace", request_id="native-default"))
            assert 0 < state["expires"] - time.time() <= 300
            assert state["baseline"] == baseline and state["policy"]["cpus"] == 1
            output = await harness.command(state, "read", ["sh", "-c", "cat web/page.txt; test ! -e untracked.txt; test ! -e ignored.txt; test ! -e .git; test ! -e link"])
            assert output["stdout"] == "edited02" and output["exit_code"] == 0
            denied = await harness.command(state, "write", ["sh", "-c", "echo changed > web/page.txt"])
            assert denied["exit_code"] != 0
            await harness.command(state, "over-limit", ["true"], timeout=11, denied=True)
            await harness.call("acquire_workspace", request_id="over-ttl", ttl_seconds=301, denied=True)
            await harness.call("acquire_workspace", request_id="network", profile="approved_https", denied=True)
            result = await harness.call("run_in_vm", argv=["uname", "-s"])
            assert result["stdout"].strip() == "Linux" and result["exit_code"] == 0, result
            explicit = await harness.call("run_in_vm", argv=["true"], timeout=11)
            assert explicit["outcome"] == "runtime_error" and "grant" in explicit["error"], explicit
            expired = await harness.call("run_in_vm", argv=["sleep", "30"])
            assert expired["outcome"] == "runtime_error" and "deadline" in expired["error"], expired
            await harness.call("release_workspace", lease=lease(state))
    asyncio.run(first_calls())
    if lib.args.deepagents_python:
        program = """
import json,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client
from deskvm_tool import make_run_in_vm
binary,key=map(Path,sys.argv[2:4])
client=Client(binary,key,'native-project','deepagents-chat')
backend=client.acquire('native-default')
assert backend.execute('cat web/page.txt').output == 'edited02'
fork=backend.fork_baseline('deepagents-fork','native-default-fork')
assert fork.execute('cat web/page.txt').output == 'edited02'
assert fork.status()['workspace']['policy']['max_ttl_seconds'] == 300
client.call('release',**fork._scope,version=fork._version)
client.call('release',**backend._scope,version=backend._version)
tool=make_run_in_vm(binary,client_key=key,conversation='deepagents-chat')
result=tool.invoke(dict(type='tool_call',name='run_in_vm',id='default-short',args=dict(argv=['uname','-s'])))
assert result.artifact['stdout'].strip() == 'Linux', result
print('PASS: Deep Agents acquisition and fork plus LangChain disposable defaults respect the native short limits',flush=True)
"""
        langchain = Path(config["mcp_script"]).parents[1] / "langchain"
        subprocess.run([lib.args.deepagents_python, "-B", "-c", program,
            str(langchain), str(lib.binary), str(key)], env=lib.env, check=True)
    print("PASS: native short policy accepts default MCP calls, rejects explicit excess, preserves the captured baseline and enforces read-only/offline", flush=True)

    if lib.args.browser_pack:
        subprocess.run(["cp", "-c", lib.args.desktop_template,
            lib.root / ".cache/deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
        lib.cli("workspace", "install-browser-runtime", lib.args.browser_pack).check_returncode()
        before = set(key.parent.glob("*.key"))
        fill(browser=True, light=True)
        answer("Cancel")
        assert set(key.parent.glob("*.key")) == before
        fill(browser=True, short=1)
        installed = lib.root / ".cache/deskvm-workspace-browser-v1.tar"
        parked = lib.root / "parked-runtime.tar"
        installed.rename(parked)
        answer("Grant access")
        unavailable = modal("OK")
        assert "Firefox runtime is unavailable" in "\n".join(unavailable["text"])
        answer("OK")
        assert set(key.parent.glob("*.key")) == before
        parked.rename(installed)
        fill(browser=True, short=1)
        answer("Save template")
        assert "Template saved" in "\n".join(modal("OK")["text"])
        answer("OK")
        rows = json.loads(lib.cli("workspace", "template", "list").stdout)
        browser_id, = [row["version"] for row in rows if row["version"] != template_id]
        assert "Managed Firefox" in use_template(browser_id, 30)
        installed.rename(parked)
        answer("Grant access")
        assert "Firefox runtime is unavailable" in "\n".join(modal("OK")["text"])
        answer("OK")
        assert set(key.parent.glob("*.key")) == before
        parked.rename(installed)
        assert "Managed Firefox" in use_template(browser_id, 30)
        answer("Grant access")
        browser_config = connection_settings()
        assert browser_config["policy"]["browser"] and browser_config["policy"]["max_ttl_seconds"] == 900
        assert browser_config["policy"]["template"]["version"] == browser_id
        assert browser_config["policy"]["template"]["browser_sha256"]
        async def browser_first_call(browser_config):
            async with connect(displayed_mcp(browser_config)) as harness:
                profile = await harness.call("workspace_profile")
                assert profile["policy"].get("guidance") == browser_config["policy"].get("guidance")
                state = await harness.ready(await harness.call("acquire_workspace", request_id="browser-default"))
                assert 0 < state["expires"] - time.time() <= 900
                assert state["policy"].get("template") == browser_config["policy"].get("template")
                if browser_config["policy"].get("lightweight"):
                    assert profile["policy"]["guidance"] == state["policy"]["guidance"] == guidance
                    assert state["policy"]["lightweight"] and state["policy"]["memory_gib"] == 1
                    cold = await harness.command(state, "cold", ["test", "!", "-e", "/run/deskvm-browser-ready"])
                    assert cold["exit_code"] == 0, cold
                observed = await harness.client.call_tool("observe_workspace_window", dict(lease=lease(state)))
                assert not observed.isError and any(c.type == "image" for c in observed.content), observed
                assert (await harness.call("run_in_vm", argv=["uname", "-s"]))["stdout"].strip() == "Linux"
                await harness.call("release_workspace", lease=lease(state))
        asyncio.run(browser_first_call(browser_config))
        print("PASS: native saved Firefox version, missing pack at grant, pinned runtime and image through MCP", flush=True)
        fill(browser=True, short=1)
        answer("Grant access")
        direct = connection_settings()
        assert "template" not in direct["policy"] and direct["policy"]["browser"]
        assert direct["policy"]["max_ttl_seconds"] == 900
        asyncio.run(browser_first_call(direct))
        print("PASS: missing Firefox runtime prevents a new grant; installed runtime supports the native 900/30-second profile through displayed MCP settings", flush=True)

        fill(browser=True, light=True, short=1)
        set_guidance(guidance)
        answer("Grant access")
        light = connection_settings()
        assert light["policy"]["lightweight"] and light["policy"]["memory_gib"] == 1
        asyncio.run(browser_first_call(light))
        print("PASS: native 1 GiB Light pairing, MCP command before first Firefox view, then guest pixels", flush=True)

    # Same-name connections stay distinct, and revocation targets only one grant.
    other_key, other_id = lib.pair("Identical harness")
    press("connection", other_id)
    answer("Connection settings…")
    legacy = modal("Done")
    assert "configured outside Agent connections" in "\n".join(legacy["text"])
    answer("Done")
    first = lib.rpc(key, "acquire", request_id="revoke", project="native-project", conversation="alpha", profile="offline")
    other = lib.rpc(other_key, "acquire", request_id="sibling", project="project-a", conversation="beta", profile="offline")
    for credential, state in ((key, first), (other_key, other)):
        until(lambda: lib.rpc(credential, "reconnect", **scope(state))["workspace"], lambda s: s["phase"] == "ready")
    press("disconnect", config["client"])
    answer("Revoke access")
    until(lambda: lib.rpc(None, "activity"), lambda all: any(s["session"] == first["session"] and s["phase"] == "ended" for s in all))
    lib.rpc(key, "reconnect", **scope(first), denied=True)
    lib.rpc(key, "workspace_profile", project="native-project", denied=True)
    assert lib.rpc(saved["client_key"], "workspace_profile", project="native-project")["policy"]["guidance"] == guidance
    assert not (lib.root / ".workspaces" / first["session"]).exists()
    intact = lib.rpc(other_key, "exec", **scope(other), version=1, operation="still-mine", argv=["printf", "independent"], timeout=10)
    assert intact["stdout"] == "independent"
    lib.rpc(other_key, "release", **scope(other), version=1)
    assert (nested / "page.txt").read_text() == "later source change"
    print("PASS: native revocation ends only the selected same-name connection; sibling work and source files survive", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "template"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--deepagents-python", type=Path)
    parser.add_argument("--desktop-template", type=Path)
    parser.add_argument("--browser-pack", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-native-pair-") as directory:
        lib = Library(args, Path(directory))
        completed = False
        try:
            lib.start()
            check(lib)
            completed = True
        finally:
            try:
                lib.stop()
            except Exception:
                if lib.process and lib.process.poll() is None:
                    lib.process.kill()
                    lib.process.wait(timeout=10)
                if completed:
                    raise
            lib.log.close()
