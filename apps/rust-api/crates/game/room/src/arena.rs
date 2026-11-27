//! One `BytesMut` split per frame (§5.3.3). When every sent frame was dropped, `reserve`
//! reclaims the original allocation; otherwise it allocates (counted as grown). The room calls
//! `begin` before a publish, while the writers have dropped the previous tick's frames: a
//! reserve in the middle of a publish never reclaims, since that tick's frames are still queued.

use bytes::{Bytes, BytesMut};
use rb_sim_netcode::EncodeError;

pub struct FrameArena {
    buf: BytesMut,
    size: usize,
    base: usize,
    grew: u32,
}

impl FrameArena {
    pub fn new(size: usize) -> Self {
        let buf = BytesMut::with_capacity(size);
        let base = buf.as_ptr() as usize;
        Self {
            buf,
            size,
            base,
            grew: 0,
        }
    }

    /// Allocations since the last call.
    pub fn take_grew(&mut self) -> u32 {
        core::mem::take(&mut self.grew)
    }

    /// Before a publish: makes room for `need` bytes of frames at the tail.
    pub fn begin(&mut self, need: usize) {
        if self.buf.capacity() < need {
            self.reserve(need);
        }
    }

    fn reserve(&mut self, need: usize) {
        self.buf.reserve(self.size.max(need));
        let at = self.buf.as_ptr() as usize;
        if at < self.base || at >= self.base + self.size {
            self.grew += 1;
            self.base = at;
            self.size = self.size.max(self.buf.capacity());
        }
    }

    /// Writes one frame of at most `max` bytes with `write` and returns it.
    pub fn frame(
        &mut self,
        max: usize,
        write: impl FnOnce(&mut [u8]) -> Result<usize, EncodeError>,
    ) -> Result<Bytes, EncodeError> {
        if self.buf.capacity() < max {
            self.reserve(max);
        }
        self.buf.resize(max, 0);
        match write(&mut self.buf[..max]) {
            Ok(n) => {
                self.buf.truncate(n);
                Ok(self.buf.split_to(n).freeze())
            }
            Err(e) => {
                self.buf.clear();
                Err(e)
            }
        }
    }
}
