//! What the notifications module reads of a member.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the notifications module reads of a member to send marketing mail or to register a push
/// token: the address, the name and locale, and the flags that make a member ineligible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailMember {
    pub id: String,
    pub email: String,
    pub first_name: Option<String>,
    pub locale: String,
    pub status: String,
    pub deleted_at: Option<DateTime<Utc>>,
    pub is_active: bool,
}

/// Narrows the eligible members to a campaign segment; both `None` is every eligible
/// member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAudienceQuery {
    /// Keeps onboarded members whose last activity (or onboarding completion) is before it.
    pub inactive_before: Option<DateTime<Utc>>,
    /// Keeps members still onboarding who signed up before it.
    pub onboarding_created_before: Option<DateTime<Utc>>,
}

/// One member a campaign may reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAudienceMember {
    pub id: String,
    pub email: String,
    pub locale: String,
}
