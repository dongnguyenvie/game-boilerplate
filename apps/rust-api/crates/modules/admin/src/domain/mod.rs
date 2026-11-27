//! Staff accounts, sessions and the sign-in rules.
//! No IO: the TOTP maths, the secrets and the errors are pure functions.

pub mod errors;
pub mod jobs;
pub mod secrets;
pub mod totp;

use chrono::{DateTime, Duration, Utc};
use rb_kernel_core::enums::AdminStatus;

pub use errors::*;
pub use secrets::*;
pub use totp::*;

/// Life of a staff access token.
pub const ACCESS_TTL: Duration = Duration::minutes(15);
/// Absolute life of a staff session: refresh never extends it.
pub const SESSION_TTL: Duration = Duration::hours(12);
/// Life of the sign-in challenge between the password and the TOTP step.
pub const CHALLENGE_TTL: Duration = Duration::minutes(5);
/// Token audience of the challenge, apart from member and admin.
pub const CHALLENGE_AUDIENCE: &str = "admin-challenge";
/// Failures inside [`FAILURE_WINDOW`] that lock the account for [`LOCK_DURATION`].
pub const MAX_FAILURES: i32 = 5;
pub const FAILURE_WINDOW: Duration = Duration::minutes(15);
pub const LOCK_DURATION: Duration = Duration::minutes(15);
/// Recovery codes made at enrolment.
pub const RECOVERY_CODE_COUNT: usize = 10;
/// Shortest staff password, in characters.
pub const PASSWORD_MIN_LENGTH: usize = 12;
/// Issuer of the otpauth URI.
pub const TOTP_ISSUER: &str = "Boilerplate";

/// Audit entity type and actions.
pub const ENTITY_ADMIN_ACCOUNT: &str = "AdminAccount";
pub const ACTION_SIGN_IN: &str = "admin.sign_in";
pub const ACTION_SIGN_IN_FAILED: &str = "admin.sign_in_failed";
pub const ACTION_LOCKED: &str = "admin.locked";
pub const ACTION_SIGN_OUT: &str = "admin.sign_out";
pub const ACTION_TOTP_ENROLLED: &str = "admin.totp_enrolled";
pub const ACTION_PASSWORD_CHANGE: &str = "admin.password_change";

/// What a sign-in challenge may be used for; it rides in the `sid` claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengePurpose {
    Verify,
    Enrol,
}

impl ChallengePurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::Enrol => "enrol",
        }
    }
}

/// Which sign-in step a failure belongs to (the `step` of the audit row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureStep {
    Password,
    Totp,
}

impl FailureStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Totp => "totp",
        }
    }
}

/// A staff account (table `admin_accounts`).
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub password_hash: String,
    pub must_change_password: bool,
    pub role: String,
    pub status: String,
    pub totp_secret_enc: Option<String>,
    pub totp_pending_enc: Option<String>,
    pub totp_enabled_at: Option<DateTime<Utc>>,
    pub failed_attempts: i32,
    pub failed_window_start: Option<DateTime<Utc>>,
    pub locked_until: Option<DateTime<Utc>>,
    pub last_sign_in_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Account {
    /// An active authenticator.
    pub fn totp_enrolled(&self) -> bool {
        self.totp_enabled_at.is_some() && self.totp_secret_enc.is_some()
    }

    /// The account may sign in (status `ACTIVE`).
    pub fn active(&self) -> bool {
        self.status == AdminStatus::Active.as_str()
    }

    /// The lock end when the account is locked at `now`.
    pub fn locked_at(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.locked_until.filter(|u| *u > now)
    }
}

/// A staff sign-in (table `admin_sessions`).
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub admin_id: String,
    pub refresh_token_hash: String,
    pub previous_refresh_token_hash: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A new session row.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSession {
    pub id: String,
    pub admin_id: String,
    pub refresh_token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

/// The client of a request, for the session row and the audit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caller {
    pub ip: String,
    pub user_agent: String,
    pub request_id: String,
}

/// `None` for an empty string.
pub fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

/// What the console needs of the signed-in account.
#[derive(Debug, Clone, PartialEq)]
pub struct Me {
    pub id: String,
    pub email: String,
    pub role: String,
    pub permissions: Vec<String>,
    pub totp_enabled: bool,
    pub must_change_password: bool,
}

impl Me {
    pub fn of(a: &Account) -> Self {
        Self {
            id: a.id.clone(),
            email: a.email.clone(),
            role: a.role.clone(),
            permissions: rb_mod_admin_port::permission_names(&a.role),
            totp_enabled: a.totp_enabled_at.is_some(),
            must_change_password: a.must_change_password,
        }
    }
}

/// A staff session as the API returns it.
#[derive(Debug, Clone, PartialEq)]
pub struct IssuedSession {
    pub access_token: String,
    pub access_token_expires_at: DateTime<Utc>,
    pub refresh_token: String,
    pub refresh_token_expires_at: DateTime<Utc>,
    pub admin: Me,
    /// Only when the authenticator was just confirmed.
    pub recovery_codes: Vec<String>,
}

/// The answer of sign-in step 1.
#[derive(Debug, Clone, PartialEq)]
pub struct SignInResult {
    pub totp_setup_required: bool,
    pub must_change_password: bool,
    pub challenge_id: String,
}

/// The authenticator to scan.
#[derive(Debug, Clone, PartialEq)]
pub struct TotpSetup {
    pub otpauth_uri: String,
    pub secret: String,
}

/// A checked staff access token.
#[derive(Debug, Clone, PartialEq)]
pub struct StaffToken {
    pub admin_id: String,
    pub session_id: String,
    pub role: String,
}

/// Whether `password` is long enough (characters not bytes).
pub fn strong_password(password: &str) -> bool {
    password.chars().count() >= PASSWORD_MIN_LENGTH
}
