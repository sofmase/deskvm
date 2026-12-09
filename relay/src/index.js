// Craterline relay: a Cloudflare Worker with one Durable Object per game code.
//
// It forwards messages between the players of one game and keeps no game state.
// Protocol (the same as games/craterline/tools/relay_local.py):
//   GET /game/<CODE>?id=<peer>  WebSocket upgrade. CODE = 6 letters A-Z, peer = 1-16 of [A-Za-z0-9_-].
//   newcomer gets {"t":"_hello","id":me,"peers":[ids],"max":8}; others get {"t":"_join","id":me}
//   any other text message is forwarded unchanged to the other players of the game
//   text "ping" is answered "pong" by the runtime (does not wake a hibernating game)
//   when a socket closes the others get {"t":"_leave","id":peer}
//   a second socket with the same peer id replaces the first (closed with 4001)
// Caps: MAX_MESSAGE bytes per message (close 1009), MAX_PLAYERS per game (HTTP 409),
// RATE_MAX messages per RATE_WINDOW_MS per socket (close 4008), games silent for IDLE_MS
// are closed (4000) and forgotten.
import { DurableObject } from "cloudflare:workers";

const MAX_MESSAGE = 256 * 1024;
const MAX_PLAYERS = 8;
const IDLE_MS = 30 * 60 * 1000;
const RATE_WINDOW_MS = 10 * 1000;
const RATE_MAX = 600;

const PATH_RE = /^\/game\/([A-Z]{6})$/;
const ID_RE = /^[A-Za-z0-9_-]{1,16}$/;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/") {
      return new Response("craterline relay\n", { headers: { "content-type": "text/plain" } });
    }
    const m = PATH_RE.exec(url.pathname);
    if (!m || request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("not found\n", { status: 404 });
    }
    if (!ID_RE.test(url.searchParams.get("id") || "")) {
      return new Response("bad player id\n", { status: 404 });
    }
    const stub = env.GAMES.get(env.GAMES.idFromName(m[1]));
    return stub.fetch(request);
  },
};

export class Game extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    // Answered by the runtime itself, so keep-alive pings never wake a hibernated game.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  get idle() {
    // IDLE_MS can be lowered for tests: npx wrangler dev --var IDLE_MS:3000
    return Number(this.env.IDLE_MS) || IDLE_MS;
  }

  sockets(except) {
    return this.ctx.getWebSockets().filter((ws) => ws !== except && ws.readyState === WebSocket.OPEN);
  }

  info(ws) {
    try {
      return ws.deserializeAttachment() || {};
    } catch {
      return {};
    }
  }

  send(ws, obj) {
    try {
      ws.send(JSON.stringify(obj));
    } catch {
      // a socket that is going away; its close handler tells the others
    }
  }

  async fetch(request) {
    const id = new URL(request.url).searchParams.get("id");
    for (const ws of this.sockets()) {
      if (this.info(ws).id === id) {
        // the same player reconnecting: the old socket goes, quietly
        ws.serializeAttachment({ ...this.info(ws), replaced: true });
        try {
          ws.close(4001, "replaced by a new connection");
        } catch {}
      }
    }
    const others = this.sockets().filter((ws) => !this.info(ws).replaced);
    if (others.length >= MAX_PLAYERS) {
      return new Response("game full\n", { status: 409 });
    }
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    this.ctx.acceptWebSocket(server);
    const now = Date.now();
    server.serializeAttachment({ id, last: now, win: now, n: 0 });
    this.send(server, { t: "_hello", id, peers: others.map((ws) => this.info(ws).id), max: MAX_PLAYERS });
    for (const ws of others) this.send(ws, { t: "_join", id });
    if ((await this.ctx.storage.getAlarm()) === null) {
      await this.ctx.storage.setAlarm(now + this.idle);
    }
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws, message) {
    const size = typeof message === "string" ? new TextEncoder().encode(message).length : message.byteLength;
    if (size > MAX_MESSAGE) {
      ws.close(1009, "message too big");
      return;
    }
    const a = this.info(ws);
    const now = Date.now();
    if (now - a.win > RATE_WINDOW_MS) {
      a.win = now;
      a.n = 0;
    }
    a.n += 1;
    a.last = now;
    ws.serializeAttachment(a);
    if (a.n > RATE_MAX) {
      ws.close(4008, "too many messages");
      return;
    }
    for (const other of this.sockets(ws)) {
      try {
        other.send(message);
      } catch {}
    }
  }

  async webSocketClose(ws, code, reason) {
    this.leave(ws);
    try {
      ws.close(code === 1005 || code === 1006 ? 1000 : code, reason);
    } catch {}
  }

  async webSocketError(ws) {
    this.leave(ws);
  }

  leave(ws) {
    const a = this.info(ws);
    if (a.gone) return;
    ws.serializeAttachment({ ...a, gone: true });
    if (a.replaced) return;
    for (const other of this.sockets(ws)) this.send(other, { t: "_leave", id: a.id });
  }

  async alarm() {
    const live = this.sockets();
    if (live.length === 0) {
      await this.ctx.storage.deleteAll();
      return;
    }
    const last = Math.max(...live.map((ws) => this.info(ws).last || 0));
    if (Date.now() - last >= this.idle) {
      for (const ws of live) {
        try {
          ws.close(4000, "game idle");
        } catch {}
      }
      await this.ctx.storage.deleteAll();
      return;
    }
    await this.ctx.storage.setAlarm(last + this.idle);
  }
}
