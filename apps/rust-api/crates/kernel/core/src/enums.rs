//! The enums of the modules. Their string values are persisted: changing one is a migration.

use serde::{Deserialize, Serialize};

/// Admin console vocabularies: staff accounts and the metrics dashboard.
/// Stored as strings in the database and exposed as OpenAPI string enums by the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AdminStatus {
    #[serde(rename = "ACTIVE")]
    Active,
    #[serde(rename = "DISABLED")]
    Disabled,
}

impl AdminStatus {
    /// Every value, in declaration order.
    pub const ALL: &'static [AdminStatus] = &[AdminStatus::Active, AdminStatus::Disabled];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            AdminStatus::Active => "ACTIVE",
            AdminStatus::Disabled => "DISABLED",
        }
    }
}

/// Metrics of the admin dashboard. The value is stored in `daily_metrics.metric`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AdminMetric {
    #[serde(rename = "DAU")]
    Dau,
    #[serde(rename = "WAU")]
    Wau,
    #[serde(rename = "MAU")]
    Mau,
    #[serde(rename = "SIGN_UPS")]
    SignUps,
    #[serde(rename = "ONBOARDING_COMPLETIONS")]
    OnboardingCompletions,
}

impl AdminMetric {
    /// Every value, in declaration order.
    pub const ALL: &'static [AdminMetric] = &[
        AdminMetric::Dau,
        AdminMetric::Wau,
        AdminMetric::Mau,
        AdminMetric::SignUps,
        AdminMetric::OnboardingCompletions,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            AdminMetric::Dau => "DAU",
            AdminMetric::Wau => "WAU",
            AdminMetric::Mau => "MAU",
            AdminMetric::SignUps => "SIGN_UPS",
            AdminMetric::OnboardingCompletions => "ONBOARDING_COMPLETIONS",
        }
    }
}

/// How a metric's daily values make the period value of a KPI tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MetricAggregation {
    #[serde(rename = "SUM")]
    Sum,
    #[serde(rename = "AVERAGE")]
    Average,
    #[serde(rename = "LAST")]
    Last,
}

impl MetricAggregation {
    /// Every value, in declaration order.
    pub const ALL: &'static [MetricAggregation] = &[
        MetricAggregation::Sum,
        MetricAggregation::Average,
        MetricAggregation::Last,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            MetricAggregation::Sum => "SUM",
            MetricAggregation::Average => "AVERAGE",
            MetricAggregation::Last => "LAST",
        }
    }
}

/// How a member signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthProvider {
    #[serde(rename = "EMAIL")]
    Email,
    #[serde(rename = "GOOGLE")]
    Google,
    #[serde(rename = "APPLE")]
    Apple,
    #[serde(rename = "PHONE")]
    Phone,
    #[serde(rename = "FACEBOOK")]
    Facebook,
}

impl AuthProvider {
    /// Every value, in declaration order.
    pub const ALL: &'static [AuthProvider] = &[
        AuthProvider::Email,
        AuthProvider::Google,
        AuthProvider::Apple,
        AuthProvider::Phone,
        AuthProvider::Facebook,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            AuthProvider::Email => "EMAIL",
            AuthProvider::Google => "GOOGLE",
            AuthProvider::Apple => "APPLE",
            AuthProvider::Phone => "PHONE",
            AuthProvider::Facebook => "FACEBOOK",
        }
    }
}

/// What a client sends to `signInWithFacebook`: a Graph access token or an iOS Limited Login OIDC token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FacebookTokenKind {
    #[serde(rename = "ACCESS_TOKEN")]
    AccessToken,
    #[serde(rename = "LIMITED_LOGIN")]
    LimitedLogin,
}

impl FacebookTokenKind {
    /// Every value, in declaration order.
    pub const ALL: &'static [FacebookTokenKind] = &[
        FacebookTokenKind::AccessToken,
        FacebookTokenKind::LimitedLogin,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            FacebookTokenKind::AccessToken => "ACCESS_TOKEN",
            FacebookTokenKind::LimitedLogin => "LIMITED_LOGIN",
        }
    }
}

/// `DevicePlatform` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DevicePlatform {
    #[serde(rename = "IOS")]
    Ios,
    #[serde(rename = "ANDROID")]
    Android,
    #[serde(rename = "WEB")]
    Web,
}

impl DevicePlatform {
    /// Every value, in declaration order.
    pub const ALL: &'static [DevicePlatform] = &[
        DevicePlatform::Ios,
        DevicePlatform::Android,
        DevicePlatform::Web,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            DevicePlatform::Ios => "IOS",
            DevicePlatform::Android => "ANDROID",
            DevicePlatform::Web => "WEB",
        }
    }
}

/// Legal documents that carry a published version. Community Guidelines are never accepted separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LegalDocumentType {
    #[serde(rename = "TERMS")]
    Terms,
    #[serde(rename = "PRIVACY")]
    Privacy,
    #[serde(rename = "COMMUNITY_GUIDELINES")]
    CommunityGuidelines,
}

impl LegalDocumentType {
    /// Every value, in declaration order.
    pub const ALL: &'static [LegalDocumentType] = &[
        LegalDocumentType::Terms,
        LegalDocumentType::Privacy,
        LegalDocumentType::CommunityGuidelines,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            LegalDocumentType::Terms => "TERMS",
            LegalDocumentType::Privacy => "PRIVACY",
            LegalDocumentType::CommunityGuidelines => "COMMUNITY_GUIDELINES",
        }
    }
}

/// Legal documents a member consents to: the subset of LegalDocumentType with the same values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConsentDocument {
    #[serde(rename = "TERMS")]
    Terms,
    #[serde(rename = "PRIVACY")]
    Privacy,
}

impl ConsentDocument {
    /// Every value, in declaration order.
    pub const ALL: &'static [ConsentDocument] = &[ConsentDocument::Terms, ConsentDocument::Privacy];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            ConsentDocument::Terms => "TERMS",
            ConsentDocument::Privacy => "PRIVACY",
        }
    }
}

/// Member lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemberStatus {
    #[serde(rename = "ONBOARDING")]
    Onboarding,
    #[serde(rename = "ACTIVE")]
    Active,
    #[serde(rename = "PAUSED")]
    Paused,
    #[serde(rename = "HIDDEN")]
    Hidden,
    #[serde(rename = "SUSPENDED")]
    Suspended,
    #[serde(rename = "BANNED")]
    Banned,
    #[serde(rename = "DELETED")]
    Deleted,
}

impl MemberStatus {
    /// Every value, in declaration order.
    pub const ALL: &'static [MemberStatus] = &[
        MemberStatus::Onboarding,
        MemberStatus::Active,
        MemberStatus::Paused,
        MemberStatus::Hidden,
        MemberStatus::Suspended,
        MemberStatus::Banned,
        MemberStatus::Deleted,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            MemberStatus::Onboarding => "ONBOARDING",
            MemberStatus::Active => "ACTIVE",
            MemberStatus::Paused => "PAUSED",
            MemberStatus::Hidden => "HIDDEN",
            MemberStatus::Suspended => "SUSPENDED",
            MemberStatus::Banned => "BANNED",
            MemberStatus::Deleted => "DELETED",
        }
    }
}

/// The onboarding step; `NAME` until the first name is saved, then `DONE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OnboardingStep {
    #[serde(rename = "NAME")]
    Name,
    #[serde(rename = "DONE")]
    Done,
}

impl OnboardingStep {
    /// Every value, in declaration order.
    pub const ALL: &'static [OnboardingStep] = &[OnboardingStep::Name, OnboardingStep::Done];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            OnboardingStep::Name => "NAME",
            OnboardingStep::Done => "DONE",
        }
    }
}

/// UI and email language; default `EN` (SUMMARY decision 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Locale {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "vi")]
    Vi,
}

impl Locale {
    /// Every value, in declaration order.
    pub const ALL: &'static [Locale] = &[Locale::En, Locale::Vi];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Vi => "vi",
        }
    }
}

/// Personal data export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DataExportStatus {
    #[serde(rename = "PENDING")]
    Pending,
    #[serde(rename = "READY")]
    Ready,
    #[serde(rename = "FAILED")]
    Failed,
    #[serde(rename = "EXPIRED")]
    Expired,
}

impl DataExportStatus {
    /// Every value, in declaration order.
    pub const ALL: &'static [DataExportStatus] = &[
        DataExportStatus::Pending,
        DataExportStatus::Ready,
        DataExportStatus::Failed,
        DataExportStatus::Expired,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            DataExportStatus::Pending => "PENDING",
            DataExportStatus::Ready => "READY",
            DataExportStatus::Failed => "FAILED",
            DataExportStatus::Expired => "EXPIRED",
        }
    }
}

/// Every grantable staff permission, in `resource:verb` form.
/// RBAC covers staff only (admin console): members carry no
/// role. This enum is the single source of truth for permission keys: handlers check one through
/// `rb_mod_admin_port::require_permissions`, and roles grant a subset (`ROLE_PERMISSIONS` there).
/// Never write the raw string. The *value* is what `adminMe` answers, so changing a string value
/// is a contract change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionKey {
    #[serde(rename = "user:read")]
    UserRead,
    #[serde(rename = "user:read_private")]
    UserReadPrivate,
    #[serde(rename = "metrics:read")]
    MetricsRead,
    #[serde(rename = "audit:read")]
    AuditRead,
    #[serde(rename = "app_config:write")]
    AppConfigWrite,
    #[serde(rename = "admin:write")]
    AdminWrite,
}

impl PermissionKey {
    /// Every value, in declaration order.
    pub const ALL: &'static [PermissionKey] = &[
        PermissionKey::UserRead,
        PermissionKey::UserReadPrivate,
        PermissionKey::MetricsRead,
        PermissionKey::AuditRead,
        PermissionKey::AppConfigWrite,
        PermissionKey::AdminWrite,
    ];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionKey::UserRead => "user:read",
            PermissionKey::UserReadPrivate => "user:read_private",
            PermissionKey::MetricsRead => "metrics:read",
            PermissionKey::AuditRead => "audit:read",
            PermissionKey::AppConfigWrite => "app_config:write",
            PermissionKey::AdminWrite => "admin:write",
        }
    }
}

/// An admin account's role (`admin_accounts.role`). A role grants a fixed PermissionKey set (see
/// ROLE_PERMISSIONS); ADMIN's set is a strict superset of MODERATOR's. Members of the app have no role.
/// The *value* is persisted, so renaming a member is safe but changing its string value is a migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RoleName {
    #[serde(rename = "moderator")]
    Moderator,
    #[serde(rename = "admin")]
    Admin,
}

impl RoleName {
    /// Every value, in declaration order.
    pub const ALL: &'static [RoleName] = &[RoleName::Moderator, RoleName::Admin];

    /// The persisted string.
    pub fn as_str(self) -> &'static str {
        match self {
            RoleName::Moderator => "moderator",
            RoleName::Admin => "admin",
        }
    }
}
