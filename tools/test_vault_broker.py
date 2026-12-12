"""Local policy checks only. No VM, network, secrets or provider accounts."""
import gzip
import http.client
import io
import json
from pathlib import Path
import sys
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "guest/personal-vault"))
import broker


class Reply:
    def __init__(self, data):
        self.data = data

    def makefile(self, mode):
        return io.BytesIO(self.data)


class VaultReads(unittest.TestCase):
    def setUp(self):
        self.config = dict(scope="f"*64, expires=int(time.time())+300, rules={
            "registry": [dict(index=2, connect=["example.org"], brokered=dict(auth="bearer"))],
            "other": [dict(index=1, connect=["example.org"], brokered=None)]})
        self.request = dict(scope=self.config["scope"], alias="registry", expires=int(time.time())+70,
                            index=2, nonce="c"*32, read="/@scope%2Fpackage")
        self.selected = {"registry": Mock(), "other": Mock()}

    def test_same_workload_and_new_grant(self):
        seen = set()
        self.assertEqual(broker.authorize(self.request,self.config,self.selected,seen)[0],"example.org")
        with self.assertRaises(ValueError):
            broker.authorize(self.request,self.config,self.selected,seen)
        broker.authorize(dict(self.request,nonce="e"*32),self.config,self.selected,seen)

    def test_unavailable_or_stale_no_connection_or_lookup(self):
        client = Mock()
        with patch.object(broker.socket,"socket") as connect:
            for change in ({"scope":"d"*64}, {"expires":0}, {"expires":int(time.time())+600},
                           {"index":1}, {"alias":"other","index":1}, {"alias":"missing"},
                           {"read":"//"}, {"read":"/a?b"}, {"read":"/@scope%2F.."}, {"method":"POST"},
                           {"recipient":"f"*64}, {"nonce":"wrong"}, {"service":"other.example.org"}):
                with self.assertRaises(ValueError):
                    broker.read(client,self.selected,dict(self.request,**change),self.config,set(),lambda:True)
            with self.assertRaises(ValueError):
                broker.read(client,self.selected,self.request,self.config,set(),lambda:False)
            connect.assert_not_called()
            client.resolve.assert_not_called()

    def test_untrusted_transport_no_lookup(self):
        client = Mock()
        with patch.object(broker.ssl, "create_default_context", side_effect=ValueError()):
            with self.assertRaises(ValueError):
                broker.read(client,self.selected,self.request,self.config,set(),lambda:True)
        client.resolve.assert_not_called()

    def test_response_is_data_only(self):
        def read(body=b"safe", status=200, headers=b""):
            msg = f"HTTP/1.1 {status} test\r\nContent-Length: {len(body)}\r\n".encode()
            with http.client.HTTPResponse(Reply(msg+headers+b"\r\n"+body)) as response:
                response.begin()
                return broker.response(response,"demo-only","Bearer demo-only")
        self.assertEqual(read(headers=b"Set-Cookie: abc\r\n"), b"safe")
        self.assertEqual(read(b'{"safe":1}'),b'{"safe":1}')
        with self.assertRaises(ValueError):
            read(status=302)
        for headers in (b"Location: https://example.org/\r\n", b"Content-Type: text/html\r\n",
                        b"Content-Encoding: gzip\r\n",b"Content-Length: 4\r\n"):
            with self.assertRaises(ValueError):
                read(headers=headers)
        for data in (b"demo-only",br'{"v":"demo\u002donly"}',gzip.compress(b"demo-only"),b"x"*(broker.LIMIT+1)):
            with self.assertRaises(ValueError):
                read(data)

    def test_only_reviewed_authentication(self):
        for auth in ("bearer", "api_key", "basic"):
            rule = dict(auth=auth, username="fixture")
            self.assertIn(broker.header(rule,"example")[0], ("Authorization","X-API-Key"))
            with self.assertRaises(ValueError):
                broker.header(rule,"line\nbreak")
        with self.assertRaises(ValueError):
            broker.header({"auth":"unknown"},"example")


if __name__ == "__main__":
    unittest.main()
