//! `StateDelta` (S→C, §4.6): a 15-byte header, then bit-packed entity records against the last
//! value the client holds (D2: over a reliable ordered transport an accepted frame is an acked
//! frame). Field widths come from `QuantConfig::DEFAULT`'s layout.

use crate::bits::{BitReader, BitWriter};
use crate::error::{DecodeError, EncodeError};
use crate::msg::MsgTag;
use crate::quant::QEntity;

/// tag · tick · ack_input_tick · lead_100us · own_id · count.
pub const DELTA_HEADER: usize = 15;
/// `DeltaHeader.own_id` of a client without an own entity.
pub const NO_OWN_ID: u16 = 0xFFFF;

const ID: u32 = 12;
const OP: u32 = 2;
const POS: u32 = 18;
const VEL: u32 = 12;
const ROT: u32 = 10;
const BYTE: u32 = 8;
const SMALL: u32 = 8;

const OP_FULL: u32 = 0;
const OP_DELTA: u32 = 1;
const OP_REMOVE: u32 = 2;

pub const REMOVE_BITS: u32 = ID + OP;
const FULL_BITS: u32 = ID + OP + 2 * BYTE + 2 * POS + 2 * VEL + ROT + 2 * BYTE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeltaHeader {
    pub tick: u32,
    pub ack_input_tick: u32,
    pub lead_100us: i16,
    pub own_id: u16,
    /// Written by `DeltaWriter::finish`.
    pub count: u16,
}

/// The base a delta may be written against: same entity (generation and kind).
#[inline]
fn usable<'a>(cur: &QEntity, base: Option<&'a QEntity>) -> Option<&'a QEntity> {
    base.filter(|b| b.generation == cur.generation && b.kind == cur.kind)
}

/// `(dx, dy)` when both fit the small position form.
#[inline]
fn small_move(cur: &QEntity, base: &QEntity) -> Option<(i32, i32)> {
    let dx = cur.x as i32 - base.x as i32;
    let dy = cur.y as i32 - base.y as i32;
    let fits = |d: i32| (-128..128).contains(&d);
    (fits(dx) && fits(dy)).then_some((dx, dy))
}

pub struct DeltaWriter<'a> {
    head: &'a mut [u8],
    bits: BitWriter<'a>,
    /// Bits available for records.
    budget_bits: usize,
    count: u16,
    short: bool,
}

impl<'a> DeltaWriter<'a> {
    /// The message, header included, is at most `budget_bytes` long.
    pub fn new(out: &'a mut [u8], header: &DeltaHeader, budget_bytes: u32) -> Self {
        let limit = out.len().min(budget_bytes as usize);
        let short = limit < DELTA_HEADER;
        let split = DELTA_HEADER.min(limit);
        let (head, body) = out[..limit].split_at_mut(split);
        if !short {
            head[0] = MsgTag::StateDelta as u8;
            head[1..5].copy_from_slice(&header.tick.to_le_bytes());
            head[5..9].copy_from_slice(&header.ack_input_tick.to_le_bytes());
            head[9..11].copy_from_slice(&header.lead_100us.to_le_bytes());
            head[11..13].copy_from_slice(&header.own_id.to_le_bytes());
        }
        let budget_bits = body.len() * 8;
        Self {
            head,
            bits: BitWriter::new(body),
            budget_bits,
            count: 0,
            short,
        }
    }

    /// The exact size of the record `entity` would write.
    pub fn cost_bits(cur: &QEntity, base: Option<&QEntity>) -> u32 {
        let Some(b) = usable(cur, base) else {
            return FULL_BITS;
        };
        let mut n = ID + OP + 5;
        if (cur.x, cur.y) != (b.x, b.y) {
            n += 1 + if small_move(cur, b).is_some() {
                2 * SMALL
            } else {
                2 * POS
            };
        }
        if (cur.vx, cur.vy) != (b.vx, b.vy) {
            n += 2 * VEL;
        }
        if cur.rot != b.rot {
            n += ROT;
        }
        if cur.hp != b.hp {
            n += BYTE;
        }
        if cur.flags != b.flags {
            n += BYTE;
        }
        n
    }

    #[inline]
    fn fits(&self, bits: u32) -> bool {
        !self.short
            && self.count < u16::MAX
            && self.bits.bit_len() + bits as usize <= self.budget_bits
    }

    /// Writes one record against `base` (`None`, or another generation or kind: a full record).
    /// False, and nothing written, when the budget is spent.
    pub fn entity(&mut self, cur: &QEntity, base: Option<&QEntity>) -> bool {
        if !self.fits(Self::cost_bits(cur, base)) {
            return false;
        }
        let w = &mut self.bits;
        w.put(u32::from(cur.id), ID);
        let Some(b) = usable(cur, base) else {
            w.put(OP_FULL, OP);
            w.put(u32::from(cur.generation), BYTE);
            w.put(u32::from(cur.kind), BYTE);
            w.put(cur.x, POS);
            w.put(cur.y, POS);
            w.put_zigzag(i32::from(cur.vx), VEL);
            w.put_zigzag(i32::from(cur.vy), VEL);
            w.put(u32::from(cur.rot), ROT);
            w.put(u32::from(cur.hp), BYTE);
            w.put(u32::from(cur.flags), BYTE);
            self.count += 1;
            return true;
        };
        w.put(OP_DELTA, OP);
        let moved = (cur.x, cur.y) != (b.x, b.y);
        w.put_bool(moved);
        if moved {
            match small_move(cur, b) {
                Some((dx, dy)) => {
                    w.put_bool(true);
                    w.put_zigzag(dx, SMALL);
                    w.put_zigzag(dy, SMALL);
                }
                None => {
                    w.put_bool(false);
                    w.put(cur.x, POS);
                    w.put(cur.y, POS);
                }
            }
        }
        let vel = (cur.vx, cur.vy) != (b.vx, b.vy);
        w.put_bool(vel);
        if vel {
            w.put_zigzag(i32::from(cur.vx), VEL);
            w.put_zigzag(i32::from(cur.vy), VEL);
        }
        for (value, old, bits) in [
            (u32::from(cur.rot), u32::from(b.rot), ROT),
            (u32::from(cur.hp), u32::from(b.hp), BYTE),
            (u32::from(cur.flags), u32::from(b.flags), BYTE),
        ] {
            w.put_bool(value != old);
            if value != old {
                w.put(value, bits);
            }
        }
        self.count += 1;
        true
    }

    /// A removal record (destroyed, or left the interest area).
    pub fn remove(&mut self, id: u16) -> bool {
        if !self.fits(REMOVE_BITS) {
            return false;
        }
        self.bits.put(u32::from(id), ID);
        self.bits.put(OP_REMOVE, OP);
        self.count += 1;
        true
    }

    pub fn count(&self) -> u16 {
        self.count
    }

    /// Patches `count` into the header. Returns the message length.
    pub fn finish(self) -> Result<usize, EncodeError> {
        if self.short {
            return Err(EncodeError::Overflow);
        }
        self.head[13..15].copy_from_slice(&self.count.to_le_bytes());
        Ok(DELTA_HEADER + self.bits.finish()?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Upsert(QEntity),
    Remove(u16),
}

pub struct DeltaReader<'a> {
    bits: BitReader<'a>,
    body_len: usize,
    left: u16,
}

impl<'a> DeltaReader<'a> {
    pub fn new(msg: &'a [u8]) -> Result<(DeltaHeader, Self), DecodeError> {
        if msg.len() < DELTA_HEADER {
            return Err(DecodeError::Truncated);
        }
        if msg[0] != MsgTag::StateDelta as u8 {
            return Err(DecodeError::BadTag);
        }
        if msg.len() > MsgTag::StateDelta.max_size() {
            return Err(DecodeError::BadLength);
        }
        let word = |at: usize| u32::from_le_bytes([msg[at], msg[at + 1], msg[at + 2], msg[at + 3]]);
        let half = |at: usize| u16::from_le_bytes([msg[at], msg[at + 1]]);
        let header = DeltaHeader {
            tick: word(1),
            ack_input_tick: word(5),
            lead_100us: half(9) as i16,
            own_id: half(11),
            count: half(13),
        };
        let body = &msg[DELTA_HEADER..];
        Ok((
            header,
            Self {
                bits: BitReader::new(body),
                body_len: body.len(),
                left: header.count,
            },
        ))
    }

    /// The next record. `base_of(id)` is the value the receiver holds for `id`.
    pub fn next(
        &mut self,
        base_of: impl Fn(u16) -> Option<QEntity>,
    ) -> Result<Option<Record>, DecodeError> {
        if self.left == 0 {
            return if self.bits.byte_pos() == self.body_len {
                Ok(None)
            } else {
                Err(DecodeError::BadLength)
            };
        }
        self.left -= 1;
        let r = &mut self.bits;
        let id = r.get(ID) as u16;
        let record = match r.get(OP) {
            OP_FULL => Record::Upsert(QEntity {
                id,
                generation: r.get(BYTE) as u8,
                kind: r.get(BYTE) as u8,
                x: r.get(POS),
                y: r.get(POS),
                vx: r.get_zigzag(VEL) as i16,
                vy: r.get_zigzag(VEL) as i16,
                rot: r.get(ROT) as u16,
                hp: r.get(BYTE) as u8,
                flags: r.get(BYTE) as u8,
            }),
            OP_DELTA => {
                let mut e = base_of(id).ok_or(DecodeError::MissingBaseline)?;
                if r.get_bool() {
                    if r.get_bool() {
                        let max = (1i32 << POS) - 1;
                        let x = e.x as i32 + r.get_zigzag(SMALL);
                        let y = e.y as i32 + r.get_zigzag(SMALL);
                        if !(0..=max).contains(&x) || !(0..=max).contains(&y) {
                            return Err(DecodeError::BadValue);
                        }
                        e.x = x as u32;
                        e.y = y as u32;
                    } else {
                        e.x = r.get(POS);
                        e.y = r.get(POS);
                    }
                }
                if r.get_bool() {
                    e.vx = r.get_zigzag(VEL) as i16;
                    e.vy = r.get_zigzag(VEL) as i16;
                }
                if r.get_bool() {
                    e.rot = r.get(ROT) as u16;
                }
                if r.get_bool() {
                    e.hp = r.get(BYTE) as u8;
                }
                if r.get_bool() {
                    e.flags = r.get(BYTE) as u8;
                }
                Record::Upsert(e)
            }
            OP_REMOVE => Record::Remove(id),
            _ => return Err(DecodeError::BadValue),
        };
        self.bits.finish()?;
        Ok(Some(record))
    }
}
