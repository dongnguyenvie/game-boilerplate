#!/usr/bin/env bash
# Cluster smoke test: DEPLOY_MODE=cluster on the redis
# drivers boots `rb_bin_api --worker=false` beside `rb_bin_worker`, both healthy, a job enqueued
# by the api runs in the worker, and both stop cleanly on SIGTERM.
#
# Needs a Postgres with the sqlx migrations applied (pnpm --filter rust-api db:migrate) and a Redis; no Docker here.
#   DATABASE_URL=postgresql://... REDIS_URL=redis://127.0.0.1:6379/0 scripts/cluster-smoke.sh
# Optional: SMOKE_API_PORT (default 17134), SMOKE_DIR (logs, default a mktemp dir),
# CARGO_TARGET_DIR (where the built binaries are; the script builds them first).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${DATABASE_URL:?set DATABASE_URL (Postgres with the sqlx migrations applied)}"
: "${REDIS_URL:?set REDIS_URL (redis://...)}"
API_PORT="${SMOKE_API_PORT:-17134}"
SMOKE_DIR="${SMOKE_DIR:-$(mktemp -d)}"
mkdir -p "$SMOKE_DIR"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
API_BIN="$TARGET/debug/rb_bin_api"
WORKER_BIN="$TARGET/debug/rb_bin_worker"
PREFIX="smoke-$$:"
API_PID=""
WORKER_PID=""

fail() {
  echo "FAIL: $*" >&2
  echo "logs: $SMOKE_DIR" >&2
  exit 1
}

cleanup() {
  for pid in $API_PID $WORKER_PID; do
    kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null || true
  done
}
trap cleanup EXIT

# The cluster environment: redis drivers, one key prefix per run (shared Redis), short shutdown.
cluster_env() {
  export DEPLOY_MODE=cluster CACHE_DRIVER=redis PUBSUB_DRIVER=redis QUEUE_DRIVER=redis
  export REDIS_URL DATABASE_URL REDIS_KEY_PREFIX="$PREFIX"
  export APP_ENV=development SHUTDOWN_TIMEOUT_MS=15000 SHUTDOWN_DRAIN_MS=1000
  export RUST_LOG="${RUST_LOG:-info,rb_infra_events=debug}"
}

# Waits until `needle` is in `file`, at most `secs` seconds.
wait_for_log() {
  local file="$1" needle="$2" secs="$3"
  for _ in $(seq 1 $((secs * 4))); do
    grep -q -- "$needle" "$file" 2>/dev/null && return 0
    sleep 0.25
  done
  return 1
}

# Runs `bin args` with the current environment; it must exit non-zero within 30 s (a boot
# refusal). A process still running after 30 s booted, so the refusal did not hold.
expect_refused() {
  local log="$1"; shift
  "$@" >"$log" 2>&1 &
  local pid=$!
  for _ in $(seq 1 120); do
    if ! kill -0 "$pid" 2>/dev/null; then
      wait "$pid" && return 1 || return 0
    fi
    sleep 0.25
  done
  kill -KILL "$pid" 2>/dev/null || true
  return 1
}

[ -x "$API_BIN" ] && [ -x "$WORKER_BIN" ] || (cd "$ROOT" && cargo build -q -p rb_bin_api -p rb_bin_worker)

# Refusals (boot must exit non-zero within seconds, before serving anything).
echo "refusal 1: cluster with a memory cache driver"
(
  cluster_env
  export CACHE_DRIVER=memory
  export PORT=$((API_PORT + 1))
  expect_refused "$SMOKE_DIR/refuse-cache.log" "$API_BIN" --worker=false \
    || fail "api booted with DEPLOY_MODE=cluster and CACHE_DRIVER=memory"
) || fail "refusal 1 did not hold"

echo "refusal 2: --worker=false with QUEUE_DRIVER=memory"
(
  export DEPLOY_MODE=single CACHE_DRIVER=memory PUBSUB_DRIVER=memory QUEUE_DRIVER=memory
  export PORT=$((API_PORT + 2))
  expect_refused "$SMOKE_DIR/refuse-queue.log" "$API_BIN" --worker=false \
    || fail "api booted with --worker=false on QUEUE_DRIVER=memory"
) || fail "refusal 2 did not hold"

# The cluster: api without workers, and the worker process.
(
  cluster_env
  export PORT="$API_PORT"
  exec "$API_BIN" --worker=false
) >"$SMOKE_DIR/api.log" 2>&1 &
API_PID=$!
(
  cluster_env
  exec "$WORKER_BIN"
) >"$SMOKE_DIR/worker.log" 2>&1 &
WORKER_PID=$!

wait_for_log "$SMOKE_DIR/api.log" "listening" 60 || fail "api did not listen"
wait_for_log "$SMOKE_DIR/worker.log" "workers, schedules and events relay running" 60 \
  || fail "worker did not start its workers"

# Health: liveness and readiness of the api (DB and cache checks), and the worker alive.
curl -fsS "http://127.0.0.1:$API_PORT/healthz" >/dev/null || fail "/healthz"
curl -fsS "http://127.0.0.1:$API_PORT/readyz" >/dev/null || fail "/readyz"
kill -0 "$WORKER_PID" 2>/dev/null || fail "worker exited after boot"
echo "healthy: api /healthz /readyz, worker running"

# Enqueue one job from the api side (the same config and redis queue), and see the worker run it.
(
  cluster_env
  cd "$ROOT"
  cargo run -q -p rb_app --example cluster_enqueue
) | tee "$SMOKE_DIR/enqueue.log"
grep -q "enqueued housekeeping.events-outbox-sweep" "$SMOKE_DIR/enqueue.log" || fail "enqueue"
wait_for_log "$SMOKE_DIR/worker.log" "events: outbox sweep" 30 \
  || fail "worker did not run the enqueued job"
if grep -q "events: outbox sweep" "$SMOKE_DIR/api.log"; then
  fail "the api process ran a job although --worker=false"
fi
echo "job enqueued by the api ran in the worker"

# SIGTERM both; each must exit 0 within the shutdown budget.
kill -TERM "$API_PID" "$WORKER_PID"
deadline=$((SECONDS + 25))
while kill -0 "$API_PID" 2>/dev/null || kill -0 "$WORKER_PID" 2>/dev/null; do
  [ "$SECONDS" -lt "$deadline" ] || fail "api or worker still running 25s after SIGTERM"
  sleep 0.25
done
api_status=0
worker_status=0
wait "$API_PID" || api_status=$?
wait "$WORKER_PID" || worker_status=$?
API_PID=""
WORKER_PID=""
[ "$api_status" -eq 0 ] || fail "api exit status $api_status after SIGTERM"
[ "$worker_status" -eq 0 ] || fail "worker exit status $worker_status after SIGTERM"
grep -q "stopped" "$SMOKE_DIR/api.log" || fail "api log has no 'stopped'"
grep -q "stopped" "$SMOKE_DIR/worker.log" || fail "worker log has no 'stopped'"

echo "PASS: cluster boot, job run and clean SIGTERM stop (logs: $SMOKE_DIR)"
