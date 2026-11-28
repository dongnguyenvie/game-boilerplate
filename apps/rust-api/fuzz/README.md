# Fuzz targets (T2, `docs/specs/server.md` §10)

The decoders a game node or client runs on bytes from the network, under libFuzzer: no panic and
bounded time on any input. Run by hand on your machine. Needs
nightly and cargo-fuzz (`rustup toolchain install nightly --profile minimal`,
`cargo install cargo-fuzz --locked`).

| Target          | Covers                                                         |
| --------------- | -------------------------------------------------------------- |
| `decode_input`  | `rb_sim_netcode::decode_input` (client → server `Input`)       |
| `relay_reader`  | `RelayReader` and every tick block (server → client relay)     |
| `delta_reader`  | `DeltaReader` records, with and without baselines (state sync) |
| `decode_hello`  | `decode_control::<Hello>` (a node's first read)                |
| `ticket_verify` | `TicketVerifier::verify` against two keys, any clock           |

Run one, seeded with the T1 golden wire vectors (the second corpus directory is read only):

```sh
cd apps/rust-api/fuzz
cargo +nightly fuzz run relay_reader corpus/relay_reader ../crates/sim/netcode/tests/golden \
  -- -max_total_time=300 -timeout=2
```

A crash leaves its input in `artifacts/<target>/`; `cargo +nightly fuzz run <target> <file>`
replays it. Turn it into a unit test in the crate before fixing.
