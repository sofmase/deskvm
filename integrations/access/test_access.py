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
        elif key is not None:
            payload["request"] = key
        return self.b.rpc(actor, pin, payload)

    def owner(self, op, key=None):
        return self.call(op, key, "alex", "owner")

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
        self.b.publish(dict(self.p, version=2, record="different"))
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


if __name__ == "__main__":
    unittest.main()
