//! `appStatus`: `GET /v1/app/status`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, Query};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::{Maintenance, PlatformParam};
use crate::app::UseCases;

// The query of `appStatus`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AppStatusQuery {
    #[param(inline)]
    platform: Option<PlatformParam>,
    /// Build version, major.minor.patch
    #[param(max_length = 32)]
    version: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct AppStatusOutputBody {
    /// The client is below the minimum version: block everything with an update screen
    force_update: bool,
    /// Below the latest version but still supported: dismissible banner
    soft_update: bool,
    maintenance: Maintenance,
    #[schema(required = true)]
    store_url: Option<String>,
}

#[utoipa::path(
    get,
    path = "/app/status",
    operation_id = "appStatus",
    tag = "appconfig",
    summary = "Update and maintenance status of a client build (public)",
    params(AppStatusQuery),
    responses((status = 200, description = "OK", body = AppStatusOutputBody))
)]
pub(super) async fn app_status(
    State(cases): State<Arc<UseCases>>,
    Query(q): Query<AppStatusQuery>,
) -> HttpResult<Json<AppStatusOutputBody>> {
    let version = q.version.unwrap_or_default();
    let st = cases
        .app_status(q.platform.map(Into::into), &version)
        .await?;
    Ok(Json(AppStatusOutputBody {
        force_update: st.force_update,
        soft_update: st.soft_update,
        maintenance: st.maintenance.into(),
        store_url: st.store_url,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::domain::Settings;
    use crate::testutil::*;

    #[tokio::test]
    async fn app_status_http() {
        let st = Settings {
            min_version_ios: Some("2.0.0".into()),
            latest_version_ios: Some("2.5.0".into()),
            store_url_ios: Some("https://apps.apple.com/x".into()),
            maintenance_enabled: true,
            maintenance_message_en: Some("down".into()),
            maintenance_ends_at: Some(at("2026-06-01T01:00:00Z")),
            ..base_settings()
        };
        let c = cases(FakeRepo::with(st, vec![]));
        let (status, body) = get_json(c.clone(), "/v1/app/status?platform=IOS&version=1.0.0").await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({
                "forceUpdate": true,
                "softUpdate": false,
                "maintenance": {
                    "enabled": true,
                    "messageEn": "down",
                    "messageVi": null,
                    "endsAt": "2026-06-01T01:00:00Z"
                },
                "storeUrl": "https://apps.apple.com/x"
            })
        );
        // No query at all is valid: nothing to update, store url null.
        let (status, body) = get_json(c.clone(), "/v1/app/status").await;
        assert_eq!(status, 200);
        assert_eq!(body["forceUpdate"], false);
        assert!(body["storeUrl"].is_null());
        // An unknown platform is a schema refusal.
        let (status, body) = get_json(c, "/v1/app/status?platform=PLAN9").await;
        assert_eq!(status, 422);
        assert_eq!(body["code"], "VALIDATION_FAILED");
    }
}
