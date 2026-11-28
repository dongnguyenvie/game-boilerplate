#!/usr/bin/env bash
# The Cloudflare Pages build command (docs/deploy.md): `bash scripts/build-pages.sh`, output
# directory apps/web/dist. The web build needs the wasm and the contract layout generated from Rust
# (both gitignored), and the Pages build image has no Rust, so this installs what is missing.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -n "${CF_PAGES:-}" ] && [ -z "${VITE_API_URL:-}" ]; then
  echo "build-pages: set VITE_API_URL in the Pages build settings" >&2
  exit 1
fi

# The agent debug API (docs/debug.md) is for local builds only.
if [ -n "${VITE_AGENT_DEBUG:-}" ]; then
  echo "build-pages: unset VITE_AGENT_DEBUG, a deployed build must not have the agent debug API" >&2
  exit 1
fi

# The same pin as the Dockerfiles and rust-toolchain.toml.
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.99.1}"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --target wasm32-unknown-unknown

# The CLI must equal the crate pin (scripts/build-wasm.mjs checks it again).
pin="$(grep -A1 '^name = "wasm-bindgen"$' apps/rust-api/Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')"
if [ "$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2)" != "$pin" ]; then
  cargo install wasm-bindgen-cli --version "=$pin" --locked
fi

# Pages installs the dependencies before the build command; a plain machine may not have.
[ -d node_modules ] || pnpm install --frozen-lockfile

pnpm generate
pnpm --filter web build
# A second guard: an .env.local with VITE_AGENT_DEBUG=1 would also build it in.
if grep -rqF '__agent' apps/web/dist; then
  echo "build-pages: apps/web/dist contains the agent debug API (__agent); check apps/web/.env*" >&2
  exit 1
fi
