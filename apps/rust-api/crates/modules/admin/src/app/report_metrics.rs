//! `adminMetrics`: the nightly `daily_metrics` rows for the range and the equally long
//! range before it, never the live tables.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use rb_kernel_core::enums::{AdminMetric, DevicePlatform, MetricAggregation};
use rb_kernel_core::{AppError, codes};

use super::metrics::{
    DATE_LAYOUT, METRICS_MAX_RANGE_DAYS, METRICS_TIME_ZONE, MetricPoint, MetricResult,
    MetricSeries, Metrics, MetricsQuery, MetricsReport, StoredMetric, aggregation_of, date_range,
    dimensions_of, has_platform, zone_date,
};

fn invalid_range() -> AppError {
    AppError::bad_request(
        codes::INVALID_RANGE,
        "range is empty, in the future or longer than 366 days",
    )
}

impl Metrics {
    pub async fn report_metrics(&self, q: MetricsQuery) -> Result<MetricsReport, AppError> {
        let from = NaiveDate::parse_from_str(&q.from, DATE_LAYOUT);
        let to = NaiveDate::parse_from_str(&q.to, DATE_LAYOUT);
        let (Ok(from), Ok(to)) = (from, to) else {
            return Err(invalid_range());
        };
        let length = (to - from).num_days() + 1;
        let today = zone_date(self.clock.now()).format(DATE_LAYOUT).to_string();
        if !(1..=METRICS_MAX_RANGE_DAYS).contains(&length) || q.to > today {
            return Err(invalid_range());
        }
        // Keep the requested order for the response, without repeats.
        let mut ordered: Vec<AdminMetric> = Vec::with_capacity(q.metrics.len());
        for m in &q.metrics {
            if !ordered.contains(m) {
                ordered.push(*m);
            }
        }
        let prev_to = from - chrono::Duration::days(1);
        let prev_from = from - chrono::Duration::days(length);
        let names: Vec<String> = ordered.iter().map(|m| m.as_str().to_owned()).collect();
        let rows = self
            .repo
            .range(
                self.db.conn(),
                &names,
                &prev_from.format(DATE_LAYOUT).to_string(),
                &q.to,
            )
            .await?;
        let mut by_metric: HashMap<String, Vec<StoredMetric>> = HashMap::new();
        for r in rows {
            by_metric.entry(r.metric.clone()).or_default().push(r);
        }
        let days = date_range(from, to);
        let prev_days = date_range(prev_from, prev_to);
        let metrics = ordered
            .iter()
            .map(|m| {
                let rows = by_metric.remove(m.as_str()).unwrap_or_default();
                metric_result(*m, rows, &days, &prev_days, q.platform)
            })
            .collect();
        Ok(MetricsReport {
            time_zone: METRICS_TIME_ZONE.to_owned(),
            from: q.from,
            to: q.to,
            previous_from: prev_from.format(DATE_LAYOUT).to_string(),
            previous_to: prev_to.format(DATE_LAYOUT).to_string(),
            metrics,
        })
    }
}

fn metric_result(
    m: AdminMetric,
    rows: Vec<StoredMetric>,
    days: &[String],
    prev_days: &[String],
    platform: Option<DevicePlatform>,
) -> MetricResult {
    let agg = aggregation_of(m);
    let applied = platform.is_some() && has_platform(m);
    let platform_key = match platform {
        Some(p) if applied => format!("platform:{}", p.as_str()),
        _ => String::new(),
    };
    let mut groups: BTreeMap<String, Vec<StoredMetric>> = BTreeMap::new();
    for r in rows {
        if applied && r.dimension_key != platform_key {
            continue;
        }
        groups.entry(r.dimension_key.clone()).or_default().push(r);
    }
    // The filtered platform keeps its (empty) series so the tile still shows 0.
    if applied {
        groups.entry(platform_key.clone()).or_default();
    } else {
        groups.entry(String::new()).or_default();
    }
    let series = groups
        .into_iter()
        .map(|(key, list)| {
            let values: HashMap<&str, f64> =
                list.iter().map(|r| (r.date.as_str(), r.value)).collect();
            let dimensions = match list.first() {
                Some(r) => r.dimensions.clone(),
                None => dimensions_of(&key),
            };
            let points = days
                .iter()
                .map(|d| MetricPoint {
                    date: d.clone(),
                    value: values.get(d.as_str()).copied().unwrap_or(0.0),
                })
                .collect();
            MetricSeries {
                primary: key == platform_key,
                value: aggregate(agg, days, &values),
                previous_value: aggregate(agg, prev_days, &values),
                dimension_key: key,
                dimensions,
                points,
            }
        })
        .collect();
    MetricResult {
        metric: m,
        aggregation: agg,
        platform_applied: applied,
        series,
    }
}

/// Looks only at days that have an aggregate, so a day not yet computed does not read as 0.
fn aggregate(agg: MetricAggregation, days: &[String], values: &HashMap<&str, f64>) -> f64 {
    let present: Vec<f64> = days
        .iter()
        .filter_map(|d| values.get(d.as_str()).copied())
        .collect();
    let Some(last) = present.last() else {
        return 0.0;
    };
    let sum: f64 = present.iter().sum();
    match agg {
        MetricAggregation::Last => *last,
        MetricAggregation::Average => sum / present.len() as f64,
        MetricAggregation::Sum => sum,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use rb_kernel_core::enums::{AdminMetric, DevicePlatform, MetricAggregation};

    use super::{StoredMetric, aggregate, metric_result};

    #[test]
    fn aggregate_looks_only_at_present_days() {
        let d: Vec<String> = ["d1", "d2", "d3"].iter().map(|x| (*x).to_owned()).collect();
        let v: HashMap<&str, f64> = HashMap::from([("d1", 2.0), ("d3", 6.0)]);
        assert_eq!(aggregate(MetricAggregation::Sum, &d, &v), 8.0);
        assert_eq!(aggregate(MetricAggregation::Average, &d, &v), 4.0);
        assert_eq!(aggregate(MetricAggregation::Last, &d, &v), 6.0);
        // No stored day reads as 0, for every aggregation.
        let none: HashMap<&str, f64> = HashMap::new();
        for agg in [
            MetricAggregation::Sum,
            MetricAggregation::Average,
            MetricAggregation::Last,
        ] {
            assert_eq!(aggregate(agg, &d, &none), 0.0);
        }
    }

    fn row(date: &str, metric: AdminMetric, key: &str, value: f64) -> StoredMetric {
        StoredMetric {
            date: date.to_owned(),
            metric: metric.as_str().to_owned(),
            dimension_key: key.to_owned(),
            dimensions: super::dimensions_of(key),
            value,
        }
    }

    fn days(list: &[&str]) -> Vec<String> {
        list.iter().map(|d| (*d).to_owned()).collect()
    }

    // The range is 03..05, the previous range 01..02; day 04 has no aggregate yet.
    const DAYS: [&str; 3] = ["2026-01-03", "2026-01-04", "2026-01-05"];
    const PREV: [&str; 2] = ["2026-01-01", "2026-01-02"];

    #[test]
    fn report_series_rules() {
        let (d, p) = (days(&DAYS), days(&PREV));
        // sum over the present days only, the previous range apart, 0 on a missing day
        let rows = vec![
            row("2026-01-01", AdminMetric::SignUps, "", 7.0),
            row("2026-01-03", AdminMetric::SignUps, "", 2.0),
            row("2026-01-05", AdminMetric::SignUps, "", 3.0),
        ];
        let r = metric_result(AdminMetric::SignUps, rows, &d, &p, None);
        assert_eq!(r.aggregation, MetricAggregation::Sum);
        assert!(!r.platform_applied);
        assert_eq!(r.series.len(), 1);
        let s = &r.series[0];
        assert!(s.primary && s.dimension_key.is_empty());
        assert_eq!((s.value, s.previous_value), (5.0, 7.0));
        let points: Vec<f64> = s.points.iter().map(|x| x.value).collect();
        assert_eq!(points, [2.0, 0.0, 3.0]);
        // average: the missing day does not read as 0
        let rows = vec![
            row("2026-01-03", AdminMetric::Dau, "", 10.0),
            row("2026-01-05", AdminMetric::Dau, "", 20.0),
        ];
        let r = metric_result(AdminMetric::Dau, rows, &d, &p, None);
        assert_eq!(r.aggregation, MetricAggregation::Average);
        assert_eq!((r.series[0].value, r.series[0].previous_value), (15.0, 0.0));
        // last: the latest present day
        let rows = vec![
            row("2026-01-03", AdminMetric::Mau, "", 9.0),
            row("2026-01-04", AdminMetric::Mau, "", 4.0),
        ];
        let r = metric_result(AdminMetric::Mau, rows, &d, &p, None);
        assert_eq!(r.aggregation, MetricAggregation::Last);
        assert_eq!(r.series[0].value, 4.0);
        // no rows: an empty total series, all zeros
        let r = metric_result(AdminMetric::OnboardingCompletions, vec![], &d, &p, None);
        assert_eq!(r.series.len(), 1);
        assert!(r.series[0].dimension_key.is_empty());
        assert_eq!(r.series[0].value, 0.0);
        assert!(r.series[0].points.iter().all(|x| x.value == 0.0));
        assert_eq!(r.series[0].points.len(), 3);
    }

    #[test]
    fn report_platform_filter() {
        let (d, p) = (days(&DAYS), days(&PREV));
        let rows = vec![
            row("2026-01-03", AdminMetric::SignUps, "", 5.0),
            row("2026-01-03", AdminMetric::SignUps, "platform:ANDROID", 3.0),
        ];
        // filtered on a platform with no rows: only that series, empty, primary
        let r = metric_result(
            AdminMetric::SignUps,
            rows.clone(),
            &d,
            &p,
            Some(DevicePlatform::Ios),
        );
        assert!(r.platform_applied);
        assert_eq!(r.series.len(), 1);
        let s = &r.series[0];
        assert_eq!(s.dimension_key, "platform:IOS");
        assert!(s.primary);
        assert_eq!(s.value, 0.0);
        let want: BTreeMap<String, String> = [("platform".to_owned(), "IOS".to_owned())]
            .into_iter()
            .collect();
        assert_eq!(s.dimensions, want);
        // filtered on a platform with rows: only that series
        let r = metric_result(
            AdminMetric::SignUps,
            rows.clone(),
            &d,
            &p,
            Some(DevicePlatform::Android),
        );
        assert_eq!(r.series.len(), 1);
        assert_eq!(r.series[0].value, 3.0);
        // a metric without the platform dimension ignores the filter: every series, the total
        // primary
        let rows = vec![
            row("2026-01-03", AdminMetric::OnboardingCompletions, "", 4.0),
            row(
                "2026-01-03",
                AdminMetric::OnboardingCompletions,
                "kind:x",
                1.0,
            ),
        ];
        let r = metric_result(
            AdminMetric::OnboardingCompletions,
            rows,
            &d,
            &p,
            Some(DevicePlatform::Ios),
        );
        assert!(!r.platform_applied);
        assert_eq!(r.series.len(), 2);
        assert!(
            r.series
                .iter()
                .any(|s| s.primary && s.dimension_key.is_empty())
        );
        assert!(
            r.series
                .iter()
                .any(|s| !s.primary && s.dimension_key == "kind:x")
        );
    }
}
