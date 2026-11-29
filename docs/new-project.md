# Start a game from this repo

What to rename, remove, replace or consciously keep when you fork `game-boilerplate` into a real game.
You are done when **`pnpm check:strip` exits 0** and `pnpm check` is green.

`pnpm check:strip` searches the tracked files (contents and paths) for the terms in
[`scripts/strip-terms.mjs`](../scripts/strip-terms.mjs). It **fails in this repo by design**, so it is not
part of `pnpm check`.

```bash
pnpm check:strip                        # every group, the first 40 hits of each
pnpm check:strip --all                  # every hit
pnpm check:strip --group bypass         # one group (repeatable)
pnpm check:strip apps/web packages      # only hits under these paths
```

Run it first, before you change anything: the output is your work list. It only finds what the list names,
so it does not replace reading this page.

## 1. Start the fork

```bash
git clone --depth 1 <this repo> my-game && cd my-game
rm -rf .git && git init          # or keep the history and add this repo as `upstream` to take later fixes
nvm use && pnpm install          # pnpm: the version in package.json → packageManager
pnpm generate                    # the contract layout and the wasm, both built from Rust
pnpm check
```

Commit this untouched state, so that every later step is a diff you can review. With `upstream` kept, every
rename below becomes a likely merge conflict.

## 2. Decide first

| Question | Options | Section |
|---|---|---|
| Renderer | 2D (PixiJS), 3D (three.js), or both | 4.1 |
| The demo's netcode extras: bots, open room, load generator | keep or remove each; the open room needs bots | 4.3 |
| The demo world: arena, pillars, projectiles, decorative entities, respawn, HUD | replace now, or keep until your rules exist | 4.4 |
| Temporary email sign-in | **remove before real users**; then the web client needs a real sign-in | 5 |
| Deploy | own Postgres and Redis, or a server's shared ones | 8 |

## 3. Rename

| What | Now | Where |
|---|---|---|
| Root package: name, description | `game-boilerplate`; add your `author` | `package.json` |
| Container images | `ghcr.io/<owner>/game-boilerplate-api` and `-game` | `.github/workflows/{api,game}-image.yml`, both `docker-compose.prod*.yml`, `.env.prod.example`, `docs/deploy.md` |
| Registry owner (required, no default) | `your-github-owner` | `GHCR_OWNER` in `.env.prod.example` and your deploy's environment |
| Database name and user | `boilerplate` | `docker-compose.prod.yml`, `DATABASE_URL` in `apps/rust-api/.env.example` and `crates/kernel/config/src/groups.rs` |
| Admin TOTP issuer | `Boilerplate` | `crates/modules/admin/src/domain/mod.rs` (`TOTP_ISSUER`), and its test in `totp.rs` |
| SMS texts, EN and VI | "your Boilerplate code" | `crates/modules/auth/src/app/request_phone_otp.rs`, `send_phone_changed_notice.rs` (and their tests) |
| Data export read-me | `Boilerplate: …` | `crates/modules/users/src/app/build_data_export.rs` |
| Mail senders | `Boilerplate <…@boilerplate.example.com>`, `Game <no-reply@example.com>` | `crates/kernel/config/src/groups.rs`, `crates/infra/mailer/src/lib.rs` (tests), both `.env.example` files |
| Page title | `<title>Game</title>` | `apps/web/index.html` |
| Mobile app id and name | `com.example.gameboilerplate`, `Game` | `apps/mobile/capacitor.config.ts`; in `apps/mobile/android/app`: `build.gradle`, `res/values/strings.xml` and `MainActivity.java` with its folder; in `apps/mobile/ios/App`: `App.xcodeproj/project.pbxproj` (`PRODUCT_BUNDLE_IDENTIFIER`) and `App/Info.plist` (`CFBundleDisplayName`) |
| Spec and docs | `docs/web-game-boilerplate.md` and the files that cite it | rename or replace it, then fix the references (`docs/worker-rules.md`, `docs/specs/`, `tools/check_structure`, `apps/rust-api/README.md`, `README.md` and the agent docs) |

(`crates/…` and `tools/…` are under `apps/rust-api`.)

- Postgres stores the database name and user on its **first boot**. Rename them before the first deploy; later it
  is a database migration of your own.
- An admin who already enrolled TOTP keeps the old label in their authenticator app.
- The mail templates in `crates/infra/mailer/templates/gen` are vendored: edit the files by hand for your
  wording and brand. `check:strip` has no term for them.
- The web client keeps its state under `game.*` keys in `localStorage`
  (`apps/web/src/features/match/email-sign-in.ts`, through `@repo/platform`). Rename them if another app shares your origin.

### Names a fork keeps

These are not in the term list, on purpose:

- **The `rb_` crate prefix** (`rb_<group>_<folder>`). No player or API client sees
  it, it appears in hundreds of files (package names, `use` paths, scripts, Dockerfiles), and
  `apps/rust-api/tools/check_structure` enforces it as the naming and dependency rule. Renaming it buys nothing
  and makes every upstream merge conflict. If you must, change the `KINDS` table and the rule tables of
  `check-structure.mjs` in the same commit, then run `pnpm check` and `pnpm gates:game`.
- **The `@repo/*` package scope.** Private workspace packages with a neutral name.
- **Member status `SUSPENDED` / `suspended_until`.** Live foundation code (a database column and the admin API),
  although the moderation module that used it most is gone.

## 4. The demo game

The demo is a top-down arena shooter. It exists to prove the engine and the netcode: keep what your game uses.

### 4.1 Renderer

```bash
pnpm gen renderer --keep 2d --dry-run   # or 3d: shows what would change
pnpm gen renderer --keep 2d             # needs a clean tree (--force overrides)
pnpm check && pnpm --filter web build
```

It deletes the other `packages/renderer-*` and updates the web app, the lint config and the install. Keeping 2D
also removes the three.js patch (`patches/three@0.187.0.patch` and its line in `pnpm-workspace.yaml`), keeping
3D the PixiJS one (`patches/pixi.js@8.23.0.patch`). To keep both, do nothing.

### 4.2 Mode names (`demo-modes`, failing)

| Mode | What it is | API name → game mode id |
|---|---|---|
| `arena8` | 8 players, relay (rollback), 60 Hz, bots fill empty slots | `arena8` → 1 |
| `duel` | 2 players, no bots; dev builds only | `duel-dev` → 2 |
| `arena8-sync` | 8 players, state sync, 30 Hz | `arena8-sync` → 3 |
| `open` | drop-in room, a player takes over a bot | `open` → 4 |

Give your modes their own names, even if they keep the demo's netcode. A name lives in:

- the game table `apps/rust-api/crates/game/app/src/modes.rs` and the matchmaking table
  `crates/modules/matchmaking/src/domain/mode.rs`;
- the web lobby `apps/web/src/features/match/lobby.ts` (`MODES`, `MODE_HZ`, the button labels);
- the load generator's scenarios, `crates/bins/loadbot/src/args.rs`;
- tests, e2e, benchmark names (change `apps/rust-api/bench-gate.json` with them) and docs.

`docs/specs/` and `docs/performance.md` describe the demo and hold its measurements. Rewrite them for your
game or delete them; do not keep numbers you did not measure.

### 4.3 Netcode extras (`demo-netcode`, advisory)

| Part | Keep it if | To remove |
|---|---|---|
| Bots | matches must start without a full room | `crates/sim/world/src/systems/bots.rs`, `WorldConfig::bot_mask`, matchmaking `fill_bots`, `RoomConfig::with_bots`, bot names in the HUD |
| Open room | you want drop-in play (needs bots) | the `open` entry of both mode tables, `crates/game/host/src/open_rooms.rs`, `crates/modules/matchmaking/src/app/join_open.rs`, `OpenRoomDto` and its `game:open:` keys (`crates/game/ticket/src/directory.rs` and the directory adapters), the lobby button, `docs/specs/open-room.md` |
| Load generator | you load-test the game server (recommended) | `crates/bins/loadbot`, its workspace entry, `-p rb_bin_loadbot` in `test:game` (`package.json`), its row in `check_structure`, the `GAME_ALLOW_LOADBOT_KEYS` setting |

Never allow load-bot keys on a production game node.

### 4.4 The demo world (`demo-world`, advisory)

Your rules replace the arena (`ArenaMap`, pillars), projectiles, respawn, the decorative entities ("decos", a
renderer stress load that online modes already set to 0), and the HUD (`apps/web/src/features/hud`: kill feed,
scoreboard, help text, player names) with `apps/web/src/features/arena-camera`. The rules are in
`crates/sim/world`, the shared layout in `crates/sim/contract`, and both renderers draw it.

The advisory groups also hit engine code that merely carries these words. Treat them as a review list: the goal
is that every hit left is one you meant to keep.

After a change to the rules or the contract:

1. Bump `RULES_VERSION` (`crates/sim/world/src/lib.rs`). It is part of the network fingerprint, so old clients
   cannot join new rooms.
2. `pnpm generate` (contract layout, `contract.fingerprint`, wasm).
3. Remake the goldens **only for an intended change**, in `apps/rust-api`, and read the diff:
   ```bash
   UPDATE_GOLDEN=1 cargo test -p rb_sim_world --test replay
   UPDATE_GOLDEN=1 cargo test -p rb_sim_netcode --test golden
   UPDATE_GOLDEN=1 cargo test -p rb_game_room --test client_e2e net_replay
   UPDATE_GOLDEN=1 cargo test -p rb_bin_contract_gen
   ```
4. `pnpm check`, `pnpm gates:game`, `pnpm gates:web`. A different simulation also moves the wasm hash
   (`scripts/check-wasm-hash.mjs`) and the benchmarks (`scripts/bench-gate.mjs`).

## 5. Temporary hacks and stand-ins

### 5.1 Email sign-in without a code (`bypass`, failing)

While `AUTH_EMAIL_BYPASS=true`, **anyone can sign in as any email address**, including an existing member's.

> `.env.prod.example` currently sets `AUTH_EMAIL_BYPASS=true`, although the compose files and the code default to
> `false`. If you paste that file into your deploy, the bypass is **on**. Set it to `false` first, then remove it.

Remove the whole feature:

- API: `crates/modules/auth/src/{app,http}/sign_in_with_email_bypass.rs`, their `mod` lines and route, the
  setting and startup warning in `modules/auth/src/lib.rs` and `app/mod.rs` (and `app/testing.rs`),
  `email_bypass` in `crates/kernel/config/src/groups.rs`.
- Config and docs: the variable in both compose files and both `.env.example` files, its row in `docs/deploy.md`.
- Web: the lobby's email field and its "No password, no code" line (`lobby.ts`). `email-sign-in.ts` also holds
  `ApiError`, `apiError`, `errorLine` and the token store, which the lobby and `match-api.ts` use: move those to
  a file of their own before you delete it.

The web client then has **no sign-in screen** (`?token=<access token>` still works). Build one on the email-OTP
routes (`POST /v1/auth/email-otp`, then `/verify`), phone OTP or social sign-in before you open the game.

### 5.2 Stubs and placeholders (`stubs`, advisory)

| Stand-in | In production | You do |
|---|---|---|
| `SMS_PROVIDER=stub` (logs the code), `email` (mails it to a sandbox) | refused at boot; compose fixes `twilio` | keep for dev; set the Twilio values and `SMS_ALLOWED_COUNTRIES` (default `VN`) |
| Mail log driver when `SMTP_HOST` is empty (one-time codes land in the log) | refused at boot | configure SMTP |
| Seeded Terms, Privacy and Community Guidelines | published as they are | **replace them** in the admin API before real users |
| Dev ticket key pair in `apps/rust-api/.env.example` (`DEV_SEED`) | a missing key is refused; a **malformed** one falls back to the public key with only a log line | generate your own pair; search the log for `using the dev key` |

## 6. Traces of absent modules (`removed-modules`, failing)

The API has no chat, file, moderation, notification, photo, realtime, safety, subscription or support module
(`docs/decisions.md` "API scope"). What still names them:

- **Config:** `PHOTO_CDN_URL` is read by the config and both compose files for a photo feature that is not here.
- **Unused read providers:** the `*_reads` providers in `modules/{admin,auth,users}` and the DTOs in
  `modules/users_port` that would serve those modules. Delete those no crate uses.
- **Sample names** in `infra/events`, `infra/storage` and `infra/observability` tests and doc comments.

Build one of those modules? Remove its lines from the term list.

## 7. New secrets and keys

Generate every one for your game; never reuse this repo's examples or another project's values. Commands:
[`docs/deploy.md` "Secrets"](deploy.md#secrets).

| Secret | Notes |
|---|---|
| `POSTGRES_PASSWORD` | URL-safe; stored on the first boot |
| `JWT_PRIVATE_KEY`, `JWT_PUBLIC_KEY` | RS256 pair |
| `AUTH_OTP_SECRET`, `APP_ENCRYPTION_KEY`, `MARKETING_UNSUBSCRIBE_SECRET` | three different values. Changing the encryption key later makes stored TOTP secrets unreadable. Production still requires the unsubscribe secret, although no module here reads it |
| `MATCHMAKING_TICKET_KEY`, `GAME_TICKET_KEYS` | your own Ed25519 pair; or `cargo run -p rb_game_ticket --features sign --example keygen` |
| `ADMIN_EMAIL`, `ADMIN_PASSWORD` | first admin, 12+ characters |
| Third parties, as you use them | SMTP, Twilio, Google / Apple / Facebook sign-in, S3 storage, `SENTRY_DSN`, `POSTHOG_KEY` |

Keep them in the deploy's environment, never in the repository.

## 8. Deploy changes (`deploy`, failing; `deploy-review`, advisory)

[`docs/deploy.md`](deploy.md) is the procedure. For a new game:

1. **Domains:** three of your own, for the web client, the API and the game WebSocket. Set `PUBLIC_WEB_URL`,
   `PUBLIC_API_URL`, `GAME_PUBLIC_URL`, `CORS_ALLOWED_ORIGINS`, `GAME_ALLOWED_ORIGINS` and, at web build time,
   `VITE_API_URL`. Replace every `game.example.com`, `api.example.com` and `play.example.com` placeholder.
2. **Images:** your names and `GHCR_OWNER`. The workflows push to `ghcr.io/<repository owner>/…` and run **only
   by hand** (`workflow_dispatch`). Run both before the first deploy. Packages of a private repository are
   private: make them public or give the server a registry login.
3. **Cloudflare Pages:** a new project (for example `my-game-web`), build command `bash scripts/build-pages.sh`,
   output `apps/web/dist`.
4. **Dokploy:** one Compose service on your repository, with **one** of:
   - `docker-compose.prod.yml`: the stack with its own Postgres and Redis. Back up their volumes.
   - `docker-compose.prod-shared.yml`: a server that already runs them. Set `DATABASE_URL` (own database and
     role), `REDIS_URL` (a free db index) and a `REDIS_KEY_PREFIX` **no other app uses**; the shared Redis needs
     `maxmemory-policy noeviction`, and the external `dokploy-network` must exist.

   Delete the file you do not use, or keep the two in step.
5. Set `GAME_SERVER_ID`, and check the deploy as in `docs/deploy.md` "Check after deploying".

A fork that deploys elsewhere removes or rewrites these files; `deploy-review` lists the places.

## 9. Database

The files in `apps/rust-api/migrations` are applied migrations: never edit one that any database has run (sqlx
checks the checksum). Add new ones. The term list allows the existing three **by name**, so your new migrations
are checked. If no database exists yet and you replace them with your own baseline, update those names in
`ALLOW`.

## 10. Finish: `pnpm check:strip` clean

| Group | Fails | Finds |
|---|---|---|
| `identity` | yes | this template's names, owner, images, database, brand texts, page title |
| `deploy` | yes | the deploy placeholders: example domains and registry owner |
| `bypass` | yes | the temporary email sign-in |
| `demo-modes` | yes | the demo's mode names |
| `removed-modules` | yes | vocabulary of the product modules that are not here |
| `stubs` | review | development stand-ins and placeholders (5.2) |
| `demo-netcode` | review | bots, load generator, open room (4.3) |
| `demo-world` | review | the demo arena shooter (4.4) |
| `deploy-review` | review | where the template deploys to, and public IP addresses (8) |

- Remove or rename a hit. If you reviewed it and it stays, add it to `ALLOW` in `scripts/strip-terms.mjs` with a
  reason, as narrow as you can (a path and a `line` pattern).
- Drop a pattern only when your game keeps the thing it names, never to silence a hit.
- If your own game uses a listed word (a `duel` mode, projectiles, a photo feature), that is such a case: remove
  the pattern.
- `docs/decisions.md` is allowed as history. Keep it and add your entries, or start a new one.
- This page and the term list are allowed too. Delete both, with the `check:strip` script in `package.json`,
  once you no longer need them.

Checklist:

- [ ] `pnpm check:strip` exits 0, and you read the advisory groups
- [ ] `pnpm check`, `pnpm gates:game` and `pnpm gates:web` pass
- [ ] `AUTH_EMAIL_BYPASS` is gone, and players have a real way to sign in
- [ ] every secret is new, and the dev ticket pair is nowhere in your deploy
- [ ] the placeholder legal documents are replaced
- [ ] a deployed build passes `docs/deploy.md` "Check after deploying"
