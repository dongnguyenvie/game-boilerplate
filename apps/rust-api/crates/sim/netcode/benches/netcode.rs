//! B1 and B3 (`docs/specs/server.md` §10): the codec, interest and rollback costs, and the
//! state-sync encoder at 100 players @ 20 Hz on the synthetic crowd (flag F3).
//! `scripts/bench-gate.mjs` reads the medians; a renamed bench must be renamed in `bench-gate.json`.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use rb_sim_contract::{Command, buttons};
use rb_sim_netcode::client::Predictor;
use rb_sim_netcode::testkit::Crowd;
use rb_sim_netcode::{
    DeltaHeader, DeltaWriter, EncodedBlock, Grid, InputFrame, NO_OWN_ID, QEntity, QuantConfig,
    RELAY_MAX, RelayHeader, RelayReader, SyncClientState, SyncConfig, SyncEncoder, TickInputs,
    decode_input, encode_input, encode_tick_block, select_top, write_relay,
};
use rb_sim_world::{World, WorldConfig};

/// Eight players, all moving and aiming, a different input each tick.
fn tick_inputs(tick: u32) -> TickInputs {
    let mut t = TickInputs {
        tick,
        active: 0xff,
        ..TickInputs::default()
    };
    for (p, f) in t.inputs.iter_mut().enumerate() {
        let k = tick.wrapping_mul(31).wrapping_add(p as u32 * 7);
        *f = InputFrame {
            buttons: (buttons::FIRE * (k & 1)) as u16,
            move_x: (k % 200) as i16 - 100,
            move_y: (k % 150) as i16 - 75,
            aim: (k.wrapping_mul(977) & 0xffff) as u16,
        };
    }
    t
}

fn codec(c: &mut Criterion) {
    let seq: Vec<TickInputs> = (100..117).map(tick_inputs).collect();
    let mut block = EncodedBlock::default();
    c.bench_function("encode_tick_block", |b| {
        b.iter(|| encode_tick_block(black_box(&seq[1]), black_box(&seq[0]), &mut block));
    });

    // The spec's sizes (§5.2 perf): one block written, a 3-block frame with a hash decoded.
    let mut blocks = vec![EncodedBlock::default(); 3];
    for i in 0..3 {
        encode_tick_block(&seq[i + 1], &seq[i], &mut blocks[i]);
    }
    let header = |count: u8| RelayHeader {
        newest_tick: seq[usize::from(count)].tick,
        count,
        ack_input_tick: seq[usize::from(count)].tick,
        lead_100us: 25,
        overflow: false,
        hash: Some((seq[usize::from(count)].tick, 0x0123_4567_89ab_cdef)),
    };
    let mut buf = vec![0u8; RELAY_MAX];
    let one = header(1);
    c.bench_function("write_relay_1", |b| {
        b.iter(|| write_relay(&mut buf, black_box(&one), blocks[..1].iter()).unwrap());
    });
    let n = write_relay(&mut buf, &header(3), blocks.iter()).unwrap();
    let frame = buf[..n].to_vec();
    c.bench_function("relay_decode_3", |b| {
        b.iter(|| {
            let (_, mut r) = RelayReader::new(black_box(&frame)).unwrap();
            let mut prev = seq[0];
            let mut cur = TickInputs::default();
            while r.next_block(&prev, &mut cur).unwrap() {
                prev = cur;
            }
            prev
        });
    });

    let frames: Vec<InputFrame> = (0..3).map(|i| tick_inputs(i).inputs[0]).collect();
    let mut ibuf = [0u8; 64];
    let len = encode_input(&mut ibuf, 200, 190, &frames).unwrap();
    c.bench_function("decode_input_3", |b| {
        b.iter(|| decode_input(black_box(&ibuf[..len]), 1).unwrap());
    });
}

/// 1 000 entities, all changed against their baseline.
fn delta(c: &mut Criterion) {
    let crowd = Crowd::new(100, 900, 64.0, 20, 7);
    let base: Vec<QEntity> = crowd.frame().to_vec();
    let mut moved = Crowd::new(100, 900, 64.0, 20, 7);
    moved.step();
    let cur: Vec<QEntity> = moved.frame().to_vec();
    let header = DeltaHeader {
        tick: 9,
        ack_input_tick: 8,
        lead_100us: 0,
        own_id: NO_OWN_ID,
        count: 0,
    };
    let mut out = vec![0u8; 64 * 1024];
    c.bench_function("delta_writer_1000", |b| {
        b.iter(|| {
            let mut w = DeltaWriter::new(&mut out, &header, 64 * 1024);
            for (e, b) in cur.iter().zip(&base) {
                w.entity(e, Some(b));
            }
            w.finish().unwrap()
        });
    });
}

fn interest(c: &mut Criterion) {
    let q = QuantConfig::DEFAULT;
    let crowd = Crowd::new(100, 900, 64.0, 20, 11);
    let s = q.pos_scale;
    let mut grid = Grid::new(
        [(-64.0 - q.world_min[0]) * s, (-64.0 - q.world_min[1]) * s],
        [128.0 * s, 128.0 * s],
        4.0 * s,
        4_096,
    );
    c.bench_function("grid_rebuild_1000", |b| {
        b.iter(|| grid.rebuild(black_box(crowd.frame())));
    });

    let mut x = 0x9e37_79b9u32;
    let template: Vec<(f32, u16)> = (0..1_000u16)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            ((x % 10_000) as f32, i)
        })
        .collect();
    let mut scratch = template.clone();
    c.bench_function("select_top_64_of_1000", |b| {
        b.iter(|| {
            scratch.copy_from_slice(&template);
            select_top(&mut scratch, 64).len()
        });
    });
}

/// The online world after 300 ticks: 8 humans firing in a spread.
fn arena8() -> World {
    let mut world = World::new(WorldConfig {
        deco_count: 0,
        bot_mask: 0,
        ..WorldConfig::default()
    })
    .unwrap();
    for p in 0..8 {
        world.apply(&[Command::input(p, buttons::FIRE, 0, 0, u16::from(p) * 7_919)]);
    }
    for _ in 0..300 {
        world.tick();
    }
    world
}

/// 16 predicted ticks, then a confirmation that differs at the first one: a full rollback.
fn reconcile(c: &mut Criterion) {
    let world = arena8();
    let start = TickInputs::from_world(&world);
    let own = start.inputs[0];
    c.bench_function("predictor_reconcile_16", |b| {
        b.iter_batched_ref(
            || {
                let mut q = Predictor::new(world.clone(), 0, 32);
                for _ in 0..16 {
                    q.step(own);
                }
                let mut t = start;
                t.tick += 1;
                t.inputs[3].move_x = 90;
                q.confirm(&t);
                q
            },
            |q| q.reconcile(),
            criterion::BatchSize::LargeInput,
        );
    });
    // The deepest rollback the window allows at its cap (48 ticks: about 300 ms RTT with a TCP
    // retransmit held, docs/performance.md).
    c.bench_function("predictor_reconcile_48", |b| {
        b.iter_batched_ref(
            || {
                let mut q = Predictor::new(world.clone(), 0, 48);
                for _ in 0..48 {
                    q.step(own);
                }
                let mut t = start;
                t.tick += 1;
                t.inputs[3].move_x = 90;
                q.confirm(&t);
                q
            },
            |q| q.reconcile(),
            criterion::BatchSize::LargeInput,
        );
    });
}

/// B3: 100 avatars + 900 entities, 100 clients, 600 B each, view radius 24 cells.
fn sync_100p(c: &mut Criterion) {
    let cfg = SyncConfig {
        quant: QuantConfig::DEFAULT,
        area_min: [-64.0; 2],
        area_size: [128.0; 2],
        cell: 4.0,
        max_ids: 1_000,
        byte_budget: 600,
        view_radius_cells: 24,
        hysteresis_ticks: 10,
    };
    let mut crowd = Crowd::new(100, 900, 64.0, 20, 3);
    let mut enc = SyncEncoder::new(cfg);
    let mut clients: Vec<SyncClientState> = (0..100).map(|_| SyncClientState::new(&cfg)).collect();
    let mut out = vec![0u8; 1_024];
    let mut tick = 0u32;
    let mut run = |crowd: &mut Crowd, enc: &mut SyncEncoder, clients: &mut [SyncClientState]| {
        tick += 1;
        crowd.step();
        enc.prepare(crowd.frame());
        let mut bytes = 0;
        for (i, cl) in clients.iter_mut().enumerate() {
            let header = DeltaHeader {
                tick,
                ack_input_tick: tick,
                lead_100us: 0,
                own_id: i as u16,
                count: 0,
            };
            bytes += enc
                .encode(crowd.frame(), cl, &header, crowd.center(i), &mut out)
                .unwrap();
            cl.commit();
        }
        bytes
    };
    // Past the first full sends.
    for _ in 0..200 {
        run(&mut crowd, &mut enc, &mut clients);
    }
    let mut total = 0usize;
    let mut ticks = 0usize;
    c.bench_function("sync_encode_100p_tick", |b| {
        b.iter(|| {
            let n = run(&mut crowd, &mut enc, &mut clients);
            total += n;
            ticks += 1;
            n
        });
    });
    if ticks > 0 {
        println!(
            "sync_encode_100p_tick: {} bytes per client per tick (mean, budget 600)",
            total / ticks / 100
        );
    }
}

criterion_group!(benches, codec, delta, interest, reconcile, sync_100p);
criterion_main!(benches);
