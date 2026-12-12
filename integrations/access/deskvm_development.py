"""Operator-run development reads. Bind REMOTE_USER in a trusted WSGI server.
Only the administrator can write policy, configure providers or run this module.
"""
import argparse
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import re
import ssl
import stat
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

from deskvm_access import (PIN, check, decode, ident, private_file, provider_files,
                           resolve, unique_pairs, valid_record)

PREFIX = "/deskvm/v1/"
LIMIT = 4 * 1024 * 1024
FIXTURE = b"DeskVM development fixture\n"


def policy(root, alias, actor, now):
    check(ident(alias) and ident(actor) and root.is_absolute())
    info = root.lstat()
    check(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and not info.st_mode & 0o077)
    p = decode(private_file(root / (alias + ".json")).read_bytes())
    base = {"actors", "expires_at", "provider", "kind", "target"}
    kind = p["kind"]
    check(kind in {"gitlab", "jfrog", "bearer", "datadog", "eks", "fixture"})
    if kind in ("gitlab", "jfrog", "fixture"):
        base.add("sha256")
        check(PIN.fullmatch(p["sha256"]))
    else:
        base.add("field")
        check(isinstance(p["field"], list) and 1 <= len(p["field"]) <= 8 and
              all(ident(part) or (type(part) is int and 0 <= part < 1024) for part in p["field"]))
    if kind == "eks":
        base.update(["cluster", "profile"])
        check(p["provider"] == "aws" and ident(p["profile"]) and ident(p["cluster"]))
    else:
        base.add("record")
        if kind == "datadog":
            base.add("application_record")
            check(p["application_record"] != p["record"])
        for name in base & {"record", "application_record"}:
            check(valid_record(p[name]) if p["provider"] == "keeper" else ident(p[name]))
        check(p["provider"] in (("fixture",) if kind == "fixture" else ("bitwarden", "keeper")))
    check(set(p) == base)
    check(type(p["expires_at"]) is int and now < p["expires_at"] <= now + 90 * 86400)
    check(isinstance(p["actors"], list) and 1 <= len(p["actors"]) <= 100 and
          all(ident(a) for a in p["actors"]) and actor in p["actors"])
    if kind == "fixture":
        check(p["target"] == "fixture://sample")
    else:
        # No userinfo, redirects, fragments or client-selected path/query parameters.
        check(re.fullmatch(r"https://[a-z0-9.-]{1,253}/[A-Za-z0-9_./-]{1,1024}"
                           r"(?:\?[A-Za-z0-9_.-]+=[A-Za-z0-9_.-]+(?:&[A-Za-z0-9_.-]+=[A-Za-z0-9_.-]+)*)?",
                           p["target"]))
        url = urlsplit(p["target"])
        check("." in url.hostname and url.hostname.split(".")[-1].isalpha() and
              all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", s) for s in url.hostname.split(".")))
        check(not set(url.path.split("/")[1:]) & {"", ".", ".."})
    return p


def headers(root, p, lookup):
    def secret(key):
        value = lookup(root, {"provider": p["provider"], "record": p[key]})
        check(isinstance(value, str) and re.fullmatch(r"[!-~]{1,8192}", value))
        return value

    if p["kind"] == "eks":
        raw = subprocess.run([str(private_file(root / "aws", executable=True)),
                              "eks", "get-token", "--profile", p["profile"],
                              "--cluster-name", p["cluster"], "--output", "json"],
                             capture_output=True, check=True, timeout=10, stdin=subprocess.DEVNULL,
                             env={"HOME": str(root), "AWS_PAGER": "", "AWS_CLI_AUTO_PROMPT": "off"}).stdout
        token = decode(raw)["status"]["token"]
        check(re.fullmatch(r"k8s-aws-v1\.[A-Za-z0-9_-]{1,8192}", token))
        return {"Authorization": "Bearer " + token}
    value = secret("record")
    if p["kind"] == "gitlab":
        return {"PRIVATE-TOKEN": value}
    if p["kind"] == "datadog":
        return {"DD-API-KEY": value, "DD-APPLICATION-KEY": secret("application_record")}
    return {"Authorization": "Bearer " + value}


def transfer(root, p, auth):
    if p["kind"] == "fixture":
        return FIXTURE
    url = urlsplit(p["target"])
    context = ssl.create_default_context()
    if p["kind"] == "eks":
        context = ssl.create_default_context(cafile=str(private_file(root / (p["cluster"] + ".ca.pem"))))
    conn = http.client.HTTPSConnection(url.hostname, timeout=8, context=context)
    try:
        path = url.path + ("?" + url.query if url.query else "")
        conn.request("GET", path, headers=auth)
        response = conn.getresponse()
        check(response.status == 200 and response.getheader("Content-Encoding", "identity") == "identity")
        return response.read(LIMIT + 1)
    finally:
        conn.close()


def project(p, data):
    check(0 < len(data) <= LIMIT)
    if "sha256" in p:
        check(hashlib.sha256(data).hexdigest() == p["sha256"])
        return data
    value = json.loads(data, object_pairs_hook=unique_pairs)
    for part in p["field"]:
        check(isinstance(value, list if type(part) is int else dict))
        value = value[part]
    check(type(value) in (int, float) and math.isfinite(value) and abs(value) <= 2**53)
    return json.dumps({"value": value}, allow_nan=False).encode()


def application(root, *, lookup=resolve, get=transfer, clock=time.time):
    """No HTTP server or header-based authentication. Deny anonymous requests."""
    root = Path(root)

    def serve(env, start_response):
        actor, alias, outcome = env.get("REMOTE_USER"), "", "denied"
        try:
            path = env["PATH_INFO"]
            check(path.startswith(PREFIX) and env["REQUEST_METHOD"] == "GET" and not env.get("QUERY_STRING"))
            check(env.get("CONTENT_LENGTH", "") in ("", "0") and not env.get("HTTP_TRANSFER_ENCODING"))
            alias = path[len(PREFIX):]
            p = policy(root, alias, actor, clock())
            auth = headers(root, p, lookup)
            check(policy(root, alias, actor, clock()) == p)
            result = project(p, get(root, p, auth))
            check(policy(root, alias, actor, clock()) == p)
            outcome = "served"
        except Exception:
            # Do not include provider exceptions, upstream bodies, paths or request headers.
            result = b"Unavailable\n"
        try:
            event = {"at": int(clock()), "resource": alias if ident(alias) else None,
                     "actor": actor if ident(actor) else None, "outcome": outcome}
            fd = os.open(root / "reads.jsonl", os.O_APPEND | os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW, 0o600)
            with os.fdopen(fd, "ab", buffering=0) as log:
                line = (json.dumps(event) + "\n").encode()
                check(log.write(line) == len(line))
                os.fsync(log.fileno())
        except Exception:
            outcome, result = "denied", b"Unavailable\n"
        start_response("200 OK" if outcome == "served" else "403 Forbidden",
                       [("Content-Type", "application/octet-stream"), ("Cache-Control", "no-store"),
                        ("X-Content-Type-Options", "nosniff"), ("Content-Length", str(len(result)))])
        return [result]
    return serve


def sample(root):
    path = root / "sample.json"
    path.write_text(json.dumps(dict(actors=["tester"], expires_at=int(time.time()) + 600,
                                    kind="fixture", provider="fixture", record="demo",
                                    target="fixture://sample", sha256=hashlib.sha256(FIXTURE).hexdigest())))
    path.chmod(0o600)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("demo")
    pre = sub.add_parser("preflight")
    pre.add_argument("root", type=Path)
    pre.add_argument("resource")
    pre.add_argument("actor")
    args = parser.parse_args()
    if args.action == "demo":
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sample(root)
            app = application(root)
            for actor, expected in [("tester", "200 OK"), ("other", "403 Forbidden")]:
                status = []
                app({"REMOTE_USER": actor, "PATH_INFO": PREFIX + "sample", "REQUEST_METHOD": "GET"},
                    lambda code, _: status.append(code))
                check(status == [expected])
            print((root / "reads.jsonl").read_text().strip())
        return
    p = policy(args.root, args.resource, args.actor, time.time())
    if p["kind"] == "eks":
        private_file(args.root / "aws", executable=True)
        private_file(args.root / (p["cluster"] + ".ca.pem"))
    else:
        provider_files(args.root, p["provider"])
    print("Policy and provider files checked. No lookup or upstream request made.")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        raise SystemExit("Development read unavailable. Check operator policy and private files.")
