//! `Input` (C→S, §4.3): fixed layout, newest frame first, with redundancy.

use rb_sim_contract::{Command, buttons};

use crate::error::{DecodeError, EncodeError};
use crate::msg::{MsgTag, ResyncRequest};

/// One player's input for one tick on the wire: 8 bytes, every bit defined, the fields of
/// `Command::input`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputFrame {
    pub buttons: u16,
    pub move_x: i16,
    pub move_y: i16,
    pub aim: u16,
}

pub const BUTTONS_DEFINED: u16 = buttons::FIRE as u16;
pub const MAX_REDUNDANCY: usize = 8;
/// tag · newest_tick · ack_tick · count.
pub const INPUT_HEADER: usize = 10;

impl InputFrame {
    #[inline]
    pub fn to_command(self, slot: u8) -> Command {
        Command::input(
            slot,
            u32::from(self.buttons),
            self.move_x,
            self.move_y,
            self.aim,
        )
    }

    /// For `Input` commands (the latched command of a world player, the client's local input).
    #[inline]
    pub fn from_command(c: &Command) -> InputFrame {
        let (move_x, move_y) = c.move_q();
        InputFrame {
            buttons: c.buttons as u16,
            move_x,
            move_y,
            aim: c.aim_q(),
        }
    }

    /// Packs into two u32 (the wasm export ABI): lo = buttons | aim << 16, hi = move_x | move_y << 16.
    #[inline]
    pub fn from_words(lo: u32, hi: u32) -> InputFrame {
        InputFrame {
            buttons: lo as u16,
            aim: (lo >> 16) as u16,
            move_x: hi as u16 as i16,
            move_y: (hi >> 16) as u16 as i16,
        }
    }

    fn write(self, out: &mut [u8]) {
        out[0..2].copy_from_slice(&self.buttons.to_le_bytes());
        out[2..4].copy_from_slice(&self.move_x.to_le_bytes());
        out[4..6].copy_from_slice(&self.move_y.to_le_bytes());
        out[6..8].copy_from_slice(&self.aim.to_le_bytes());
    }

    fn read(b: &[u8]) -> InputFrame {
        InputFrame {
            buttons: u16::from_le_bytes([b[0], b[1]]),
            move_x: i16::from_le_bytes([b[2], b[3]]),
            move_y: i16::from_le_bytes([b[4], b[5]]),
            aim: u16::from_le_bytes([b[6], b[7]]),
        }
    }
}

/// Masks undefined buttons and clamps -32768 to -32767 (±32767 is ±1.0).
#[inline]
pub fn sanitize(f: InputFrame) -> InputFrame {
    InputFrame {
        buttons: f.buttons & BUTTONS_DEFINED,
        move_x: f.move_x.max(-32767),
        move_y: f.move_y.max(-32767),
        aim: f.aim,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct InputPacket {
    pub newest_tick: u32,
    pub ack_tick: u32,
    pub count: u8,
    /// `frames[i]` is the input for tick `newest_tick - i`.
    pub frames: [InputFrame; MAX_REDUNDANCY],
    /// Arrival time on the session's clock (µs).
    pub recv_us: u64,
}

/// What a session hands its room through the SPSC ring.
#[derive(Clone, Copy, Debug)]
pub enum Inbound {
    Input(InputPacket),
    Resync(ResyncRequest),
    Leave,
}

/// Writes an `Input` message with `frames` (newest first, 1..=8). Returns the length.
pub fn encode_input(
    out: &mut [u8],
    newest_tick: u32,
    ack_tick: u32,
    frames: &[InputFrame],
) -> Result<usize, EncodeError> {
    let n = frames.len();
    let len = INPUT_HEADER + 8 * n;
    if n == 0 || n > MAX_REDUNDANCY || out.len() < len {
        return Err(EncodeError::Overflow);
    }
    out[0] = MsgTag::Input as u8;
    out[1..5].copy_from_slice(&newest_tick.to_le_bytes());
    out[5..9].copy_from_slice(&ack_tick.to_le_bytes());
    out[9] = n as u8;
    for (i, f) in frames.iter().enumerate() {
        let at = INPUT_HEADER + 8 * i;
        f.write(&mut out[at..at + 8]);
    }
    Ok(len)
}

/// Validates the layout (§4.3) and sanitizes every frame.
pub fn decode_input(msg: &[u8], recv_us: u64) -> Result<InputPacket, DecodeError> {
    if msg.len() < INPUT_HEADER {
        return Err(DecodeError::Truncated);
    }
    if msg[0] != MsgTag::Input as u8 {
        return Err(DecodeError::BadTag);
    }
    let newest_tick = u32::from_le_bytes([msg[1], msg[2], msg[3], msg[4]]);
    let ack_tick = u32::from_le_bytes([msg[5], msg[6], msg[7], msg[8]]);
    let count = msg[9];
    let n = usize::from(count);
    if n == 0 || n > MAX_REDUNDANCY || msg.len() != INPUT_HEADER + 8 * n {
        return Err(DecodeError::BadLength);
    }
    if newest_tick < u32::from(count) - 1 {
        return Err(DecodeError::BadValue);
    }
    let mut frames = [InputFrame::default(); MAX_REDUNDANCY];
    for (i, f) in frames.iter_mut().take(n).enumerate() {
        let at = INPUT_HEADER + 8 * i;
        *f = sanitize(InputFrame::read(&msg[at..at + 8]));
    }
    Ok(InputPacket {
        newest_tick,
        ack_tick,
        count,
        frames,
        recv_us,
    })
}
