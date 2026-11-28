#!/usr/bin/env bash
# Postgres and Redis for the rust-api tests. Usage: test-stack.sh up|down|env
#   up    start the containers, wait until ready, apply the sqlx migrations (rb_bin_cli migrate up)
#   down  stop and remove them
#   env   print the exports for DATABASE_URL and REDIS_URL
# Names and ports are overridable so parallel test phases never collide.
set -euo pipefail

PREFIX="${RB_STACK_PREFIX:-rb1-29}"
PG_PORT="${RB_STACK_PG_PORT:-55400}"
REDIS_PORT="${RB_STACK_REDIS_PORT:-55401}"
DB_URL="postgresql://postgres:postgres@127.0.0.1:${PG_PORT}/postgres?sslmode=disable"
REDIS_URL="redis://127.0.0.1:${REDIS_PORT}/0"
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"

case "${1:-}" in
  up)
    docker rm -f "${PREFIX}-pg" "${PREFIX}-redis" >/dev/null 2>&1 || true
    docker run -d --name "${PREFIX}-pg" -p "${PG_PORT}:5432" -e POSTGRES_PASSWORD=postgres postgres:16-alpine >/dev/null
    docker run -d --name "${PREFIX}-redis" -p "${REDIS_PORT}:6379" redis:7-alpine >/dev/null
    for _ in $(seq 1 60); do
      docker exec "${PREFIX}-pg" pg_isready -U postgres >/dev/null 2>&1 && break
      sleep 1
    done
    sleep 2
    (cd "${ROOT}/apps/rust-api" && DATABASE_URL="${DB_URL}" cargo run -q -p rb_bin_cli -- migrate up)
    ;;
  down)
    docker rm -f "${PREFIX}-pg" "${PREFIX}-redis" >/dev/null 2>&1 || true
    ;;
  env)
    echo "export DATABASE_URL='${DB_URL}'"
    echo "export REDIS_URL='${REDIS_URL}'"
    ;;
  *)
    echo "usage: $0 up|down|env" >&2
    exit 2
    ;;
esac
