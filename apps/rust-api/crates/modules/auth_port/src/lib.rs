//! `rb_mod_auth_port`: what other modules may use of the auth module: event topics and payloads,
//! and the DTOs of sign-in and sessions. A consumer never depends on `rb_mod_auth`; it
//! declares the trait it needs in its own crate and `rb_app` adapts the provider of `rb_mod_auth`
//! to it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Topic `auth.signedUp`: a first sign-in that created the account (analytics `signed_up`).
pub const SIGNED_UP: &str = "auth.signedUp";

/// The payload of `auth.signedUp`: ids, not entities. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedUp {
    pub user_id: String,
    pub method: String,
}

/// Topic `auth.signedOut`: one device signed out or revoked by its owner.
pub const SIGNED_OUT: &str = "auth.signedOut";

/// The payload of `auth.signedOut`. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedOut {
    pub user_id: String,
    pub device_id: String,
    /// The session that ended; the realtime hub closes only its sockets.
    pub session_id: String,
}

/// Topic `auth.signedOutEverywhere`: sign out everywhere.
pub const SIGNED_OUT_EVERYWHERE: &str = "auth.signedOutEverywhere";

/// The payload of `auth.signedOutEverywhere`. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedOutEverywhere {
    pub user_id: String,
}

/// The device a session belongs to. `platform` is a `DevicePlatform` string, checked by the
/// operation that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInput {
    pub device_id: String,
    pub platform: String,
    pub device_name: Option<String>,
    pub app_version: Option<String>,
}

/// Who sent the request: session rows, consent rows, rate limits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientMeta {
    pub ip: String,
    pub user_agent: String,
}

/// The member of a session payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthUser {
    pub id: String,
    /// `None` for a phone-only account.
    pub email: Option<String>,
    pub name: Option<String>,
    pub status: String,
}

/// A new or refreshed session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPayload {
    pub access_token: String,
    pub refresh_token: String,
    pub access_token_expires_at: DateTime<Utc>,
    pub user: AuthUser,
    pub is_new_user: bool,
    pub needs_consent: bool,
}

/// A checked Google, Apple or Facebook token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub subject: String,
    /// Lower-cased and trimmed; `None` when the token carries none.
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    /// The Apple `aud` (bundle or services id), the client id of the Apple grant; empty otherwise.
    pub audience: String,
}

/// An issued code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtpChallenge {
    pub challenge_id: String,
    pub resend_available_at: DateTime<Utc>,
}

/// A number typed by the member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPhone {
    /// `+84912345678`.
    pub e164: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
    /// The calling code plus the first 4 national digits (for the SMS limits).
    pub prefix: String,
}

/// One sign-in method of a member as the users module reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserIdentity {
    pub id: String,
    pub user_id: String,
    /// An `AuthProvider` string.
    pub provider: String,
    pub provider_user_id: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub refresh_token_enc: Option<String>,
    pub client_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One active session of a member as the admin detail reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSession {
    pub id: String,
    pub device_name: Option<String>,
    pub platform: String,
    pub app_version: Option<String>,
    pub ip: Option<String>,
    pub last_used_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// The OpenAPI shapes of the session payload and the device, shared by auth and users so one
/// component name has one type (`check:schema-names`).
pub mod schemas {
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Serialize};
    use utoipa::ToSchema;

    use super::AuthPayload;

    // The platform of a device.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
    pub enum DevicePlatformInput {
        #[serde(rename = "IOS")]
        Ios,
        #[serde(rename = "ANDROID")]
        Android,
        #[serde(rename = "WEB")]
        Web,
    }

    impl DevicePlatformInput {
        pub fn as_str(self) -> &'static str {
            match self {
                Self::Ios => "IOS",
                Self::Android => "ANDROID",
                Self::Web => "WEB",
            }
        }
    }

    // The device a session is opened on.
    #[derive(Debug, Deserialize, ToSchema)]
    #[schema(as = DeviceInput)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct DeviceInputBody {
        /// UUID generated and persisted by the client
        #[schema(format = Uuid)]
        pub device_id: String,
        #[schema(inline)]
        pub platform: DevicePlatformInput,
        #[schema(max_length = 120, nullable = false)]
        pub device_name: Option<String>,
        #[schema(max_length = 32, nullable = false)]
        pub app_version: Option<String>,
    }

    // The member a session belongs to.
    #[derive(Debug, Serialize, ToSchema)]
    #[schema(as = AuthUser)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct AuthUserBody {
        pub id: String,
        #[schema(required = true)]
        pub email: Option<String>,
        #[schema(required = true)]
        pub name: Option<String>,
        pub status: String,
    }

    // A new or refreshed session.
    #[derive(Debug, Serialize, ToSchema)]
    #[schema(as = AuthPayload)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct AuthPayloadBody {
        pub access_token: String,
        pub refresh_token: String,
        pub access_token_expires_at: DateTime<Utc>,
        pub user: AuthUserBody,
        pub is_new_user: bool,
        pub needs_consent: bool,
    }

    impl From<AuthPayload> for AuthPayloadBody {
        fn from(p: AuthPayload) -> Self {
            Self {
                access_token: p.access_token,
                refresh_token: p.refresh_token,
                access_token_expires_at: p.access_token_expires_at,
                user: AuthUserBody {
                    id: p.user.id,
                    email: p.user.email,
                    name: p.user.name,
                    status: p.user.status,
                },
                is_new_user: p.is_new_user,
                needs_consent: p.needs_consent,
            }
        }
    }
}
