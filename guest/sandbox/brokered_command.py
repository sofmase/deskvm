"""A loopback reverse endpoint in a single command's private network namespace."""
import base64
import hashlib
import hmac
import http.server
import json
import threading

import direct_command

AUTHORITY = "127.0.0.1:4873"
ENDPOINT = "http://" + AUTHORITY


def header(rule, token):
    if rule["auth"] == "basic":
        pair = (rule["username"] + ":" + token).encode("ascii")
        return "Authorization", "Basic " + base64.b64encode(pair).decode()
    if rule["auth"] == "api_key":
        return "X-API-Key", token
    if rule["auth"] == "bearer":
        return "Authorization", "Bearer " + token
    raise ValueError()


def run(tool, env, ticket, fetch):
    rule = tool["brokered"]
    token = hashlib.sha256(("deskvm-broker-v1:" + ticket).encode()).hexdigest()
    key, expected = header(rule, token)
    service = "https://" + tool["connect"][0] + "/"
    delivery = dict(rule["delivery"])
    if "template" in delivery:
        delivery["template"] = delivery["template"].replace("{{endpoint}}", ENDPOINT).replace("{{authority}}", AUTHORITY)
    if rule.get("endpoint_env"):
        env[rule["endpoint_env"]] = ENDPOINT

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            # The caller cannot select a second service or forward arbitrary headers.
            try:
                if (self.headers.get_all("Host") != [AUTHORITY]
                        or self.requestline.split()[1] != self.path
                        or self.headers.get_all("Content-Length", []) not in ([], ["0"])
                        or any(k in self.headers for k in ("Transfer-Encoding", "Proxy-Authorization",
                                                          "Upgrade", "Cookie", "Expect"))
                        or self.headers.get_all("X-API-Key" if key == "Authorization" else "Authorization")
                        or len(self.headers.get_all(key, [])) != 1
                        or not hmac.compare_digest(self.headers[key], expected)):
                    raise ValueError()
                data = fetch(ticket, self.path, placeholder=token)
                # Package metadata may contain same-service absolute tarball links.
                # Translate only JSON string values with the exact approved authority.
                if data.lstrip()[:1] in (b"{", b"["):
                    def links(x):
                        if isinstance(x, str) and x.startswith(service):
                            return ENDPOINT + "/" + x[len(service):]
                        if isinstance(x, list):
                            return [links(v) for v in x]
                        if isinstance(x, dict):
                            return {k: links(v) for k, v in x.items()}
                        return x
                    data = json.dumps(links(json.loads(data)), separators=(",", ":"), allow_nan=False).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("Content-Type", "application/json" if data[:1] in (b"{", b"[") else "application/octet-stream")
                self.end_headers()
                self.wfile.write(data)
            except (ValueError, OSError, KeyError, TypeError, RecursionError):
                self.send_error(403)

    class Server(http.server.HTTPServer):
        request_queue_size = 32

        def get_request(self):
            c, addr = super().get_request()
            c.settimeout(6)
            return c, addr

        def handle_error(self, *args):
            pass

    with Server(("127.0.0.1", 4873), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            return direct_command.execute(tool, [delivery], env, lambda _: token)
        finally:
            server.shutdown()
