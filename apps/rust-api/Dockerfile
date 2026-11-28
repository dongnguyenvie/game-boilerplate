# syntax=docker/dockerfile:1
# Build context: the repository root (`docker build -f apps/rust-api/Dockerfile .`). Builds the api,
# worker and cli binaries. The mail templates are embedded in the binaries at build time
# from crates/infra/mailer/templates/gen, which must hold an export (see docs/decisions.md).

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
RUN cargo chef cook --release -p rb_bin_api -p rb_bin_worker -p rb_bin_cli --recipe-path recipe.json
COPY apps/rust-api .
RUN test -s crates/infra/mailer/templates/gen/manifest.json || { \
      echo "mail templates not exported: templates/gen has no manifest.json" >&2; \
      exit 1; }
RUN cargo build --release -p rb_bin_api -p rb_bin_worker -p rb_bin_cli

FROM debian:trixie-slim
# curl is for the container healthcheck.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/rb_bin_api /usr/local/bin/api
COPY --from=builder /app/target/release/rb_bin_worker /usr/local/bin/worker
COPY --from=builder /app/target/release/rb_bin_cli /usr/local/bin/cli
USER 65532:65532
EXPOSE 7001
ENTRYPOINT ["/usr/local/bin/api"]
