"""Online play transport: a small WebSocket client on the standard library, run on a thread.

Why not the `websockets` package: Ubuntu 24.04 ships websockets 10.4, which has no sync client,
Fedora 43 ships a much newer one with a different API, and the game would need one more distro
package in every VM. RFC 6455 framing is short, so the client lives here (ssl + socket).

The pygame thread never blocks: send() queues, poll() drains what the network thread received.
The frame codec is shared with tools/relay_local.py (the server side of the same protocol).
"""
import base64
import hashlib
import json
import os
import queue
import secrets
import select
import socket
import ssl
import struct
import threading
import time
from urllib.parse import urlsplit

# Production relay (relay/README.md); CRATERLINE_RELAY overrides it.
RELAY_URL = "wss://craterline-relay.udirom.workers.dev"
CODE_LETTERS = "ABCDEFGHJKLMNPQRSTUVWXYZ"   # no I or O: codes are read aloud and typed
CODE_LEN = 6
MAX_MESSAGE = 256 * 1024                    # the relay's cap; bigger messages are refused
PING_EVERY = 25.0                            # text "ping"; the relay answers "pong" without waking up
DEAD_AFTER = 70.0                            # nothing heard for this long: the link is gone
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

OP_CONT, OP_TEXT, OP_BIN, OP_CLOSE, OP_PING, OP_PONG = 0x0, 0x1, 0x2, 0x8, 0x9, 0xA


def relay_url():
    return (os.environ.get("CRATERLINE_RELAY") or RELAY_URL).rstrip("/")


def make_code():
    return "".join(secrets.choice(CODE_LETTERS) for _ in range(CODE_LEN))


def clean_code(s):
    s = "".join(ch for ch in (s or "").upper() if "A" <= ch <= "Z")
    return s[:CODE_LEN]


def make_peer_id():
    return secrets.token_hex(4)


def accept_key(key):
    return base64.b64encode(hashlib.sha1((key + GUID).encode()).digest()).decode()


# ---------------------------------------------------------------- frames (RFC 6455)
def encode_frame(opcode, payload, mask):
    """One final frame. Clients mask, servers don't."""
    if isinstance(payload, str):
        payload = payload.encode()
    n = len(payload)
    head = bytes([0x80 | opcode])
    mbit = 0x80 if mask else 0
    if n < 126:
        head += bytes([mbit | n])
    elif n < 65536:
        head += bytes([mbit | 126]) + struct.pack("!H", n)
    else:
        head += bytes([mbit | 127]) + struct.pack("!Q", n)
    if not mask:
        return head + payload
    key = os.urandom(4)
    return head + key + _xor(payload, key)


def _xor(data, key):
    if not data:
        return b""
    k = (key * (len(data) // 4 + 1))[:len(data)]
    return (int.from_bytes(data, "big") ^ int.from_bytes(k, "big")).to_bytes(len(data), "big")


class FrameError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code = code


class FrameParser:
    """Feed bytes, get whole messages back as (opcode, payload); joins fragments."""

    def __init__(self, max_message=MAX_MESSAGE):
        self.buf = bytearray()
        self.max = max_message
        self.frag_op = None
        self.frag = bytearray()

    def feed(self, data):
        self.buf += data
        out = []
        while True:
            m = self._one()
            if m is None:
                return out
            out.append(m)

    def _one(self):
        b = self.buf
        while True:
            if len(b) < 2:
                return None
            fin, op = b[0] & 0x80, b[0] & 0x0F
            masked, n = b[1] & 0x80, b[1] & 0x7F
            i = 2
            if n == 126:
                if len(b) < 4:
                    return None
                n = struct.unpack("!H", b[2:4])[0]
                i = 4
            elif n == 127:
                if len(b) < 10:
                    return None
                n = struct.unpack("!Q", b[2:10])[0]
                i = 10
            if n > self.max + 16:
                raise FrameError(1009, "message too big")
            key = None
            if masked:
                if len(b) < i + 4:
                    return None
                key = bytes(b[i:i + 4])
                i += 4
            if len(b) < i + n:
                return None
            payload = bytes(b[i:i + n])
            del b[:i + n]
            if key:
                payload = _xor(payload, key)
            if op >= 0x8:                   # control frames are never fragmented
                return op, payload
            if op != OP_CONT:
                self.frag_op = op
                self.frag = bytearray()
            elif self.frag_op is None:
                raise FrameError(1002, "stray continuation frame")
            self.frag += payload
            if len(self.frag) > self.max:
                raise FrameError(1009, "message too big")
            if fin:
                op, data = self.frag_op, bytes(self.frag)
                self.frag_op = None
                self.frag = bytearray()
                return op, data


# ---------------------------------------------------------------- client
class Connection:
    """One WebSocket to the relay, driven by a daemon thread.

    poll() returns decoded JSON objects from other players and the relay, plus one
    {"t": "_closed", "error": str|None, "code": int|None} when the link ends (for whatever
    reason). code is the relay's close code (4001: this id connected again elsewhere, 4000:
    game idle) or its HTTP status when the handshake was refused (404, 409); None otherwise.
    """

    def __init__(self, url, connect_timeout=10.0):
        self.url = url
        self.connect_timeout = connect_timeout
        self.inbox = queue.Queue()
        self.outbox = queue.Queue()
        self.state = "connecting"          # connecting, open, closed
        self.error = None
        self.code = None
        self._sock = None
        self.sent = self.received = 0
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, name="craterline-net", daemon=True)
        self._thread.start()

    # ---- pygame side
    def send(self, obj):
        if self.state == "closed":
            return False
        data = json.dumps(obj, separators=(",", ":"))
        if len(data.encode()) > MAX_MESSAGE:
            raise ValueError("message over %d bytes" % MAX_MESSAGE)
        self.outbox.put(data)
        return True

    def poll(self):
        out = []
        while True:
            try:
                out.append(self.inbox.get_nowait())
            except queue.Empty:
                return out

    def close(self, wait=0.0):
        self._stop.set()
        if wait:
            self._thread.join(wait)

    def cut(self):
        """Tests: drop the TCP link without a goodbye, like a network blip."""
        sock = self._sock
        if sock is not None:
            self.error = "link cut (test)"
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    # ---- network thread
    def _run(self):
        sock = None
        try:
            sock = self._connect()
            self._sock = sock
            self.state = "open"
            self._loop(sock)
        except Exception as exc:       # noqa: BLE001 - every failure ends the link the same way
            self.error = self.error or _describe(exc)
        finally:
            self.state = "closed"
            if sock is not None:
                try:
                    sock.close()
                except OSError:
                    pass
            self.inbox.put({"t": "_closed", "error": self.error, "code": self.code})

    def _connect(self):
        u = urlsplit(self.url)
        if u.scheme not in ("ws", "wss"):
            raise ValueError("relay URL must start with ws:// or wss://")
        port = u.port or (443 if u.scheme == "wss" else 80)
        raw = socket.create_connection((u.hostname, port), timeout=self.connect_timeout)
        raw.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sock = raw
        if u.scheme == "wss":
            sock = ssl.create_default_context().wrap_socket(raw, server_hostname=u.hostname)
        key = base64.b64encode(os.urandom(16)).decode()
        path = (u.path or "/") + ("?" + u.query if u.query else "")
        host = u.hostname if not u.port else "%s:%d" % (u.hostname, u.port)
        req = ("GET %s HTTP/1.1\r\nHost: %s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
               "Sec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\nUser-Agent: craterline\r\n\r\n"
               % (path, host, key))
        sock.sendall(req.encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = sock.recv(4096)
            if not chunk:
                raise ConnectionError("relay closed the connection during the handshake")
            head += chunk
            if len(head) > 65536:
                raise ConnectionError("bad handshake from relay")
        head, rest = head.split(b"\r\n\r\n", 1)
        lines = head.decode("latin-1").split("\r\n")
        parts = lines[0].split(" ", 2)
        status = int(parts[1]) if len(parts) > 1 and parts[1].isdigit() else 0
        headers = {}
        for line in lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                headers[k.strip().lower()] = v.strip()
        if status != 101:
            body = rest.decode("utf-8", "replace").strip()
            self.code = status
            if status == 409:
                self.error = body or "that game is full"
            elif status == 404:
                self.error = body or "no relay at that address"
            else:
                self.error = "relay answered %s%s" % (lines[0], (": " + body[:120]) if body else "")
            raise ConnectionError(self.error)
        if headers.get("sec-websocket-accept") != accept_key(key):
            raise ConnectionError("relay sent a bad WebSocket accept key")
        self._pending = rest
        sock.settimeout(5.0)
        return sock

    def _loop(self, sock):
        parser = FrameParser(MAX_MESSAGE)
        last_in = last_ping = time.monotonic()
        if self._pending:
            self._deliver(parser.feed(self._pending), sock)
        while True:
            closing = self._stop.is_set()
            while True:
                try:
                    data = self.outbox.get_nowait()
                except queue.Empty:
                    break
                sock.sendall(encode_frame(OP_TEXT, data, True))
                self.sent += 1
            # A match can finish with its last result still in the outbox.
            if closing:
                break
            now = time.monotonic()
            if now - last_ping > PING_EVERY:
                sock.sendall(encode_frame(OP_TEXT, "ping", True))
                last_ping = now
            if now - last_in > DEAD_AFTER:
                raise ConnectionError("lost contact with the relay")
            ready = isinstance(sock, ssl.SSLSocket) and sock.pending()
            if not ready:
                ready = bool(select.select([sock], [], [], 0.03)[0])
            if not ready:
                continue
            try:
                data = sock.recv(65536)
            except (ssl.SSLWantReadError, socket.timeout):
                continue
            if not data:
                raise ConnectionError(self.error or "the relay closed the connection")
            last_in = time.monotonic()
            if self._deliver(parser.feed(data), sock):
                return
        try:
            sock.sendall(encode_frame(OP_CLOSE, struct.pack("!H", 1000), True))
        except OSError:
            pass

    def _deliver(self, frames, sock):
        """Returns True when the relay closed the link."""
        for op, payload in frames:
            if op == OP_TEXT:
                if payload == b"pong":
                    continue
                try:
                    msg = json.loads(payload)
                except ValueError:
                    continue
                if isinstance(msg, dict):
                    self.received += 1
                    self.inbox.put(msg)
            elif op == OP_PING:
                sock.sendall(encode_frame(OP_PONG, payload, True))
            elif op == OP_CLOSE:
                code = struct.unpack("!H", payload[:2])[0] if len(payload) >= 2 else 1005
                reason = payload[2:].decode("utf-8", "replace")
                self.code = code
                if code != 1000:
                    self.error = reason or "closed by the relay (%d)" % code
                try:
                    sock.sendall(encode_frame(OP_CLOSE, payload[:2], True))
                except OSError:
                    pass
                return True
        return False


def _describe(exc):
    if isinstance(exc, socket.gaierror):
        return "cannot find the relay host (offline?)"
    if isinstance(exc, (ConnectionRefusedError,)):
        return "the relay refused the connection"
    if isinstance(exc, socket.timeout):
        return "the relay did not answer in time"
    if isinstance(exc, ssl.SSLError):
        return "secure connection failed: %s" % (exc.reason or exc)
    return str(exc) or exc.__class__.__name__
