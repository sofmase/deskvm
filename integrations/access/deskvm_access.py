#!/usr/bin/env python3
"""Customer-run, one-record health checks. Run behind a forced SSH command.
Only the service administrator may run this script directly or change its files.
"""
import argparse
import contextlib
import hashlib
import hmac
import http.client
import io
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.parse

MAX_INPUT = 16384
LABEL = re.compile(r'[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}')
PIN = re.compile(r'[0-9a-f]{64}')
REQUEST_ID = re.compile(r'[0-9a-f]{32}')


class Denied(Exception):
    pass


def check(ok):
    if not ok:
        raise Denied()


def ident(value):
    return isinstance(value, str) and LABEL.fullmatch(value) is not None


def unique_pairs(pairs):
    result = dict(pairs)
    check(len(pairs) == len(result))
    return result


def decode(data):
    check(len(data) <= MAX_INPUT)
    return json.loads(data, object_pairs_hook=unique_pairs)


def validate(p, now):
    check(isinstance(p, dict) and set(p) == {
        "name", "owner", "provider", "record", "target", "template_sha256",
        "grants", "expires_at", "ttl_seconds", "version"})
    check(all(ident(p[k]) for k in ("name", "record", "owner")))
    check(type(p["version"]) is int and 1 <= p["version"] < 2**31)
    check(PIN.fullmatch(p["template_sha256"]))
    check(type(p["ttl_seconds"]) is int and 1 <= p["ttl_seconds"] <= 900)
    check(type(p["expires_at"]) is int and now < p["expires_at"] <= now + 86400 * 90)
    check(p["provider"] in ("fixture", "keeper", "bitwarden"))
    if p["provider"] == "fixture":
        check(p["target"] == "fixture://health")
    else:
        check(re.fullmatch(r'https://[a-zA-Z0-9.-]{1,253}/[a-zA-Z0-9_./-]{0,240}', p["target"]))
        check(".." not in p["target"] and "." in urllib.parse.urlsplit(p["target"]).hostname)
    grants = p["grants"]
    check(isinstance(grants, dict) and 1 <= len(grants) <= 100 and p["owner"] not in grants)
    for actor, grant in grants.items():
        check(ident(actor) and isinstance(grant, dict))
        check(set(grant) == {"mode"} or set(grant) == {"mode", "on_behalf_of"})
        check(grant["mode"] in ("direct", "approval"))
        if "on_behalf_of" in grant:
            person = grant["on_behalf_of"]
            check(grant["mode"] == "approval" and person in grants and
                  "on_behalf_of" not in grants[person])


def resolve(root, p):
    """Use only service-owned configuration. Never return this value to a client."""
    record = p["record"]
    if p["provider"] == "fixture":
        return "synthetic-" + record
    if p["provider"] == "keeper":
        from keeper_secrets_manager_core import SecretsManager
        from keeper_secrets_manager_core.storage import FileKeyValueStorage
        client = SecretsManager(config=FileKeyValueStorage(str(root / "ksm-config.json")))
        rows = client.get_secrets(uids=[record])
        check(len(rows) == 1 and rows[0].uid == record)
        return rows[0].field("password", single=True)
    check(p["provider"] == "bitwarden")
    env = {"BWS_ACCESS_TOKEN": (root / "bws-token").read_text().strip(), "HOME": str(root)}
    raw = subprocess.run([str(root / "bws"), "secret", "get", record],
                         env=env, capture_output=True, timeout=12, check=True).stdout
    value = json.loads(raw)
    check(value["id"] == record)
    return value["value"]


def health(p, token):
    if p["provider"] == "fixture":
        return True
    target = urllib.parse.urlsplit(p["target"])
    conn = http.client.HTTPSConnection(target.hostname, timeout=6, context=ssl.create_default_context())
    try:
        # The endpoint, method and output are fixed by the administrator. No redirect or body.
        conn.request("GET", target.path, headers={"Authorization": "Bearer " + token})
        response = conn.getresponse()
        return 200 <= response.status < 300
    finally:
        conn.close()


class Broker:
    def __init__(self, root, clock=time.time, read=resolve, execute=health):
        self.root, self.clock = Path(root), clock
        self.read, self.execute = read, execute
        self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
        info = self.root.stat()
        check(info.st_uid == os.geteuid() and not info.st_mode & 0o077)
        self.db = sqlite3.connect(str(self.root / "access.sqlite"), isolation_level=None, timeout=15)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
          PRAGMA synchronous=FULL;
          CREATE TABLE IF NOT EXISTS bindings (
             name TEXT PRIMARY KEY, version INTEGER, policy TEXT, tag TEXT, active INTEGER);
          CREATE TABLE IF NOT EXISTS requests (
             id TEXT PRIMARY KEY, name TEXT, version INTEGER, actor TEXT,
             state TEXT, start INTEGER, expiry INTEGER);
          CREATE TABLE IF NOT EXISTS events (
             id INTEGER PRIMARY KEY, at INTEGER, actor TEXT, event TEXT, name TEXT,
             version INTEGER, request TEXT, subject TEXT, delegated_by TEXT, target TEXT, record TEXT);
        """)

    @contextlib.contextmanager
    def transaction(self):
        self.db.execute("BEGIN IMMEDIATE")
        try:
            yield
        except Exception:
            self.db.rollback()
            raise
        else:
            self.db.commit()

    def event(self, actor, action, p=None, key=None, subject=None):
        p = p or {}
        delegator = p.get("grants", {}).get(subject, {}).get("on_behalf_of")
        self.db.execute("INSERT INTO events VALUES(NULL,?,?,?,?,?,?,?,?,?,?)",
                        (int(self.clock()), actor, action, p.get("name"), p.get("version"),
                         key, subject, delegator, p.get("target"), p.get("record")))

    def secret(self, p):
        # The provider must never write to the SSH response stream.
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            token = self.read(self.root, p)
        check(isinstance(token, str) and re.fullmatch(r'[!-~]{1,8192}', token))
        # Keep the rotation check separate from the database and its audit export.
        key = (self.root / "rotation.key").read_bytes()
        check(len(key) == 32)
        return token, hmac.new(key, token.encode(), hashlib.sha256).hexdigest()

    def publish(self, p):
        validate(p, int(self.clock()))
        with self.transaction():
            old = self.db.execute("SELECT version FROM bindings WHERE name=?", (p["name"],)).fetchone()
            check(old is None or old["version"] < p["version"])
            if not (self.root / "rotation.key").exists():
                check(not self.db.execute("SELECT 1 FROM bindings LIMIT 1").fetchone())
                with (self.root / "rotation.key").open("xb") as out:
                    out.write(secrets.token_bytes(32))
            _, tag = self.secret(p)
            self.cancel(p["name"])
            self.db.execute("INSERT OR REPLACE INTO bindings VALUES(?,?,?,?,1)",
                            (p["name"], p["version"], json.dumps(p), tag))
            self.event("admin", "published", p)
            return {"share": p["name"], "version": p["version"]}

    def cancel(self, name, actor="admin", exclude=""):
        row = self.db.execute("SELECT policy FROM bindings WHERE name=?", (name,)).fetchone()
        if row is None:
            return
        p = json.loads(row["policy"])
        pending = self.db.execute("""SELECT * FROM requests WHERE name=? AND id<>?
                      AND state IN ('pending','approved','claimed')""", (name, exclude)).fetchall()
        for item in pending:
            self.state(item, p, "revoked", actor)

    def binding(self, name):
        row = self.db.execute("SELECT * FROM bindings WHERE active=1 AND name=?", (name,)).fetchone()
        check(row is not None)
        return json.loads(row["policy"]), row["tag"]

    def revoke(self, name, owner=None):
        with self.transaction():
            p, _ = self.binding(name)
            check(owner is None or p["owner"] == owner)
            self.db.execute("UPDATE bindings SET active=0 WHERE name=?", (name,))
            self.cancel(name, owner or "admin")
            self.event(owner or "admin", "revoked", p)
            return {"state": "revoked"}

    def audit(self):
        for row in self.db.execute("SELECT * FROM events ORDER BY id"):
            yield dict(row)

    @staticmethod
    def describe(row, p):
        return {"request": row["id"], "share": row["name"], "version": row["version"],
                "actor": row["actor"], "state": row["state"], "expires_at": row["expiry"],
                "on_behalf_of": p["grants"][row["actor"]].get("on_behalf_of"),
                "target": p["target"], "operation": "health", "template_sha256": p["template_sha256"]}

    def pending(self, actor):
        now = int(self.clock())
        rows = self.db.execute("""SELECT r.*, b.policy FROM requests r JOIN bindings b
          ON r.name=b.name AND r.version=b.version WHERE b.active=1 AND r.state='pending'
          AND r.start<=? AND r.expiry>? ORDER BY r.start""", (now, now))
        result = []
        for row in rows:
            p = json.loads(row["policy"])
            if actor == p["owner"]:
                result.append(dict(self.describe(row, p), record=p["record"], provider=p["provider"]))
                if len(result) == 25:
                    break
        return result

    def rpc(self, actor, pin, msg):
        """actor and pin come from a forced command, never from the client's request."""
        check(ident(actor))
        try:
            check(isinstance(msg, dict))
            op = msg["op"]
            if pin == "owner":
                if op == "pending" and set(msg) == {"op"}:
                    return self.pending(actor)
                if op == "revoke" and set(msg) == {"op", "share"}:
                    return self.revoke(msg["share"], actor)
                check(op in ("approve", "deny"))
            else:
                check(PIN.fullmatch(pin) and msg.get("template") == pin)
                msg = dict(msg)
                del msg["template"]
                if op == "request" and set(msg) == {"op", "share"}:
                    return self.request(actor, pin, msg["share"])
                check(op in ("status", "use"))
            check(set(msg) == {"op", "request"} and REQUEST_ID.fullmatch(msg["request"]))
            return self.transition(actor, pin, op, msg["request"])
        except Exception:
            # Only an opaque request ID may enter the audit from an untrusted payload.
            key = msg.get("request") if isinstance(msg, dict) else None
            if not isinstance(key, str) or not REQUEST_ID.fullmatch(key):
                key = None
            self.event(actor, "rejected", key=key)
            raise Denied() from None

    def request(self, actor, pin, name):
        check(ident(name))
        with self.transaction():
            p, _ = self.binding(name)
            now = int(self.clock())
            validate(p, now)
            check(p["template_sha256"] == pin and actor in p["grants"])
            state = "approved" if p["grants"][actor]["mode"] == "direct" else "pending"
            key = secrets.token_hex(16)
            expiry = min(p["expires_at"], now + p["ttl_seconds"])
            self.db.execute("INSERT INTO requests VALUES(?,?,?,?,?,?,?)",
                            (key, name, p["version"], actor, state, now, expiry))
            self.event(actor, "requested", p, key, actor)
            if state == "approved":
                self.event("policy", "approved", p, key, actor)
            return {"request": key, "state": state, "expires_at": expiry}

    def current(self, key, actor, pin):
        row = self.db.execute("SELECT * FROM requests WHERE id=?", (key,)).fetchone()
        check(row is not None)
        p, tag = self.binding(row["name"])
        check(p["version"] == row["version"] and row["actor"] in p["grants"])
        if pin == "owner":
            check(actor == p["owner"])
        else:
            check(actor == row["actor"] and pin == p["template_sha256"])
        return row, p, tag

    def transition(self, actor, pin, op, key):
        with self.transaction():
            row, p, _ = self.current(key, actor, pin)
            now = int(self.clock())
            if row["state"] in ("pending", "approved") and not row["start"] <= now < row["expiry"]:
                self.state(row, p, "expired", actor)
                return {"state": "expired", "request": key}
            if op == "status":
                return {"request": key, "state": row["state"], "expires_at": row["expiry"]}
            if op in ("approve", "deny"):
                check(row["state"] == "pending")
                state = "approved" if op == "approve" else "denied"
                self.state(row, p, state, actor)
                return {"state": state}
            check(op == "use" and row["state"] == "approved")
            # Commit the claim before I/O. A crash can leave an unknown outcome, never a replay.
            self.state(row, p, "claimed", actor)
        return self.dispatch(actor, pin, key)

    def state(self, row, p, state, actor):
        self.db.execute("UPDATE requests SET state=? WHERE id=?", (state, row["id"]))
        self.event(actor, state, p, row["id"], row["actor"])

    def dispatch(self, actor, pin, key):
        # Load the record outside the write transaction so slow vault reads do not block revocation.
        row, p, _ = self.current(key, actor, pin)
        try:
            token, actual = self.secret(p)
        except Exception:
            actual = token = None
        with self.transaction():
            row, p, expected = self.current(key, actor, pin)
            check(row["state"] == "claimed")
            now = int(self.clock())
            if not row["start"] <= now < row["expiry"]:
                state = "expired"
            elif token is None:
                state = "unavailable"
            elif not hmac.compare_digest(expected, actual):
                state = "rotated"
                self.cancel(p["name"], "policy", exclude=key)
                self.db.execute("UPDATE bindings SET active=0 WHERE name=?", (p["name"],))
            else:
                # Serialize the last policy check and outbound read with revocation.
                try:
                    ok = self.execute(p, token)
                    check(type(ok) is bool)
                    state = "healthy" if ok else "unhealthy"
                except Exception:
                    state = "unknown"
            self.state(row, p, state, actor)
            return {"state": state, "request": key}

def demo_policy(pin):
    return {"name": "staging", "record": "monitor-v1", "version": 1,
            "owner": "alex", "provider": "fixture", "target": "fixture://health",
            "template_sha256": pin, "ttl_seconds": 300, "expires_at": int(time.time()) + 3600,
            "grants": {"maya": {"mode": "direct"},
                       "maya-agent": {"mode": "approval", "on_behalf_of": "maya"}}}


def demo():
    with tempfile.TemporaryDirectory() as name:
        broker = Broker(name)
        pin = "a" * 64
        broker.publish(demo_policy(pin))
        for actor in ["maya", "maya-agent"]:
            item = broker.rpc(actor, pin, {"template": pin, "op": "request", "share": "staging"})
            if item["state"] == "pending":
                broker.rpc("alex", "owner", {"op": "approve", "request": item["request"]})
            broker.rpc(actor, pin, {"template": pin, "op": "use", "request": item["request"]})
        broker.revoke("staging", "alex")
        for event in broker.audit():
            print(json.dumps(event))
        broker.db.close()


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.home() / ".deskvm-access")
    sub = parser.add_subparsers(dest="op", required=True)
    sub.add_parser("demo")
    sub.add_parser("example").add_argument("pin")
    sub.add_parser("publish").add_argument("policy", type=Path)
    sub.add_parser("revoke").add_argument("share")
    sub.add_parser("audit")
    serve = sub.add_parser("serve")
    serve.add_argument("actor")
    serve.add_argument("scope", help="reviewed template SHA-256 or owner")
    args = parser.parse_args()
    if args.op == "demo":
        demo()
        return
    if args.op == "example":
        check(PIN.fullmatch(args.pin))
        print(json.dumps(demo_policy(args.pin), indent=2))
        return
    broker = Broker(args.root)
    if args.op == "publish":
        result = broker.publish(decode(args.policy.read_bytes()))
    elif args.op == "revoke":
        result = broker.revoke(args.share)
    elif args.op == "audit":
        for event in broker.audit():
            print(json.dumps(event))
        return
    else:
        # Ignore SSH_ORIGINAL_COMMAND entirely. Input is one bounded JSON line.
        data = sys.stdin.buffer.readline(MAX_INPUT + 1)
        check(data.endswith(b"\n"))
        result = broker.rpc(args.actor, args.scope, decode(data))
    print(json.dumps(result, separators=(",", ":")))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        # Never expose a provider exception or the supplied policy on the wire.
        print('{"error":"Access denied or unavailable"}')
        sys.exit(1)
