# Deploy

| Part | Where | From |
|---|---|---|
| `apps/web` | Cloudflare Pages | `scripts/build-pages.sh` → `apps/web/dist` |
| `bins/api`, `bins/game`, Postgres, Redis | Dokploy, one Compose service | `docker-compose.prod.yml` |

The browser calls the API at `VITE_API_URL`. A match ticket carries the game server's WebSocket URL
(`serverUrl`, from `GAME_PUBLIC_URL`), so the web build has no game URL of its own.

## Domains

Example names; use your own.

| Domain | Points to | Serves |
|---|---|---|
| `game.example.com` | Cloudflare Pages (custom domain of the project) | the web client |
| `api.example.com` | the Dokploy server (A/AAAA) → service `api`, port 7001 | REST under `/v1` |
| `play.example.com` | the Dokploy server (A/AAAA) → service `game`, port 7000 | WebSocket `wss://play.example.com/play` |

Keep `api` and `play` **DNS only** in Cloudflare (grey cloud). If you proxy the API through Cloudflare, there
are two hops: configure Traefik's `forwardedHeaders.trustedIPs` with Cloudflare's ranges and set
`TRUST_PROXY_HOPS=2`. Without the trusted ranges every client has Cloudflare's address in the rate limits.

## Ports

| Service | Port | Exposure |
|---|---|---|
| `api` | 7001 | public through Traefik (HTTPS) |
| `game` | 7000 (`/play`) | public through Traefik (WSS) |
| `game` admin | 7001 inside the `game` container | private: `/metrics` has no authentication |
| `postgres` | 5432 | private |
| `redis` | 6379 | private |

The compose file publishes no host ports. Do not add a domain for the admin port.

The image builds `rb_bin_game` without the `agent-debug` feature, so its admin port has no `/debug/*` routes. Do
not add the feature to a deployed build: such a binary refuses `GAME_ENV=production` ([debug.md](debug.md)).

## Health endpoints

| URL | Means | Used by |
|---|---|---|
| api `GET /healthz` | the process answers | compose healthcheck |
| api `GET /readyz` | database and cache answer, not draining (else 503) | uptime monitor |
| game `GET :7001/healthz` | the process answers | compose healthcheck |
| game `GET :7001/readyz` | not draining | inside the network only |
| game `GET :7001/metrics` | Prometheus | inside the network only |

The healthchecks use `/healthz` because Traefik removes an unhealthy container from routing.

## Dokploy

It needs:

1. A **Compose** service (Docker Compose type) on this repository, compose path `./docker-compose.prod.yml`.
2. The variables of [`.env.prod.example`](../.env.prod.example) in the **Environment** tab, filled in.
3. Two entries in the **Domains** tab, both HTTPS with a Let's Encrypt certificate and path `/`:
   `api.example.com` → service `api`, port 7001; `play.example.com` → service `game`, port 7000.
   Dokploy adds the Traefik labels and its network. Traefik forwards WebSocket upgrades without extra settings.
4. The images on GHCR (next section). The server only pulls them, it does not build.
5. A backup of the `postgres-data` volume (or Dokploy's database backup). `redis-data` holds the job queue.

### Images

`ghcr.io/<owner>/game-boilerplate-api` and `ghcr.io/<owner>/game-boilerplate-game` are built and pushed by two
GitHub workflows that run only by hand: Actions → **API image** / **Game image** → Run workflow, with a
comma-separated `tags` input (default `latest`, e.g. `latest,v0.1.0`). Run both before the first deploy, and
again after a backend change; then redeploy in Dokploy. `IMAGE_TAG` picks the tag (default `latest`).

GHCR packages of a private repository are private. Either make both packages public (package settings →
Change visibility), or add a registry in Dokploy (`ghcr.io`, your GitHub user, a classic token with
`read:packages`) and select it on the service.

On every deploy the one-shot `migrate` service runs `cli migrate up` and `cli seed` (both safe to repeat), and
`api` starts only after it exits with 0. If the API does not start, read the `migrate` log first. The seed
publishes **placeholder** Terms, Privacy and Community Guidelines: replace them in the admin API before real
users sign up.

Run one replica of `api` (`DEPLOY_MODE=single` also runs the job worker in it) and one of `game`. A redeploy
drains the game node: no new matches, and running ones get `GAME_DRAIN_GRACE_S` (30 s) to end. Raise it, and
`GAME_STOP_GRACE_PERIOD` above it, if matches must not be cut.

## Variables

`.env.prod.example` lists every variable the compose file reads; `apps/rust-api/.env.example` says what each
API setting means. Compose refuses to start without the first group.

| Variable | Value |
|---|---|
| `GHCR_OWNER` | the lowercase GitHub user or organisation that owns the images |
| `POSTGRES_PASSWORD` | URL-safe; stored by Postgres on the first boot |
| `PUBLIC_API_URL` | `https://api.example.com` |
| `PUBLIC_WEB_URL` | `https://game.example.com` |
| `CORS_ALLOWED_ORIGINS` | the Pages origins, exact, comma separated |
| `GAME_ALLOWED_ORIGINS` | the same origins; `/play` answers 403 to any other |
| `GAME_PUBLIC_URL` | `wss://play.example.com/play` |
| `JWT_PRIVATE_KEY`, `JWT_PUBLIC_KEY` | RS256 pair, base64 PEM |
| `AUTH_OTP_SECRET`, `APP_ENCRYPTION_KEY`, `MARKETING_UNSUBSCRIBE_SECRET` | three different random values |
| `MATCHMAKING_TICKET_KEY`, `GAME_TICKET_KEYS` | Ed25519 seed and `1:<public key>` |
| `MATCHMAKING_FILL_WAIT_MS` | optional, default `1000`: how long `arena8` waits for more players before bots fill the room; `0` starts a solo player at once |
| `AUTH_EMAIL_BYPASS` | **temporary**, default `false`: `true` lets anyone sign in as any email with no code (`POST /v1/auth/email-bypass`, the web lobby's email field). Turn it off and remove it before real users |
| `SMTP_HOST`, `MAIL_FROM` | the mail server and sender; set `SMTP_PORT`, `SMTP_USER`, `SMTP_PASSWORD`, `SMTP_SECURE` to match |

Fixed in the compose file, so not variables: `APP_ENV=production`, `GAME_ENV=production`, the database and Redis
URLs, the Redis drivers, `DEPLOY_MODE=single`, `GAME_DIRECTORY=redis`, `SMS_PROVIDER=twilio`.

`TRUST_PROXY_HOPS` is 1 (Dokploy's Traefik): the API then reads the client address from `X-Forwarded-For` for
its rate limits. The game node does not limit by address and has no such setting.

A page on another origin, such as a `*.pages.dev` preview, works only if its exact origin is in both origin
lists. Wildcards are not supported.

Keep `GAME_REGION=local`: it is the matchmaker's default, and the web client asks for another region only with
`?region=`.

### Secrets

Needs OpenSSL 3 (macOS: `brew install openssl@3`; the system LibreSSL has no Ed25519 here).

```bash
openssl rand -hex 32        # POSTGRES_PASSWORD
openssl rand -base64 32     # run once each: AUTH_OTP_SECRET, APP_ENCRYPTION_KEY, MARKETING_UNSUBSCRIBE_SECRET

openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out jwt.pem
openssl pkey -in jwt.pem -pubout -out jwt.pub.pem
echo "JWT_PRIVATE_KEY=$(base64 < jwt.pem | tr -d '\n')"
echo "JWT_PUBLIC_KEY=$(base64 < jwt.pub.pem | tr -d '\n')"

openssl genpkey -algorithm ed25519 -out ticket.pem
echo "MATCHMAKING_TICKET_KEY=$(openssl pkey -in ticket.pem -outform DER | tail -c 32 | base64)"
echo "GAME_TICKET_KEYS=1:$(openssl pkey -in ticket.pem -pubout -outform DER | tail -c 32 | base64)"

rm jwt.pem jwt.pub.pem ticket.pem
```

With Rust, `cargo run -p rb_game_ticket --features sign --example keygen` (in `apps/rust-api`) prints the ticket
pair too. The ticket keys in the `.env.example` files are public: never deploy them. **A malformed
`MATCHMAKING_TICKET_KEY` does not stop the API:** it logs `bad MATCHMAKING_TICKET_KEY; using the dev key` and
signs with the public key. Search the log for that line after the first deploy.

## Cloudflare Pages

| Setting | Value |
|---|---|
| Root directory | the repository root |
| Build command | `bash scripts/build-pages.sh` |
| Build output directory | `apps/web/dist` |
| `VITE_API_URL` | `https://api.example.com` (no `/v1`) |
| `NODE_VERSION` | the content of `.nvmrc` |
| `PNPM_VERSION` | the version in `package.json` → `packageManager` |

The build needs the wasm and the contract layout, which are generated from Rust and not committed. The Pages
image has no Rust, so the script installs it and the `wasm-bindgen` CLI. That runs on every build and takes
several minutes.

To build on your own machine and upload instead:

```bash
pnpm generate
VITE_API_URL=https://api.example.com pnpm --filter web build
npx wrangler pages deploy apps/web/dist --project-name <project>
```

`VITE_API_URL` is written into the bundle, so changing it needs a rebuild. The script stops a Pages build that
does not set it.

It also stops a build with `VITE_AGENT_DEBUG` set, or whose output contains the agent debug API (`__agent`,
[docs/debug.md](debug.md)). Do not add that variable to the Pages settings.

`apps/web/public/` is copied into the output:

- `_headers`: `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp` (without
  them there is no `SharedArrayBuffer` and the engine drops to tier B), a one-year immutable cache for the hashed
  files in `/assets/`, and `Content-Type: application/wasm`. Under `require-corp`, a third-party script, image or
  iframe loads only if it sends CORP or CORS headers (spec §15).
- `404.html`: the app has one page and uses query parameters, so it needs no SPA fallback.

## Check after deploying

```bash
curl -fsS https://api.example.com/readyz
curl -sI https://game.example.com | grep -i cross-origin   # both headers
# 101 for your origin, 403 for any other:
curl -s -o /dev/null -w '%{http_code}\n' --http1.1 --max-time 5 -H 'Origin: https://game.example.com' \
  -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' \
  -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' https://play.example.com/play
```

The online lobby is `https://game.example.com/?online=1`. Its only sign-in is the email field, which works with
`AUTH_EMAIL_BYPASS=true` (temporary, see the table above). Without it, pass an access token as `?token=`, which you
get from the API's sign-in endpoints (for example `POST /v1/auth/email-otp`, then `/v1/auth/email-otp/verify`).

## Run the stack locally

```bash
docker compose -f docker-compose.prod.yml --env-file <filled env file> config -q   # validate
docker compose -f docker-compose.prod.yml --env-file <filled env file> up -d --wait              # GHCR images
docker compose -f docker-compose.prod.yml -f docker-compose.build.yml --env-file <filled env file> up -d --build --wait  # from source
```

A source build needs about 8 GiB of memory (both are Rust release builds).

On macOS with Podman, if a build fails with `faccessat ...: connection refused`, the machine's `/Users` mount is
stale. Restart the machine, or build through its API socket so the context is uploaded:
`DOCKER_HOST=unix://<podman machine inspect socket> DOCKER_BUILDKIT=0 docker-compose ... build`.

## Server with a shared Postgres and Redis

`docker-compose.prod-shared.yml` is the same stack without the `postgres` and `redis` containers, for a server
that already runs shared ones. Set `DATABASE_URL` (a database and role made for this app),
`REDIS_URL` (a free db index) and a unique `REDIS_KEY_PREFIX` (e.g. `my-game:`); `POSTGRES_PASSWORD` is not used.
The shared Redis must use `maxmemory-policy noeviction`, since the job queue lives there. Keep this file in step
with `docker-compose.prod.yml` when either changes.

## Redis keys and their lifetime

Every key lives under `REDIS_KEY_PREFIX` (default `app:`, written `<p>` below) and has a TTL or a cap. A change
that writes a new key declares its lifetime in the same change.

| Key pattern | Written by | TTL or cap |
|---|---|---|
| `<p>queue:jobs:data` (hash), `<p>queue:jobs:data::result` (hash), `<p>queue:jobs:done` and `:dead` (sorted sets) | apalis-redis, one entry per job | the queue cleanup (below): done jobs 24 h, dead jobs 7 days |
| `<p>queue:jobs:active`, `:scheduled`, `:signal`, `:consumers`, `:inflight:<worker>` | apalis-redis | queue structures: waiting and delayed jobs, the live workers. Redis deletes an empty set or list |
| `<p>queue:job:<id>` | queue wrapper (dedupe hold) | delay + 1 day, deleted when the job finishes |
| `<p>queue:schedule:<id>:<tick>` | queue wrapper (tick claim, also the cleanup's) | 1 day |
| `<p>queue:cancel:<id>` | queue wrapper | 7 days |
| `<p>queue:cleanup:last` | queue cleanup (last run, JSON) | 7 days |
| `<p><module key>` (sign-in codes and attempts, restore tokens, session and consent caches, matchmaking and game directory entries `game:match:*`, `game:srv:*`) | `Cache::set` / `Cache::incr` | every call passes a TTL (6 s to a few days); no production code passes a zero TTL |
| `<p>rl:...`, `<p><key>:<window start>` | rate limiter (`Cache::incr`) | the rest of the window |
| pub/sub channels `<p><topic>` | `PUBLISH` / `SUBSCRIBE` | no keys: nothing is stored |

**Queue cleanup.** apalis-redis never deletes a finished job: `done_job.lua` and `kill_job.lua` add the id to the
done or dead set and write the result to `<data hash>::result`, and the payload stays in the data hash. The Redis
driver (`rb_infra_queue`, `drivers/redis.rs`) runs a cleanup on the processes that run the workers: at start and at
every boundary of `QUEUE_REDIS_CLEANUP_INTERVAL_S` (default 3600, 0 = off) the process that wins the tick claim
(`queue:schedule:queue-redis-cleanup:<tick>`) removes the jobs older than `QUEUE_DONE_RETENTION_S` (default 86400,
done set) and `QUEUE_DEAD_RETENTION_DAYS` (default 7, dead set) from the set, the data hash and `::result`, in
batches of `QUEUE_REDIS_CLEANUP_BATCH` (default 500, 1..=1000; one Lua script per batch, selected by score with
`ZRANGEBYSCORE ... LIMIT`), and logs `queue: redis cleanup` with the removed counts and the milliseconds. The key
names come from the apalis-redis `Config`. All four variables are optional (see `apps/rust-api/.env.example`).

Check a server with SCAN, never `KEYS`: `redis-cli --scan --pattern 'app:*' | wc -l`, and with the real prefix
`redis-cli ZCARD app:queue:jobs:done`, `ZCARD app:queue:jobs:dead`, `HLEN app:queue:jobs:data`,
`HLEN app:queue:jobs:data::result`.
