"""One supervised command. The credential and the command share a trust boundary."""
from contextlib import ExitStack
import http.server
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import threading

from deskvm_channel import Recipient


def connect_proxy(allowed, ticket):
    class Handler(http.server.BaseHTTPRequestHandler):
        rbufsize = 0

        def log_message(self, *args):
            pass

        def do_CONNECT(self):
            target = self.path
            if target not in allowed:
                self.send_error(403)
                return
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as remote:
                remote.settimeout(15)
                remote.connect("/run/deskvm-https.sock")
                remote.sendall(json.dumps(dict(ticket=ticket, connect=True, path="",
                                               host=allowed[target])).encode() + b"\n")
                with remote.makefile("rb", buffering=0) as pipe:
                    if json.loads(pipe.readline(1024)).get("ok") is not True:
                        self.send_error(403)
                        return
                self.send_response_only(200)
                self.end_headers()
                client = self.connection
                client.settimeout(15)
                while True:
                    ready, _, _ = select.select([client, remote], [], [], 90)
                    if not ready:
                        return
                    for source in ready:
                        data = source.recv(65536)
                        if not data:
                            return
                        (remote if source is client else client).sendall(data)

    class Server(http.server.ThreadingHTTPServer):
        request_queue_size = 16

        def handle_error(self, *args):
            pass

    return Server(("127.0.0.1", 0), Handler)


def copy_output(source, sink, values):
    # Suppress accidental literal echoes, including across read boundaries.
    # An untrusted command can still transform, copy or transmit a real credential.
    tail = max(map(len, values)) - 1
    buf = b""
    while True:
        data = source.read1(32768)
        buf += data
        limit = max(0, len(buf) - tail) if data else len(buf)
        while limit:
            start, end = min(((i, i + len(v)) for v in values
                              if (i := buf.find(v)) >= 0), default=(limit, limit),
                             key=lambda span: (span[0], -span[1]))
            if start >= limit:
                sink.write(buf[:limit])
                buf = buf[limit:]
                break
            sink.write(buf[:start] + b"[redacted]")
            buf = buf[end:]
            limit = max(0, limit - end)
        sink.flush()
        if not data:
            return


def run(tool, aliases, env, ticket, fetch):
    def resolve(key):
        recipient = Recipient({"purpose": "deskvm-direct-v1", "alias": aliases[key]})
        sealed = fetch(ticket, key, recipient.public).decode("ascii")
        return recipient.consume(sealed)["value"]
    return execute(tool, tool["direct"], env, resolve, ticket)


def execute(tool, bindings, env, resolve, ticket=None):
    os.umask(0o077)
    with ExitStack() as cleanup:
        home = cleanup.enter_context(tempfile.TemporaryDirectory(dir="/tmp"))
        env.update(HOME=home, XDG_CONFIG_HOME=home + "/.config", XDG_CACHE_HOME=home + "/.cache")
        values = []
        for item in bindings:
            value = resolve(item["resource"])
            if not isinstance(value, str) or not value or "\0" in value:
                raise ValueError()
            values.append(value.encode())
            if "env" in item:
                env[item["env"]] = value
            else:
                target = Path(home) / item["file"]
                if target.parent != Path(home) or target.name != item["file"]:
                    raise ValueError()
                if "template" in item and any(c in value for c in "\r\n"):
                    raise ValueError()
                with target.open("x", encoding="utf-8") as output:
                    output.write(item.get("template", "{{secret}}").replace("{{secret}}", value))
                if "path_env" in item:
                    env[item["path_env"]] = str(target)

        if ticket is not None and tool.get("connect"):
            allowed = {host + ":443": host for host in tool["connect"]}
            server = cleanup.enter_context(connect_proxy(allowed, ticket))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            cleanup.callback(server.shutdown)
            proxy = "http://127.0.0.1:" + str(server.server_port)
            env.update(HTTPS_PROXY=proxy, https_proxy=proxy)
            ca = "/etc/deskvm-tool-ca.pem"
            if Path(ca).is_file():
                env.update(NODE_EXTRA_CA_CERTS=ca, SSL_CERT_FILE=ca, CURL_CA_BUNDLE=ca)

        with subprocess.Popen(tool["argv"], env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as proc:
            readers = [threading.Thread(target=copy_output, args=(src, dst, values))
                       for src, dst in ((proc.stdout, sys.stdout.buffer),
                                        (proc.stderr, sys.stderr.buffer))]
            for t in readers:
                t.start()
            for t in readers:
                t.join()
            return proc.wait()
