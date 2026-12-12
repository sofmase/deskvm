"""Exercise only synthetic requests and stub providers."""
import hashlib
import json
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import deskvm_development as dev


class ReadTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.path = self.root / "pkg.json"
        self.clock = int(time.time())
        self.spec = dict(actors=["alice"], expires_at=self.clock + 120, provider="keeper",
                         kind="jfrog", record="artifacts", target="https://example.org/pkg.tgz",
                         sha256=hashlib.sha256(b"package").hexdigest())
        self.save()
        self.env = dict(REMOTE_USER="alice", REQUEST_METHOD="GET", PATH_INFO=dev.PREFIX + "pkg")
        self.seen = []
        self.calls = []
        self.body = b"package"
        self.sources = None

    def save(self):
        self.path.write_text(json.dumps(self.spec))
        self.path.chmod(0o600)

    def lookup(self, root, p):
        self.seen.append(p["record"])
        return "PRIVATE-" + p["record"]

    def get(self, root, p, headers):
        self.calls.append(headers)
        return self.body

    def request(self, ok=False, **fields):
        app = dev.application(self.root, lookup=self.lookup, get=self.get, clock=lambda: self.clock, sources=self.sources)
        statuses = []
        result = b"".join(app(dict(self.env, **fields), lambda status, hdr: statuses.append(status)))
        self.assertEqual(statuses, ["200 OK" if ok else "403 Forbidden"])
        self.assertNotIn(b"PRIVATE", result)
        event = (self.root / "reads.jsonl").read_text()
        for term in ("PRIVATE", "artifacts", "https:", "package", "sample body"):
            self.assertNotIn(term, event)
        self.assertEqual(json.loads(event.splitlines()[-1])["outcome"], "served" if ok else "denied")
        if not ok:
            self.assertEqual(result, b"Unavailable\n")
        return result

    def use_environment(self):
        self.spec = dict(version=2, actors=["alice"], expires_at=self.clock + 300,
                         target="https://example.org/immutable/v4",
                         headers=[dict(name="X-Asset-Key", source="readonly", record="one", style="raw")],
                         output={"sha256": hashlib.sha256(self.body).hexdigest()})
        self.sources = {"readonly": lambda _, ref: self.seen.append(ref) or "PRIVATE-first"}
        self.save()

    def test_change_source_without_changing_the_policy_or_workspace(self):
        self.use_environment()
        before = self.path.read_bytes()
        self.request(REMOTE_USER="unrelated")
        self.assertFalse(self.seen)
        self.assertEqual(self.request(True), self.body)
        self.sources["readonly"] = lambda _, ref: self.seen.append(ref) or "PRIVATE-second"
        self.assertEqual(self.request(True), self.body)
        self.assertEqual(self.path.read_bytes(), before)
        self.assertEqual(self.calls, [{"X-Asset-Key": "PRIVATE-first"}, {"X-Asset-Key": "PRIVATE-second"}])
        self.assertEqual(self.seen, ["one", "one"])

    def test_two_bindings_and_numeric_projection(self):
        self.use_environment()
        self.sources["second"] = lambda _, ref: self.seen.append(ref) or "PRIVATE-alt"
        self.spec["headers"].append(dict(name="Authorization", source="second", record="two", style="bearer"))
        self.spec["output"] = {"field": ["counts", 0]}
        self.save()
        self.body = b'{"counts":[12],"other":"PRIVATE"}'
        self.assertEqual(json.loads(self.request(True)), {"value": 12})
        self.assertEqual(self.seen, ["one", "two"])
        self.assertEqual(self.calls, [{"X-Asset-Key": "PRIVATE-first", "Authorization": "Bearer PRIVATE-alt"}])

    def test_unknown_sources_and_malformed_headers_fail_before_lookup(self):
        self.use_environment()
        for change in ({"source": "unregistered"}, {"source": "fixture"}, {"name": "Host"},
                       {"style": "unknown"}, {"name": "Content-Length"}, {"name": "X-Forwarded-User"},
                       {"name": "not a field"}, {"name": "x-asset-key"}, {"value": "PRIVATE"}):
            self.spec["headers"][1:] = [dict(dict(name="Authorization", source="readonly",
                                                  record="two", style="bearer"), **change)]
            self.save()
            self.request()
        self.assertFalse(self.seen or self.calls)

    def test_no_unknown_config_or_mixed_legacy_fields(self):
        self.use_environment()
        original = self.spec
        for extra in [dict(version=3), dict(provider="unused"), dict(output={}),
                      dict(target="fixture://sample"), dict(headers=[]), dict(kind="other"),
                      dict(output=dict(field=["n"], sha256=original["output"]["sha256"]))]:
            self.spec = dict(original, **extra)
            self.save()
            self.request()
        self.assertFalse(self.seen or self.calls)

    def test_no_prefetch_or_implicit_authority(self):
        self.request(REMOTE_USER="", HTTP_REMOTE_USER="alice")
        self.request(REMOTE_USER="bob")
        self.request(REQUEST_METHOD="POST")
        self.request(QUERY_STRING="x=1")
        self.request(PATH_INFO=dev.PREFIX + "other")
        self.request(PATH_INFO=dev.PREFIX + "pkg/")
        self.request(CONTENT_LENGTH="5")
        self.path.chmod(0o644)
        self.request()
        self.save()
        self.clock += 120
        self.request()
        self.assertFalse(self.seen or self.calls)

    def test_one_resource_at_a_time(self):
        self.assertEqual(self.request(True), b"package")
        self.assertEqual(self.seen, ["artifacts"])
        self.assertEqual(self.calls, [{"Authorization": "Bearer PRIVATE-artifacts"}])
        self.spec.update(provider="bitwarden", record="repo", kind="gitlab")
        self.save()
        self.request(True)
        self.assertEqual(self.seen, ["artifacts", "repo"])
        self.assertEqual(self.calls[-1], {"PRIVATE-TOKEN": "PRIVATE-repo"})
        self.body = b"changed content"
        self.request()
        self.body = b"x" * (dev.LIMIT + 1)
        self.request()

    def test_no_implicit_provider_or_target(self):
        for value in ("http://example.org/file", "https://example.org/file#part",
                      "https://example.org/a/../b", "https://example.org/file\n"):
            self.spec.update(target=value)
            self.save()
            self.request()
        self.spec.update(target="https://example.org/file", provider="fixture")
        self.save()
        self.request()
        self.assertFalse(self.seen or self.calls)

    def test_number_only(self):
        del self.spec["sha256"]
        self.spec.update(kind="datadog", field=["results", 0, "samples"],
                         application_record="appkey")
        self.save()
        self.body = b'{"results":[{"samples":7,"message":"PRIVATE sample body"}]}'
        self.assertEqual(json.loads(self.request(True)), {"value": 7})
        self.assertEqual(self.calls, [{"DD-API-KEY": "PRIVATE-artifacts", "DD-APPLICATION-KEY": "PRIVATE-appkey"}])
        for bad in [b'"PRIVATE"', b"true", b"NaN", b"{}", b"1e999", b"null"]:
            self.body = b'{"results":[{"samples":' + bad + b'}]}'
            self.request()

    def test_revocation_during_lookup_or_get(self):
        def expire(root, p):
            self.clock += 300
            return "PRIVATE"
        self.lookup = expire
        self.request()
        self.assertFalse(self.calls)
        self.clock -= 300
        self.lookup = lambda root, p: "PRIVATE"

        def remove(*args):
            self.path.unlink()
            return self.body
        self.get = remove
        self.request()

    def test_failure_is_generic(self):
        def failed(*_):
            raise RuntimeError("PRIVATE")
        self.lookup = failed
        self.request()
        self.assertFalse(self.calls)

    @patch("deskvm_development.http.client.HTTPSConnection")
    def test_transport_is_one_fixed_read(self, https):
        self.get = dev.transfer
        conn = https.return_value
        response = conn.getresponse.return_value
        response.status = 302
        self.request()
        conn.request.assert_called_once_with("GET", "/pkg.tgz", headers={"Authorization": "Bearer PRIVATE-artifacts"})
        conn.close.assert_called_once()
        response.status = 200
        response.getheader.return_value = "identity"
        response.read.return_value = b"package"
        self.request(True)
        response.read.assert_called_once_with(dev.LIMIT + 1)

    @patch("deskvm_read_adapters.subprocess.run")
    def test_eks_status_uses_only_the_operator_profile(self, run):
        aws = self.root / "aws"
        aws.write_text("fixture")
        aws.chmod(0o700)
        del self.spec["sha256"], self.spec["record"]
        self.spec.update(provider="aws", profile="dev", cluster="blue", kind="eks",
                         field=["status", "readyReplicas"])
        self.save()
        run.return_value.stdout = b'{"status":{"token":"k8s-aws-v1.PRIVATE"}}'
        self.body = b'{"status":{"readyReplicas":2,"message":"PRIVATE"}}'
        self.assertEqual(json.loads(self.request(True)), {"value": 2})
        self.assertEqual(self.calls, [{"Authorization": "Bearer k8s-aws-v1.PRIVATE"}])
        self.assertFalse(self.seen)
        self.assertIn("--profile", run.call_args.args[0])
        self.assertEqual(run.call_args.kwargs["env"]["HOME"], str(self.root))


if __name__ == "__main__":
    unittest.main()
