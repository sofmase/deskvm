"""Exercise the guest-only local Direct issuer without an account or a VM."""
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch
import sys
import time
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "guest/personal-vault"))
import channel
import issuer
import providers


class Fixture(providers.Sample):
    def __init__(self):
        self.reads = []

    def resolve(self, entry):
        self.reads.append(entry.uid)
        return super().resolve(entry)


class LocalIssuer(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        base = patch.object(issuer, "BASE", self.base)
        base.start()
        self.addCleanup(base.stop)
        self.client = Fixture()
        self.scope = "9" * 64
        self.context = {"purpose": "deskvm-direct-v1", "alias": "alpha"}
        self.recipient = channel.Recipient(self.context)
        self.request = dict(scope=self.scope, alias="alpha", recipient=self.recipient.public,
                            expires=int(time.time()) + 75)
        self.config = dict(expires=int(time.time())+600, pairing="a"*64, project="example", provider="keeper", controller="agent",
                           run="a", version=1, rules={
                               k: [dict(argv=["test", k], approval=approval, connect=[])]
                               for k, approval in (("alpha", "automatic"), ("beta", "ask"))})
        self.chosen = {"alpha": self.client.row}

    def test_select_or_skip(self):
        with patch("builtins.input", side_effect=["*", "1", "", "connect"]), redirect_stdout(StringIO()) as out:
            result = issuer.select(self.client, self.config)
        self.assertNotIn("deskvm-sample-only", out.getvalue())
        self.assertEqual(result, self.chosen)
        self.assertEqual(self.client.reads, [])

    def test_cancel(self):
        for replies in [["", ""], ["*", "1", "", ""]]:
            with patch("builtins.input", side_effect=replies), redirect_stdout(StringIO()), self.assertRaises(providers.Stop):
                issuer.select(self.client, self.config)
        self.assertEqual(self.client.reads, [])

    def test_remember_does_not_activate(self):
        def choose(*replies, **changes):
            with patch("builtins.input", side_effect=replies), redirect_stdout(StringIO()):
                return issuer.select(self.client, dict(self.config, **changes))
        self.assertEqual(choose("*", "1", "", "remember"), self.chosen)
        saved, = self.base.glob("direct-*.json")
        for text in ("deskvm-sample-only", "alpha", "sample", "offline", "example.org"):
            self.assertNotIn(text, saved.read_text())
        with self.assertRaises(providers.Stop):
            choose("review", "", "")
        self.assertEqual(choose("review", "", "connect"), self.chosen)
        with self.assertRaises(providers.Stop):
            choose("", "", pairing="b"*64)
        with patch.object(self.client, "account", "new"), self.assertRaises(providers.Stop):
            choose("", "")
        with patch.object(self.client, "row", providers.Entry("sample", "changed", (), "2")), self.assertRaises(providers.Stop):
            choose("review", "", "")
        with self.assertRaises(providers.Stop):
            choose("forget")
        self.assertFalse(saved.exists())
        self.assertEqual(self.client.reads, [])

    def test_expired_confirmation_cannot_save_choices(self):
        with patch("builtins.input", side_effect=["*", "1", "", "remember"]), redirect_stdout(StringIO()), self.assertRaises(providers.Stop):
            issuer.select(self.client, dict(self.config, expires=1))
        self.assertFalse(list(self.base.iterdir()))

    def test_no_provider_fallback(self):
        with redirect_stdout(StringIO()), self.assertRaises(ValueError):
            issuer.select(self.client, dict(self.config, provider="sample"))

    def test_sealed(self):
        data = issuer.issue(self.client, self.chosen, self.request, self.scope, lambda: True)
        self.assertEqual(len(data), 8312)
        self.assertNotIn("deskvm-sample-only", data)
        self.assertEqual(self.recipient.consume(data), {"value": "deskvm-sample-only"})
        self.assertEqual(self.client.reads, ["sample"])

    def test_no_unreviewed_fetch(self):
        for override in (dict(scope="8"*64), dict(alias="beta"), dict(expires=1), dict(expires=2**40),
                         dict(host="example.org"), dict(recipient="x"), dict(recipient="0"*64)):
            with self.assertRaises(ValueError):
                issuer.issue(self.client, self.chosen, dict(self.request, **override), self.scope, lambda: True)
        with self.assertRaises(ValueError):
            issuer.issue(self.client, self.chosen, self.request, self.scope, lambda: False)
        self.assertEqual(self.client.reads, [])

    def test_revoked_during_lookup(self):
        with self.assertRaises(ValueError):
            issuer.issue(self.client, self.chosen, self.request, self.scope, lambda: not self.client.reads)
        self.assertEqual(self.client.reads, ["sample"])


if __name__ == "__main__":
    unittest.main()
