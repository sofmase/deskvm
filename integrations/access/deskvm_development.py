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
import tempfile
import time
from urllib.parse import urlsplit

from deskvm_access import PIN, check, decode, ident, private_file, resolve, unique_pairs, valid_record
from deskvm_read_adapters import check_source, compatibility_sources, installed_sources, legacy

PREFIX = "/deskvm/v1/"
LIMIT = 4 * 1024 * 1024
FIXTURE = b"DeskVM development fixture\n"


def validate_headers(items, sources, old):
    check(isinstance(items, list) and 1 <= len(items) <= 4)
    names = set()
    refs = set()
    for item in items:
        check(isinstance(item, dict) and set(item) == {"name", "style", "source", "record"})
        name = item["name"]
        check(isinstance(name, str) and re.fullmatch(r"[A-Za-z][A-Za-z0-9-]{0,63}", name))
        key = name.lower()
        # Credential headers cannot change routing, request framing, proxy
        # identity, cookies, response representation or HTTP methods.
        check(key not in {"host", "content-length", "connection", "te", "transfer-encoding",
                          "expect", "upgrade", "trailer", "cookie", "forwarded", "via", "range",
                          "user-agent", "accept", "referer", "origin", "keep-alive", "authorization-info"})
        check(not key.startswith(("proxy-", "content-", "accept-", "x-forwarded-", "x-http-",
                                  "x-original-", "x-rewrite-", "sec-", "if-")))
        check(key not in names and item["style"] in {"raw", "bearer"})
        names.add(key)
        source, record = item["source"], item["record"]
        if old and source in ("_cluster", "fixture"):
            continue
        check(ident(source) and source in sources and callable(sources[source]))
        check(valid_record(record) and (source, record) not in refs)
        refs.add((source, record))


def policy(root, alias, actor, now, sources=None):
    check(ident(alias) and ident(actor) and root.is_absolute())
    info = root.lstat()
    check(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and not info.st_mode & 0o077)
    raw = decode(private_file(root / (alias + ".json")).read_bytes())
    check(isinstance(raw, dict))
    if raw.get("mode") == "direct":
        check(type(raw["version"]) is int and raw["version"] == 3)
        check(set(raw) == {"mode", "version", "source", "record", "actors", "expires_at"})
        check(type(raw["expires_at"]) is int and now < raw["expires_at"] <= now + 90 * 86400)
        check(isinstance(raw["actors"], list) and 1 <= len(raw["actors"]) <= 100
              and all(ident(a) for a in raw["actors"]) and actor in raw["actors"])
        registry = installed_sources() if sources is None else sources
        check(ident(raw["source"]) and callable(registry.get(raw["source"])) and valid_record(raw["record"]))
        return raw
    old = "version" not in raw
    p = legacy(raw) if old else raw
    if not old:
        check(type(p["version"]) is int and p["version"] == 2)
        check(set(p) == {"version", "actors", "expires_at", "target", "headers", "output"})
    validate_headers(p["headers"], installed_sources() if sources is None else sources, old)
    output = p["output"]
    check(isinstance(output, dict))
    if set(output) == {"sha256"}:
        check(PIN.fullmatch(output["sha256"]))
    else:
        check(set(output) == {"field"})
        parts = output["field"]
        check(isinstance(parts, list) and 1 <= len(parts) <= 8 and
              all(ident(part) or (type(part) is int and 0 <= part < 1024) for part in parts))
    check(type(p["expires_at"]) is int and now < p["expires_at"] <= now + 90 * 86400)
    check(isinstance(p["actors"], list) and 1 <= len(p["actors"]) <= 100 and
          all(ident(a) for a in p["actors"]) and actor in p["actors"])
    if not (old and raw.get("provider") == "fixture"):
        # No userinfo, redirects, fragments or client-selected path/query parameters.
        check(re.fullmatch(r"https://[a-z0-9.-]{1,253}/[A-Za-z0-9_./-]{1,1024}"
                           r"(?:\?[A-Za-z0-9_.-]+=[A-Za-z0-9_.-]+(?:&[A-Za-z0-9_.-]+=[A-Za-z0-9_.-]+)*)?",
                           p["target"]))
        url = urlsplit(p["target"])
        check("." in url.hostname and url.hostname.split(".")[-1].isalpha() and
              all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", s) for s in url.hostname.split(".")))
        check(not set(url.path.split("/")[1:]) & {"", ".", ".."})
    return p


def headers(root, p, sources):
    result = {}
    for binding in p["headers"]:
        value = sources[binding["source"]](root, binding["record"])
        check(isinstance(value, str) and re.fullmatch(r"[!-~]{1,8192}", value))
        prefix = "Bearer " if binding["style"] == "bearer" else ""
        result[binding["name"]] = prefix + value
    return result


def transfer(root, p, auth):
    if p["target"] == "fixture://sample":
        return FIXTURE
    url = urlsplit(p["target"])
    context = ssl.create_default_context()
    if "ca" in p:
        context = ssl.create_default_context(cafile=str(private_file(root / (p["ca"] + ".ca.pem"))))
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


def application(root, *, lookup=resolve, get=transfer, clock=time.time, sources=None, allow_direct=False):
    """No HTTP server or header-based authentication. Deny anonymous requests."""
    root = Path(root)
    registry = installed_sources(lookup) if sources is None else dict(sources)
    check("fixture" not in registry and all(ident(k) and callable(v) for k, v in registry.items()))
    # Internal compatibility names are excluded from the v2 policy registry.
    readers = {**registry, **compatibility_sources(lookup)}

    def serve(env, start_response):
        actor, alias, outcome = env.get("REMOTE_USER"), "", "denied"
        try:
            path = env["PATH_INFO"]
            check(path.startswith(PREFIX) and env["REQUEST_METHOD"] == "GET" and not env.get("QUERY_STRING"))
            check(env.get("CONTENT_LENGTH", "") in ("", "0") and not env.get("HTTP_TRANSFER_ENCODING"))
            alias = path[len(PREFIX):]
            p = policy(root, alias, actor, clock(), registry)
            recipient = env.get("HTTP_DESKVM_RECIPIENT")
            if p.get("mode") == "direct":
                # An actor listed here is entitled to receive the actual value.
                # A recipient key is a delivery address, never proof of workspace identity.
                check(allow_direct is True and isinstance(recipient, str)
                      and re.fullmatch("[a-f0-9]{64}", recipient))
                import deskvm_channel
                context = {"purpose": "deskvm-direct-v1", "alias": alias}
                # Reject unusable public keys before contacting any credential source.
                deskvm_channel.cipher(deskvm_channel.X25519PrivateKey.generate(), recipient, context)
                value = registry[p["source"]](root, p["record"])
                check(isinstance(value, str) and 0 < len(value) <= 4096 and "\0" not in value)
                result = deskvm_channel.seal(recipient, context, {"value": value}).encode("ascii")
            else:
                check(recipient is None)
                auth = headers(root, p, readers)
                check(policy(root, alias, actor, clock(), registry) == p)
                result = project(p["output"], get(root, p, auth))
            check(policy(root, alias, actor, clock(), registry) == p)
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
    for item in p.get("headers", [p]):
        check_source(args.root, item["source"], item["record"])
    print("Policy and provider files checked. No lookup or upstream request made.")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        raise SystemExit("Development read unavailable. Check operator policy and private files.")
