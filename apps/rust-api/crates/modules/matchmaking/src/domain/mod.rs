//! Modes, request states and errors; no IO.

pub mod errors;
pub mod mode;
pub mod request;

use std::time::Duration;

pub use errors::MatchmakingError;
pub use mode::{MODES, Mode, mode};
pub use request::RequestStatus;

/// The longest a status request is held open (`?waitMs=`). Well under `REQUEST_TIMEOUT_MS` and
/// the shutdown budget.
pub const MAX_POLL_WAIT: Duration = Duration::from_secs(5);
/// How often a held status request looks again when nothing wakes it: another replica formed the
/// match, or a due queue found no game server.
pub const POLL_RECHECK: Duration = Duration::from_millis(500);
/// Requests queued longer than this expire (the cron job).
pub const QUEUE_EXPIRY_S: i64 = 120;
/// The region of a request that names none: the game node's default `GAME_REGION`.
pub const DEFAULT_REGION: &str = "local";
/// The job that forms matches and expires old requests, every second.
pub const FORM_MATCHES_JOB: &str = "matchmaking.form-matches";
/// The job a game node's result sink enqueues (wired in M7).
pub const RECORD_RESULT_JOB: &str = "matchmaking.record-result";
