#!/usr/bin/python3 -I
"""Run one ordinary command with a private, credential-free HTTP read endpoint."""
import hashlib
import http.server
import json
import os
import socket
import subprocess
import sys
import threading

PORT = 4873


def fetch(ticket, path, recipient="", *, placeholder=None):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(115)
        conn.connect("/run/deskvm-https.sock")
        request = dict(ticket=ticket, host="", path=path, recipient=recipient)
        if placeholder is not None:
            request["placeholder"] = placeholder
        conn.sendall(json.dumps(request).encode()+b"\n")
        with conn.makefile("rb") as stream:
            reply = json.loads(stream.readline(8192))
            if reply.get("ok") is not True:
                raise ValueError("declined")
            size = reply["bytes"]
            if not 0 <= size <= 4*1024*1024:
                raise ValueError("invalid size")
            body = stream.read(size)
            if len(body) != size or stream.read(1):
                raise ValueError("incomplete body")
            return body


def local_links(data, links):
    """Translate only exact JSON string values, after the service checked the upstream digest."""
    if not links:
        return data

    def convert(value):
        if isinstance(value, str) and value in links:
            return f"http://127.0.0.1:{PORT}{links[value]}"
        if isinstance(value, list):
            return [convert(x) for x in value]
        if isinstance(value, dict):
            return {key: convert(x) for key, x in value.items()}
        return value

    result = json.dumps(convert(json.loads(data)), allow_nan=False, separators=(",", ":")).encode()
    if len(result) > 4 * 1024 * 1024:
        raise ValueError("response too large")
    return result


def run(index, ticket, argv):
    with open("/etc/deskvm-workspace-policy.json", encoding="utf-8") as config:
        policy = json.load(config)
        tool = policy["tools"][index]
    if argv != tool["argv"]:
        raise ValueError("mismatched command")
    folder = "/opt/deskvm/bin"
    for name, digest in tool.get("binaries", {}).items():
        with open(os.path.join(folder, name), "rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError("tool changed")

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            # Never forward a client header, arbitrary URL, query or request body.
            if self.headers.get("Host") != f"127.0.0.1:{PORT}" or self.path not in tool["routes"] \
                    or self.requestline.split()[1] != self.path or self.headers.get("Transfer-Encoding") \
                    or self.headers.get("Content-Length", "0") != "0":
                self.send_error(403)
                return
            if self.path not in cache:
                try:
                    body = fetch(ticket, self.path)
                    links = tool.get("json_links", {}).get(self.path)
                    cache[self.path] = local_links(body, links)
                except (KeyError, TypeError, ValueError, RecursionError, OSError):
                    cache[self.path] = None
            body = cache[self.path]
            if body is None:
                self.send_error(403)
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Type", "application/octet-stream")
            self.end_headers()
            self.wfile.write(body)

    class Server(http.server.HTTPServer):
        request_queue_size = 32

        def handle_error(self, *args):
            pass

        def get_request(self):
            request, address = super().get_request()
            request.settimeout(5)
            return request, address

    cache = {}
    env = dict(os.environ, PATH=folder + ":" + os.environ["PATH"])
    if tool.get("brokered"):
        sys.path.insert(0, "/usr/local/lib/deskvm")
        import brokered_command
        return brokered_command.run(tool, env, ticket, fetch)
    if tool.get("direct"):
        sys.path.insert(0, "/usr/local/lib/deskvm")
        import direct_command
        return direct_command.run(tool, policy["direct_aliases"], env, ticket, fetch)
    for key, path in tool.get("endpoints", {}).items():
        env[key] = f"http://127.0.0.1:{PORT}{path}"
    # systemd gives this command a private network namespace with loopback only.
    # A fresh process, ticket, namespace and in-memory response cache per command.
    with Server(("127.0.0.1", PORT), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return subprocess.call(argv, env=env)


if __name__ == "__main__":
    try:
        sys.exit(run(int(sys.argv[1]), sys.argv[2], sys.argv[3:]))
    except (ValueError, KeyError, IndexError, OSError, TypeError):
        sys.exit("DeskVM could not start the reviewed tool. Check the guest executable and policy.")
