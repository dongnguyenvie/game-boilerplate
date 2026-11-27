//! The only input of the sim: a 16-byte command, the element of the input ring.
//! `packages/contract/src/command.ts` is the TypeScript twin.

use crate::{ContractEnum, Layout};

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Layout)]
pub struct Command {
    /// Bits 0..7 the [`CommandKind`], bits 8..15 the player, bits 16..31 reserved (0).
    pub head: u32,
    /// [`buttons`]; for `Join`, bit 0 marks a bot.
    pub buttons: u32,
    /// Bits 0..15 `move_x` as i16, bits 16..31 `move_y` as i16; ±32767 is ±1.0.
    pub move_xy: u32,
    /// Bits 0..15 the aim angle as a u16 turn fraction, bits 16..31 reserved.
    pub aim: u32,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, ContractEnum)]
pub enum CommandKind {
    Input = 1,
    Join = 2,
    Leave = 3,
}

pub mod buttons {
    pub const FIRE: u32 = 1 << 0;
}

const fn head(kind: CommandKind, player: u8) -> u32 {
    kind as u32 | ((player as u32) << 8)
}

impl Command {
    pub const fn input(player: u8, buttons: u32, mx: i16, my: i16, aim: u16) -> Self {
        Self {
            head: head(CommandKind::Input, player),
            buttons,
            move_xy: (mx as u16 as u32) | ((my as u16 as u32) << 16),
            aim: aim as u32,
        }
    }

    pub const fn join(player: u8, bot: bool) -> Self {
        Self {
            head: head(CommandKind::Join, player),
            buttons: bot as u32,
            move_xy: 0,
            aim: 0,
        }
    }

    pub const fn leave(player: u8) -> Self {
        Self {
            head: head(CommandKind::Leave, player),
            buttons: 0,
            move_xy: 0,
            aim: 0,
        }
    }

    /// `None` for an unknown kind byte.
    pub fn kind(&self) -> Option<CommandKind> {
        CommandKind::from_u32(self.head & 0xFF)
    }

    pub fn player(&self) -> u8 {
        (self.head >> 8) as u8
    }

    pub fn move_q(&self) -> (i16, i16) {
        (
            self.move_xy as u16 as i16,
            (self.move_xy >> 16) as u16 as i16,
        )
    }

    pub fn aim_q(&self) -> u16 {
        self.aim as u16
    }
}
