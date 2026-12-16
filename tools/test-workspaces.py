"""Exercise the host broker, native Activity and an actual Debian VM on an Apple silicon Mac."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def until(read, predicate, seconds=45):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = read()
        if predicate(value):
            return value
        time.sleep(.08)
    if isinstance(value, dict) and "png" in value:
        value = {**value, "png": f"<{len(value['png'])} base64 characters>"}
    raise AssertionError(f"Timed out waiting for state. Last value: {value!r}")


class Library:
    def __init__(self, args, root):
        self.args = args
        self.root = root
        self.binary = args.binary.resolve(strict=True)
        self.env = dict(os.environ, DESKVM_ROOT=str(root), DESKVM_UI_TEST="1")
        self.process = None
        self.log = (root / "library.log").open("w")
        cache = root / ".cache"
        cache.mkdir()
        subprocess.run(["cp", "-c", args.template, cache / "deskvm-debian13-base-arm64.qcow2"], check=True)

    def cli(self, *args, data=None):
        return subprocess.run(
            [self.binary, *args], env=self.env, text=True, capture_output=True,
            input=json.dumps(data) if data is not None else None, timeout=125,
        )

    def rpc(self, key_file, action, *, denied=False, **fields):
        command = ("owner",) if key_file is None else ("call", key_file)
        response = self.cli("workspace", *command, data=dict(action=action, **fields))
        envelope = json.loads(response.stdout)
        if denied:
            assert response.returncode and envelope["ok"] is False, envelope
            return envelope["error"]
        assert response.returncode == 0 and envelope["ok"] is True, envelope
        return envelope["result"]

    def pair(self, name):
        path = self.root / f"{name}.key"
        response = self.cli("workspace", "pair", name, "project-a", path)
        response.check_returncode()
        assert path.stat().st_mode & 0o777 == 0o600
        return path, json.loads(response.stdout)["client"]

    def start(self):
        self.process = subprocess.Popen([self.binary, "gui"], env=self.env, stdout=self.log, stderr=self.log)
        def listening():
            assert self.process.poll() is None, "test library exited"
            return self.cli("workspace", "owner", data={"action":"activity"}).returncode == 0
        until(listening, bool, seconds=15)

    def stop(self, *, crash=False):
        if self.process is None or self.process.poll() is not None:
            return
        if crash:
            self.process.kill()
        else:
            self.cli("quit").check_returncode()
        self.process.wait(timeout=15)

    def snapshot(self):
        assert self.cli("activity").stdout.strip() == "ok"
        self.cli("snap").check_returncode()
        screenshot = self.root / ".snap-activity.png"
        assert screenshot.read_bytes().startswith(b"\x89PNG")
        if self.args.activity_png:
            shutil.copyfile(screenshot, self.args.activity_png)


def scenario(lib):
    rpc = lib.rpc
    key, client_id = lib.pair("LangChain")
    other, _ = lib.pair("Another")
    request = dict(request_id="create-a",conversation="chat-a",project="project-a",profile="offline",ttl_seconds=180)
    assert "grant" in rpc(key, "acquire", denied=True, **dict(request, project="unauthorized"))
    with ThreadPoolExecutor(max_workers=2) as pool:
        first, duplicate = pool.map(lambda _: rpc(key, "acquire", **request), range(2))
    scope = {k:first[k] for k in ("session","run")}
    target = {"session":first["session"]}
    assert all(duplicate[k] == v for k,v in scope.items())
    assert "different" in rpc(key,"acquire",denied=True,**dict(request,ttl_seconds=181))
    assert "Unknown workspace" in rpc(other,"reconnect",denied=True,**scope)

    def state():
        return rpc(key,"reconnect",**scope)["workspace"]

    def ready(ids):
        result = until(lambda:rpc(key,"reconnect",**ids)["workspace"], lambda s:s["phase"] not in ("queued", "preparing"))
        assert result["phase"] == "ready",result

    def agent(op, argv, version=1, **kwargs):
        return rpc(key,"exec",**scope,version=version,operation=op,argv=argv,timeout=35,**kwargs)

    def human(action, version, **kwargs):
        return rpc(None,action,**target,version=version,**kwargs)

    ready(scope)
    argv = ["sh","-c","echo x >> count; cat /proc/sys/kernel/random/boot_id"]
    boot = agent("write-once",argv)
    assert boot["exit_code"] == 0 and boot == agent("write-once",argv)
    assert "different" in agent("write-once",["false"],denied=True)
    assert agent("read",["sh","-c","cat count /proc/sys/kernel/random/boot_id"])["stdout"] == "x\n"+boot["stdout"]

    second = rpc(key,"acquire",**dict(request,request_id="create-b",conversation="chat-b"))
    other_scope = {k:second[k] for k in ("session","run")}
    ready(other_scope)
    assert "Unknown workspace" in rpc(key,"reconnect",denied=True,session=first["session"],run=second["run"])
    help_request = rpc(key,"ask",**scope,version=1,operation="layout",question="Which layout should I use?")
    assert "Control" in agent("late",["true"],denied=True)
    lib.snapshot()
    control = human("take",help_request["version"])
    chosen = human("exec",control["version"],operation="choose",argv=["sh","-c","echo compact > layout; printf private-text"],timeout=10)
    assert chosen["stdout"] == "private-text"
    assert "private-text" not in json.dumps(rpc(key,"reconnect",**scope))
    control = human("return",control["version"],note="Use compact")
    assert rpc(key,"reconnect",**scope)["events"][-1]["data"] == {"request":"layout","note":"Use compact","version":control["version"]}
    assert "Use compact" not in json.dumps(rpc(key,"reconnect",**other_scope))
    assert agent("verify",["cat","layout"],control["version"])["stdout"] == "compact\n"

    writer = ["sh","-c","echo started > progress; setsid sh -c 'while true; do echo child >> progress; sleep .03; done' & wait"]
    with ThreadPoolExecutor(max_workers=2) as pool:
        background = pool.submit(rpc,key,"exec",**other_scope,version=1,operation="other-job",
                                 argv=["sh","-c","sleep 3; echo independent"],timeout=15)
        execution = pool.submit(agent,"writer",writer,control["version"])
        until(state,lambda s:s["active"]=="writer")
        assert agent("writer",writer,control["version"])["outcome"] == "pending"
        time.sleep(.8)
        assert human("take",control["version"])["owner"] == "taking"
        assert "Control" in agent("late-write",["true"],control["version"],denied=True)
        assert execution.result(timeout=15)["outcome"] == "canceled"
        assert background.result(timeout=15)["stdout"] == "independent\n"
    taken = state()
    assert taken["owner"] == "human" and taken["active"] is None
    verify = 'a=$(wc -l < progress); sleep .5; b=$(wc -l < progress); test "$a" -gt 1 && test "$a" = "$b"'
    assert human("exec",taken["version"],operation="stopped",argv=["sh","-c",verify],timeout=5)["exit_code"] == 0
    control = human("return",taken["version"],note="Writer stopped")
    assert "Control" in human("exec",taken["version"],denied=True,operation="late-human",argv=["true"],timeout=5)
    req = rpc(key,"ask",**scope,version=control["version"],operation="second-choice",question="Switch layouts?")
    control = human("decline",req["version"],note="Keep compact")
    assert control["owner"]=="agent"
    for _ in range(2):
        assert rpc(key,"release",**scope,version=control["version"])["phase"] == "ended"
    assert not (lib.root/".workspaces"/target["session"]).exists()

    # Only this test instance is killed. The new broker must never repeat work
    # whose acknowledgment could have been lost with its original process.
    with ThreadPoolExecutor(max_workers=1) as pool:
        sleep_job = dict(version=1,operation="interrupted",argv=["sleep","40"],timeout=60)
        pending = pool.submit(lib.cli,"workspace","call",key,data=dict(action="exec",**other_scope,**sleep_job))
        until(lambda:rpc(key,"reconnect",**other_scope)["workspace"],lambda s:s["active"]=="interrupted")
        lib.stop(crash=True)
        assert pending.result(timeout=10).returncode != 0
    lib.start()
    assert rpc(key,"reconnect",**other_scope)["workspace"]["phase"] == "lost"
    assert rpc(key,"exec",**other_scope,**sleep_job)["outcome"] == "unknown"
    rpc(None,"revoke",client=client_id)
    assert "Unpaired" in rpc(key,"reconnect",denied=True,**other_scope)
    assert not (lib.root/".workspaces"/second["session"]).exists()
    print("PASS: two conversations, replay, live cancellation, private handoff, independent job, broker crash and revocation",flush=True)

    short = rpc(other,"acquire",**dict(request,request_id="short",ttl_seconds=10))
    ids = {k:short[k] for k in ("session","run")}
    until(lambda:rpc(other,"reconnect",**ids)["workspace"],lambda s:s["phase"]=="expired",seconds=16)
    assert not (lib.root/".workspaces"/short["session"]).exists()
    print("PASS: native Activity and expiry cleanup",flush=True)

    if lib.args.deepagents_python:
        sdk_check = Path(__file__).resolve().parents[1] / "integrations/langchain/check_backend.py"
        subprocess.run([lib.args.deepagents_python,sdk_check,lib.binary,other,"project-a"],env=lib.env,check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--template",type=Path,required=True)
    parser.add_argument("--browser-png",type=Path)
    parser.add_argument("--browser-only",action="store_true")
    parser.add_argument("--browser-cache-only",action="store_true")
    parser.add_argument("--browser-pack",type=Path)
    parser.add_argument("--desktop-template",type=Path)
    parser.add_argument("--network-only",action="store_true")
    parser.add_argument("--projects-only",action="store_true")
    parser.add_argument("--activity-png",type=Path)
    parser.add_argument("--deepagents-python",type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-retained-") as directory:
        library = Library(options,Path(directory))
        try:
            library.start()
            if options.browser_only:
                from check_workspace_browser import check
                check(library,until)
            elif options.browser_cache_only:
                from check_browser_volume import check
                check(library,until)
            elif options.network_only:
                from check_workspace_network import check
                check(library)
            elif options.projects_only:
                from check_project_forks import check
                check(library)
            else:
                scenario(library)
        finally:
            library.stop()
            library.log.close()
