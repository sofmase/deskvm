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
import stat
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


def valid_record(value):
    # Keeper UIDs use the full URL-safe alphabet, including a leading '-' or '_'.
    return isinstance(value, str) and re.fullmatch(r'[A-Za-z0-9_-]{1,64}', value)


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
    check(ident(p["name"]) and ident(p["owner"]) and valid_record(p["record"]))
    if p["provider"] != "keeper":
        check(ident(p["record"]))
    check(type(p["version"]) is int and 1 <= p["version"] < 2**31)
    check(PIN.fullmatch(p["template_sha256"]))
    check(type(p["ttl_seconds"]) is int and 1 <= p["ttl_seconds"] <= 900)
    check(type(p["expires_at"]) is int and now < p["expires_at"] <= now + 86400 * 90)
    check(p["provider"] in ("fixture", "keeper", "bitwarden"))
    if p["provider"] == "fixture":
        check(p["target"] == "fixture://health")
    else:
        check(re.fullmatch(r'https://[a-zA-Z0-9.-]{1,253}/[a-zA-Z0-9_./-]{0,240}', p["target"]))
        url = urllib.parse.urlsplit(p["target"])
        check(".." not in p["target"] and "." in url.hostname and not url.path.startswith("//"))
        check(all(re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?", part)
                  for part in url.hostname.split(".")))
        check(url.hostname.split(".")[-1].isalpha() and "." not in url.path.split("/"))
    grants = p["grants"]
    check(isinstance(grants, dict) and 1 <= len(grants) <= 100 and p["owner"] not in grants)
    for actor, grant in grants.items():
        check(ident(actor) and isinstance(grant, dict))
        check(set(grant) in ({"mode"}, {"mode", "on_behalf_of"},
                             {"mode", "on_behalf_of", "require_consent"}))
        if "require_consent" in grant:
            check(type(grant["require_consent"]) is bool)
        check(grant["mode"] in ("direct", "approval"))
        if "on_behalf_of" in grant:
            person = grant["on_behalf_of"]
            check(grant["mode"] == "approval" and person in grants and
                  "on_behalf_of" not in grants[person])


def private_file(path, executable=False):
    info = path.lstat()
    check(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid())
    check(not info.st_mode & (0o022 if executable else 0o077))
    check(info.st_size > 0)
    if executable:
        check(info.st_mode & stat.S_IXUSR)
    else:
        check(info.st_size <= 1024 * 1024)
    return path


def provider_files(root, provider):
    if provider == "keeper":
        private_file(root / "ksm-config.json")
    elif provider == "bitwarden":
        private_file(root / "bws", executable=True)
        private_file(root / "bws-token")
    else:
        check(provider == "fixture")


def resolve(root, p):
    """Use only service-owned configuration. Never return this value to a client."""
    record = p["record"]
    provider_files(root, p["provider"])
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
    access = (root / "bws-token").read_text().strip()
    check(re.fullmatch(r'[!-~]{1,8192}', access))
    env = {"BWS_ACCESS_TOKEN": access, "HOME": str(root)}
    raw = subprocess.run([str(root / "bws"), "secret", "get", record],
                         env=env, capture_output=True, timeout=12, check=True).stdout
    check(len(raw) <= 1024 * 1024)
    value = json.loads(raw, object_pairs_hook=unique_pairs)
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
        check(not self.root.is_symlink() and info.st_uid == os.geteuid() and not info.st_mode & 0o077)
        for filename in ("access.sqlite", "rotation.key"):
            check(not (self.root / filename).is_symlink())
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
          CREATE INDEX IF NOT EXISTS request_order ON requests(start DESC, id DESC);
          CREATE INDEX IF NOT EXISTS request_events ON events(request, id);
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
        key = private_file(self.root / "rotation.key").read_bytes()
        check(len(key) == 32)
        return token, hmac.new(key, token.encode(), hashlib.sha256).hexdigest()

    def review_policy(self, p):
        validate(p, int(self.clock()))
        old = self.db.execute("SELECT version,policy FROM bindings WHERE name=?", (p["name"],)).fetchone()
        check(old is None or old["version"] < p["version"])
        if old:
            # A known share must never silently start using another record or destination.
            previous = json.loads(old["policy"])
            check(all(previous[k] == p[k] for k in ("record", "target", "provider")))

    def publish(self, p):
        with self.transaction():
            self.review_policy(p)
            if not (self.root / "rotation.key").exists():
                check(not self.db.execute("SELECT 1 FROM bindings LIMIT 1").fetchone())
                with os.fdopen(os.open(self.root / "rotation.key", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
                    out.write(secrets.token_bytes(32))
                    out.flush()
                    os.fsync(out.fileno())
            _, tag = self.secret(p)
            validate(p, int(self.clock()))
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
                      AND state IN ('consent_required','pending','approved','claimed')""", (name, exclude)).fetchall()
        for item in pending:
            # A previous process may have sent a claimed read before losing the result.
            self.state(item, p, "unknown" if item["state"] == "claimed" else "revoked", actor)

    def binding(self, name):
        row = self.db.execute("SELECT * FROM bindings WHERE active=1 AND name=?", (name,)).fetchone()
        check(row is not None)
        return json.loads(row["policy"]), row["tag"]

    def revoke(self, name, owner=None, version=None):
        with self.transaction():
            p, _ = self.binding(name)
            check(owner is None or p["owner"] == owner)
            check(version is None or (type(version) is int and version == p["version"]))
            self.db.execute("UPDATE bindings SET active=0 WHERE name=?", (name,))
            self.cancel(name, owner or "admin")
            self.event(owner or "admin", "revoked", p)
            return {"state": "revoked", "share": name, "version": p["version"]}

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

    def consent_queue(self, actor, msg):
        # A dedicated employee key can see only that person's pending delegations.
        check(set(msg) == {"op", "view", "offset"} and msg["view"] == "consent")
        offset = msg["offset"]
        check(type(offset) is int and 0 <= offset <= 1000000)
        now = int(self.clock())
        rows = self.db.execute("""SELECT r.*, b.policy FROM requests r JOIN bindings b
             ON r.name=b.name AND r.version=b.version WHERE b.active=1 AND r.state='consent_required'
             AND r.start<=? AND r.expiry>? ORDER BY r.start DESC, r.id DESC""", (now, now))
        items = []
        for row in rows:
            p = json.loads(row["policy"])
            grant = p["grants"][row["actor"]]
            if grant.get("on_behalf_of") != actor or not grant.get("require_consent"):
                continue
            if offset:
                offset -= 1
                continue
            if len(items) == 6:
                return {"items": items, "can_request": False, "more": True}
            item = self.describe(row, p)
            item["started_at"] = row["start"]
            # The record ID and provider are for the record owner only.
            items.append(item)
        return {"items": items, "can_request": False, "more": False}

    def console(self, actor, pin, msg):
        """Page through only this owner's or this requester's current policy revision."""
        owner = pin == "owner"
        check(set(msg) == ({"op", "view", "offset"} if owner else {"op", "view", "offset", "share"}))
        view, offset = msg["view"], msg["offset"]
        check(type(offset) is int and 0 <= offset <= 1000000)
        check(view in ("inbox", "shares", "history") if owner else view == "history")
        now = int(self.clock())
        can_request = False
        if not owner:
            check(ident(msg["share"]))
            p, _ = self.binding(msg["share"])
            check(pin == p["template_sha256"] and actor in p["grants"])
            can_request = now < p["expires_at"]
        if view == "shares":
            rows = self.db.execute("SELECT policy FROM bindings WHERE active=1 ORDER BY name")
        else:
            query = """SELECT r.*, b.policy FROM requests r JOIN bindings b
                       ON r.name=b.name AND r.version=b.version WHERE b.active=1"""
            params = ()
            if not owner:
                query += " AND r.actor=? AND r.name=?"
                params = (actor, msg["share"])
            if view == "inbox":
                query += " AND r.state='pending' AND r.start<=? AND r.expiry>?"
                params = (now, now)
            rows = self.db.execute(query + " ORDER BY r.start DESC, r.id DESC", params)
        items = []
        for row in rows:
            p = json.loads(row["policy"])
            if owner and p["owner"] != actor:
                continue
            if not owner and (p["template_sha256"] != pin or actor not in p["grants"]):
                continue
            if offset:
                offset -= 1
                continue
            if len(items) == 6:
                return {"items": items, "can_request": can_request, "more": True}
            if view == "shares":
                item = dict(share=p["name"], version=p["version"], expires_at=p["expires_at"],
                            operation="health", target=p["target"], template_sha256=p["template_sha256"],
                            state="active" if now < p["expires_at"] else "expired")
            else:
                item = self.describe(row, p)
                if row["state"] in ("approved", "pending", "consent_required") and not row["start"] <= now < row["expiry"]:
                    item["state"] = "expired"
                item["started_at"] = row["start"]
                decision = self.db.execute("""SELECT actor, at FROM events WHERE request=?
                          AND event IN ('approved','denied') ORDER BY id DESC LIMIT 1""",
                                           (row["id"],)).fetchone()
                if owner and decision:
                    item.update(decided_by=decision["actor"], decided_at=decision["at"])
            if owner:
                item.update(record=p["record"], provider=p["provider"])
            else:
                # A requester already knows their share. Withhold the actual target and record.
                del item["target"]
            items.append(item)
        return {"items": items, "can_request": can_request, "more": False}

    def rpc(self, actor, pin, msg):
        """actor and pin come from a forced command, never from the client's request."""
        check(ident(actor))
        try:
            check(isinstance(msg, dict))
            op = msg["op"]
            if pin == "consent":
                if op == "console":
                    return self.consent_queue(actor, msg)
                check(op in ("consent", "decline"))
            elif pin == "owner":
                if op == "console":
                    return self.console(actor, pin, msg)
                if op == "revoke" and set(msg) == {"op", "share", "version"}:
                    check(type(msg["version"]) is int and ident(msg["share"]))
                    return self.revoke(msg["share"], actor, msg["version"])
                if op == "pending" and set(msg) == {"op"}:
                    return self.pending(actor)
                check(op in ("approve", "deny"))
            else:
                check(PIN.fullmatch(pin) and msg.get("template") == pin)
                msg = dict(msg)
                del msg["template"]
                if op == "console":
                    return self.console(actor, pin, msg)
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
            if p["grants"][actor].get("require_consent"):
                state = "consent_required"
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
        if pin == "consent":
            grant = p["grants"][row["actor"]]
            check(grant.get("require_consent") and grant.get("on_behalf_of") == actor)
        elif pin == "owner":
            check(actor == p["owner"])
        else:
            check(actor == row["actor"] and pin == p["template_sha256"])
        return row, p, tag

    def transition(self, actor, pin, op, key):
        with self.transaction():
            row, p, _ = self.current(key, actor, pin)
            now = int(self.clock())
            if row["state"] in ("pending", "approved", "consent_required") and not row["start"] <= now < row["expiry"]:
                self.state(row, p, "expired", actor)
                return {"state": "expired", "request": key}
            if op in ("consent", "decline"):
                check(pin == "consent" and row["state"] == "consent_required")
                state = "pending" if op == "consent" else "denied"
                self.event(actor, "consented" if op == "consent" else "declined", p, key, row["actor"])
                self.state(row, p, state, actor)
                return {"request": key, "state": state}
            if op == "status":
                return {"request": key, "state": row["state"], "expires_at": row["expiry"]}
            if op in ("approve", "deny"):
                check(row["state"] == "pending")
                state = "approved" if op == "approve" else "denied"
                self.state(row, p, state, actor)
                return {"state": state, "request": key}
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
    review = sub.add_parser("preflight", help="validate policy and service files without contacting the target")
    review.add_argument("policy", type=Path)
    review.add_argument("--read-record", action="store_true", help="also verify staging vault lookup")
    sub.add_parser("revoke").add_argument("share")
    sub.add_parser("audit")
    serve = sub.add_parser("serve")
    serve.add_argument("actor")
    serve.add_argument("scope", help="reviewed template SHA-256, consent or owner")
    args = parser.parse_args()
    if args.op == "demo":
        demo()
        return
    if args.op == "example":
        check(PIN.fullmatch(args.pin))
        print(json.dumps(demo_policy(args.pin), indent=2))
        return
    broker = Broker(args.root)
    if args.op == "preflight":
        with args.policy.open("rb") as file:
            p = decode(file.read(MAX_INPUT + 1))
        broker.review_policy(p)
        provider_files(broker.root, p["provider"])
        if args.read_record:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                token = resolve(broker.root, p)
                check(isinstance(token, str) and re.fullmatch(r'[!-~]{1,8192}', token))
                del token
        result = {"provider": p["provider"], "policy": "valid", "files": "ready",
                  "lookup": "verified" if args.read_record else "skipped", "published": False}
    elif args.op == "publish":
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
