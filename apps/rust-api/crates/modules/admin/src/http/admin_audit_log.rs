//! `adminAuditLog`: `GET /v1/admin/audit-log`.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_core::{AppError, PageInput};
use rb_kernel_http::{AdminAuth, HttpResult, Json, PageInfoBody, Query, RequestContext};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

use super::schemas::{caller, check_len, invalid};
use super::staff_schemas::check_uuid;
use crate::app::{AuditFilter, AuditRow, UseCases};

const FIRST_MAX: i64 = 100;

// The query of `adminAuditLog`; an empty string is no filter.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AdminAuditLogQuery {
    /// Page size
    #[serde(default = "default_first")]
    #[param(minimum = 1, maximum = 100, default = 20)]
    first: i64,
    /// endCursor of the previous page
    #[serde(default)]
    after: Option<String>,
    #[serde(default, rename = "actorId")]
    #[param(format = Uuid)]
    actor_id: Option<String>,
    #[serde(default, rename = "targetUserId")]
    #[param(format = Uuid)]
    target_user_id: Option<String>,
    #[serde(default)]
    #[param(max_length = 100)]
    action: Option<String>,
    /// RFC 3339, inclusive
    #[serde(default)]
    #[param(format = DateTime)]
    from: Option<String>,
    /// RFC 3339, exclusive
    #[serde(default)]
    #[param(format = DateTime)]
    to: Option<String>,
}

fn default_first() -> i64 {
    20
}

// One audit row.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = AuditEntry)]
pub struct AuditEntryBody {
    id: String,
    #[schema(required = true)]
    actor_id: Option<String>,
    #[schema(required = true)]
    actor_email: Option<String>,
    /// A value such as user.ban or permission_denied
    action: String,
    entity_type: String,
    #[schema(required = true)]
    entity_id: Option<String>,
    #[schema(required = true)]
    target_user_id: Option<String>,
    #[schema(required = true, value_type = Value)]
    before: Option<Value>,
    #[schema(required = true, value_type = Value)]
    after: Option<Value>,
    #[schema(required = true)]
    request_id: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<AuditRow> for AuditEntryBody {
    fn from(r: AuditRow) -> Self {
        Self {
            id: r.id,
            actor_id: r.actor_id,
            actor_email: r.actor_email,
            action: r.action,
            entity_type: r.entity_type,
            entity_id: r.entity_id,
            target_user_id: r.target_user_id,
            before: r.before,
            after: r.after,
            request_id: r.request_id,
            created_at: r.created_at,
        }
    }
}

// The response of `adminAuditLog`: a page.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = PageAuditEntry)]
pub struct PageAuditEntryBody {
    #[schema(nullable = true)]
    data: Vec<AuditEntryBody>,
    page_info: PageInfoBody,
}

/// A filter given and not empty.
fn given(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.is_empty())
}

fn instant(location: &str, v: Option<String>) -> Result<Option<DateTime<Utc>>, AppError> {
    given(v)
        .map(|s| {
            DateTime::parse_from_rfc3339(&s)
                .map(|t| t.with_timezone(&Utc))
                .map_err(|_| invalid(location, "expected string to be RFC 3339 date-time"))
        })
        .transpose()
}

#[utoipa::path(
    get,
    path = "/admin/audit-log",
    operation_id = "adminAuditLog",
    tag = "admin-audit",
    summary = "Audit log, newest first",
    security(("adminBearer" = [])),
    params(AdminAuditLogQuery),
    responses((status = 200, description = "OK", body = PageAuditEntryBody))
)]
pub(super) async fn admin_audit_log(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Query(q): Query<AdminAuditLogQuery>,
) -> HttpResult<Json<PageAuditEntryBody>> {
    cases
        .require(
            &admin,
            &caller(&ctx),
            "adminAuditLog",
            PermissionKey::AuditRead,
        )
        .await?;
    if !(1..=FIRST_MAX).contains(&q.first) {
        return Err(invalid("query.first", "expected number between 1 and 100").into());
    }
    let actor_id = given(q.actor_id);
    if let Some(id) = &actor_id {
        check_uuid("query.actorId", id)?;
    }
    let target_user_id = given(q.target_user_id);
    if let Some(id) = &target_user_id {
        check_uuid("query.targetUserId", id)?;
    }
    let action = given(q.action);
    if let Some(a) = &action {
        check_len("query.action", a, 0, Some(100))?;
    }
    let filter = AuditFilter {
        actor_id,
        target_user_id,
        action,
        from: instant("query.from", q.from)?,
        to: instant("query.to", q.to)?,
    };
    let page = cases
        .admin_audit_log(
            filter,
            &PageInput {
                first: q.first,
                after: q.after,
            },
        )
        .await?;
    Ok(Json(PageAuditEntryBody {
        data: page.data.into_iter().map(Into::into).collect(),
        page_info: page.page_info.into(),
    }))
}
