//! The committed replay format, shared by the world tests, the `rb_bin_wasm` tests and (parsed
//! again in JavaScript) `scripts/check-wasm-hash.mjs`:
//!
//! ```text
//! config <seed> <tick_hz> <deco_count> <bot_mask> <ticks>
//! cmd <tick> <head> <buttons> <move_xy> <aim>      applied before the tick that makes <tick>
//! hash <tick> <16 hex digits>                      state_hash after that tick
//! ```
//!
//! Within a tick, Join, Leave and invalid commands come first, then at most one valid-kind Input per
//! player in player order: the order `InputMerger::drain` keeps, so a replay through the merger
//! (the wasm path) applies the same batch as a direct `World::apply`.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]
#![allow(dead_code)]

use rb_sim_contract::{Command, buttons};
use rb_sim_rng::Pcg32;
use rb_sim_world::{World, WorldConfig};

#[derive(Debug, PartialEq, Eq)]
pub struct Replay {
    pub seed: u64,
    pub tick_hz: u32,
    pub deco_count: u32,
    pub bot_mask: u8,
    pub ticks: u32,
    /// `(tick, command)`, tick ascending, 1-based.
    pub cmds: Vec<(u32, Command)>,
    pub hashes: Vec<(u32, u64)>,
}

impl Replay {
    pub fn config(&self) -> WorldConfig {
        WorldConfig {
            seed: self.seed,
            tick_hz: self.tick_hz,
            deco_count: self.deco_count,
            bot_mask: self.bot_mask,
            ..WorldConfig::default()
        }
    }

    /// The commands of tick `t`.
    pub fn commands(&self, t: u32) -> impl Iterator<Item = Command> + '_ {
        let from = self.cmds.partition_point(|c| c.0 < t);
        self.cmds[from..]
            .iter()
            .take_while(move |c| c.0 == t)
            .map(|c| c.1)
    }

    /// Applies tick `t` to `world`.
    pub fn step(&self, world: &mut World, t: u32) {
        for c in self.commands(t) {
            world.apply(&[c]);
        }
        world.tick();
    }

    /// `state_hash` after every tick, index 0 being tick 1.
    pub fn run(&self) -> Vec<u64> {
        let mut world = World::new(self.config()).unwrap();
        (1..=self.ticks)
            .map(|t| {
                self.step(&mut world, t);
                world.state_hash()
            })
            .collect()
    }

    pub fn parse(text: &str) -> Replay {
        let mut replay = None;
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let w: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| w[i].parse::<u32>().unwrap();
            match w[0] {
                "config" => {
                    replay = Some(Replay {
                        seed: w[1].parse().unwrap(),
                        tick_hz: num(2),
                        deco_count: num(3),
                        bot_mask: num(4) as u8,
                        ticks: num(5),
                        cmds: Vec::new(),
                        hashes: Vec::new(),
                    });
                }
                "cmd" => replay.as_mut().unwrap().cmds.push((
                    num(1),
                    Command {
                        head: num(2),
                        buttons: num(3),
                        move_xy: num(4),
                        aim: num(5),
                    },
                )),
                "hash" => replay
                    .as_mut()
                    .unwrap()
                    .hashes
                    .push((num(1), u64::from_str_radix(w[2], 16).unwrap())),
                other => panic!("unknown line {other}"),
            }
        }
        replay.unwrap()
    }

    pub fn format(&self) -> String {
        let mut out = String::from(
            "# Golden replay (tests/common/mod.rs). Regenerate only for an intended rule change, with\n\
             # UPDATE_GOLDEN=1 cargo test -p rb_sim_world --test replay, and bump RULES_VERSION.\n",
        );
        out += &format!(
            "config {} {} {} {} {}\n",
            self.seed, self.tick_hz, self.deco_count, self.bot_mask, self.ticks
        );
        for (t, c) in &self.cmds {
            out += &format!("cmd {t} {} {} {} {}\n", c.head, c.buttons, c.move_xy, c.aim);
        }
        for (t, h) in &self.hashes {
            out += &format!("hash {t} {h:016x}\n");
        }
        out
    }
}

/// Players 0 and 1 are scripted humans, 2..=7 bots. Player 1 leaves and joins again, and a few
/// commands are invalid.
pub fn script(ticks: u32, deco_count: u32, seed: u64) -> Replay {
    const LEAVE_AT: u32 = 150;
    const JOIN_AT: u32 = 240;
    let mut rng = Pcg32::new(seed, 99);
    let mut cmds = Vec::new();
    for t in 1..=ticks {
        if t == LEAVE_AT {
            cmds.push((t, Command::leave(1)));
        }
        if t == JOIN_AT {
            cmds.push((t, Command::join(1, false)));
        }
        if t == 300 {
            // A player out of range, an unknown kind, and a Join for a connected player.
            cmds.push((t, Command::input(9, 0, 0, 0, 0)));
            cmds.push((t, Command::default()));
            cmds.push((t, Command::join(0, false)));
        }
        for p in 0..2u8 {
            let away = p == 1 && (LEAVE_AT..JOIN_AT).contains(&t);
            if away || !(t + u32::from(p) * 3).is_multiple_of(7) {
                continue;
            }
            let fire = if rng.below(3) > 0 { buttons::FIRE } else { 0 };
            let mx = rng.next_u32() as u16 as i16;
            let my = rng.next_u32() as u16 as i16;
            let aim = rng.next_u32() as u16;
            cmds.push((t, Command::input(p, fire, mx, my, aim)));
        }
    }
    Replay {
        seed,
        tick_hz: 60,
        deco_count,
        bot_mask: 0b1111_1100,
        ticks,
        cmds,
        hashes: Vec::new(),
    }
}

/// Every player a bot: the busiest load the rules produce.
pub fn all_bots(deco_count: u32) -> WorldConfig {
    WorldConfig {
        deco_count,
        bot_mask: 0xFF,
        ..WorldConfig::default()
    }
}

pub fn saved(world: &World) -> Vec<u8> {
    let mut out = Vec::with_capacity(world.state_size_max() as usize);
    world.save_into(&mut out);
    out
}
