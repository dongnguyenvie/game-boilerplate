//! Field-by-field difference of two `save_into` states, for desync reports (`docs/debug.md`).
//! It allocates: a debug tool, never on a tick path.

use std::fmt;

use crate::config::{WorldConfig, WorldError};
use crate::hash::WordSink;
use crate::world::World;

/// One word that differs: `field[index]`, `a` against `b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldDiff {
    pub field: &'static str,
    pub index: u32,
    /// The words are f32 bits.
    pub float: bool,
    pub a: u32,
    pub b: u32,
}

/// What `state_diff` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateDiff {
    pub tick_a: u32,
    pub tick_b: u32,
    /// Words compared.
    pub words: u32,
    pub fields: Vec<FieldDiff>,
    /// Fields of a different length (the free stack of projectiles): `(field, len a, len b)`.
    pub lengths: Vec<(&'static str, u32, u32)>,
}

impl StateDiff {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.lengths.is_empty()
    }

    /// The names of the fields that differ, in walk order, each once.
    pub fn field_names(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let names = self.fields.iter().map(|f| f.field);
        for n in names.chain(self.lengths.iter().map(|l| l.0)) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }
}

fn value(f: &mut fmt::Formatter<'_>, float: bool, v: u32) -> fmt::Result {
    if float {
        write!(f, "{}", f32::from_bits(v))
    } else {
        write!(f, "{v}")
    }
}

impl fmt::Display for StateDiff {
    /// One line per differing word, `field[index]: a != b`, after a summary line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.field_names();
        writeln!(
            f,
            "tick {} vs {}: {} words differ in {} fields ({} words compared)",
            self.tick_a,
            self.tick_b,
            self.fields.len(),
            names.len(),
            self.words
        )?;
        for &(name, a, b) in &self.lengths {
            writeln!(f, "{name}: length {a} != {b}")?;
        }
        for d in &self.fields {
            write!(f, "{}[{}]: ", d.field, d.index)?;
            value(f, d.float, d.a)?;
            f.write_str(" != ")?;
            value(f, d.float, d.b)?;
            writeln!(f)?;
        }
        Ok(())
    }
}

/// The words of a walk, grouped by `WordSink::field`.
#[derive(Default)]
struct Labels {
    sections: Vec<(&'static str, Vec<(u32, bool)>)>,
}

impl Labels {
    fn push(&mut self, v: u32, float: bool) {
        if self.sections.is_empty() {
            self.sections.push(("?", Vec::new()));
        }
        if let Some(s) = self.sections.last_mut() {
            s.1.push((v, float));
        }
    }
}

impl WordSink for Labels {
    fn word(&mut self, v: u32) {
        self.push(v, false);
    }

    fn float(&mut self, v: f32) {
        self.push(rb_sim_math::canonical_bits(v), true);
    }

    fn field(&mut self, name: &'static str) {
        self.sections.push((name, Vec::new()));
    }
}

/// The world config a state was saved with: its words 1–5 (seed, tick rate, decorations,
/// projectile capacity). The bot and connected masks are part of the state, not needed here.
fn config_of(state: &[u8]) -> Result<WorldConfig, WorldError> {
    let word = |i: usize| match state.get(i * 4..i * 4 + 4) {
        Some(&[a, b, c, d]) => Ok(u32::from_le_bytes([a, b, c, d])),
        _ => Err(WorldError::StateSize),
    };
    Ok(WorldConfig {
        seed: u64::from(word(1)?) | u64::from(word(2)?) << 32,
        tick_hz: word(3)?,
        deco_count: word(4)?,
        projectile_cap: word(5)?,
        bot_mask: 0,
        connected_mask: 0,
    })
}

fn labels(cfg: WorldConfig, state: &[u8]) -> Result<Labels, WorldError> {
    let mut world = World::new(cfg)?;
    world.load(state)?;
    let mut l = Labels::default();
    world.walk(&mut l);
    Ok(l)
}

/// Compares two `save_into` states field by field. Both must come from worlds with the same
/// config (`WorldError::StateConfig` otherwise) and rules; the config is read from `a`.
pub fn state_diff(a: &[u8], b: &[u8]) -> Result<StateDiff, WorldError> {
    let cfg = config_of(a)?;
    let la = labels(cfg, a)?;
    let lb = labels(cfg, b)?;
    let mut out = StateDiff::default();
    for ((name, wa), (_, wb)) in la.sections.iter().zip(&lb.sections) {
        if *name == "tick" {
            out.tick_a = wa.first().map_or(0, |w| w.0);
            out.tick_b = wb.first().map_or(0, |w| w.0);
        }
        if wa.len() != wb.len() {
            out.lengths.push((name, wa.len() as u32, wb.len() as u32));
        }
        for (i, (x, y)) in wa.iter().zip(wb).enumerate() {
            out.words += 1;
            if x.0 != y.0 {
                out.fields.push(FieldDiff {
                    field: name,
                    index: i as u32,
                    float: x.1,
                    a: x.0,
                    b: y.0,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        World::new(WorldConfig {
            deco_count: 0,
            ..WorldConfig::default()
        })
        .unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn same_state_has_no_diff_and_a_change_is_named() {
        let mut w = world();
        let mut a = Vec::new();
        w.save_into(&mut a);
        let same = state_diff(&a, &a).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(same.is_empty());
        assert!(same.words > 100);

        w.tick();
        let mut b = Vec::new();
        w.save_into(&mut b);
        let d = state_diff(&a, &b).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!((d.tick_a, d.tick_b), (0, 1));
        assert!(d.field_names().contains(&"tick"));
        assert!(d.to_string().contains("tick[0]: 0 != 1"));
    }

    #[test]
    fn other_config_is_refused() {
        let w = world();
        let mut a = Vec::new();
        w.save_into(&mut a);
        let other = World::new(WorldConfig {
            seed: 9,
            deco_count: 0,
            ..WorldConfig::default()
        })
        .unwrap_or_else(|e| panic!("{e:?}"));
        let mut b = Vec::new();
        other.save_into(&mut b);
        assert_eq!(state_diff(&a, &b), Err(WorldError::StateConfig));
    }
}
