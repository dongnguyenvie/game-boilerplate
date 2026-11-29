# Agent debug

A JSON debug surface for coding agents (and people): what the client is doing, what it logged, and a way to
drive the local player, without reading pixels; on the game server, its rooms and recent logs; and on a desync,
both states and the fields that differ. Not built
yet: the API side (a trace id from the page through the API, its log ring).

## When it is there

| Build                                      | `window.__agent`                              |
| ------------------------------------------ | --------------------------------------------- |
| `pnpm --filter web dev` (any dev server)   | yes                                           |
| `VITE_AGENT_DEBUG=1 pnpm --filter web build` | yes, for a local preview or the mobile app  |
| `pnpm --filter web build`                  | no: the module is not in the bundle           |
| `scripts/build-pages.sh` (Cloudflare Pages) | no: it refuses `VITE_AGENT_DEBUG` and fails if `apps/web/dist` contains `__agent` |

`apps/web/src/app/start.ts` imports `features/agent-debug` behind
`import.meta.env.DEV || import.meta.env.VITE_AGENT_DEBUG === '1'`. Vite replaces both at build time, so a
production build drops the import. Nothing in the module runs per frame: the console wrapper runs per log call,
and every read happens when something calls in.

The older `?debug` probe (`window.__game.read()` / `step()`) is separate: the Playwright tests use it on
production builds, and it also turns on the renderers' debug counters.

## `pnpm debug snapshot`

Opens the page in headless Chrome (Playwright), waits for the first frame, runs the inputs, waits, and writes to
`.debug/<timestamp>/` (gitignored):

| File             | Contents                                                                       |
| ---------------- | ------------------------------------------------------------------------------ |
| `summary.json`   | ok, tier, backend, tick, fatal, net state, own player, fps, the first errors (also printed) |
| `state.json`     | `__agent.state()` at the end                                                   |
| `logs.jsonl`     | page and worker console, page errors, failed requests, HTTP ≥ 400, engine fatals, net state changes |
| `net.json`       | `__agent.net()`, online only                                                   |
| `screenshot.png` | the page at the end                                                            |
| `server-rooms.json` | with `--game`/`--game-admin`: the node's `/debug/rooms`                     |
| `server-logs.jsonl` | with `--game`/`--game-admin`: the node's `/debug/logs` of this match (its id)  |
| `desync-client.bin`, `desync-server.bin` | with `--game`, after a desync: the client's and the room's `World::save_into` state of the tick |
| `desync.json`       | the two reports without the state (tick, slot, both hashes)                  |
| `desync-diff.txt`   | `state_diff(client, server)`: which fields differ                            |

```sh
pnpm --filter web dev                       # in another terminal
pnpm debug snapshot                         # 3D, tier A
pnpm debug snapshot --query "renderer=2d&tier=D" --ms 500
pnpm debug snapshot --input '{"move":[1,0],"fire":true,"ms":800}' --input '{"aim":[0,1],"ms":200}'
pnpm --filter web dev:noisolation           # then --url http://localhost:5173/ for tier B
pnpm debug snapshot --help
```

Online against a local game node, with no API, Postgres or Redis:

```sh
pnpm debug game                             # in another terminal: the node, built with --features agent-debug
pnpm debug snapshot --game= --input '{"move":[1,0],"ms":800}'
```

`--game` mocks the matchmaking API in the page with a ticket signed by the e2e test key (`apps/web/e2e/net-stack.ts`),
clicks Quick match and waits for the `Running` net state. Afterwards it reads the node's admin port
(`--game-admin`, default `http://127.0.0.1:7102`): `summary.json` gains `matchId` and `server` (rooms, sessions,
whether the match has a room, the match's warnings and errors, which also fail the run). `pnpm debug game` serves
ws on `localhost:7100` (7000 is macOS's AirPlay receiver) and admin on `127.0.0.1:7102`, allows the origin
`http://localhost:5173`, and lets variables already set in the environment win. `--game-admin` alone reads a node
the page reached some other way.

### Desyncs

When the client's state hash at a hash tick (every 30 ticks) differs from the room's, the client keeps its state
of that tick and the room (only in an `agent-debug` build) keeps its own. With `--game`, a snapshot reads both,
writes the files above, and `summary.json` gains `desync`: `tick`, `count`, `clientHash`, `serverHash`, `fields`
(the names that differ) and `error`. A desync without `--desync` fails the run.

`--desync` forces one to check the path: it calls `__agent.desyncNow()`, which adds 1 to `cmds_rejected`
(hashed, read by no rule) in the predicted world and in every saved one, so the next hash tick differs in that
field only; then it waits up to 10 s for the report and fails without it.

```sh
pnpm debug snapshot --game= --desync        # desync-diff.txt: cmds_rejected[0]: 1 != 0
pnpm debug diff a.bin b.bin                 # any two save_into states of the same world config
```

`pnpm debug diff` runs `state_diff` from the wasm sim (`rb_sim_world::state_diff`): it loads both states, walks
them with the field names the state walk gives (`players.x`, `projectiles.live`, `rng_bots`, …) and prints
`field[index]: a != b` per differing word (floats as numbers) after a summary line. Both states must have the same
config (seed, tick rate, decorations, projectile capacity) and come from the same rules version.

It exits 1 when the page never drew a frame or logged an error, so an agent can use it as a check. It needs the
installed Google Chrome, as the Playwright tests do (`--channel chromium` for Playwright's own). Fetch and Chrome
refuse some ports ("bad port", e.g. 4190): serve a preview on another one.

## `window.__agent` (version 1)

All results are plain JSON. `version` changes on a breaking change.

| Call                    | Returns                                                                                       |
| ----------------------- | --------------------------------------------------------------------------------------------- |
| `ready(timeoutMs?)`     | a promise of `state()` once a frame was drawn; rejects on a fatal or after the timeout (20 s) |
| `state()`               | `running`, `tier`, `backend`, `me`, `matchId` (online: the ticket's uuid), `tick`, `resync`, `visible`, `total`, `fatal`, `net` (state name, close code), `players` (all 8 slots: x, y, rot, hp, kills, deaths, alive, respawnTicks), `perf` |
| `logs(since?)`          | log entries after sequence number `since`: `{seq, t, level, src, msg}`, `src` is `console`, `window`, `promise`, `engine` or `net`; the last 1000 are kept |
| `net()`                 | the last `NetInfo` (state, close code, every `NetStats` field), or `null` offline             |
| `input({move, aim, fire, ms})` | drives the local player like a touch stick: `move` and `aim` in sim axes (y up), held for `ms` (500), then move and fire are released; resolves then |
| `step(n)`               | tier D only (`?tier=D`): advances exactly `n` ticks; `false` on other tiers                    |
| `desync()`              | a promise: online, the last desync the client saw (`matchId`, `me`, `count`, `tick`, `clientHash`, `serverHash` as 16 hex digits, `state` as base64), or `null` |
| `desyncNow()`           | a promise: online, makes the next hash check fail (see Desyncs); `false` offline or before the first state |

Logs are captured from the moment the module loads, a few milliseconds after the page script starts, and stay
across an online engine reboot.

## Game server (`--features agent-debug`)

`rb_bin_game` built with the `agent-debug` feature (it forwards `rb_game_app/agent-debug`) keeps the last 5000
log events that pass `LOG_LEVEL` in memory and answers three more routes on the admin port (`GAME_ADMIN_BIND`). A
build without the feature has neither; the routes answer 404 there. A feature build refuses to start with
`GAME_ENV=production`, and logs a warning at start.

| Route                              | Returns                                                                                   |
| ---------------------------------- | ----------------------------------------------------------------------------------------- |
| `GET /debug/logs?since=&q=&limit=` | `{next, logs}`: records after `since` (pass `next` back), oldest first, at most `limit` (1000); `q` keeps those whose message, target or a field value contains it. A record is `{seq, ts (unix ms), level, target, message, fields}` |
| `GET /debug/rooms`                 | `server_id`, `region`, `draining`, `directory_ok`, `sessions`, `rooms`, `capacity`, `shards` (`index`, `rooms`, `max_rooms`), `matches` (`match_id`, `shard`) |
| `GET /debug/desyncs?match_id=`     | `{desyncs}`: the newest 16 the rooms kept, oldest first, optionally of one match: `id`, `match_id`, `mode`, `seed` (a string), `slot`, `tick`, `client_hash`, `server_hash` (hex), `state_hex` (the room's state at `tick`) |

The server writes a match id as 32 lowercase hex digits, the uuid without dashes, in the logs (`match_id`) and in
`/debug/rooms`, so `q=<id>` finds one match. Shard threads do not log (`docs/specs/server.md` §7), so the ring sees
what the io and side runtimes log: room start and end, admission (at `LOG_LEVEL=debug`), drain, directory.

```sh
curl -s 127.0.0.1:7102/debug/rooms
curl -s '127.0.0.1:7102/debug/desyncs?match_id=5a8a10f5e97c5355cb927404ff292d74'
curl -s '127.0.0.1:7102/debug/logs?q=5a8a10f5e97c5355cb927404ff292d74'
```

To answer `/debug/desyncs`, a relay room of a feature build keeps its state at the last 8 hash ticks
(`RoomConfig::keep_states`, 0 in every other build, so the room then saves nothing). When a client reports a
desync for one of them, the room copies that state into a buffer allocated with the room and hands it to the
shard, which sends it to the host as `Effect::Desync`. One dump per room: later desyncs of the room are still
logged, but carry no state.
