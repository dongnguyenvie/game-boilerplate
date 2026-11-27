//! The member counts of the dashboard metrics. The platform split is auth's; `rb_app`
//! composes both in the admin metric source.

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_db::Db;

use crate::infra::member_metrics as store;

/// DAU / WAU / MAU, sign-ups and onboarding completions.
pub struct MemberMetricsProvider {
    db: Db,
}

impl MemberMetricsProvider {
    pub(crate) fn new(db: Db) -> Self {
        Self { db }
    }

    /// DAU, WAU and MAU of the members last active up to the day starting at `start`.
    pub async fn active_counts(&self, start: DateTime<Utc>) -> Result<(i64, i64, i64), AppError> {
        Ok(store::active_counts(self.db.conn(), start).await?)
    }

    /// The members created in `[start, end)`.
    pub async fn sign_up_ids(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<Vec<String>, AppError> {
        Ok(store::sign_up_ids(self.db.conn(), start, end).await?)
    }

    /// The members that finished onboarding in `[start, end)`.
    pub async fn onboarding_completions(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<i64, AppError> {
        Ok(store::onboarding_completions(self.db.conn(), start, end).await?)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    use chrono::TimeZone;
    #[tokio::test]
    async fn active_counts() {
        use super::MemberMetricsProvider;
        let Some((_, db)) = Harness::pg() else { return };
        let p = MemberMetricsProvider::new(db.clone());
        // A day start far from the real data: the counts are exact for the members seeded here.
        let start = chrono::Utc.with_ymd_and_hms(2031, 6, 15, 0, 0, 0).unwrap();
        // Rows an earlier run left in the window go out of it.
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET last_active_at = NULL WHERE last_active_at >= $1",
            &[(start - chrono::Duration::days(60)).into()],
        )
        .await;
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET created_at = now() WHERE created_at >= $1 AND created_at < $2",
            &[start.into(), (start + chrono::Duration::days(3)).into()],
        )
        .await;
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET onboarding_completed_at = NULL WHERE onboarding_completed_at >= $1 AND onboarding_completed_at < $2",
            &[start.into(), (start + chrono::Duration::days(3)).into()],
        )
        .await;
        let before = p.active_counts(start).await.unwrap();
        assert_eq!(before, (0, 0, 0), "nothing is active that far out");
        for hours_ago in [-1, 24 * 3, 24 * 20, 24 * 40] {
            let id = seed_member(&db, "ACTIVE").await;
            rb_kernel_testkit::exec(
                &db,
                "UPDATE users SET last_active_at = $2 WHERE id = $1::uuid",
                &[
                    (&id).into(),
                    (start - chrono::Duration::hours(hours_ago)).into(),
                ],
            )
            .await;
        }
        // The windows start at the day start, 6 and 29 days before it (the 40 day one is outside all).
        let (dau, wau, mau) = p.active_counts(start).await.unwrap();
        assert_eq!((dau, wau, mau), (1, 2, 3));
        // The sign-up and onboarding counts follow created_at / onboarding_completed_at.
        let id = seed_member(&db, "ACTIVE").await;
        let t0 = start + chrono::Duration::days(1);
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET created_at = $2, onboarding_completed_at = $2 WHERE id = $1::uuid",
            &[(&id).into(), t0.into()],
        )
        .await;
        let end = t0 + chrono::Duration::hours(1);
        assert_eq!(p.sign_up_ids(t0, end).await.unwrap(), vec![id]);
        assert_eq!(p.onboarding_completions(t0, end).await.unwrap(), 1);
        assert_eq!(
            p.onboarding_completions(end, end + chrono::Duration::days(1))
                .await
                .unwrap(),
            0
        );
    }
}
