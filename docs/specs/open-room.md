# Open room (drop-in mode `open`)

A public room that anyone can drop into at once: no queue, no wait. Extends `server.md` §5.3.4 (join flow), §5.6
(host), §5.9 (matchmaking) and §5.10.6 (lobby). Decision log: `docs/decisions.md` "Open room".

## Names

| Where | Name | Value |
|---|---|---|
| API mode (`POST /v1/matchmaking/requests { mode }`) | `open` | `domain/mode.rs`: size 8, `fill_bots`, `open: true`, public |
| Game mode (`rb_game_app::modes`, `MatchSpecDto.mode`, `Welcome.world_cfg`) | `open`, id **4** | relay, 60 Hz, 8 slots, `match_ticks` 30 min, `open: true` |
| Client world (`rb_sim_netcode::online_world`) | id 4 | 60 Hz, like `arena8` |
| Load bot | `--scenario open` | mode 4, 8 bots per room |
| Web (`lobby.ts`) | "Open room" button | `MODES.open = 'open'`, `MODE_HZ.open = 60` |

The wire is unchanged: no new message, no new field. `NET_PROTO_VERSION` and `MATCHMAKING_GAME_PROTO` stay 1.

## Behaviour

- One shared room per (mode, region): every **Play** joins the oldest live open room with a free slot. A new room
  is made only when every live one is full (8 humans) or none is live.
- The room starts with 8 bots (spec `bots = 0xFF`, roster empty). A human joining a bot slot takes it over at
  once: the room queues `Leave{slot}` (the bot) and `Join{slot, bot: false}` (one system command per slot per tick,
  so the bot leaves at tick t+1 and the human joins at t+2). The human's client loads the room's full state through
  the normal join path (Welcome + `StateChunk`s after the join tick, §5.3.4), so it sees everyone who is there.
- When a human leaves (explicit `Leave`) or times out (reconnect grace, capped at 10 s in open rooms), the room
  applies `Leave{slot}` and queues `Join{slot, bot: true}` for the next tick: the slot is a bot again.
- Bots stay outside `TickInputs::active` (D11): a bot `Join`/`Leave` is a relay system command every peer applies,
  and each peer's world runs the bot. Determinism is the same as for match-start bots.
- The room still closes after `empty_close_ms` (30 s) with no human; the next Play makes a new one. The match lasts
  30 min, then ends like any match (Ending 2 s, close); the web client asks for an open room again by itself.

## Slot assignment (API, `app/join_open.rs`)

`POST /v1/matchmaking/requests { mode: "open" }` answers `202 { requestId, status: "matched", match: { …ticket } }`
at once; no polling. The request row is inserted already `matched` (match id, slot), so `GET …/requests/{id}` and
the rejoin route keep working unchanged.

The game node publishes the human-held seats of each open room in the directory (D9), and slots are claimed with
the cache's atomic `incr`, so two concurrent requests (on any API instance) never get the same slot:

| Key | Writer | Value, TTL |
|---|---|---|
| `game:open:<match_id>` | node | `OpenRoomDto { seats: u8, ended: bool, updated_unix_ms }`, TTL 6 s, rewritten on every change and on the 2 s heartbeat; deleted when the room closes |
| `game:open:<match_id>:slot:<n>` | API | `incr` counter, TTL 35 s (ticket 30 s + 5 s): the claim of a ticket not yet connected |
| `game:open:new:<mode>:<region>` | API | `incr` counter, TTL 5 s: one request at a time makes a new room |

`join_open(user, mode, region)`:

1. List the live open matches of (mode, region), oldest first (Postgres).
2. For each: read `game:open:<id>`. Missing and the match is older than 20 s (the node never made the room, or it
   closed), or `ended` → mark the match `ended` and skip. Missing and younger → no human seat yet.
3. For each slot `0..8` not in `seats`: `incr game:open:<id>:slot:<n>`; the first caller (value 1) owns the slot.
   A slot whose claim is held by another request is skipped.
4. No room had a free slot: `incr game:open:new:<mode>:<region>`; the winner picks a server, writes the spec
   (mode 4, empty roster, `bots: 0xFF`), inserts the match and claims slot 0 of it. A loser waits 100 ms and goes
   back to 1 (at most 30 tries, then `TEMPORARILY_UNAVAILABLE`). The winner deletes the lock once the match row is in,
   so the waiters find the new room on their next try.
5. Insert the request row (`matched`, slot) and mint the ticket.

A claim outlives the ticket, and the seats show a connected human (and one inside the reconnect grace), so a slot
is never handed out while a ticket for it can still connect or its human can still come back.

**Rejoin** (`POST /matches/{id}/ticket`) of an open match keeps the slot (the web client's camera follows it) when
the member owns it: their request row is the newest for (match, slot), the match is live and the room is not
`ended`. The slot's claim is then renewed (whatever `incr` answers) to cover the new ticket. Otherwise
`MATCH_NOT_LIVE`.

Left as is: a rejoin can race a request whose claim `incr` answered 1 in a fresh window but whose row is not in yet
(both tickets name the slot; the room refuses the second human with `BadTicket`). One member in two tabs of the same
open room rejoins to the slot of its newest row.

The room trusts the ticket's slot and only refuses (`BadTicket`) a slot held by a different human.

## Node (`rb_game_host`)

- `RoomEffect::Seats(u8)` (open rooms only): the slots with a human link (connected, inside the grace, or a join
  queued), emitted by `step` when the mask changes.
- The dispatcher keeps `open_rooms: match → OpenRoomDto` and writes it with `RoomDirectory::open_room` on every
  change; `MatchEnded` sets `ended`; `RoomClosed`/`RoomFailed` delete the key. The heartbeat rewrites every entry
  (TTL 6 s), so a dead node's rooms disappear from the directory within 6 s.
- The dev directory ignores it (no API there).

## Web

- Lobby: "Quick match" (submit), "Open room", and "Dev duel" only in a dev build (`import.meta.env.DEV`); the
  production API refuses `duel-dev` (`UNKNOWN_MODE`). Buttons stack in one column, 44 px tall, full width up to
  320 px, so they fit a phone.
- "Open room" uses the ticket of the create response; no poll. When an open match ends, the page asks for an open
  room again after 3 s and boots a new engine.
