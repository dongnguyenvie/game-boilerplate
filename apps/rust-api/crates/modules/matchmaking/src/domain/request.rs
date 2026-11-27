//! The state of a matchmaking request.

/// `queued → matched | cancelled | expired`; the three others are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    Queued,
    Matched,
    Cancelled,
    Expired,
}

impl RequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Matched => "matched",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Queued, Self::Matched, Self::Cancelled, Self::Expired]
            .into_iter()
            .find(|v| v.as_str() == s)
    }

    /// Only a queued request moves.
    pub fn can_move_to(self, next: Self) -> bool {
        self == Self::Queued && next != Self::Queued
    }
}
