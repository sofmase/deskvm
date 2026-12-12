"""All fixtures are synthetic. No vault, SSH daemon, external account or TCP listener."""
from concurrent.futures import ThreadPoolExecutor
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

import deskvm_access as access

PIN = "1" * 64


class Case(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.now = 1000
        self.key = "fixture-value"
        self.sent = []
        self.b = self.broker()
        self.addCleanup(self.b.db.close)
        self.p = dict(access.demo_policy(PIN), expires_at=2000)
        self.b.publish(self.p)

    def broker(self):
        return access.Broker(self.root, clock=lambda: self.now, read=lambda *_: self.key,
                             execute=lambda p, token: self.sent.append((p["name"], token)) is None)

    def call(self, op, key=None, actor="maya", pin=PIN):
        payload = {"op": op}
        if pin != "owner":
            payload["template"] = pin
        if op in ("request", "revoke"):
            payload["share"] = "staging"
            if op == "revoke":
                payload["version"] = 1
        elif key is not None:
            payload["request"] = key
        return self.b.rpc(actor, pin, payload)

    def owner(self, op, key=None):
        return self.call(op, key, "alex", "owner")

    def delegated(self):
        self.p["version"] += 1
        self.p["grants"]["maya-agent"]["require_consent"] = True
        self.b.publish(self.p)
        r = self.call("request", actor="maya-agent")
        self.assertEqual(r["state"], "consent_required")
        return r["request"]

    def test_employee_then_owner_then_agent(self):
        key = self.delegated()
        msg = {"op":"console", "view":"consent", "offset":0}
        self.assertEqual(self.b.rpc("lee", "consent", msg)["items"], [])
        entry, = self.b.rpc("maya", "consent", msg)["items"]
        self.assertNotIn("record", entry)
        self.assertNotIn("provider", entry)
        self.assertEqual(entry["request"], key)
        self.assertEqual(self.owner("pending"), [])
        for actor, scope, op in [
            ("alex", "owner", "approve"), ("maya-agent", "consent", "consent"),
            ("alex", "consent", "consent"), ("maya", "owner", "approve"),
            ("maya", "consent", "approve"), ("maya", "consent", "use"),
        ]:
            with self.assertRaises(access.Denied):
                self.b.rpc(actor, scope, {"op":op, "request":key})
        choice = {"op":"consent","request":key}
        self.assertEqual(self.b.rpc("maya", "consent", choice)["state"], "pending")
        self.assertEqual(self.b.rpc("maya", "consent", msg)["items"], [])
        with self.assertRaises(access.Denied):
            self.call("use", key, "maya-agent")
        with self.assertRaises(access.Denied):
            self.b.rpc("maya", "consent", choice)
        self.owner("approve", key)
        self.assertEqual(self.call("use", key, "maya-agent")["state"], "healthy")
        self.assertEqual(len(self.sent), 1)
        self.assertIn(("maya","consented"), [(e["actor"],e["event"]) for e in self.b.audit()])

    def test_consent_can_be_declined_expire_or_be_revoked(self):
        key = self.delegated()
        self.assertEqual(self.b.rpc("maya","consent",{"op":"decline","request":key})["state"],"denied")
        with self.assertRaises(access.Denied):
            self.owner("approve",key)
        key = self.delegated()
        self.b.revoke("staging")
        with self.assertRaises(access.Denied):
            self.b.rpc("maya","consent",{"op":"consent","request":key})
        key = self.delegated()
        self.now = self.p["expires_at"]
        self.assertEqual(self.b.rpc("maya","consent",{"op":"consent","request":key})["state"], "expired")
        self.assertEqual(self.sent, [])

    def test_consent_scope_is_delegated_only(self):
        for actor,value in [("maya",True),("maya-agent","true"),("maya-agent",0)]:
            self.p["grants"][actor]["require_consent"] = value
            with self.assertRaises(access.Denied):
                access.validate(self.p,self.now)
            del self.p["grants"][actor]["require_consent"]

    def test_direct_once(self):
        r = self.call("request")
        self.assertEqual(r["state"], "approved")
        self.assertEqual(self.call("use", r["request"])["state"], "healthy")
        with self.assertRaises(access.Denied):
            self.call("use", r["request"])
        self.assertEqual(self.sent, [("staging", self.key)])
        self.assertNotIn(self.key, json.dumps(list(self.b.audit())))
        self.assertNotIn(self.key.encode(), (self.root / "access.sqlite").read_bytes())

    def test_identity_template_and_delegation(self):
        for who, pin in [("other", PIN), ("maya", "0" * 64), ("alex", PIN)]:
            with self.assertRaises(access.Denied):
                self.call("request", actor=who, pin=pin)
        r = self.call("request", actor="maya-agent")
        k = r["request"]
        self.assertEqual(r["state"], "pending")
        self.assertEqual(self.owner("pending")[0]["on_behalf_of"], "maya")
        for who, pin, op in [("maya-agent", PIN, "use"), ("maya", PIN, "approve"),
                             ("maya", "owner", "approve"), ("maya", PIN, "use")]:
            with self.assertRaises(access.Denied):
                self.call(op, k, who, pin)
        self.owner("approve", k)
        with self.assertRaises(access.Denied):
            self.call("use", k)
        self.assertEqual(self.call("use", k, "maya-agent")["state"], "healthy")
        self.assertEqual(list(self.b.audit())[-1]["delegated_by"], "maya")

    def test_decline(self):
        k = self.call("request", actor="maya-agent")["request"]
        self.owner("deny", k)
        with self.assertRaises(access.Denied):
            self.owner("approve", k)
        with self.assertRaises(access.Denied):
            self.call("use", k, "maya-agent")
        self.assertFalse(self.sent)

    def test_expiry_and_clock_rollback(self):
        k = self.call("request")["request"]
        self.now += 300
        self.assertEqual(self.call("use", k)["state"], "expired")
        k = self.call("request")["request"]
        self.now -= 1
        self.assertEqual(self.call("use", k)["state"], "expired")
        self.assertFalse(self.sent)

    def test_owner_revokes(self):
        k = self.call("request")["request"]
        self.owner("revoke")
        with self.assertRaises(access.Denied):
            self.call("use", k)
        with self.assertRaises(access.Denied):
            self.call("request")

    def test_republish(self):
        k = self.call("request")["request"]
        with self.assertRaises(access.Denied):
            self.b.publish(dict(self.p, version=2, record="different"))
        self.b.publish(dict(self.p, version=2))
        with self.assertRaises(access.Denied):
            self.call("use", k)
        with self.assertRaises(access.Denied):
            self.b.publish(self.p)
        self.assertFalse(self.sent)

    def test_rotation_disables_binding(self):
        k = self.call("request")["request"]
        self.key = "changed"
        self.assertEqual(self.call("use", k)["state"], "rotated")
        with self.assertRaises(access.Denied):
            self.call("request")
        self.assertFalse(self.sent)

    def test_concurrent_and_restart(self):
        def use(k):
            b = self.broker()
            try:
                return b.rpc("maya", PIN, {"op": "use", "request": k, "template": PIN})["state"]
            except access.Denied:
                return "rejected"
            finally:
                b.db.close()
        k = self.call("request")["request"]
        with ThreadPoolExecutor(max_workers=5) as pool:
            outcomes = list(pool.map(use, [k] * 5))
        self.assertEqual(outcomes.count("healthy"), 1)
        self.assertEqual(outcomes.count("rejected"), 4)
        self.assertEqual(len(self.sent), 1)
        second = self.call("request")["request"]
        with patch.object(self.b, "dispatch", side_effect=SystemExit):
            with self.assertRaises(SystemExit):
                self.call("use", second)
        self.assertEqual(use(second), "rejected")
        self.assertEqual(self.call("status", second)["state"], "claimed")
        self.owner("revoke")
        events = [e["event"] for e in self.b.audit() if e["request"] == second]
        self.assertEqual(events[-1], "unknown")

    def test_revoke_during_vault_lookup(self):
        k = self.call("request")["request"]
        def refresh(*_):
            self.b.revoke("staging")
            return self.key
        self.b.read = refresh
        with self.assertRaises(access.Denied):
            self.call("use", k)
        self.assertFalse(self.sent)

    def test_unavailable_or_unknown(self):
        for field, outcome in [("read", "unavailable"), ("execute", "unknown")]:
            k = self.call("request")["request"]
            with patch.object(self.b, field, side_effect=OSError(self.key)):
                self.assertEqual(self.call("use", k)["state"], outcome)
            with self.assertRaises(access.Denied):
                self.call("use", k)
        self.assertNotIn(self.key, json.dumps(list(self.b.audit())))

    def test_no_client_chosen_operation(self):
        with self.assertRaises(access.Denied):
            self.b.rpc("maya", PIN, {"op": "request", "share": "staging", "template": PIN,
                                     "target": "other"})
        with self.assertRaises(access.Denied):
            self.b.rpc("maya", PIN, {"op": "request", "share": "staging", "template": "0"*64})
        with self.assertRaises(access.Denied):
            access.decode('{"op":1,"op":2}')
        for item in [dict(self.p, grants={"alex": {"mode": "direct"}}),
                     dict(self.p, target="https://unapproved.example/"),
                     dict(self.p, provider="keeper", target="http://unapproved.example/"),
                     dict(self.p, grants={"bot": {"mode": "direct", "on_behalf_of": "maya"}})]:
            with self.assertRaises(access.Denied):
                access.validate(item, self.now)

    def test_provider_adapters_with_fake_objects(self):
        for filename, mode in (("ksm-config.json", 0o600), ("bws-token", 0o600), ("bws", 0o700)):
            path = self.root / filename
            path.write_text("fake")
            path.chmod(mode)
        record = types.SimpleNamespace(uid=self.p["record"], field=lambda *a, **kw: self.key)
        client = types.SimpleNamespace(get_secrets=lambda uids: [record])
        api = types.SimpleNamespace(SecretsManager=lambda config: client)
        storage = types.SimpleNamespace(FileKeyValueStorage=lambda path: path)
        with patch.dict(sys.modules, {"keeper_secrets_manager_core": api,
                        "keeper_secrets_manager_core.storage": storage}):
            self.assertEqual(access.resolve(self.root, dict(self.p, provider="keeper")), self.key)
        (self.root / "bws-token").write_text("fake")
        item = {"id": self.p["record"], "value": self.key}
        with patch.object(subprocess, "run", return_value=types.SimpleNamespace(stdout=json.dumps(item))) as run:
            self.assertEqual(access.resolve(self.root, dict(self.p, provider="bitwarden")), self.key)
            self.assertNotIn("fake", run.call_args[0][0])
        with patch.object(access.http.client, "HTTPSConnection") as conn:
            conn.return_value.getresponse.return_value.status = 302
            self.assertFalse(access.health(dict(self.p, provider="keeper", target="https://test.example/"), self.key))
            self.assertEqual(conn.call_count, 1)
            conn.return_value.getresponse.return_value.read.assert_not_called()

    def test_ssh_stdio_and_demo(self):
        command = [sys.executable, "-I", str(Path(access.__file__))]
        demo = subprocess.check_output(command + ["demo"], text=True)
        self.assertEqual(sum(json.loads(line)["event"] == "healthy" for line in demo.splitlines()), 2)
        args = command + ["--root", str(self.root), "serve", "maya", PIN]
        for data in [b"{}", b"{}" + b" "*16384, b"malformed"]:
            out = subprocess.run(args, input=data+b"\n", capture_output=True)
            self.assertNotEqual(out.returncode, 0)
            self.assertIn("error", json.loads(out.stdout))
            self.assertFalse(out.stderr)

    def console(self, view, actor="alex", pin="owner", offset=0):
        q = {"op": "console", "view": view, "offset": offset}
        if pin != "owner":
            q.update(template=pin, share="staging")
        return self.b.rpc(actor, pin, q)

    def test_console_scope_and_decision(self):
        key = self.call("request", actor="maya-agent")["request"]
        self.assertEqual(self.console("inbox")["items"][0]["request"], key)
        self.assertEqual(self.console("history", "maya", PIN)["items"], [])
        self.assertEqual(self.console("shares", "other")["items"], [])
        self.assertEqual(self.console("inbox", "other")["items"], [])
        for view in ("inbox", "shares", "audit"):
            with self.assertRaises(access.Denied):
                self.console(view, "maya", PIN)
        self.owner("approve", key)
        self.assertFalse(self.console("inbox")["items"])
        self.assertEqual(self.console("history")["items"][0]["decided_by"], "alex")
        mine = self.console("history", "maya-agent", PIN)["items"][0]
        self.assertEqual(mine["on_behalf_of"], "maya")
        self.assertNotIn("record", mine)
        self.assertNotIn("target", mine)
        self.assertNotIn("decided_by", mine)
        self.assertNotIn(self.key, json.dumps(self.console("history")))
        self.b.publish(dict(self.p, version=2, owner="new"))
        self.assertEqual(self.console("history", "new")["items"], [])
        self.assertEqual(self.console("history")["items"], [])

    def test_history_after_policy_expiry(self):
        self.call("request")
        self.assertTrue(self.console("history", "maya", PIN)["can_request"])
        self.assertFalse(self.console("inbox")["can_request"])
        self.now = self.p["expires_at"]
        history = self.console("history", "maya", PIN)
        self.assertFalse(history["can_request"])
        self.assertEqual(history["items"][0]["state"], "expired")

    def test_paged_history_expiry_and_versioned_revoke(self):
        with self.assertRaises(access.Denied):
            self.b.rpc("alex", "owner", {"op":"revoke","share":"staging"})
        for _ in range(7):
            self.call("request", actor="maya-agent")
        page = self.console("inbox")
        tail = self.console("inbox", offset=6)
        self.assertTrue(page["more"])
        self.assertFalse(tail["more"])
        self.assertEqual(len({i["request"] for i in page["items"] + tail["items"]}), 7)
        self.now += 301
        self.assertFalse(self.console("inbox")["items"])
        self.assertEqual(self.console("history")["items"][0]["state"], "expired")
        q = {"op": "revoke", "share": "staging", "version": 1}
        self.b.publish(dict(self.p, version=2))
        with self.assertRaises(access.Denied):
            self.b.rpc("alex", "owner", q)
        self.assertEqual(self.console("shares")["items"][0]["version"], 2)
        self.assertEqual(self.b.rpc("alex", "owner", dict(q, version=2)),
                         {"state": "revoked", "version": 2, "share": "staging"})
        self.assertEqual(self.console("shares")["items"], [])

    def test_provider_file_permissions_and_preflight(self):
        k = self.root / "ksm-config.json"
        k.write_text("dummy")
        k.chmod(0o644)
        with self.assertRaises(access.Denied):
            access.provider_files(self.root, "keeper")
        k.chmod(0o600)
        access.provider_files(self.root, "keeper")
        k.rename(self.root / "elsewhere")
        k.symlink_to(self.root / "elsewhere")
        with self.assertRaises(access.Denied):
            access.provider_files(self.root, "keeper")
        policy = self.root / "test-policy.json"
        policy.write_text(json.dumps(dict(access.demo_policy(PIN),version=2)))
        cmd = [sys.executable, "-I", str(Path(access.__file__)), "--root", str(self.root),
               "preflight", str(policy)]
        for args, outcome in [([], "skipped"), (["--read-record"], "verified")]:
            result = json.loads(subprocess.check_output(cmd + args))
            self.assertEqual(result["lookup"], outcome)
            self.assertFalse(result["published"])
        self.assertEqual(len(list(self.b.audit())), 1)
        policy.write_text(json.dumps(access.demo_policy(PIN)))
        self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)


if __name__ == "__main__":
    unittest.main()
