//! `adminUpdateAppConfig`: `PATCH /v1/admin/app-config`.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, RequestContext};
use serde::{Deserialize, Deserializer};
use utoipa::ToSchema;

use super::schemas::{AdminAppConfigOutputBody, meta};
use crate::app::UseCases;
use crate::domain::SettingsChanges;

/// An absent field is `None`, an explicit null `Some(None)`.
fn present<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

// The body of `adminUpdateAppConfig`: an omitted field is left as is, an explicit null clears it.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdminUpdateAppConfigBody {
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    latest_version_android: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    latest_version_ios: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<bool>)]
    maintenance_enabled: Option<Option<bool>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    maintenance_ends_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    maintenance_message_en: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    maintenance_message_vi: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    min_version_android: Option<Option<String>>,
    /// major.minor.patch
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    min_version_ios: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    store_url_android: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    store_url_ios: Option<Option<String>>,
}

impl From<AdminUpdateAppConfigBody> for SettingsChanges {
    fn from(b: AdminUpdateAppConfigBody) -> Self {
        Self {
            min_version_ios: b.min_version_ios,
            min_version_android: b.min_version_android,
            latest_version_ios: b.latest_version_ios,
            latest_version_android: b.latest_version_android,
            store_url_ios: b.store_url_ios,
            store_url_android: b.store_url_android,
            // A null leaves the flag as it is.
            maintenance_enabled: b.maintenance_enabled.flatten(),
            maintenance_message_en: b.maintenance_message_en,
            maintenance_message_vi: b.maintenance_message_vi,
            maintenance_ends_at: b.maintenance_ends_at,
        }
    }
}

#[utoipa::path(
    patch,
    path = "/admin/app-config",
    operation_id = "adminUpdateAppConfig",
    tag = "admin-appconfig",
    summary = "Change app settings",
    security(("adminBearer" = [])),
    request_body = AdminUpdateAppConfigBody,
    responses((status = 200, description = "OK", body = AdminAppConfigOutputBody))
)]
pub(super) async fn admin_update_app_config(
    State(cases): State<Arc<UseCases>>,
    AdminAuth(admin): AdminAuth,
    ctx: RequestContext,
    Json(body): Json<AdminUpdateAppConfigBody>,
) -> HttpResult<Json<AdminAppConfigOutputBody>> {
    let meta = meta(ctx);
    cases
        .require(
            &admin,
            &meta,
            "adminUpdateAppConfig",
            PermissionKey::AppConfigWrite,
        )
        .await?;
    let settings = cases
        .update_app_config(&admin.admin_id, body.into(), meta)
        .await?;
    Ok(Json(AdminAppConfigOutputBody {
        app_config: settings.into(),
    }))
}
