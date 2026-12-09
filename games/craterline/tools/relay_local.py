#!/usr/bin/env python3
"""Local stand-in for the Cloudflare relay (relay/), same protocol, standard library only.

    python3 tools/relay_local.py [--port 8787] [--host 127.0.0.1] [--idle 1800] [--cert C --key K]
    CRATERLINE_RELAY=ws://127.0.0.1:8787 craterline
    (with --cert/--key it speaks wss://; a self-signed cert is trusted via SSL_CERT_FILE=C)

Protocol (identical to relay/src/index.js):
  * GET /game/<CODE>?id=<peer> with a WebSocket upgrade; CODE is 6 letters A-Z, peer is
    1-16 letters, digits, - or _. Anything else: 404. A full game (8 players): 409.
  * On join the relay sends {"t":"_hello","id":<you>,"peers":[ids already there],"max":8}
    to the newcomer and {"t":"_join","id":<newcomer>} to everyone else.
  * Every other text message is forwarded unchanged to all other players of the game.
    The relay never reads or keeps game state.
  * Text "ping" is answered with "pong" (not forwarded).
  * When a socket closes the others get {"t":"_leave","id":<peer>}.
  * A second socket with the same peer id replaces the first (closed with 4001).
  * Caps: 256 KB per message (close 1009), 8 players per game, games with no message for
    --idle seconds are closed (4000).
"""
import argparse
import asyncio
import json
import os
import re
import struct
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from craterline.net import (FrameParser, FrameError, encode_frame, accept_key, MAX_MESSAGE,  # noqa: E402
                            OP_TEXT, OP_BIN, OP_CLOSE, OP_PING, OP_PONG)

MAX_PLAYERS = 8
PATH_RE = re.compile(r"^/game/([A-Z]{6})$")
ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,16}$")


class Peer:
    def __init__(self, pid, writer):
        self.id = pid
        self.writer = writer
        self.closed = False

    def send_text(self, s):
        if not self.closed:
            self.writer.write(encode_frame(OP_TEXT, s, False))

    def close(self, code, reason=""):
        if self.closed:
            return
        self.closed = True
        try:
            self.writer.write(encode_frame(OP_CLOSE, struct.pack("!H", code) + reason.encode(), False))
            self.writer.close()
        except Exception:
            pass


class Relay:
    def __init__(self, idle, verbose=False):
        self.games = {}       # code -> {"peers": [Peer], "last": t}
        self.idle = idle
        self.verbose = verbose
        self.forwarded = 0

    def log(self, *a):
        if self.verbose:
            print("relay:", *a, flush=True)

    async def handle(self, reader, writer):
        try:
            head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 10)
        except Exception:
            writer.close()
            return
        lines = head.decode("latin-1").split("\r\n")
        parts = lines[0].split(" ")
        headers = {}
        for line in lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                headers[k.strip().lower()] = v.strip()
        target = parts[1] if len(parts) > 1 else "/"
        path, _, query = target.partition("?")
        q = dict(p.partition("=")[::2] for p in query.split("&") if p)
        m = PATH_RE.match(path)
        if path == "/":
            return await self.http(writer, 200, "craterline relay (local)\n")
        if not m or headers.get("upgrade", "").lower() != "websocket" or "sec-websocket-key" not in headers:
            return await self.http(writer, 404, "not found\n")
        pid = q.get("id", "")
        if not ID_RE.match(pid):
            return await self.http(writer, 404, "bad player id\n")
        code = m.group(1)
        game = self.games.setdefault(code, {"peers": [], "last": time.monotonic()})
        old = next((p for p in game["peers"] if p.id == pid), None)
        if old is not None:
            game["peers"].remove(old)
            old.close(4001, "replaced by a new connection")
        if len(game["peers"]) >= MAX_PLAYERS:
            return await self.http(writer, 409, "game full\n")
        writer.write(("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                      "Sec-WebSocket-Accept: %s\r\n\r\n" % accept_key(headers["sec-websocket-key"])).encode())
        me = Peer(pid, writer)
        others = [p for p in game["peers"]]
        game["peers"].append(me)
        game["last"] = time.monotonic()
        me.send_text(json.dumps({"t": "_hello", "id": pid, "peers": [p.id for p in others], "max": MAX_PLAYERS}))
        for p in others:
            p.send_text(json.dumps({"t": "_join", "id": pid}))
        self.log("join", code, pid, "players", len(game["peers"]))
        parser = FrameParser(MAX_MESSAGE)
        try:
            while not me.closed:
                data = await reader.read(65536)
                if not data:
                    break
                try:
                    frames = parser.feed(data)
                except FrameError as e:
                    me.close(e.code, str(e))
                    break
                for op, payload in frames:
                    if op == OP_CLOSE:
                        me.close(1000)
                        break
                    if op == OP_PING:
                        writer.write(encode_frame(OP_PONG, payload, False))
                        continue
                    if op not in (OP_TEXT, OP_BIN):
                        continue
                    if len(payload) > MAX_MESSAGE:
                        me.close(1009, "message too big")
                        break
                    if op == OP_TEXT and payload == b"ping":
                        writer.write(encode_frame(OP_TEXT, "pong", False))
                        continue
                    game["last"] = time.monotonic()
                    for p in game["peers"]:
                        if p is not me and not p.closed:
                            p.writer.write(encode_frame(op, payload, False))
                            self.forwarded += 1
                await writer.drain()
        except (ConnectionError, asyncio.IncompleteReadError):
            pass
        finally:
            me.closed = True
            try:
                writer.close()
            except Exception:
                pass
            if me in game["peers"]:
                game["peers"].remove(me)
                for p in game["peers"]:
                    p.send_text(json.dumps({"t": "_leave", "id": pid}))
                self.log("leave", code, pid, "players", len(game["peers"]))
            if not game["peers"] and self.games.get(code) is game:
                del self.games[code]

    async def http(self, writer, status, body):
        reason = {200: "OK", 404: "Not Found", 409: "Conflict"}[status]
        writer.write(("HTTP/1.1 %d %s\r\nContent-Type: text/plain\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s"
                      % (status, reason, len(body), body)).encode())
        try:
            await writer.drain()
        finally:
            writer.close()

    async def reaper(self):
        while True:
            await asyncio.sleep(min(30.0, max(0.2, self.idle / 4)))
            now = time.monotonic()
            for code, game in list(self.games.items()):
                if now - game["last"] > self.idle:
                    self.log("idle", code)
                    for p in list(game["peers"]):
                        p.close(4000, "game idle")
                    self.games.pop(code, None)


async def serve(host, port, idle, verbose=False, ready=None, cert=None, key=None):
    relay = Relay(idle, verbose)
    tls = None
    if cert:
        import ssl
        tls = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
        tls.load_cert_chain(cert, key)
    server = await asyncio.start_server(relay.handle, host, port, ssl=tls)
    asyncio.get_running_loop().create_task(relay.reaper())
    addr = server.sockets[0].getsockname()
    print("craterline relay on %s://%s:%d" % ("wss" if tls else "ws", addr[0], addr[1]), flush=True)
    if ready:
        ready(addr[1])
    async with server:
        await server.serve_forever()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8787)
    ap.add_argument("--idle", type=float, default=1800.0, help="close games silent this many seconds")
    ap.add_argument("--cert", help="PEM certificate: serve wss:// instead of ws://")
    ap.add_argument("--key", help="PEM private key for --cert")
    ap.add_argument("-v", "--verbose", action="store_true")
    a = ap.parse_args()
    try:
        asyncio.run(serve(a.host, a.port, a.idle, a.verbose, cert=a.cert, key=a.key))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
