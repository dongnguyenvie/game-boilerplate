//! Agent debug: the rooms' desync dumps for `/debug/desyncs` (`docs/debug.md`). Only an
//! `agent-debug` build turns `RoomDefaults::keep_states` on, so elsewhere this stays empty.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use rb_game_room::DesyncState;

/// The newest dumps kept.
const KEEP: usize = 16;

#[derive(Default)]
pub(crate) struct Desyncs {
    dumps: Mutex<VecDeque<(u64, Box<DesyncState>)>>,
    next: std::sync::atomic::AtomicU64,
}

impl Desyncs {
    pub(crate) fn push(&self, d: Box<DesyncState>) {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let mut q = self.dumps.lock().unwrap_or_else(PoisonError::into_inner);
        if q.len() == KEEP {
            q.pop_front();
        }
        q.push_back((id, d));
    }

    /// `{"desyncs":[…]}`, oldest first; `match_id` filters. The state is hex.
    pub(crate) fn json(&self, match_id: Option<&str>) -> String {
        let q = self.dumps.lock().unwrap_or_else(PoisonError::into_inner);
        let mut o =
            String::with_capacity(64 + q.iter().map(|d| d.1.state.len() * 2 + 256).sum::<usize>());
        o.push_str("{\"desyncs\":[");
        let mut first = true;
        for (id, d) in q.iter() {
            let mid = d.match_id.to_string();
            if match_id.is_some_and(|m| m != mid) {
                continue;
            }
            let _ = write!(
                o,
                "{}{{\"id\":{id},\"match_id\":\"{mid}\",\"mode\":{},\"seed\":\"{}\",\"slot\":{},\"tick\":{},\"client_hash\":\"{:016x}\",\"server_hash\":\"{:016x}\",\"state_hex\":\"",
                if first { "" } else { "," },
                d.mode,
                d.seed,
                d.slot,
                d.tick,
                d.client_hash,
                d.server_hash,
            );
            for b in &d.state {
                let _ = write!(o, "{b:02x}");
            }
            o.push_str("\"}");
            first = false;
        }
        o.push_str("]}\n");
        o
    }
}
