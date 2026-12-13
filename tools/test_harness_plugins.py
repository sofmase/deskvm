"""Check both DeskVM plugins without a VM, a login or the user's harness settings."""
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import shlex
import shutil
import subprocess
import tempfile
import threading
import tomllib
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / "plugins/deskvm"
CHAT = runpy.run_path(str(PLUGIN / "chat.py"))
SCOPE = {"session": "a" * 32, "run": "b" * 32}
URL = "deskvm://workspace/" + SCOPE["session"] + "/" + SCOPE["run"]
ASK = {"lease": {**SCOPE, "version": 1}, "operation": "choose", "question": "PRIVATE"}
WAITING = {"owner": "waiting", "request": "choose", "version": 2, "activity_url": URL}
CHECK = {"workspace": SCOPE, "request_id": "choose"}


def read(path):
    return json.loads(path.read_text())


class Plugins(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="deskvm plugins ")
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        for directory in ("codex", "claude", "vms", "tmp"):
            (self.home / directory).mkdir()
        self.env = {
            "PATH": os.environ["PATH"], "HOME": tmp.name, "TMPDIR": str(self.home / "tmp"),
            "CODEX_HOME": str(self.home / "codex"), "DESKVM_ROOT": str(self.home / "vms"),
            "CLAUDE_CONFIG_DIR": str(self.home / "claude"),
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1",
        }

    def execute(self, *args, data=None):
        return subprocess.run(args, env=self.env, cwd=self.home, input=data, text=True,
                              check=True, timeout=30, stdout=subprocess.PIPE).stdout

    def test_package(self):
        skill = "skills/deskvm/SKILL.md"
        self.assertEqual((ROOT / skill).read_bytes(), (PLUGIN / skill).read_bytes(),
                         f"Refresh with cp {skill} plugins/deskvm/{skill}")
        claude = read(PLUGIN / ".claude-plugin/plugin.json")
        codex = read(PLUGIN / ".codex-plugin/plugin.json")
        self.assertEqual(claude["version"], codex["version"])
        self.assertEqual(read(PLUGIN / "hooks/hooks.json")["modules"], ["./register.js"])
        for path, manifest in [(".claude-plugin", claude), (".agents/plugins", codex)]:
            market = read(ROOT / path / "marketplace.json")
            self.assertEqual(market["name"], "deskvm-tools")
            entry, = market["plugins"]
            self.assertEqual(entry["name"], manifest["name"])
            source = entry["source"]
            self.assertEqual(ROOT / (source if isinstance(source, str) else source["path"]), PLUGIN)
        self.assertFalse(any(f.is_symlink() or f.suffix == ".key" for f in PLUGIN.rglob("*")))

    def feedback(self, tool, args, result, *, error=False, content=False):
        hooks = read(PLUGIN / read(PLUGIN / ".codex-plugin/plugin.json")["hooks"])["hooks"]
        self.assertEqual(list(hooks), ["PostToolUse"])
        match, = hooks["PostToolUse"]
        name = "mcp__deskvm__" + tool
        self.assertRegex(name, match["matcher"])
        self.assertIsNone(re.search(match["matcher"], "mcp__other__" + tool))
        command = match["hooks"][0]["command"].replace("$" + "{PLUGIN_ROOT}", str(PLUGIN))
        response = {"content": [{"type": "text", "text": json.dumps(result)}], "isError": error}
        if not content:
            response["structuredContent"] = result
        event = dict(hook_event_name="PostToolUse", tool_name=name, tool_input=args, tool_response=response)
        raw = self.execute(*shlex.split(command), data=json.dumps(event))
        self.assertNotIn("PRIVATE", raw)
        if raw:
            data = json.loads(raw)
            self.assertEqual(set(data), {"systemMessage", "hookSpecificOutput"})
            specific = data["hookSpecificOutput"]
            self.assertEqual(set(specific), {"hookEventName", "additionalContext"})
            self.assertEqual(specific["hookEventName"], "PostToolUse")
        return raw

    def test_manifest_review(self):
        result = dict(id="a"*64, revision="b"*64, manifest={"apiVersion":"deskvm/v1","values":{"name":"PRIVATE"}})
        self.assertIn("untrusted data",self.feedback("workspace_manifest", {}, result))
        self.assertIn("No new access",self.feedback("workspace_manifest", {}, dict(result,saved=True,granted=False)))
        self.assertFalse(self.feedback("workspace_manifest", {}, result, error=True))
        self.assertFalse(self.feedback("workspace_manifest", {}, {"id":"PRIVATE"}))

    def test_development_notice(self):
        args = {"source": "development"}
        state = dict(SCOPE, phase="preparing", profile="offline", detail="PRIVATE")
        self.assertIn("offline development copy", self.feedback("acquire_workspace", args, state))
        self.assertFalse(self.feedback("acquire_workspace", {}, state))
        self.assertFalse(self.feedback("acquire_workspace", args, dict(state, profile="approved_https")))
        self.assertFalse(self.feedback("acquire_workspace", args, state, error=True))

    def test_chat_definition_and_approved_workspace(self):
        state = dict(SCOPE, phase="preparing", profile="offline", detail="PRIVATE")
        chat=self.feedback("acquire_workspace", {"setup":{"name":"PRIVATE"}}, state)
        self.assertIn("chat workspace instance",chat)
        self.assertNotIn("PRIVATE",chat)
        source=dict(source="workspace",workspace_id="a"*64,profile="approved_https")
        self.assertFalse(self.feedback("acquire_workspace", source, state))
        paired=self.feedback("acquire_workspace", source, dict(state,profile="approved_https"))
        self.assertIn("reviewed workspace instance",paired)
        self.assertNotIn("PRIVATE",paired)
        self.assertNotIn("a"*64,paired)

    def test_profile_is_only_a_notice(self):
        payload = {"project": "PRIVATE", "policy": {"read_only": True, "guidance": {"purpose": "PRIVATE"}}}
        self.assertIn("read-only", self.feedback("workspace_profile", {}, payload))
        payload["policy"]["resources"] = [{"name": "PRIVATE", "destination": "PRIVATE"}]
        self.assertIn("by name", self.feedback("workspace_profile", {}, payload))
        payload["policy"]["tools"] = [{"argv": ["PRIVATE"], "approval": "automatic"}]
        self.assertIn("exact reviewed tool", self.feedback("workspace_profile", {}, payload))
        payload["policy"]["tools"][0]["mode"] = "direct"
        message = self.feedback("workspace_profile", {}, payload)
        self.assertIn("Direct exposes", message)
        self.assertNotIn("Connect vault", message)
        payload["policy"]["local_vault"] = True
        local = self.feedback("workspace_profile", {}, payload)
        self.assertIn("Connect vault", local)
        self.assertIn("Settings → Secrets → Existing tasks", local)
        payload["policy"]["tools"][0]["mode"]="brokered"
        notice=self.feedback("workspace_profile", {}, payload)
        self.assertIn("Brokered uses a placeholder", notice)
        self.assertIn("Connect vault", notice)
        self.assertNotIn("Direct exposes", notice)
        self.assertNotIn("PRIVATE", notice)
        self.assertNotIn("PRIVATE", local)
        self.assertIn("including the project folder", message)
        self.assertIn("diagnostics only when needed", message)
        self.assertNotIn("PRIVATE", message)
        self.assertFalse(self.feedback("workspace_profile", {}, payload, error=True))
        self.assertFalse(self.feedback("workspace_profile", {}, {"project": "PRIVATE"}))

    def test_exact_activity_link(self):
        for content in (False, True):
            feedback = self.feedback("ask_workspace_human", ASK, WAITING, content=content)
            self.assertIn(URL, feedback)
            self.assertIn("does not transfer control", feedback)
        for url in (URL + "?take=true", URL + "\n", URL[:-1] + "9", "https://example.org/"):
            self.assertFalse(self.feedback("ask_workspace_human", ASK, {**WAITING, "activity_url": url}))
        self.assertFalse(self.feedback("ask_workspace_human", ASK, WAITING, error=True))
        self.assertFalse(self.feedback("ask_workspace_human", ASK, {**WAITING, "request": "wrong"}))

    def test_decision_and_lease(self):
        decision = {"request": "choose", "version": 4, "note": "PRIVATE"}
        result = dict(outcome="ready", lease={**SCOPE, "version": 4},
                      decision={"kind": "returned", "data": decision})
        self.assertIn("fresh lease", self.feedback("workspace_decision", CHECK, result))
        result["decision"]["kind"] = "declined"
        self.assertIn("Stop the declined action", self.feedback("workspace_decision", CHECK, result))
        for key, val in [("version", 2), ("run", "0" * 32)]:
            bad = {**result, "lease": {**result["lease"], key: val}}
            self.assertFalse(self.feedback("workspace_decision", CHECK, bad))
        self.assertFalse(self.feedback("workspace_decision", {**CHECK, "request_id": "wrong"}, result))

    def test_stopped_and_pending(self):
        for outcome in ("kept", "help_expired", "run_expired"):
            result = dict(outcome=outcome, workspace={**SCOPE, "version": 4, "phase": "retained"})
            self.assertIn("access ended", self.feedback("workspace_decision", CHECK, result))
        state = {**SCOPE, "phase": "ready", "version": 4}
        self.assertFalse(self.feedback("workspace_decision", CHECK, dict(outcome="pending", workspace=state)))
        old = dict(outcome="superseded", workspace=state)
        self.assertIn("superseded", self.feedback("workspace_decision", CHECK, old))
        state["pending"] = "newer question"
        self.assertFalse(self.feedback("workspace_decision", CHECK, old))

    def test_chat_config(self):
        app = self.home / "Test App.app"
        binary = app / "Contents/MacOS/deskvm"
        adapter = app / "Contents/Resources/integrations/mcp/deskvm_mcp.py"
        for file in (binary, adapter):
            file.parent.mkdir(parents=True)
            file.touch(mode=0o700)
        key = self.home / "paired key"
        key.write_text("PRIVATE")
        config = CHAT["server_options"]
        self.assertEqual(config(app, None, None, None), {"command": str(binary), "args": ["mcp"]})
        for values in [(key, "p", None), (None, "p", "id"), (key, "p", "YOUR_CHAT_ID"), (key, "", "id")]:
            with self.assertRaises(ValueError):
                config(app, *values)
        opts = config(app, key, 'project "one"', "chat-01")
        self.assertNotIn("PRIVATE", str(opts))
        host_id = uuid.uuid4()
        claude = CHAT["launch_args"]("claude", opts, host_id)
        self.assertEqual(json.loads(claude[2])["mcpServers"]["deskvm"], opts)
        self.assertEqual(claude[-2:], ["--resume", str(host_id)])
        codex = CHAT["launch_args"]("codex", opts, host_id)
        self.assertEqual(tomllib.loads(codex[2])["mcp_servers"]["deskvm"]["args"], opts["args"])
        self.assertEqual(codex[-2:], ["resume", str(host_id)])

    def test_hosts(self):
        if not HOSTS:
            self.skipTest("Pass --hosts with claude and codex on PATH to test both installations.")
        # Install from a folder without the source tree, an existing home or repository settings.
        for path in (".claude-plugin", ".agents/plugins", "plugins/deskvm"):
            shutil.copytree(ROOT / path, self.home / "market" / path)
        market = self.home / "market"
        for host, action in (("claude", "install"), ("codex", "add")):
            self.execute(host, "plugin", "marketplace", "add", market)
            self.execute(host, "plugin", action, "deskvm@deskvm-tools")
            self.assertIn("deskvm@deskvm-tools", self.execute(host, "plugin", "list", "--json"))
        self.execute("claude", "plugin", "validate", "--strict", market / ".claude-plugin/marketplace.json")
        self.execute("claude", "plugin", "validate", "--strict", market / "plugins/deskvm")
        self.execute("claude", "plugin", "test", market / "plugins/deskvm")
        opts = dict(command="/usr/bin/python3", args=["-B", "/fixture path/adapter.py"])
        result = self.execute(*CHAT["launch_args"]("codex", opts), "mcp", "get", "deskvm", "--json")
        self.assertEqual(json.loads(result)["transport"]["args"], opts["args"])
        self.check_codex_runtime()

    def test_app_install(self):
        if not BINARY:
            self.skipTest("Pass --binary to exercise the packaged installer and both MCP clients.")
        bin_dir = self.home / ".local/bin"
        bin_dir.mkdir(parents=True)
        # Reproduce macOS /var vs /private/var even under a canonical TMPDIR.
        alias = self.home / "Library alias"
        alias.symlink_to(self.home / "vms", target_is_directory=True)
        for host in ("codex", "claude"):
            (bin_dir / host).symlink_to(shutil.which(host))
            for root in (alias.resolve(), alias):
                self.env["DESKVM_ROOT"] = str(root)
                result = json.loads(self.execute(BINARY, "agent", "install", host))
                self.assertEqual(result["installed"], "deskvm@deskvm-tools")
            reply = json.loads(self.execute(BINARY, "api", "agent", "install", host))
            self.assertEqual(reply["exit_code"], 0, reply["diagnostics"])
            self.assertEqual(reply["output"]["installed"], "deskvm@deskvm-tools")
        self.check_codex_runtime(discovery=True)
        status = self.execute("claude", "mcp", "list")
        self.assertTrue(any("deskvm" in line and "Connected" in line for line in status.splitlines()), status)

    def test_app_refuses_other_marketplace(self):
        if not BINARY:
            self.skipTest("Pass --binary to check existing marketplace protection.")
        bin_dir = self.home / ".local/bin"
        bin_dir.mkdir(parents=True)
        other = self.home / "other market"
        for path in (".claude-plugin", ".agents/plugins", "plugins/deskvm"):
            shutil.copytree(ROOT / path, other / path)
        for host in ("codex", "claude"):
            (bin_dir / host).symlink_to(shutil.which(host))
            self.execute(host, "plugin", "marketplace", "add", other)
            query = (host, "plugin", "marketplace", "list", "--json")
            before = json.loads(self.execute(*query))
            result = subprocess.run([BINARY, "agent", "install", host], env=self.env,
                                    cwd=self.home, text=True, capture_output=True, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Another deskvm-tools marketplace", result.stderr)
            self.assertEqual(json.loads(self.execute(*query)), before)

    def check_codex_runtime(self, discovery=False):
        # Installation alone doesn't guarantee the runtime loaded the hook.
        requests = [
            {"id": 1, "method": "initialize", "params": {
                "clientInfo": {"name": "deskvm_check", "version": "1.0.0"},
                "capabilities": {"experimentalApi": True}}},
            {"method": "initialized"},
            {"id": 2, "method": "hooks/list", "params": {}},
            {"id": 3, "method": "skills/list", "params": {"forceReload": True}},
        ]
        if discovery:
            requests.append({"id": 4, "method": "mcpServerStatus/list", "params": {}})
        results = {}
        with subprocess.Popen(["codex", "app-server", "--stdio"], env=self.env, cwd=self.home,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
            timer = threading.Timer(30, proc.kill)
            timer.start()
            try:
                for request in requests:
                    proc.stdin.write(json.dumps(request) + "\n")
                    proc.stdin.flush()
                    if "id" in request:
                        for response in map(json.loads, proc.stdout):
                            if response.get("id") == request["id"]:
                                results[response["id"]] = response["result"]
                                break
                proc.stdin.close()
                self.assertEqual(proc.wait(timeout=5), 0)
            finally:
                timer.cancel()
                if proc.poll() is None:
                    proc.kill()
        if discovery:
            server, = [r for r in results[4]["data"] if r["name"] == "deskvm"]
            expected = {t["name"] for t in json.loads(self.execute(BINARY, "agent", "tools"))}
            self.assertEqual(set(server["tools"]), expected)
        for index, field in [(2, "hooks"), (3, "skills")]:
            items = results[index]["data"][0][field]
            item, = [i for i in items if i.get("pluginId") == "deskvm@deskvm-tools"]
            self.assertTrue(item["enabled"])
            if index == 2:
                self.assertEqual(item["eventName"], "postToolUse")
                self.assertEqual(item["trustStatus"], "untrusted")
                self.assertTrue(Path(shlex.split(item["command"])[1]).is_file())


BINARY = None
HOSTS = False
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hosts", action="store_true", help="Also check isolated CLI installs and native mod tests.")
    parser.add_argument("--binary", type=Path, help="Test the packaged installer in separate host profiles.")
    args = parser.parse_args()
    HOSTS = args.hosts
    BINARY = args.binary.resolve(strict=True) if args.binary else None
    unittest.main(argv=[__file__], verbosity=2)
