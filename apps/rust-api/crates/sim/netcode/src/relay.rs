//! `Relay` (S→C, §4.4): a byte-aligned header, then one bit-packed block per tick, oldest first.
//! A block depends only on (tick, prev), so the room encodes it once per tick and copies it into
//! every client's frame.

use rb_sim_contract::{Command, player_flags};
use rb_sim_world::{PLAYERS, World};

use crate::bits::{BitReader, BitWriter};
use crate::error::{DecodeError, EncodeError};
use crate::input::InputFrame;
use crate::msg::MsgTag;

pub const MAX_FRAME_TICKS: u32 = 16;
/// 8 + 2 + 3·13 + 8·65 = 569 bits.
pub const TICK_BLOCK_MAX: usize = 72;
/// System commands per tick.
pub const MAX_SYS: usize = 3;
/// Commands of one tick: system commands, then one input per slot.
pub const MAX_TICK_COMMANDS: usize = MAX_SYS + PLAYERS;
/// tag · newest_tick · count · ack_input_tick · lead · flags · hash_tick · hash.
pub const RELAY_HEADER_MAX: usize = 13 + 12;
pub const RELAY_MAX: usize = RELAY_HEADER_MAX + MAX_FRAME_TICKS as usize * TICK_BLOCK_MAX;

const FLAG_HASH: u8 = 1;
const FLAG_OVERFLOW: u8 = 2;

/// A system command, applied before the inputs of its tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysCmd {
    Join { slot: u8, bot: bool },
    Leave { slot: u8 },
}

impl Default for SysCmd {
    fn default() -> Self {
        SysCmd::Leave { slot: 0 }
    }
}

impl SysCmd {
    pub fn to_command(self) -> Command {
        match self {
            SysCmd::Join { slot, bot } => Command::join(slot, bot),
            SysCmd::Leave { slot } => Command::leave(slot),
        }
    }
}

/// What was applied at one tick. Canonical: inputs of slots outside `active` and `sys` entries
/// past `sys_len` are default, so `==` compares what matters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickInputs {
    pub tick: u32,
    /// Human players present in the world at this tick, after its system commands. Bots are
    /// never active: each peer's world writes their `Input` itself (`systems::bots`), so no bot
    /// input is relayed (D11).
    pub active: u8,
    pub inputs: [InputFrame; PLAYERS],
    pub sys_len: u8,
    pub sys: [SysCmd; MAX_SYS],
}

impl TickInputs {
    /// The inputs a world last applied, read back from its state: the active mask is the
    /// connected human players (bots excluded), an input is the latched command. Every active
    /// slot gets an `Input` at every tick, so this equals the `TickInputs` of the world's last
    /// tick (the `prev` of the first relay block after a full-state transfer).
    pub fn from_world(world: &World) -> TickInputs {
        let players = world.players();
        let mut t = TickInputs {
            tick: world.tick_count(),
            ..TickInputs::default()
        };
        for p in 0..PLAYERS {
            if players.is_connected(p) && !players.has(p, player_flags::BOT) {
                t.active |= 1 << p;
                t.inputs[p] = InputFrame::from_command(&players.input[p]);
            }
        }
        t
    }

    #[inline]
    pub fn has(&self, slot: usize) -> bool {
        self.active & (1 << slot) != 0
    }

    /// The input of `slot` (default when not active).
    #[inline]
    pub fn input(&self, slot: usize) -> InputFrame {
        if self.has(slot) {
            self.inputs[slot]
        } else {
            InputFrame::default()
        }
    }

    pub fn push_sys(&mut self, c: SysCmd) -> bool {
        let n = usize::from(self.sys_len);
        if n >= MAX_SYS {
            return false;
        }
        self.sys[n] = c;
        self.sys_len += 1;
        true
    }

    pub fn sys(&self) -> &[SysCmd] {
        &self.sys[..usize::from(self.sys_len)]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EncodedBlock {
    pub len: u8,
    pub bytes: [u8; TICK_BLOCK_MAX],
}

impl Default for EncodedBlock {
    fn default() -> Self {
        Self {
            len: 0,
            bytes: [0; TICK_BLOCK_MAX],
        }
    }
}

impl EncodedBlock {
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

pub fn encode_tick_block(cur: &TickInputs, prev: &TickInputs, out: &mut EncodedBlock) {
    let mut w = BitWriter::new(&mut out.bytes);
    w.put(u32::from(cur.active), 8);
    w.put(u32::from(cur.sys_len), 2);
    for s in cur.sys() {
        let (kind, slot, param) = match *s {
            SysCmd::Join { slot, bot } => (0, slot, u32::from(bot)),
            SysCmd::Leave { slot } => (1, slot, 0),
        };
        w.put(kind, 2);
        w.put(u32::from(slot & 7), 3);
        w.put(param, 8);
    }
    for slot in 0..PLAYERS {
        if !cur.has(slot) {
            continue;
        }
        let f = cur.inputs[slot];
        let same = f == prev.input(slot);
        w.put_bool(same);
        if !same {
            w.put(u32::from(f.buttons), 16);
            w.put(u32::from(f.move_x as u16), 16);
            w.put(u32::from(f.move_y as u16), 16);
            w.put(u32::from(f.aim), 16);
        }
    }
    // 72 bytes always fit the largest block.
    out.len = w.finish().map_or(0, |n| n as u8);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayHeader {
    /// Last tick in the frame.
    pub newest_tick: u32,
    /// Ticks `newest_tick - count + 1 ..= newest_tick`, 1..=16.
    pub count: u8,
    pub ack_input_tick: u32,
    /// Input lead feedback in 100 µs, saturating.
    pub lead_100us: i16,
    pub overflow: bool,
    pub hash: Option<(u32, u64)>,
}

/// Writes a relay frame. `blocks` are the `count` blocks, oldest first.
pub fn write_relay<'b>(
    out: &mut [u8],
    h: &RelayHeader,
    blocks: impl Iterator<Item = &'b EncodedBlock>,
) -> Result<usize, EncodeError> {
    if out.len() < RELAY_HEADER_MAX {
        return Err(EncodeError::Overflow);
    }
    out[0] = MsgTag::Relay as u8;
    out[1..5].copy_from_slice(&h.newest_tick.to_le_bytes());
    out[5] = h.count;
    out[6..10].copy_from_slice(&h.ack_input_tick.to_le_bytes());
    out[10..12].copy_from_slice(&h.lead_100us.to_le_bytes());
    let mut flags = 0;
    if h.overflow {
        flags |= FLAG_OVERFLOW;
    }
    let mut at = 13;
    if let Some((tick, hash)) = h.hash {
        flags |= FLAG_HASH;
        out[13..17].copy_from_slice(&tick.to_le_bytes());
        out[17..25].copy_from_slice(&hash.to_le_bytes());
        at = 25;
    }
    out[12] = flags;
    let mut n = 0u8;
    for b in blocks {
        let s = b.as_slice();
        let end = at + s.len();
        let dst = out.get_mut(at..end).ok_or(EncodeError::Overflow)?;
        dst.copy_from_slice(s);
        at = end;
        n = n.wrapping_add(1);
    }
    if n != h.count {
        return Err(EncodeError::Overflow);
    }
    Ok(at)
}

/// Decodes a relay frame block by block; the caller supplies `prev` from its own history.
pub struct RelayReader<'a> {
    bits: BitReader<'a>,
    next_tick: u32,
    left: u8,
}

impl<'a> RelayReader<'a> {
    pub fn new(msg: &'a [u8]) -> Result<(RelayHeader, Self), DecodeError> {
        if msg.len() < 13 {
            return Err(DecodeError::Truncated);
        }
        if msg[0] != MsgTag::Relay as u8 {
            return Err(DecodeError::BadTag);
        }
        if msg.len() > RELAY_MAX {
            return Err(DecodeError::BadLength);
        }
        let newest_tick = u32::from_le_bytes([msg[1], msg[2], msg[3], msg[4]]);
        let count = msg[5];
        if count == 0 || u32::from(count) > MAX_FRAME_TICKS || newest_tick < u32::from(count) - 1 {
            return Err(DecodeError::BadValue);
        }
        let ack_input_tick = u32::from_le_bytes([msg[6], msg[7], msg[8], msg[9]]);
        let lead_100us = i16::from_le_bytes([msg[10], msg[11]]);
        let flags = msg[12];
        if flags & !(FLAG_HASH | FLAG_OVERFLOW) != 0 {
            return Err(DecodeError::BadValue);
        }
        let mut at = 13;
        let hash = if flags & FLAG_HASH != 0 {
            if msg.len() < 25 {
                return Err(DecodeError::Truncated);
            }
            at = 25;
            Some((
                u32::from_le_bytes([msg[13], msg[14], msg[15], msg[16]]),
                u64::from_le_bytes([
                    msg[17], msg[18], msg[19], msg[20], msg[21], msg[22], msg[23], msg[24],
                ]),
            ))
        } else {
            None
        };
        let header = RelayHeader {
            newest_tick,
            count,
            ack_input_tick,
            lead_100us,
            overflow: flags & FLAG_OVERFLOW != 0,
            hash,
        };
        let reader = RelayReader {
            bits: BitReader::new(&msg[at..]),
            next_tick: newest_tick - (u32::from(count) - 1),
            left: count,
        };
        Ok((header, reader))
    }

    /// The tick of the next block.
    pub fn next_tick(&self) -> u32 {
        self.next_tick
    }

    /// Decodes the next block into `out`; `prev` is the previous tick's inputs. `Ok(false)` when
    /// every block was read.
    pub fn next_block(
        &mut self,
        prev: &TickInputs,
        out: &mut TickInputs,
    ) -> Result<bool, DecodeError> {
        if self.left == 0 {
            return Ok(false);
        }
        let r = &mut self.bits;
        *out = TickInputs {
            tick: self.next_tick,
            active: r.get(8) as u8,
            ..TickInputs::default()
        };
        let sys_len = r.get(2) as u8;
        if usize::from(sys_len) > MAX_SYS {
            return Err(DecodeError::BadValue);
        }
        for _ in 0..sys_len {
            let kind = r.get(2);
            let slot = r.get(3) as u8;
            let param = r.get(8);
            let cmd = match kind {
                0 => SysCmd::Join {
                    slot,
                    bot: param & 1 != 0,
                },
                1 => SysCmd::Leave { slot },
                _ => return Err(DecodeError::BadValue),
            };
            out.push_sys(cmd);
        }
        for slot in 0..PLAYERS {
            if !out.has(slot) {
                continue;
            }
            out.inputs[slot] = if r.get_bool() {
                prev.input(slot)
            } else {
                InputFrame {
                    buttons: r.get(16) as u16,
                    move_x: r.get(16) as u16 as i16,
                    move_y: r.get(16) as u16 as i16,
                    aim: r.get(16) as u16,
                }
            };
        }
        r.align();
        r.finish()?;
        self.left -= 1;
        self.next_tick = self.next_tick.wrapping_add(1);
        Ok(true)
    }
}

/// The canonical command order of a tick (§4.4): system commands, then one input per active slot
/// ascending. Returns the count.
pub fn to_commands(t: &TickInputs, out: &mut [Command; MAX_TICK_COMMANDS]) -> usize {
    let mut n = 0;
    for s in t.sys() {
        out[n] = s.to_command();
        n += 1;
    }
    for slot in 0..PLAYERS {
        if t.has(slot) {
            out[n] = t.inputs[slot].to_command(slot as u8);
            n += 1;
        }
    }
    n
}
