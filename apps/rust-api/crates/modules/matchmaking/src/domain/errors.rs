//! The refusals of the module, mapped to kernel error codes.

use rb_kernel_core::{AppError, FieldError, codes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchmakingError {
    UnknownMode,
    BadRegion,
    AlreadyQueued,
    NotFound,
    NotQueued,
    /// Not on the roster, or the match ended.
    MatchNotLive,
    /// No open room had a free slot and no game server could take a new one.
    NoRoom,
}

impl From<MatchmakingError> for AppError {
    fn from(e: MatchmakingError) -> Self {
        match e {
            MatchmakingError::UnknownMode => {
                AppError::new(422, codes::UNKNOWN_MODE, "unknown mode")
                    .with_details([FieldError::new("body.mode", "unknown mode")])
            }
            MatchmakingError::BadRegion => AppError::validation([FieldError::new(
                "body.region",
                "expected 1..32 chars [a-z0-9-]",
            )]),
            MatchmakingError::AlreadyQueued => {
                AppError::conflict(codes::ALREADY_QUEUED, "a request is already queued")
            }
            MatchmakingError::NotFound => AppError::not_found("no such request"),
            MatchmakingError::NotQueued => {
                AppError::conflict(codes::NOT_QUEUED, "the request is not queued")
            }
            MatchmakingError::MatchNotLive => {
                AppError::conflict(codes::MATCH_NOT_LIVE, "the match is not live")
            }
            MatchmakingError::NoRoom => AppError::new(
                503,
                codes::TEMPORARILY_UNAVAILABLE,
                "no open room available",
            )
            .with_extra("retryAfterSeconds", 1),
        }
    }
}
