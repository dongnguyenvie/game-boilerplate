//! `--net-rtt`, `--net-jitter`, `--net-loss`: a TCP-like path in front of the verify bots, one
//! ordered delay line per direction (docs/performance.md, netcode at real-world RTT).
//!
//! Each message waits half the RTT plus up to `jitter` more; a "lost" one is resent by TCP, so
//! it arrives one RTT + 20 ms later and holds everything behind it (head-of-line). Messages
//! never reorder. The light bots run no client and are not delayed.

use std::collections::VecDeque;

use bytes::Bytes;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetEm {
    pub rtt_us: u64,
    pub jitter_us: u64,
    /// Resent messages per 10 000 (`--net-loss 1` = 100).
    pub loss_bp: u64,
}

impl NetEm {
    pub fn is_on(self) -> bool {
        self != NetEm::default()
    }
}

/// One direction.
pub struct Lane {
    em: NetEm,
    q: VecDeque<(u64, Bytes)>,
    last_at: u64,
    rng: u64,
}

impl Lane {
    pub fn new(em: NetEm, seed: u64) -> Self {
        Self {
            em,
            q: VecDeque::new(),
            last_at: 0,
            rng: seed | 1,
        }
    }

    /// splitmix64.
    fn next(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn send(&mut self, now_us: u64, msg: Bytes) {
        let mut at = now_us + self.em.rtt_us / 2;
        if self.em.jitter_us > 0 {
            at += self.next() % (self.em.jitter_us + 1);
        }
        if self.em.loss_bp > 0 && self.next() % 10_000 < self.em.loss_bp {
            at += self.em.rtt_us + 20_000;
        }
        let at = at.max(self.last_at);
        self.last_at = at;
        self.q.push_back((at, msg));
    }

    /// The front message once it is due.
    pub fn due(&mut self, now_us: u64) -> Option<Bytes> {
        if self.q.front().is_some_and(|(at, _)| *at <= now_us) {
            self.q.pop_front().map(|(_, m)| m)
        } else {
            None
        }
    }

    /// When the front message is due.
    pub fn next_at(&self) -> Option<u64> {
        self.q.front().map(|(at, _)| *at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_and_holds_behind_a_resend() {
        let em = NetEm {
            rtt_us: 100_000,
            jitter_us: 10_000,
            loss_bp: 10_000,
        };
        let mut lane = Lane::new(em, 7);
        lane.send(0, Bytes::from_static(b"a"));
        lane.send(1_000, Bytes::from_static(b"b"));
        let first = lane.next_at().unwrap();
        assert!((170_000..=180_000).contains(&first), "{first}");
        assert!(lane.due(first - 1).is_none());
        assert_eq!(lane.due(first).as_deref(), Some(&b"a"[..]));
        assert!(lane.next_at().unwrap() >= first);
        assert_eq!(lane.due(u64::MAX).as_deref(), Some(&b"b"[..]));
        assert!(lane.due(u64::MAX).is_none());
    }
}
