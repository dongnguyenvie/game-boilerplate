//! The step the daily job and the backfill share.

use chrono::NaiveDate;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::AdminMetric;

use super::metrics::{DATE_LAYOUT, Metrics, StoredMetric, day_of, dimension_key, is_snapshot};

impl Metrics {
    /// Recomputes one business day from every source and replaces its rows, so a rerun never
    /// duplicates. A failing source is skipped and its error returned after the others stored.
    pub(super) async fn compute_day(&self, date: &str, snapshots: bool) -> Result<(), AppError> {
        let parsed = NaiveDate::parse_from_str(date, DATE_LAYOUT).map_err(AppError::internal)?;
        let day = day_of(parsed);
        let mut rows: Vec<StoredMetric> = Vec::new();
        let mut measured: Vec<AdminMetric> = Vec::new();
        let mut errs: Vec<String> = Vec::new();
        for src in &self.sources {
            let values = match src.compute(&day, snapshots).await {
                Ok(v) => v,
                Err(e) => {
                    errs.push(e.to_string());
                    continue;
                }
            };
            for m in src.metrics() {
                if (snapshots || !is_snapshot(m)) && !measured.contains(&m) {
                    measured.push(m);
                }
            }
            for v in values {
                if !snapshots && is_snapshot(v.metric) {
                    continue;
                }
                rows.push(StoredMetric {
                    date: date.to_owned(),
                    metric: v.metric.as_str().to_owned(),
                    dimension_key: dimension_key(&v.dimensions),
                    dimensions: v.dimensions,
                    value: v.value,
                });
            }
        }
        if !measured.is_empty() {
            let names: Vec<String> = measured.iter().map(|m| m.as_str().to_owned()).collect();
            if let Err(e) = self.replace_day(date, &names, &rows).await {
                errs.push(e.to_string());
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(AppError::internal(std::io::Error::other(errs.join("; "))))
        }
    }

    async fn replace_day(
        &self,
        date: &str,
        names: &[String],
        rows: &[StoredMetric],
    ) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        if let Err(e) = self
            .repo
            .replace_day(&mut tx, date, names, rows, self.clock.now())
            .await
        {
            let _ = tx.rollback().await;
            return Err(e.into());
        }
        tx.commit().await?;
        Ok(())
    }

    /// The business day that just ended.
    pub(super) fn yesterday(&self) -> NaiveDate {
        super::metrics::zone_date(self.clock.now()) - chrono::Duration::days(1)
    }
}
