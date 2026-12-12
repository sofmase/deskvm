"""Offline personal vault tests. No network, accounts, provider tools, or real VM."""
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest.mock import patch, MagicMock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "guest/personal-vault"))
import channel
import picker
import providers
import receive
from cryptography.exceptions import InvalidTag

SID = "ae" * 16
TERM = dict(name="demo", label="Demo", kind="terminal", identity="alpha", host="")
BROWSER = dict(TERM, kind="browser", identity="bravo", host="example.org")
ITEM = dict(type=1, id="test", name="Synthetic", revisionDate="1",
            login={"username": "example", "password": "demo-value",
                   "uris": [{"uri": "https://example.org/login"}]})


class Providers(unittest.TestCase):
    def test_exact_match(self):
        for url in ("http://example.org", "https://sub.example.org", "https://example.org:8443",
                    "https://user@example.org", "https://example.org.", "https://example.org\\other",
                    "https://example.org.attacker.test", "https://[", "https://example.org:broken"):
            self.assertNotIn("example.org", providers.domains([url]))
        self.assertEqual(providers.domains(["https://EXAMPLE.ORG:443/test"]), ("example.org",))
        self.assertNotIn("\x1b", picker.title("a\x1bb\u202e"))
        self.assertNotIn("\u202e", picker.title("\u202e"))

    def test_personal_bitwarden_only(self):
        row = providers.bitwarden_entry(ITEM)
        self.assertTrue(picker.allowed(row, BROWSER))
        self.assertNotIn("demo-value", repr(row))
        for update in (dict(organizationId="org"), dict(type=2), dict(reprompt=1),
                       dict(deletedDate="yesterday"), dict(viewPassword=False),
                       dict(login={}), dict(archivedDate="yesterday")):
            self.assertIsNone(providers.bitwarden_entry(dict(ITEM, **update)))

    def test_explicit_uri_rules(self):
        for rule in (2, 3, 4, 5, 99):
            login = dict(ITEM["login"], uris=[dict(uri="https://example.org", match=rule)])
            self.assertFalse(picker.allowed(providers.bitwarden_entry(dict(ITEM, login=login)), BROWSER))

    def test_email_login_uses_stdin_without_replaying_or_falling_back(self):
        for success in [True, False]:
            client = providers.Bitwarden()
            def fake(*args, data=b""):
                if args==("status",):
                    return json.dumps(dict(status="unlocked",userId="sample") if "BW_SESSION" in client.env
                                      else dict(status="unauthenticated"))
                self.assertEqual(args,("login","person@example.invalid","--passwordfile","/dev/stdin","--raw","--nointeraction"))
                self.assertEqual(data,b"fixture-password\n")
                if not success:
                    raise providers.Stop("fixture provider failure")
                return b"sample-session"
            with patch.object(client,"call",side_effect=fake), patch("builtins.input",side_effect=["1","person@example.invalid"]), \
                    patch.object(providers,"getpass",return_value="fixture-password"), patch("sys.stdout", new_callable=io.StringIO) as output:
                if success:
                    client.connect()
                    self.assertEqual(client.account,"sample")
                else:
                    with self.assertRaises(providers.Stop) as error:
                        client.connect()
                    self.assertNotIn("fixture provider failure",str(error.exception))
                    self.assertNotIn("BW_SESSION",client.env)
                self.assertNotIn("fixture-password",output.getvalue())
                self.assertNotIn("sample-session",output.getvalue())

    def test_bitwarden_json_sync_and_lock(self):
        client = providers.Bitwarden()
        def fake(*args, data=b""):
            if args == ("status",):
                return b'{"userId":"test","status":"unlocked"}'
            if args[0] == "unlock":
                self.assertNotIn("demo-password", args)
                self.assertEqual(data.rstrip(), b"demo-password")
                return b"demo-session"
            if args == ("list", "items"):
                return json.dumps([ITEM])
            if args == ("get", "item", "test"):
                return json.dumps(ITEM)
            if args not in [("lock",), ("sync",)]:
                self.fail("unexpected provider call")
        with patch.object(client, "call", side_effect=fake) as calls, patch.object(
                providers, "getpass", return_value="demo-password"):
            client.connect()
            entry = next(client.entries())
            self.assertEqual(client.resolve(entry).password, "demo-value")
            client.close()
            calls.assert_called_with("lock")
            self.assertEqual(client.env, {})

    def test_changed_record(self):
        client = providers.Bitwarden()
        with patch.object(client, "call", side_effect=[b"", json.dumps(dict(ITEM, revisionDate="2"))]):
            with self.assertRaises(providers.Stop):
                client.resolve(providers.bitwarden_entry(ITEM))

    def test_keeper_access_check_and_refresh(self):
        class PasswordRecord:
            login, password, link = "demo", "secret-sample", "https://example.org"
            title, revision = "demo", 1
        record = PasswordRecord()
        vault = types.SimpleNamespace(PasswordRecord=PasswordRecord, KeeperRecord=MagicMock())
        vault.KeeperRecord.load.return_value = record
        client = providers.Keeper()
        client.api, client.params = MagicMock(), MagicMock()
        client.params.record_cache = {"a": {}}
        with patch.dict(sys.modules, keepercommander=types.SimpleNamespace(vault=vault)):
            client.api.resolve_record_view_path.return_value = None
            self.assertFalse(list(client.entries()))
            vault.KeeperRecord.load.assert_not_called()
            client.api.resolve_record_view_path.return_value = {"can_view": True}
            entry = next(client.entries())
            self.assertEqual(client.resolve(entry).password, "secret-sample")
            record.revision += 1
            with self.assertRaises(providers.Stop):
                client.resolve(entry)
            client.close()
            client.params.clear_session.assert_called_once()

    def test_no_fallback_or_provider_output(self):
        client = providers.Bitwarden()
        with patch.object(subprocess, "run", return_value=types.SimpleNamespace(
                returncode=1, stdout=b"private failure")):
            with self.assertRaises(providers.Stop) as e:
                client.call("sync")
            self.assertNotIn("private", str(e.exception))


class Handoff(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.path = self.base / ("deskvm-" + SID)
        self.path.mkdir()
        self.data = {"password": "demo-only"}

    def offer(self, target, expires=None):
        ctx = dict(id=SID, target=target, expires=expires or int(time.time()) + 180)
        self.r = channel.Recipient(ctx)
        channel.write(self.path / "offer", json.dumps(dict(context=ctx, public=self.r.public)))
        channel.write(self.path / "receipt", "received\n")

    def exercise(self, fixed, target, inputs):
        cfg = dict(provider="sample", targets=[target], workspace_first=fixed)
        with patch.object(picker, "BASE", self.base), patch("builtins.input", side_effect=inputs), \
             patch("sys.stdout", new_callable=io.StringIO) as out:
            picker.run(self.path, cfg, providers.Sample())
            self.assertNotIn("deskvm-sample-only", out.getvalue())

    def test_workspace_first_one_field(self):
        self.offer(TERM)
        self.exercise(True, TERM, ["", "1", "remember"])
        packet = (self.path / "packet").read_text()
        self.assertEqual(self.r.consume(packet), dict(password="deskvm-sample-only"))
        self.assertNotIn("sample", (self.base / "links.json").read_text())
        with self.assertRaises(ValueError):
            self.r.consume(packet)

    def test_record_first_existing(self):
        self.offer(BROWSER)
        self.exercise(False, BROWSER, ["Example", "1", "1", "use"])
        self.assertEqual((self.path / "selection").read_text(), "0")
        self.assertEqual(self.r.consume((self.path / "packet").read_text())["username"], "demo@example.org")
        self.assertFalse((self.base / "links.json").exists())

    def test_record_first_new(self):
        self.offer(BROWSER)
        self.exercise(False, TERM, ["", "1", "2", "use"])
        self.assertEqual((self.path / "selection").read_text(), "browser")
        self.assertEqual(self.r.consume((self.path / "packet").read_text())["password"], "deskvm-sample-only")

    def test_cancel_and_forget(self):
        self.offer(TERM)
        key = channel.binding("sample", "offline", "sample", TERM)
        store = self.base / "links.json"
        store.write_text(json.dumps([key]))
        with patch.object(providers.Sample, "resolve") as resolve:
            for choice in ["", "yes", "forget"]:
                with self.assertRaises(providers.Stop):
                    self.exercise(True, TERM, ["", "1", choice])
            resolve.assert_not_called()
        self.assertEqual(store.read_text(), "[]")
        self.assertFalse((self.path / "packet").exists())

    def test_mismatch_or_expired(self):
        for target, expires in [(dict(TERM, identity="another"), None), (TERM, 1),
                                (dict(BROWSER, host="different.org"), None)]:
            self.offer(target, expires)
            with self.assertRaises(providers.Stop):
                self.exercise(True, TERM, ["", "1", "use"])
            self.assertFalse((self.path / "packet").exists())

    def test_confidentiality_and_recipient_binding(self):
        self.offer(TERM)
        ctx = self.r.context
        packet = channel.seal(self.r.public, ctx, self.data)
        self.assertEqual(len(packet), 8312)
        self.assertNotIn(b"demo-only", bytes.fromhex(packet))
        with self.assertRaises(InvalidTag):
            channel.Recipient(ctx).consume(packet)
        self.r.context = dict(ctx, target=BROWSER)
        with self.assertRaises(InvalidTag):
            self.r.consume(packet)

    def test_refuse_an_unexpected_session(self):
        self.offer(TERM)
        offer = json.loads((self.path / "offer").read_text())
        offer["context"]["id"] = "b" * 32
        channel.write(self.path / "offer", json.dumps(offer))
        with self.assertRaises(providers.Stop):
            self.exercise(True, TERM, ["", "1", "use"])
        self.assertFalse((self.path / "packet").exists())

    def test_primary_selection_only(self):
        with patch("builtins.input", return_value=""), patch("sys.stdout", new_callable=io.StringIO), \
                patch.object(subprocess, "Popen") as proc:
            receive.paste("Username", "demo-only")
            argv = proc.call_args.args[0]
            for flag in ["--primary", "--foreground", "--paste-once", "timeout"]:
                self.assertIn(flag, argv)
            self.assertNotIn("demo-only", argv)

    def test_command_only_receives_stdin(self):
        with patch("builtins.input", side_effect=["wc -c", "run"]), \
                patch("sys.stdout", new_callable=io.StringIO), patch.object(subprocess, "run") as cmd:
            receive.terminal(self.data)
            cmd.assert_called_once_with(["wc", "-c"], input=b"demo-only", timeout=90)

    def test_terminal_direct(self):
        for mode in (":env TEST_TOKEN", ":file .npmrc"):
            saved = []
            def check(args, *, env, timeout):
                self.assertEqual(args, ["tool"])
                if mode.startswith(":file"):
                    p = Path(env["HOME"])/".npmrc"
                    self.assertEqual(p.stat().st_mode & 0o777, 0o600)
                    self.assertEqual(p.read_text(), "demo-only")
                    saved.append(p)
                else:
                    self.assertEqual(env["TEST_TOKEN"], "demo-only")
                return MagicMock(returncode=0)
            with tempfile.TemporaryDirectory() as ram:
                original = tempfile.TemporaryDirectory
                with patch("builtins.input", side_effect=[mode, "tool", "run"]), \
                        patch.object(receive.subprocess, "run", side_effect=check) as cmd, \
                        patch.object(receive.tempfile, "TemporaryDirectory", side_effect=lambda dir: original(dir=ram)):
                    receive.terminal(self.data)
                    self.assertTrue(cmd.called)
            self.assertTrue(all(not p.exists() for p in saved))
        with patch("builtins.input", side_effect=[":file ../invalid"]):
            self.assertRaises(ValueError, receive.terminal, self.data)

    def test_no_browser_use_without_confirmation(self):
        with patch("builtins.input", return_value=""), patch("sys.stdout", new_callable=io.StringIO), \
                patch.object(receive, "paste") as paste:
            receive.browser("example.org", self.data)
            paste.assert_not_called()


if __name__ == "__main__":
    unittest.main()
