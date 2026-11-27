//! What the safety module reads of a member.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The account of a member as other modules read it (profiles, safety, moderation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub status: String,
    pub first_name: Option<String>,
    pub last_active_at: Option<DateTime<Utc>>,
    pub locale: String,
    pub suspended_until: Option<DateTime<Utc>>,
    pub onboarding_done: bool,
    pub purged: bool,
}

/// The phone and email identities of a member (canonical forms).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyIdentities {
    pub phones: Vec<String>,
    pub emails: Vec<String>,
}
