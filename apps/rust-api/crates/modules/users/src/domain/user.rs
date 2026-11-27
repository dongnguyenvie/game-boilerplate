//! The member row and what is derived from it.

use chrono::{DateTime, Utc};
use rb_kernel_core::enums::OnboardingStep;

/// The `users` row (every column the storage reads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub email: String,
    pub phone: Option<String>,
    pub name: Option<String>,
    pub status: String,
    pub suspended_until: Option<DateTime<Utc>>,
    pub first_name: Option<String>,
    pub last_active_at: Option<DateTime<Utc>>,
    pub time_zone: String,
    pub locale: String,
    pub onboarding_completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purge_after: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub deletion_reason: Option<String>,
    pub status_before_deletion: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `NAME` until the first name is saved, `DONE` after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardingStatus {
    pub completed: bool,
    pub next_step: OnboardingStep,
}

/// The onboarding status of the row.
pub fn onboarding_status(u: &User) -> OnboardingStatus {
    let named = u.first_name.as_deref().is_some_and(|n| !n.is_empty());
    OnboardingStatus {
        completed: u.onboarding_completed_at.is_some(),
        next_step: if named {
            OnboardingStep::Done
        } else {
            OnboardingStep::Name
        },
    }
}

/// The wire name of a step.
pub(super) fn step_name(s: OnboardingStep) -> &'static str {
    s.as_str()
}

/// The member's email unless it is a placeholder (`*.invalid`): `None` then.
pub fn contact_email(u: &User) -> Option<&str> {
    (!u.email.ends_with(".invalid")).then_some(u.email.as_str())
}
