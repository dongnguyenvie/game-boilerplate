//! What the bots press.

use rb_sim_netcode::{BUTTONS_DEFINED, InputFrame};

use crate::args::InputKind;

pub struct InputGen {
    kind: InputKind,
    rng: u64,
    held: InputFrame,
    ticks: u32,
}

impl InputGen {
    pub fn new(kind: InputKind, seed: u64) -> Self {
        Self {
            kind,
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            held: InputFrame::default(),
            ticks: 0,
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    /// The input of the next tick. Random keeps a choice for about half a second at 60 Hz, as
    /// a player would; fire is pressed in bursts.
    pub fn next(&mut self) -> InputFrame {
        self.ticks = self.ticks.wrapping_add(1);
        match self.kind {
            InputKind::Idle => InputFrame::default(),
            InputKind::Random => {
                if self.ticks == 1 || self.next_u64().is_multiple_of(30) {
                    let r = self.next_u64();
                    self.held = InputFrame {
                        buttons: if r & 3 == 0 { BUTTONS_DEFINED } else { 0 },
                        move_x: ((r >> 8) as u16 as i16).max(-32767),
                        move_y: ((r >> 24) as u16 as i16).max(-32767),
                        aim: (r >> 40) as u16,
                    };
                }
                self.held
            }
            InputKind::Circle => {
                let turn = (self.ticks % 240) as f32 / 240.0;
                let (sin, cos) = (turn * core::f32::consts::TAU).sin_cos();
                InputFrame {
                    buttons: if self.ticks % 60 < 10 {
                        BUTTONS_DEFINED
                    } else {
                        0
                    },
                    move_x: (cos * 32767.0) as i16,
                    move_y: (sin * 32767.0) as i16,
                    aim: (turn * 65535.0) as u16,
                }
            }
        }
    }
}
