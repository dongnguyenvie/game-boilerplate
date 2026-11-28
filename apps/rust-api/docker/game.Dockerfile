# syntax=docker/dockerfile:1
# The game server node (docs/specs/server.md §5.8). Build context: the repository root
# (`docker build -f apps/rust-api/docker/game.Dockerfile .`). No gate builds it.

# The builder and the runtime are the same Debian release: a newer builder glibc would not load.
# Pinned: apalis-redis 0.7.4 does not compile on the newest stable (never-type fallback), and
# the same version as rust-toolchain.toml; RUSTUP_TOOLCHAIN uses the image's toolchain without
# installing that file's components and target on top.
ARG RUST_VERSION=1.99.1
FROM rust:${RUST_VERSION}-slim-trixie AS chef
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION}
RUN cargo install cargo-chef --locked
WORKDIR /app

FROM chef AS planner
COPY apps/rust-api .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config cmake make && rm -rf /var/lib/apt/lists/*
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook -p rb_bin_game --profile game-release --recipe-path recipe.json
COPY apps/rust-api .
RUN cargo build -p rb_bin_game --profile game-release

FROM debian:trixie-slim
# curl is for the container healthcheck.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/game-release/rb_bin_game /usr/local/bin/game
USER 65532:65532
# 7000: WebSocket /play (public, behind TLS), 7001: admin (/metrics, /healthz, /readyz; keep private).
EXPOSE 7000 7001
ENV GAME_BIND=0.0.0.0:7000 GAME_ADMIN_BIND=0.0.0.0:7001
ENTRYPOINT ["/usr/local/bin/game"]
