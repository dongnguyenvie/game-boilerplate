use rb_kernel_core::AppError;
use rb_kernel_core::enums::DevicePlatform;

use super::UseCases;
use crate::domain::{
    Maintenance, is_below, is_below_minimum, is_maintenance_active, maintenance_view,
};

/// What a client learns at cold start.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub force_update: bool,
    pub soft_update: bool,
    pub maintenance: Maintenance,
    pub store_url: Option<String>,
}

impl UseCases {
    /// The public status for a platform and build version; without a platform nothing is forced
    /// and there is no store link.
    pub async fn app_status(
        &self,
        platform: Option<DevicePlatform>,
        version: &str,
    ) -> Result<Status, AppError> {
        let settings = self.settings().await?;
        // Read the clock once per run.
        let now = self.clock.now();
        let force = platform.is_some_and(|p| is_below_minimum(&settings, p, version));
        let mut status = Status {
            force_update: force,
            soft_update: false,
            maintenance: maintenance_view(&settings, is_maintenance_active(&settings, now)),
            store_url: None,
        };
        let (latest, store_url): (Option<&str>, &Option<String>) = match platform {
            Some(DevicePlatform::Ios) => (
                settings.latest_version_ios.as_deref(),
                &settings.store_url_ios,
            ),
            Some(DevicePlatform::Android) => (
                settings.latest_version_android.as_deref(),
                &settings.store_url_android,
            ),
            Some(DevicePlatform::Web) | None => return Ok(status),
        };
        status.soft_update = !force && is_below(version, latest);
        status.store_url = store_url.clone();
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use rb_kernel_core::enums::DevicePlatform;

    use crate::domain::Settings;
    use crate::testutil::*;

    fn settings() -> Settings {
        Settings {
            min_version_ios: Some("2.0.0".into()),
            latest_version_ios: Some("2.5.0".into()),
            store_url_ios: Some("https://apps.apple.com/x".into()),
            latest_version_android: Some("3.0.0".into()),
            store_url_android: Some("https://play.google.com/x".into()),
            ..base_settings()
        }
    }

    #[tokio::test]
    async fn status_rules() {
        let c = cases(FakeRepo::with(settings(), vec![]));
        // Below the minimum: forced, not softened.
        let s = c
            .app_status(Some(DevicePlatform::Ios), "1.9.0")
            .await
            .unwrap();
        assert!(s.force_update && !s.soft_update);
        assert_eq!(s.store_url.as_deref(), Some("https://apps.apple.com/x"));
        // Below the latest only: softened.
        let s = c
            .app_status(Some(DevicePlatform::Ios), "2.1.0")
            .await
            .unwrap();
        assert!(!s.force_update && s.soft_update);
        // Current: neither.
        let s = c
            .app_status(Some(DevicePlatform::Ios), "2.5.0")
            .await
            .unwrap();
        assert!(!s.force_update && !s.soft_update);
        // Android has no minimum, only a latest.
        let s = c
            .app_status(Some(DevicePlatform::Android), "1.0.0")
            .await
            .unwrap();
        assert!(!s.force_update && s.soft_update);
        assert_eq!(s.store_url.as_deref(), Some("https://play.google.com/x"));
        // WEB and no platform do neither and carry no store url.
        for p in [Some(DevicePlatform::Web), None] {
            let s = c.app_status(p, "0.0.1").await.unwrap();
            assert!(!s.force_update && !s.soft_update && s.store_url.is_none());
        }
        // Settings are read once, then served from the cache.
    }

    #[tokio::test]
    async fn settings_served_from_cache() {
        let repo = FakeRepo::with(settings(), vec![]);
        let c = cases(repo.clone());
        c.app_status(None, "").await.unwrap();
        c.app_status(None, "").await.unwrap();
        assert_eq!(
            repo.config_reads.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn maintenance_window() {
        let mut st = base_settings();
        st.maintenance_enabled = true;
        st.maintenance_message_en = Some("down".into());
        st.maintenance_ends_at = Some(at("2026-06-01T01:00:00Z"));
        let clock = clock("2026-06-01T00:00:00Z");
        let repo = FakeRepo::with(st.clone(), vec![]);
        let c = use_cases(repo, clock.clone());
        let m = c.app_status(None, "").await.unwrap().maintenance;
        assert!(m.enabled);
        assert_eq!(m.message_en.as_deref(), Some("down"));
        assert_eq!(m.ends_at, st.maintenance_ends_at);
        // At the end time it is over (the end is exclusive).
        clock.set(at("2026-06-01T01:00:00Z"));
        assert!(!c.app_status(None, "").await.unwrap().maintenance.enabled);

        // No end time: active until switched off.
        st.maintenance_ends_at = None;
        let c = use_cases(FakeRepo::with(st.clone(), vec![]), clock);
        assert!(c.app_status(None, "").await.unwrap().maintenance.enabled);
        // Switched off: never active, even before the end.
        st.maintenance_enabled = false;
        st.maintenance_ends_at = Some(at("2030-01-01T00:00:00Z"));
        let c = use_cases(
            FakeRepo::with(st, vec![]),
            self::clock("2026-06-01T00:00:00Z"),
        );
        assert!(!c.app_status(None, "").await.unwrap().maintenance.enabled);
    }
}
