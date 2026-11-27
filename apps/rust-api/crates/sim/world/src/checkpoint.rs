//! The full state as bytes, for late join and resync: the words of `World::walk` (the fields
//! `state_hash` covers, in that order), little-endian. There is no header and no version: both ends
//! must be built with the same rules (`RULES_VERSION`).

use rb_sim_contract::{Command, PROJECTILE_CAP_MAX};
use rb_sim_rng::Pcg32;

use crate::config::WorldError;
use crate::hash::WordSink;
use crate::state::PLAYERS;
use crate::world::World;

struct ByteSink<'a>(&'a mut Vec<u8>);

impl WordSink for ByteSink<'_> {
    #[inline]
    fn word(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

struct CountSink(u32);

impl WordSink for CountSink {
    #[inline]
    fn word(&mut self, _: u32) {
        self.0 += 1;
    }
}

/// Reads the words back. With `apply` off it only validates and stores nothing.
struct Reader<'a> {
    bytes: &'a [u8],
    /// Index of the next word.
    at: u32,
    apply: bool,
}

impl Reader<'_> {
    /// The word at index `i`.
    fn peek(&self, i: u32) -> Result<u32, WorldError> {
        let start = i as usize * 4;
        match self.bytes.get(start..start + 4) {
            Some(&[a, b, c, d]) => Ok(u32::from_le_bytes([a, b, c, d])),
            _ => Err(WorldError::StateSize),
        }
    }

    fn word(&mut self) -> Result<u32, WorldError> {
        let v = self.peek(self.at)?;
        self.at += 1;
        Ok(v)
    }

    /// A word no greater than `max`.
    fn bounded(&mut self, max: u32) -> Result<u32, WorldError> {
        let v = self.word()?;
        if v > max {
            return Err(WorldError::StateValue);
        }
        Ok(v)
    }

    fn set<T>(&self, dst: &mut T, v: T) {
        if self.apply {
            *dst = v;
        }
    }

    fn u32_to(&mut self, dst: &mut u32) -> Result<(), WorldError> {
        let v = self.word()?;
        self.set(dst, v);
        Ok(())
    }

    fn words(&mut self, dst: &mut [u32]) -> Result<(), WorldError> {
        for d in dst {
            self.u32_to(d)?;
        }
        Ok(())
    }

    fn floats(&mut self, dst: &mut [f32]) -> Result<(), WorldError> {
        for d in dst {
            let v = f32::from_bits(self.word()?);
            self.set(d, v);
        }
        Ok(())
    }

    fn halves(&mut self, dst: &mut [u16]) -> Result<(), WorldError> {
        for d in dst {
            let v = self.bounded(u32::from(u16::MAX))? as u16;
            self.set(d, v);
        }
        Ok(())
    }

    fn byte_to(&mut self, dst: &mut u8, max: u8) -> Result<(), WorldError> {
        let v = self.bounded(u32::from(max))? as u8;
        self.set(dst, v);
        Ok(())
    }

    fn bytes(&mut self, dst: &mut [u8], max: u8) -> Result<(), WorldError> {
        for d in dst {
            self.byte_to(d, max)?;
        }
        Ok(())
    }

    fn rng(&mut self, dst: &mut Pcg32) -> Result<(), WorldError> {
        let state = [self.word()?, self.word()?, self.word()?, self.word()?];
        self.set(dst, Pcg32::from_state(state));
        Ok(())
    }

    fn expect(&mut self, want: u32) -> Result<(), WorldError> {
        if self.word()? == want {
            Ok(())
        } else {
            Err(WorldError::StateConfig)
        }
    }
}

impl World {
    /// The largest `save_into` length, in bytes, for this world's config.
    pub fn state_size_max(&self) -> u32 {
        let mut count = CountSink(0);
        self.walk(&mut count);
        // The only part of variable length is the free stack.
        let shots = &self.parts.projectiles;
        (count.0 + shots.cap - shots.free.len() as u32) * 4
    }

    /// Clears `out` and writes the state into it. With `state_size_max()` bytes reserved once, this
    /// does not allocate.
    pub fn save_into(&self, out: &mut Vec<u8>) {
        out.clear();
        self.walk(&mut ByteSink(out));
    }

    /// Replaces the state with `save_into` bytes of a world with the same seed, tick rate and
    /// capacities. Afterwards `state_hash()` equals the saved world's. This tick's events are
    /// cleared. On an error the world is unchanged: the bytes may come from the network, so all of
    /// them are checked before any is stored. No allocation.
    pub fn load(&mut self, bytes: &[u8]) -> Result<(), WorldError> {
        self.read_state(&mut Reader {
            bytes,
            at: 0,
            apply: false,
        })?;
        self.read_state(&mut Reader {
            bytes,
            at: 0,
            apply: true,
        })?;
        self.parts.events.clear();
        self.rebuild_spawned();
        Ok(())
    }

    /// The mirror of `World::walk`.
    fn read_state(&mut self, r: &mut Reader<'_>) -> Result<(), WorldError> {
        let w = &mut self.parts;
        let tick = r.word()?;
        r.expect(w.cfg.seed as u32)?;
        r.expect((w.cfg.seed >> 32) as u32)?;
        r.expect(w.cfg.tick_hz)?;
        r.expect(w.cfg.deco_count)?;
        r.expect(w.cfg.projectile_cap)?;
        r.set(&mut w.tick, tick);
        r.rng(&mut w.rng_respawn)?;
        r.rng(&mut w.rng_bots)?;

        let p = &mut w.players;
        r.floats(&mut p.x)?;
        r.floats(&mut p.y)?;
        r.floats(&mut p.vx)?;
        r.floats(&mut p.vy)?;
        r.floats(&mut p.aim)?;
        r.words(&mut p.hp)?;
        r.words(&mut p.flags)?;
        r.words(&mut p.cooldown)?;
        r.words(&mut p.respawn)?;
        r.words(&mut p.invuln)?;
        r.words(&mut p.kills)?;
        r.words(&mut p.deaths)?;
        r.halves(&mut p.generation)?;
        r.byte_to(&mut p.teleport, u8::MAX)?;
        r.byte_to(&mut p.joined, u8::MAX)?;
        for i in 0..PLAYERS {
            let cmd = Command {
                head: r.word()?,
                buttons: r.word()?,
                move_xy: r.word()?,
                aim: r.word()?,
            };
            r.set(&mut p.input[i], cmd);
        }
        r.words(&mut p.bot_timer)?;
        r.bytes(&mut p.bot_target, u8::MAX)?;
        r.floats(&mut p.bot_wx)?;
        r.floats(&mut p.bot_wy)?;

        let shots = &mut w.projectiles;
        let cap = shots.cap;
        r.floats(&mut shots.x)?;
        r.floats(&mut shots.y)?;
        r.floats(&mut shots.vx)?;
        r.floats(&mut shots.vy)?;
        let life_at = r.at;
        r.words(&mut shots.life)?;
        // An owner indexes the player arrays.
        r.bytes(&mut shots.owner, PLAYERS as u8 - 1)?;
        r.halves(&mut shots.generation)?;
        let teleport_at = r.at;
        r.bytes(&mut shots.teleport, 1)?;

        // The free stack holds each dead slot exactly once, so it never outgrows its capacity.
        let mut dead = 0;
        let mut marked = 0;
        for i in 0..cap {
            dead += u32::from(r.peek(life_at + i)? == 0);
            marked += r.peek(teleport_at + i)?;
        }
        let free_len = r.bounded(cap)?;
        if free_len != dead || marked > PLAYERS as u32 {
            return Err(WorldError::StateValue);
        }
        if r.apply {
            shots.free.clear();
        }
        let mut seen = [0u64; (PROJECTILE_CAP_MAX as usize).div_ceil(64)];
        for _ in 0..free_len {
            let slot = r.bounded(cap - 1)?;
            let (word, bit) = (slot as usize / 64, 1u64 << (slot % 64));
            if seen[word] & bit != 0 || r.peek(life_at + slot)? != 0 {
                return Err(WorldError::StateValue);
            }
            seen[word] |= bit;
            if r.apply {
                shots.free.push(slot);
            }
        }
        let live = r.word()?;
        if live != cap - free_len {
            return Err(WorldError::StateValue);
        }
        r.set(&mut shots.live, live);

        let d = &mut w.decos;
        r.floats(&mut d.x)?;
        r.floats(&mut d.y)?;
        r.floats(&mut d.vx)?;
        r.floats(&mut d.vy)?;
        r.floats(&mut d.rot)?;
        r.floats(&mut d.spin)?;
        r.floats(&mut d.phase)?;
        r.floats(&mut d.bob_w)?;
        r.floats(&mut d.z)?;
        r.bytes(&mut d.kind, u8::MAX)?;
        r.words(&mut d.tint)?;

        r.u32_to(&mut w.cmds_rejected)?;
        r.u32_to(&mut w.shots_dropped)?;
        if r.at as usize * 4 != r.bytes.len() {
            return Err(WorldError::StateSize);
        }
        Ok(())
    }

    /// The list of this tick's new projectiles follows from their teleport marks.
    fn rebuild_spawned(&mut self) {
        let shots = &mut self.parts.projectiles;
        shots.spawned_len = 0;
        for i in 0..shots.cap {
            if shots.teleport[i as usize] != 0 {
                shots.spawned[shots.spawned_len as usize] = i;
                shots.spawned_len += 1;
            }
        }
    }
}
