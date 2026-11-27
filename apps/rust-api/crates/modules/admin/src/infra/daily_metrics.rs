//! The sqlx repository of `daily_metrics`.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError, Tx};

use crate::app::{MetricsRepository, StoredMetric};

/// Postgres implementation of [`MetricsRepository`]. Stateless: the connection comes in as a
/// [`Conn`].
pub struct PgDailyMetrics;

#[derive(sqlx::FromRow)]
struct Row {
    date: NaiveDate,
    metric: String,
    dimension_key: String,
    dimensions: serde_json::Value,
    value: f64,
}

impl From<Row> for StoredMetric {
    fn from(r: Row) -> Self {
        // A dimensions value that is not a string map reads as empty.
        let dimensions: BTreeMap<String, String> =
            serde_json::from_value(r.dimensions).unwrap_or_default();
        Self {
            date: r.date.format("%Y-%m-%d").to_string(),
            metric: r.metric,
            dimension_key: r.dimension_key,
            dimensions,
            value: r.value,
        }
    }
}

fn parse_date(date: &str) -> Result<NaiveDate, DbError> {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|e| DbError::Other(sqlx::Error::Protocol(e.to_string())))
}

#[async_trait]
impl MetricsRepository for PgDailyMetrics {
    async fn range(
        &self,
        conn: Conn<'_>,
        metrics: &[String],
        from: &str,
        to: &str,
    ) -> Result<Vec<StoredMetric>, DbError> {
        let (from, to) = (parse_date(from)?, parse_date(to)?);
        let mut guard = conn.acquire().await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT date, metric, dimension_key, dimensions, value FROM daily_metrics \
             WHERE metric = ANY($1) AND date >= $2 AND date <= $3",
        )
        .bind(metrics)
        .bind(from)
        .bind(to)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn replace_day(
        &self,
        tx: &mut Tx<'_>,
        date: &str,
        metrics: &[String],
        rows: &[StoredMetric],
        at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let day = parse_date(date)?;
        sqlx::query("DELETE FROM daily_metrics WHERE date = $1 AND metric = ANY($2)")
            .bind(day)
            .bind(metrics)
            .execute(tx.executor())
            .await
            .map_err(DbError::from_sqlx)?;
        for r in rows {
            let dimensions = serde_json::to_value(&r.dimensions)
                .map_err(|e| DbError::Other(sqlx::Error::Protocol(e.to_string())))?;
            sqlx::query(
                "INSERT INTO daily_metrics \
                 (id, date, metric, dimension_key, dimensions, value, computed_at, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $7)",
            )
            .bind(ids::new())
            .bind(day)
            .bind(&r.metric)
            .bind(&r.dimension_key)
            .bind(dimensions)
            .bind(r.value)
            .bind(at)
            .execute(tx.executor())
            .await
            .map_err(DbError::from_sqlx)?;
        }
        Ok(())
    }

    async fn metrics_empty(&self, conn: Conn<'_>) -> Result<bool, DbError> {
        let mut guard = conn.acquire().await?;
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM (SELECT 1 FROM daily_metrics LIMIT 1) t")
                .fetch_one(&mut *guard)
                .await
                .map_err(DbError::from_sqlx)?;
        Ok(n == 0)
    }
}

/// Test helper: a database failure for fakes.
#[cfg(test)]
pub(crate) fn db_failure() -> rb_kernel_db::DbError {
    rb_kernel_db::DbError::Other(sqlx::Error::PoolClosed)
}

/// Test helper: empties the rows of one calendar year so a rerun starts from nothing.
#[cfg(test)]
pub(crate) async fn clean_year(db: &rb_kernel_db::Db, year: i32) {
    sqlx::query("DELETE FROM daily_metrics WHERE date >= $1 AND date < $2")
        .bind(chrono::NaiveDate::from_ymd_opt(year, 1, 1).unwrap())
        .bind(chrono::NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap())
        .execute(db.pool())
        .await
        .unwrap();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::collections::BTreeMap;

    use chrono::Utc;
    use rb_kernel_core::ids;

    use super::*;

    fn row(date: &str, metric: &str, dim: &str, value: f64) -> StoredMetric {
        let mut dimensions = BTreeMap::new();
        if !dim.is_empty() {
            dimensions.insert("platform".to_string(), dim.to_string());
        }
        StoredMetric {
            date: date.into(),
            metric: metric.into(),
            dimension_key: dim.into(),
            dimensions,
            value,
        }
    }

    #[tokio::test]
    async fn daily_metrics_repo() {
        let Some(db) = rb_kernel_testkit::db() else {
            return;
        };
        // Unique metric names keep the suite independent of the other rows of the table.
        let (m1, m2) = (
            format!("T1-{}", ids::new_string()),
            format!("T2-{}", ids::new_string()),
        );
        let repo = PgDailyMetrics;
        let day = "1901-05-06";
        let ms = [m1.clone(), m2.clone()];

        let mut tx = db.begin().await.unwrap();
        repo.replace_day(
            &mut tx,
            day,
            &ms,
            &[
                row(day, &m1, "", 1.0),
                row(day, &m1, "IOS", 2.0),
                row(day, &m2, "", 3.0),
            ],
            Utc::now(),
        )
        .await
        .unwrap();
        repo.replace_day(
            &mut tx,
            "1901-05-07",
            &ms,
            &[row("1901-05-07", &m1, "", 9.0)],
            Utc::now(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert!(!repo.metrics_empty(db.conn()).await.unwrap());

        // range filters the metric and the dates, and reads the dimensions back.
        let got = repo
            .range(db.conn(), std::slice::from_ref(&m1), day, day)
            .await
            .unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|r| r.metric == m1 && r.date == day));
        let ios = got.iter().find(|r| r.dimension_key == "IOS").unwrap();
        assert_eq!(
            ios.dimensions.get("platform").map(String::as_str),
            Some("IOS")
        );
        assert_eq!(
            repo.range(db.conn(), &ms, day, "1901-05-07")
                .await
                .unwrap()
                .len(),
            4
        );
        assert!(
            repo.range(db.conn(), &ms, "1901-06-01", "1901-06-02")
                .await
                .unwrap()
                .is_empty()
        );

        // replace_day deletes only the given metrics of that day, then inserts the new rows.
        let mut tx = db.begin().await.unwrap();
        repo.replace_day(
            &mut tx,
            day,
            std::slice::from_ref(&m1),
            &[row(day, &m1, "", 5.0)],
            Utc::now(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let got = repo.range(db.conn(), &ms, day, day).await.unwrap();
        assert_eq!(got.len(), 2, "m1 rewritten to one row, m2 untouched");
        assert_eq!(got.iter().find(|r| r.metric == m1).unwrap().value, 5.0);
        assert_eq!(got.iter().find(|r| r.metric == m2).unwrap().value, 3.0);
        let other = repo
            .range(
                db.conn(),
                std::slice::from_ref(&m1),
                "1901-05-07",
                "1901-05-07",
            )
            .await
            .unwrap();
        assert_eq!(other.len(), 1, "another day untouched");

        // A rolled back replace changes nothing.
        let mut tx = db.begin().await.unwrap();
        repo.replace_day(&mut tx, day, &ms, &[], Utc::now())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(repo.range(db.conn(), &ms, day, day).await.unwrap().len(), 2);
    }
}
