//! The contract of the `sections` of `adminUser`: one typed entry per providing module. The
//! providers answer JSON of these shapes through `DetailSection`; these types describe it. A
//! module that owns member data adds its section to `UserSections` and a `DetailSection` in
//! `rb_app::adapters::admin_users`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

// A way the member signs in.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AdminSignInMethod)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInMethodSection {
    provider: String,
    #[schema(required = true)]
    email: Option<String>,
    created_at: DateTime<Utc>,
}

// The account of the member.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AdminAccountInfo)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountSection {
    status: String,
    #[schema(required = true)]
    suspended_until: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    #[schema(required = true)]
    last_active_at: Option<DateTime<Utc>>,
    #[schema(required = true)]
    deleted_at: Option<DateTime<Utc>>,
    #[schema(required = true)]
    purge_after: Option<DateTime<Utc>>,
    #[schema(required = true)]
    email: Option<String>,
    #[schema(nullable = true)]
    sign_in_methods: Vec<SignInMethodSection>,
}

// The member profile.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AdminMemberInfo)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberSection {
    #[schema(required = true)]
    first_name: Option<String>,
    #[schema(required = true)]
    locale: Option<String>,
    paused: bool,
}

// A session of the member.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AdminSessionInfo)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSection {
    id: String,
    #[schema(required = true)]
    device_name: Option<String>,
    platform: String,
    #[schema(required = true)]
    app_version: Option<String>,
    #[schema(required = true)]
    ip: Option<String>,
    last_used_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

// The member detail by section.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AdminUserSections)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserSections {
    account: AccountSection,
    member: MemberSection,
    #[schema(nullable = true)]
    sessions: Vec<SessionSection>,
}
