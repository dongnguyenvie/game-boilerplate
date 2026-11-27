//! What one bot measured, and the sum over all of them.

use hdrhistogram::Histogram;
use rb_sim_netcode::RejectCode;

/// 1 µs .. 60 s at 2 significant figures: a few KB per histogram, so every bot owns two.
pub fn histogram() -> Histogram<u32> {
    match Histogram::new_with_bounds(1, 60_000_000, 2) {
        Ok(h) => h,
        Err(e) => unreachable!("constant histogram bounds: {e:?}"),
    }
}

/// Why a connection ended before the match did (`disconnect_reasons` in the report).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// The WebSocket did not open, or the Hello was not sent.
    Connect,
    /// No Welcome (or first message) within the connect timeout.
    NoWelcome,
    /// The first message was neither a Welcome nor a Reject.
    NotWelcome,
    /// The server closed the socket.
    Closed,
    /// A `Kick` from the server.
    Kicked,
    /// Sending to the server failed.
    Send,
    /// The verify bot's `ClientSession` closed (protocol error, timeout).
    Session,
}

impl Lost {
    pub const ALL: [Lost; 7] = [
        Lost::Connect,
        Lost::NoWelcome,
        Lost::NotWelcome,
        Lost::Closed,
        Lost::Kicked,
        Lost::Send,
        Lost::Session,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Lost::Connect => "connect",
            Lost::NoWelcome => "no_welcome",
            Lost::NotWelcome => "not_welcome",
            Lost::Closed => "closed",
            Lost::Kicked => "kicked",
            Lost::Send => "send",
            Lost::Session => "session",
        }
    }
}

/// How a bot's connection ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    /// Still connected when the run stopped.
    #[default]
    Stopped,
    /// The match ended.
    Ended,
    Rejected(RejectCode),
    /// No connection, a kick, a closed socket or a protocol error before the end.
    Disconnected(Lost),
    /// The node created another mode than the scenario's.
    WrongMode,
}

/// What the verify bots' `ClientSession` saw (summed; the maxima are over bots).
#[derive(Clone, Copy, Debug, Default)]
pub struct ClientNumbers {
    /// Advances that could not predict (window full).
    pub stalls: u64,
    pub rollbacks: u64,
    pub rollback_ticks: u64,
    pub max_depth: u32,
    pub snaps: u64,
    /// Time the predicted tick stood still for more than two frames.
    pub frozen_us: u64,
    /// Stand-stills of 100 ms or more.
    pub freezes: u64,
    pub input_delay: u32,
    pub window: u32,
    /// The verify bots' joined time (the rates' denominator).
    pub joined_us: u64,
}

pub struct BotStats {
    pub rtt_us: Histogram<u32>,
    /// Time between two Relay / StateDelta frames.
    pub frame_gap_us: Histogram<u32>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub frames: u64,
    /// Ticks missing between frames.
    pub tick_gaps: u64,
    pub decode_errors: u64,
    pub resyncs: u64,
    /// Hash mismatches (verify bots).
    pub desyncs: u64,
    /// Time from Welcome to the end of the connection.
    pub joined_us: u64,
    /// Matches this bot finished before its last one (`--rematch`).
    pub matches: u32,
    pub outcome: Outcome,
    pub client: ClientNumbers,
}

impl Default for BotStats {
    fn default() -> Self {
        Self {
            rtt_us: histogram(),
            frame_gap_us: histogram(),
            bytes_in: 0,
            bytes_out: 0,
            frames: 0,
            tick_gaps: 0,
            decode_errors: 0,
            resyncs: 0,
            desyncs: 0,
            joined_us: 0,
            matches: 0,
            outcome: Outcome::default(),
            client: ClientNumbers::default(),
        }
    }
}

#[derive(Default)]
pub struct Totals {
    pub sum: BotStats,
    pub bots: u32,
    pub ended: u32,
    pub disconnects: u32,
    /// Disconnects by `Lost` (in `Lost::ALL` order).
    pub drops: [u32; Lost::ALL.len()],
    pub rejects: u32,
    pub wrong_mode: u32,
    /// The first reject seen, for the log.
    pub first_reject: Option<RejectCode>,
}

impl Totals {
    pub fn add(&mut self, s: &BotStats) {
        let t = &mut self.sum;
        // Same bounds on both sides: adding cannot fail.
        let _ = t.rtt_us.add(&s.rtt_us);
        let _ = t.frame_gap_us.add(&s.frame_gap_us);
        t.bytes_in += s.bytes_in;
        t.bytes_out += s.bytes_out;
        t.frames += s.frames;
        t.tick_gaps += s.tick_gaps;
        t.decode_errors += s.decode_errors;
        t.resyncs += s.resyncs;
        t.desyncs += s.desyncs;
        t.joined_us += s.joined_us;
        let (a, b) = (&mut t.client, &s.client);
        a.stalls += b.stalls;
        a.rollbacks += b.rollbacks;
        a.rollback_ticks += b.rollback_ticks;
        a.max_depth = a.max_depth.max(b.max_depth);
        a.snaps += b.snaps;
        a.frozen_us += b.frozen_us;
        a.freezes += b.freezes;
        a.input_delay = a.input_delay.max(b.input_delay);
        a.window = a.window.max(b.window);
        a.joined_us += b.joined_us;
        self.bots += 1;
        self.ended += s.matches;
        match s.outcome {
            Outcome::Stopped => {}
            Outcome::Ended => self.ended += 1,
            Outcome::Rejected(code) => {
                self.rejects += 1;
                self.first_reject.get_or_insert(code);
            }
            Outcome::Disconnected(why) => {
                self.disconnects += 1;
                self.drops[why as usize] += 1;
            }
            Outcome::WrongMode => self.wrong_mode += 1,
        }
    }
}
