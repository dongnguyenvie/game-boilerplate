//! `adminMetrics`: `GET /v1/admin/metrics`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{RawQuery, State};
use rb_kernel_core::enums::{AdminMetric, DevicePlatform, PermissionKey};
use rb_kernel_core::{AppError, FieldError};
use rb_kernel_http::{AdminAuth, HttpResult, Json};
use rb_mod_admin_port::require_permissions;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::{Metrics, MetricsQuery, MetricsReport};

// `AdminMetric` on the wire.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum MetricChoice {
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

// `DevicePlatform` on the wire.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum MetricsPlatformChoice {
    #[serde(rename = "IOS")]
    Ios,
    #[serde(rename = "ANDROID")]
    Android,
    #[serde(rename = "WEB")]
    Web,
}

// The query of `adminMetrics`. `metrics` is a comma list (explode:false; only the first key is
// read), so the handler reads the raw query string; this type is the contract.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[allow(dead_code)]
pub struct AdminMetricsQuery {
    /// First business day, inclusive
    #[param(format = Date, explode = false)]
    from: Option<String>,
    /// Last business day, inclusive; not after today
    #[param(format = Date, explode = false)]
    to: Option<String>,
    /// Comma separated list of metrics
    #[param(inline, min_items = 1, explode = false, nullable = true)]
    metrics: Option<Vec<MetricChoice>>,
    /// Applies to DAU and sign-ups only
    #[param(inline, explode = false)]
    platform: Option<MetricsPlatformChoice>,
}

// One day of a series.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = MetricPoint)]
#[serde(deny_unknown_fields)]
pub struct MetricPointBody {
    date: String,
    value: f64,
}

// One dimension of a metric.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = MetricSeries)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricSeriesBody {
    /// name:value pairs joined by |; empty for the metric's total
    dimension_key: String,
    dimensions: BTreeMap<String, String>,
    /// The series a KPI tile shows: the total, or the filtered platform's row
    primary: bool,
    /// Period value by the metric's aggregation
    value: f64,
    previous_value: f64,
    /// Every day of the range, 0 where no aggregate exists
    #[schema(nullable = true)]
    points: Vec<MetricPointBody>,
}

// One requested metric.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = MetricResult)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricResultBody {
    metric: String,
    aggregation: String,
    /// False when a platform filter was asked but this metric has no platform dimension
    platform_applied: bool,
    #[schema(nullable = true)]
    series: Vec<MetricSeriesBody>,
}

// The response of `adminMetrics`.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = MetricsReport)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricsReportBody {
    time_zone: String,
    from: String,
    to: String,
    previous_from: String,
    previous_to: String,
    #[schema(nullable = true)]
    metrics: Vec<MetricResultBody>,
}

impl From<MetricsReport> for MetricsReportBody {
    fn from(r: MetricsReport) -> Self {
        Self {
            time_zone: r.time_zone,
            from: r.from,
            to: r.to,
            previous_from: r.previous_from,
            previous_to: r.previous_to,
            metrics: r
                .metrics
                .into_iter()
                .map(|m| MetricResultBody {
                    metric: m.metric.as_str().to_owned(),
                    aggregation: aggregation_str(m.aggregation).to_owned(),
                    platform_applied: m.platform_applied,
                    series: m
                        .series
                        .into_iter()
                        .map(|s| MetricSeriesBody {
                            dimension_key: s.dimension_key,
                            dimensions: s.dimensions,
                            primary: s.primary,
                            value: s.value,
                            previous_value: s.previous_value,
                            points: s
                                .points
                                .into_iter()
                                .map(|p| MetricPointBody {
                                    date: p.date,
                                    value: p.value,
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

fn aggregation_str(a: rb_kernel_core::enums::MetricAggregation) -> &'static str {
    use rb_kernel_core::enums::MetricAggregation as A;
    match a {
        A::Sum => "SUM",
        A::Average => "AVERAGE",
        A::Last => "LAST",
    }
}

fn invalid(location: &str, message: &str) -> AppError {
    AppError::validation([FieldError::new(location, message)])
}

/// Reads the query: `metrics` as a comma list in its first key only (later keys ignored), empty values skipped.
fn parse_query(raw: Option<&str>) -> Result<MetricsQuery, AppError> {
    let (mut from, mut to, mut platform) = (String::new(), String::new(), None);
    let mut metrics: Vec<AdminMetric> = Vec::new();
    let mut metrics_seen = false;
    for pair in raw.unwrap_or_default().split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = value.replace("%2C", ",").replace("%2c", ",");
        // `metrics` is read with explode:false: only the first key counts, as a comma list.
        if name == "metrics" {
            if metrics_seen {
                continue;
            }
            metrics_seen = true;
        }
        if value.is_empty() {
            continue;
        }
        match name {
            "from" => from = value,
            "to" => to = value,
            "platform" => {
                platform = Some(
                    DevicePlatform::ALL
                        .iter()
                        .copied()
                        .find(|p| p.as_str() == value)
                        .ok_or_else(|| {
                            invalid(
                                "query.platform",
                                "expected value to be one of IOS, ANDROID, WEB",
                            )
                        })?,
                );
            }
            "metrics" => {
                for item in value.split(',').filter(|v| !v.is_empty()) {
                    metrics.push(
                        AdminMetric::ALL
                            .iter()
                            .copied()
                            .find(|m| m.as_str() == item)
                            .ok_or_else(|| {
                                invalid("query.metrics", "expected value to be one of the metrics")
                            })?,
                    );
                }
            }
            _ => {}
        }
    }
    if from.is_empty() || to.is_empty() {
        return Err(invalid(
            "query.from",
            "from and to are required dates (YYYY-MM-DD)",
        ));
    }
    if metrics.is_empty() {
        return Err(invalid("query.metrics", "expected array length >= 1"));
    }
    Ok(MetricsQuery {
        from,
        to,
        metrics,
        platform,
    })
}

#[utoipa::path(
    get,
    path = "/admin/metrics",
    operation_id = "adminMetrics",
    tag = "admin-metrics",
    summary = "Metrics dashboard (metrics:read)",
    description = "Reads the nightly daily_metrics rows for the range and the equally long range before it.",
    security(("adminBearer" = [])),
    params(AdminMetricsQuery),
    responses((status = 200, description = "OK", body = MetricsReportBody))
)]
pub(super) async fn admin_metrics(
    State(cases): State<Arc<Metrics>>,
    AdminAuth(admin): AdminAuth,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<MetricsReportBody>> {
    require_permissions(&admin.role, "adminMetrics", &[PermissionKey::MetricsRead])
        .map_err(|d| d.error())?;
    let q = parse_query(raw.as_deref())?;
    let report = cases.report_metrics(q).await?;
    Ok(Json(report.into()))
}
