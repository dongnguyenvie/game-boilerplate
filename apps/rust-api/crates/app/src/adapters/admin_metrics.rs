//! `rb_mod_admin` consumes the counts of the modules that own the dashboard metrics: users
//! and auth. The other metrics (messages, reports, bans, subscriptions) have no source here and
//! stay at zero.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::AdminMetric;
use rb_kernel_platform::Deps;
use rb_mod_admin::app::{MetricDay, MetricSource, MetricValue};

/// DAU / WAU / MAU (snapshots, DAU also per platform), sign-ups (also per first-session platform)
/// and onboarding completions. The platform of a session is auth's.
struct MembersSource {
    members: Arc<rb_mod_users::MemberMetricsProvider>,
    platforms: Arc<rb_mod_auth::PlatformReadsProvider>,
}

#[async_trait]
impl MetricSource for MembersSource {
    fn metrics(&self) -> Vec<AdminMetric> {
        vec![
            AdminMetric::Dau,
            AdminMetric::Wau,
            AdminMetric::Mau,
            AdminMetric::SignUps,
            AdminMetric::OnboardingCompletions,
        ]
    }

    async fn compute(
        &self,
        day: &MetricDay,
        snapshots: bool,
    ) -> Result<Vec<MetricValue>, AppError> {
        let mut out = Vec::new();
        let total = |metric: AdminMetric, value: i64| MetricValue {
            metric,
            dimensions: Default::default(),
            value: value as f64,
        };
        let by_platform = |metric: AdminMetric, platform: String, value: i64| MetricValue {
            metric,
            dimensions: [("platform".to_owned(), platform)].into(),
            value: value as f64,
        };
        if snapshots {
            let (dau, wau, mau) = self.members.active_counts(day.start).await?;
            out.push(total(AdminMetric::Dau, dau));
            out.push(total(AdminMetric::Wau, wau));
            out.push(total(AdminMetric::Mau, mau));
            for (platform, users) in self.platforms.active_users_by_platform(day.start).await? {
                out.push(by_platform(AdminMetric::Dau, platform, users));
            }
        }
        // Sign-ups by the platform of the member's first session; members without one only count
        // in the total.
        let sign_ups = self.members.sign_up_ids(day.start, day.end).await?;
        out.push(total(AdminMetric::SignUps, sign_ups.len() as i64));
        let mut per_platform: BTreeMap<String, i64> = BTreeMap::new();
        for platform in self
            .platforms
            .first_platforms(&sign_ups)
            .await?
            .into_values()
        {
            *per_platform.entry(platform).or_default() += 1;
        }
        for (platform, n) in per_platform {
            out.push(by_platform(AdminMetric::SignUps, platform, n));
        }
        let onboarded = self
            .members
            .onboarding_completions(day.start, day.end)
            .await?;
        out.push(total(AdminMetric::OnboardingCompletions, onboarded));
        Ok(out)
    }
}

/// The sources `AdminModule::with_metric_sources` computes the dashboard from.
pub fn metric_sources(deps: &Deps) -> Vec<Arc<dyn MetricSource>> {
    vec![Arc::new(MembersSource {
        members: rb_mod_users::member_metrics(deps),
        platforms: rb_mod_auth::platform_reads(deps),
    })]
}
