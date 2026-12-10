// Protocol tests for a running relay: `npx wrangler dev` (port 8787) or tools/relay_local.py.
//   RELAY_URL=ws://127.0.0.1:8787 node --test test/*.test.mjs
// Start the relay with a short idle timeout to include the idle test:
//   npx wrangler dev --var IDLE_MS:4000      or      relay_local.py --idle 4
//   RELAY_IDLE_MS=4000 node --test test/*.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import https from "node:https";

const BASE = (process.env.RELAY_URL || "ws://127.0.0.1:8787").replace(/\/$/, "");
const IDLE = Number(process.env.RELAY_IDLE_MS || 0);
const HTTP = BASE.replace(/^ws/, "http");

function code() {
  const L = "ABCDEFGHJKLMNPQRSTUVWXYZ";
  return Array.from({ length: 6 }, () => L[Math.floor(Math.random() * L.length)]).join("");
}

// HTTP status of a WebSocket upgrade request (fetch refuses Upgrade headers).
function upgradeStatus(path) {
  const url = new URL(HTTP + path);
  const transport = url.protocol === "https:" ? https : http;
  return new Promise((resolve, reject) => {
    const req = transport.get(url, { headers: {
      Connection: "Upgrade", Upgrade: "websocket", "Sec-WebSocket-Version": "13",
      "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==" } });
    req.on("response", (r) => { r.resume(); resolve(r.statusCode); });
    req.on("upgrade", (r, sock) => { sock.destroy(); resolve(101); });
    req.on("error", reject);
  });
}

function open(game, id) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`${BASE}/game/${game}?id=${id}`);
    ws.inbox = [];
    ws.waiters = [];
    ws.closed = new Promise((r) => ws.addEventListener("close", (e) => r({ code: e.code, reason: e.reason })));
    ws.addEventListener("message", (e) => {
      const msg = e.data === "pong" ? "pong" : JSON.parse(e.data);
      const w = ws.waiters.shift();
      if (w) w(msg);
      else ws.inbox.push(msg);
    });
    ws.next = (ms = 3000) =>
      ws.inbox.length
        ? Promise.resolve(ws.inbox.shift())
        : new Promise((res, rej) => {
            const t = setTimeout(() => rej(new Error(`${id}: no message in ${ms} ms`)), ms);
            ws.waiters.push((m) => {
              clearTimeout(t);
              res(m);
            });
          });
    ws.addEventListener("open", () => resolve(ws));
    ws.addEventListener("error", () => reject(new Error(`${id}: could not connect`)));
  });
}

test("hello, join, forward, leave", async () => {
  const g = code();
  const a = await open(g, "aaa");
  assert.deepEqual(await a.next(), { t: "_hello", id: "aaa", peers: [], max: 8 });
  const b = await open(g, "bbb");
  assert.deepEqual(await b.next(), { t: "_hello", id: "bbb", peers: ["aaa"], max: 8 });
  assert.deepEqual(await a.next(), { t: "_join", id: "bbb" });
  a.send(JSON.stringify({ t: "hi", n: 1 }));
  assert.deepEqual(await b.next(), { t: "hi", n: 1 });
  b.send(JSON.stringify({ t: "shot", a: 45 }));
  assert.deepEqual(await a.next(), { t: "shot", a: 45 });
  b.close(1000);
  assert.deepEqual(await a.next(), { t: "_leave", id: "bbb" });
  a.close(1000);
});

test("games are separate", async () => {
  const a = await open(code(), "x1");
  const b = await open(code(), "x2");
  await a.next();
  await b.next();
  a.send(JSON.stringify({ t: "hi" }));
  await assert.rejects(b.next(600));
  a.close();
  b.close();
});

test("ping is answered, not forwarded", async () => {
  const g = code();
  const a = await open(g, "p1");
  const b = await open(g, "p2");
  await a.next();
  await a.next();
  await b.next();
  a.send("ping");
  assert.equal(await a.next(), "pong");
  await assert.rejects(b.next(600));
  a.close();
  b.close();
});

test("messages over 256 KB close the sender", async () => {
  const g = code();
  const a = await open(g, "big");
  const b = await open(g, "small");
  await a.next();
  await b.next();
  await a.next();
  a.send(JSON.stringify({ t: "x", pad: "y".repeat(200 * 1024) }));
  const ok = await b.next();
  assert.equal(ok.pad.length, 200 * 1024);
  a.send(JSON.stringify({ t: "x", pad: "y".repeat(300 * 1024) }));
  const c = await a.closed;
  assert.equal(c.code, 1009);
  assert.deepEqual(await b.next(), { t: "_leave", id: "big" });
  b.close();
});

test("eight players at most", async () => {
  const g = code();
  const socks = [];
  for (let i = 0; i < 8; i++) socks.push(await open(g, `s${i}`));
  await assert.rejects(open(g, "s8"));
  assert.equal(await upgradeStatus(`/game/${g}?id=s9`), 409);
  for (const s of socks) s.close();
});

test("same id replaces the old socket", async () => {
  const g = code();
  const a = await open(g, "me");
  const b = await open(g, "other");
  await a.next();
  await a.next();
  await b.next();
  const t0 = Date.now();
  const a2 = await open(g, "me");
  const c = await a.closed;
  console.log(`replaced socket closed after ${Date.now() - t0} ms`);
  assert.equal(c.code, 4001);
  assert.deepEqual(await a2.next(), { t: "_hello", id: "me", peers: ["other"], max: 8 });
  assert.deepEqual(await b.next(), { t: "_join", id: "me" });
  await assert.rejects(b.next(600)); // no _leave for a replaced socket
  a2.close();
  b.close();
});

test("bad paths are 404", async () => {
  for (const p of ["/game/abc", "/game/ABCDEFG?id=x", "/game/ABCDEF?id=", "/game/ABCDEF?id=bad%20id", "/nope"]) {
    assert.equal(await upgradeStatus(p), 404, p);
  }
  const root = await fetch(HTTP + "/");
  assert.equal(root.status, 200);
});

test("idle games are closed", { skip: !IDLE && "set RELAY_IDLE_MS to the relay's idle timeout" }, async () => {
  const g = code();
  const a = await open(g, "sleepy");
  await a.next();
  a.send(JSON.stringify({ t: "hi" }));
  const c = await Promise.race([a.closed, new Promise((r) => setTimeout(() => r(null), IDLE * 4 + 3000))]);
  assert.ok(c, "not closed");
  assert.equal(c.code, 4000);
});
