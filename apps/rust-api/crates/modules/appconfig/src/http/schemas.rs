//! Response shapes shared by several operations, and the wire enums.
//!
//! The enums of `rb_kernel_core` carry no OpenAPI schema (kernel/core has no utoipa), so each wire
//! enum is mirrored here with its schema and converted at the edge; the values are the same
//! strings.

use chrono::{DateTime, Utc};
use rb_kernel_core::enums::{DevicePlatform, LegalDocumentType, Locale};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use rb_kernel_core::{AppError, FieldError};

use crate::domain::{self, Maintenance as DomainMaintenance};

/// A 422 for one refused field.
pub fn invalid(location: &str, message: &str) -> AppError {
    AppError::validation([FieldError::new(location, message)])
}

// `DevicePlatform` on the wire.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum PlatformParam {
    #[serde(rename = "IOS")]
    Ios,
    #[serde(rename = "ANDROID")]
    Android,
    #[serde(rename = "WEB")]
    Web,
}

impl From<PlatformParam> for DevicePlatform {
    fn from(p: PlatformParam) -> Self {
        match p {
            PlatformParam::Ios => Self::Ios,
            PlatformParam::Android => Self::Android,
            PlatformParam::Web => Self::Web,
        }
    }
}

// `LegalDocumentType` on the wire.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub enum LegalType {
    #[serde(rename = "TERMS")]
    Terms,
    #[serde(rename = "PRIVACY")]
    Privacy,
    #[serde(rename = "COMMUNITY_GUIDELINES")]
    CommunityGuidelines,
}

impl From<LegalType> for LegalDocumentType {
    fn from(t: LegalType) -> Self {
        match t {
            LegalType::Terms => Self::Terms,
            LegalType::Privacy => Self::Privacy,
            LegalType::CommunityGuidelines => Self::CommunityGuidelines,
        }
    }
}

impl From<LegalDocumentType> for LegalType {
    fn from(t: LegalDocumentType) -> Self {
        match t {
            LegalDocumentType::Terms => Self::Terms,
            LegalDocumentType::Privacy => Self::Privacy,
            LegalDocumentType::CommunityGuidelines => Self::CommunityGuidelines,
        }
    }
}

// `Locale` as a response field.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub enum LocaleParam {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "vi")]
    Vi,
}

impl From<Locale> for LocaleParam {
    fn from(l: Locale) -> Self {
        match l {
            Locale::En => Self::En,
            Locale::Vi => Self::Vi,
        }
    }
}

// `Locale` as the `locale` query parameter: English unless the client asks otherwise. A separate
// type from the response one because only the parameter carries the default in the contract.
#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[schema(default = "en")]
pub enum LocaleQuery {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "vi")]
    Vi,
}

impl From<LocaleQuery> for Locale {
    fn from(l: LocaleQuery) -> Self {
        match l {
            LocaleQuery::En => Self::En,
            LocaleQuery::Vi => Self::Vi,
        }
    }
}

// The maintenance state.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct Maintenance {
    pub enabled: bool,
    #[schema(required = true)]
    pub message_en: Option<String>,
    #[schema(required = true)]
    pub message_vi: Option<String>,
    #[schema(required = true)]
    pub ends_at: Option<DateTime<Utc>>,
}

impl From<DomainMaintenance> for Maintenance {
    fn from(m: DomainMaintenance) -> Self {
        Self {
            enabled: m.enabled,
            message_en: m.message_en,
            message_vi: m.message_vi,
            ends_at: m.ends_at,
        }
    }
}

// One published document.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct LegalDocument {
    pub id: String,
    #[serde(rename = "type")]
    #[schema(inline)]
    pub doc_type: LegalType,
    #[schema(inline)]
    pub locale: LocaleParam,
    pub version: String,
    pub content: String,
    pub published_at: DateTime<Utc>,
}

impl From<domain::LegalDocument> for LegalDocument {
    fn from(d: domain::LegalDocument) -> Self {
        Self {
            id: d.id,
            doc_type: d.doc_type.into(),
            locale: d.locale.into(),
            version: d.version,
            content: d.content,
            published_at: d.published_at,
        }
    }
}

// The settings as the admin console sees them.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[schema(required = true)]
    pub min_version_ios: Option<String>,
    #[schema(required = true)]
    pub min_version_android: Option<String>,
    #[schema(required = true)]
    pub latest_version_ios: Option<String>,
    #[schema(required = true)]
    pub latest_version_android: Option<String>,
    #[schema(required = true)]
    pub store_url_ios: Option<String>,
    #[schema(required = true)]
    pub store_url_android: Option<String>,
    pub maintenance: Maintenance,
    pub updated_at: DateTime<Utc>,
}

impl From<domain::Settings> for AppConfig {
    fn from(s: domain::Settings) -> Self {
        // The console sees the flag as stored, not whether maintenance is still active.
        let maintenance = domain::maintenance_view(&s, s.maintenance_enabled).into();
        Self {
            min_version_ios: s.min_version_ios,
            min_version_android: s.min_version_android,
            latest_version_ios: s.latest_version_ios,
            latest_version_android: s.latest_version_android,
            store_url_ios: s.store_url_ios,
            store_url_android: s.store_url_android,
            maintenance,
            updated_at: s.updated_at,
        }
    }
}

// The output of `adminAppConfig` and `adminUpdateAppConfig`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct AdminAppConfigOutputBody {
    pub app_config: AppConfig,
}

/// The `Meta` of a staff request, for the audit log.
pub fn meta(ctx: rb_kernel_http::RequestContext) -> crate::app::Meta {
    crate::app::Meta {
        ip: ctx.client.ip,
        user_agent: ctx.client.user_agent,
        request_id: ctx.request_id,
    }
}
