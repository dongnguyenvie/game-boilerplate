use chrono::{DateTime, Utc};
use rb_kernel_core::enums::DevicePlatform;

use super::{Settings, is_below};

/// The maintenance state shown to clients.
#[derive(Debug, Clone, PartialEq)]
pub struct Maintenance {
    pub enabled: bool,
    pub message_en: Option<String>,
    pub message_vi: Option<String>,
    pub ends_at: Option<DateTime<Utc>>,
}

/// The maintenance state of `settings` with the given `enabled` flag: a client sees
/// [`is_maintenance_active`].
pub fn maintenance_view(settings: &Settings, enabled: bool) -> Maintenance {
    Maintenance {
        enabled,
        message_en: settings.maintenance_message_en.clone(),
        message_vi: settings.maintenance_message_vi.clone(),
        ends_at: settings.maintenance_ends_at,
    }
}

/// True while maintenance is on and has not passed its end.
pub fn is_maintenance_active(settings: &Settings, now: DateTime<Utc>) -> bool {
    settings.maintenance_enabled && settings.maintenance_ends_at.is_none_or(|end| end > now)
}

/// True when the build is below the minimum of its platform.
pub fn is_below_minimum(settings: &Settings, platform: DevicePlatform, version: &str) -> bool {
    match platform {
        DevicePlatform::Ios => is_below(version, settings.min_version_ios.as_deref()),
        DevicePlatform::Android => is_below(version, settings.min_version_android.as_deref()),
        DevicePlatform::Web => false,
    }
}
