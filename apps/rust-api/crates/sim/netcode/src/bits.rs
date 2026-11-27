//! Bit IO: LSB-first in a u64 accumulator, flushed little-endian byte by byte. Errors are sticky
//! (checked once in `finish`), so the hot path has no `Result` per field.

use crate::error::{DecodeError, EncodeError};

#[inline]
const fn mask(bits: u32) -> u64 {
    (1u64 << bits) - 1
}

pub struct BitWriter<'a> {
    buf: &'a mut [u8],
    acc: u64,
    acc_bits: u32,
    pos: usize,
    overflow: bool,
}

impl<'a> BitWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self {
            buf,
            acc: 0,
            acc_bits: 0,
            pos: 0,
            overflow: false,
        }
    }

    #[inline]
    fn byte(&mut self, b: u8) {
        if let Some(slot) = self.buf.get_mut(self.pos) {
            *slot = b;
            self.pos += 1;
        } else {
            self.overflow = true;
        }
    }

    /// Writes the low `bits` (1..=32) of `value`.
    #[inline]
    pub fn put(&mut self, value: u32, bits: u32) {
        debug_assert!((1..=32).contains(&bits));
        debug_assert!(bits == 32 || value < (1u32 << bits));
        self.acc |= (u64::from(value) & mask(bits)) << self.acc_bits;
        self.acc_bits += bits;
        while self.acc_bits >= 8 {
            self.byte(self.acc as u8);
            self.acc >>= 8;
            self.acc_bits -= 8;
        }
    }

    #[inline]
    pub fn put_bool(&mut self, b: bool) {
        self.put(u32::from(b), 1);
    }

    /// Zigzag (`0, -1, 1, -2, …` → `0, 1, 2, 3, …`) in `bits`.
    #[inline]
    pub fn put_zigzag(&mut self, v: i32, bits: u32) {
        let z = ((v << 1) ^ (v >> 31)) as u32;
        self.put(z & mask(bits) as u32, bits);
    }

    /// Pads to the next byte with zero bits.
    #[inline]
    pub fn align(&mut self) {
        if self.acc_bits > 0 {
            self.byte(self.acc as u8);
            self.acc = 0;
            self.acc_bits = 0;
        }
    }

    /// Bits written so far, including the unflushed ones.
    #[inline]
    pub fn bit_len(&self) -> usize {
        self.pos * 8 + self.acc_bits as usize
    }

    /// Aligns and returns the bytes written.
    pub fn finish(mut self) -> Result<usize, EncodeError> {
        self.align();
        if self.overflow {
            Err(EncodeError::Overflow)
        } else {
            Ok(self.pos)
        }
    }
}

pub struct BitReader<'a> {
    buf: &'a [u8],
    acc: u64,
    acc_bits: u32,
    pos: usize,
    overrun: bool,
}

impl<'a> BitReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            acc: 0,
            acc_bits: 0,
            pos: 0,
            overrun: false,
        }
    }

    /// Reads `bits` (1..=32). Past the end it returns 0 and marks the reader overrun.
    #[inline]
    pub fn get(&mut self, bits: u32) -> u32 {
        debug_assert!((1..=32).contains(&bits));
        while self.acc_bits < bits {
            let Some(&b) = self.buf.get(self.pos) else {
                self.overrun = true;
                return 0;
            };
            self.acc |= u64::from(b) << self.acc_bits;
            self.pos += 1;
            self.acc_bits += 8;
        }
        let v = (self.acc & mask(bits)) as u32;
        self.acc >>= bits;
        self.acc_bits -= bits;
        v
    }

    #[inline]
    pub fn get_bool(&mut self) -> bool {
        self.get(1) != 0
    }

    #[inline]
    pub fn get_zigzag(&mut self, bits: u32) -> i32 {
        let z = self.get(bits);
        ((z >> 1) as i32) ^ -((z & 1) as i32)
    }

    /// Skips the rest of the current byte. After any `get` fewer than 8 bits are buffered, and
    /// all of them belong to the last byte read.
    #[inline]
    pub fn align(&mut self) {
        self.acc = 0;
        self.acc_bits = 0;
    }

    /// Bytes consumed (the current partial byte counts as consumed).
    #[inline]
    pub fn byte_pos(&self) -> usize {
        self.pos
    }

    pub fn finish(&self) -> Result<(), DecodeError> {
        if self.overrun {
            Err(DecodeError::Truncated)
        } else {
            Ok(())
        }
    }
}
