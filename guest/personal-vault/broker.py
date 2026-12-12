"""Perform a single authenticated GET inside the vault. No forwarding of client headers."""
import base64
import http.client
import json
import re
import socket
import ssl
import time
import urllib.parse
import zlib
from pathlib import Path

LIMIT = 4 * 1024 * 1024


def authorize(request, config, selected, seen):
    if (set(request) != {"scope", "alias", "expires", "read", "index", "nonce"}
            or request["scope"] != config["scope"] or request["alias"] not in selected
            or type(request["expires"]) is not int or type(request["index"]) is not int
            or not time.time() < request["expires"] <= min(time.time() + 95, config["expires"])
            or not re.fullmatch("[a-f0-9]{32}", request["nonce"])
            or request["nonce"] in seen or len(seen) >= 256):
        raise ValueError()
    path = request["read"]
    decoded = re.sub("%2[fF]", "/", path)
    if (len(path) > 512 or not re.fullmatch(r"/[A-Za-z0-9@._+/-]{0,511}", decoded) or "//" in decoded
            or any(not p.startswith("@") or p.count("%") != 1 for p in path.split("/") if "%" in p)
            or any(p in (".", "..") for p in decoded.split("/"))):
        raise ValueError()
    rule, = (r for r in config["rules"][request["alias"]] if r["index"] == request["index"])
    auth = rule["brokered"]
    host, = rule["connect"]
    if (not auth or auth["auth"] not in ("bearer", "basic", "api_key")
            or not re.fullmatch("[a-z0-9.-]+", host)):
        raise ValueError()
    seen.add(request["nonce"])
    return host, auth


def header(auth, value):
    if not re.fullmatch(r"[!-~]{1,4096}", value):
        raise ValueError()
    if auth["auth"] == "basic":
        if not re.fullmatch(r"[A-Za-z0-9_.+-]{1,80}", auth["username"]):
            raise ValueError()
        encoded = base64.b64encode((auth["username"] + ":" + value).encode())
        return "Authorization", "Basic " + encoded.decode()
    if auth["auth"] == "api_key":
        return "X-API-Key", value
    if auth["auth"] == "bearer":
        return "Authorization", "Bearer " + value
    raise ValueError()


def response(resp, value, field):
    # Only trusted content services. Never proxy response headers or follow links.
    if (resp.status != 200 or resp.getheader("Content-Encoding", "identity").lower() != "identity"
            or resp.getheader("Location") is not None
            or len(resp.headers.get_all("Content-Length", [])) > 1
            or resp.getheader("Transfer-Encoding", "").lower() not in ("", "chunked")
            or (resp.chunked and resp.getheader("Content-Length") is not None)
            or resp.headers.get_content_type() not in
                ("application/json", "application/octet-stream", "application/gzip",
                 "application/x-gzip", "application/x-tar", "text/plain")):
        raise ValueError()
    data = resp.read(LIMIT + 1)
    if len(data) > LIMIT or resp.length not in (0, None):
        raise ValueError()
    raw = value.encode()
    markers = (raw, field.split(" ")[-1].encode(), base64.b64encode(raw).rstrip(b"="),
               urllib.parse.quote(value, safe="").encode())
    def check(buf):
        if any(m in buf for m in markers):
            raise ValueError()
    check(data)
    if data.startswith(b"\x1f\x8b"):
        stream = zlib.decompressobj(31)
        check(stream.decompress(data, 16*1024*1024))
        if not stream.eof or stream.unused_data:
            raise ValueError()
    elif data.lstrip()[:1] in (b"{", b"["):
        # Also check decoded JSON text (including string escapes).
        def inspect(x):
            if isinstance(x, str):
                check(x.encode())
            if isinstance(x, dict):
                for k, v in x.items():
                    inspect(k)
                    inspect(v)
            if isinstance(x, list):
                for item in x:
                    inspect(item)
        inspect(json.loads(data))
    return data


def read(client, selected, request, config, seen, live):
    host, auth = authorize(request, config, selected, seen)
    def check():
        if not live() or time.time() >= request["expires"]:
            raise ValueError()
    check()
    # A one-shot SSH stream from the owner worker transports only TLS.
    # This code never dials a destination supplied by the workspace.
    ca = config.get("trusted_ca") or None
    context = ssl.create_default_context(cadata=ca)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as tunnel:
        tunnel.settimeout(12)
        tunnel.connect(str(Path.cwd() / request["nonce"]))
        with tunnel.makefile("rb", buffering=0) as inp:
            if json.loads(inp.readline(128)) != {"ok": True}:
                raise ValueError()
        with context.wrap_socket(tunnel, server_hostname=host) as tls:
            check()
            value = client.resolve(selected[request["alias"]]).password
            name, field = header(auth, value)
            check()
            tls.sendall((f"GET {request['read']} HTTP/1.1\r\nHost: {host}\r\n"
                         f"{name}: {field}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n").encode("ascii"))
            with http.client.HTTPResponse(tls) as reply:
                reply.begin()
                body = response(reply, value, field)
            check()
            return body
