//! What the subscriptions module reads of a member.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What subscriptions reads about a member's account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionAccount {
    pub status: String,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub onboarding_completed_at: Option<DateTime<Utc>>,
}
