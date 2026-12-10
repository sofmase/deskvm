# Craterline relay

Online play for Craterline (`games/craterline/`) goes through this relay: a Cloudflare Worker
with one Durable Object per game code. Players dial out over WebSocket, so any network works and
nobody opens a port. The relay only forwards messages between the players of one game. It keeps
no game state; the games agree among themselves (see `games/craterline/craterline/online.py`).

It fits the Workers Free plan: SQLite-backed Durable Objects and the WebSocket hibernation API
(an idle game costs nothing; keep-alive pings are answered without waking it).

## Production

DeskVM bundles `wss://craterline-relay.udirom.workers.dev` as the default endpoint. Health check:

```sh
curl -fsS https://craterline-relay.udirom.workers.dev/
```

From the relay directory, install the development dependencies and deploy with the Cloudflare CLI.
If the CLI is already signed in, skip the login command.

```sh
cd relay
npm install
npx cf auth login
npm run deploy -- --dry-run
npm run deploy
```

Production uses the exports and bindings in `cloudflare.config.ts`. Keep `wrangler.toml` in sync
for the local simulator. To try another relay from an existing Craterline install, run
`CRATERLINE_RELAY=wss://… craterline` in the guest.

## Protocol

`GET /game/<CODE>?id=<player>` with a WebSocket upgrade. CODE is 6 letters A-Z, the player id
1-16 of `[A-Za-z0-9_-]`; anything else is a 404.

| Event | What the relay does |
|---|---|
| a player joins | sends them `{"t":"_hello","id":me,"peers":[ids],"max":8}`, the others `{"t":"_join","id":me}` |
| a text message | forwards it unchanged to every other player of the game |
| text `ping` | answers `pong` (not forwarded) |
| a socket closes | sends the others `{"t":"_leave","id":player}` |
| the same id joins again | closes the old socket (4001), no `_leave` |

Caps: 256 KB per message (close 1009), 8 players per game (HTTP 409), 600 messages per
10 s per player (close 4008), a game with no message for 30 minutes is closed (4000) and
forgotten.

## Test locally

```sh
npm install
npx wrangler dev --var IDLE_MS:4000                       # the Worker in workerd, port 8787
RELAY_URL=ws://127.0.0.1:8787 RELAY_IDLE_MS=4000 npm test  # protocol tests (node:test)
```

`games/craterline/tools/relay_local.py` is the same relay in plain Python (no dependencies),
and passes the same tests:

```sh
python3 games/craterline/tools/relay_local.py --port 8787 --idle 4
RELAY_URL=ws://127.0.0.1:8787 RELAY_IDLE_MS=4000 npm test
```

Whole games through a relay (needs pygame + numpy, so run it in a VM):

```sh
python3 games/craterline/tools/online_test.py                              # starts relay_local.py
python3 games/craterline/tools/online_test.py --relay ws://192.168.127.254:8787   # wrangler dev on the Mac
```

It runs separate game processes that play whole matches against each other (the computer plays
each seat), one of them vanishing mid-match, and checks that every machine ends every turn in
the same state.
