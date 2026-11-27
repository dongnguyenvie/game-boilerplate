use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The single settings row (table `app_configs`) as the use cases and the cache see it. `Serialize`
/// / `Deserialize` because it is cached as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub min_version_ios: Option<String>,
    pub min_version_android: Option<String>,
    pub latest_version_ios: Option<String>,
    pub latest_version_android: Option<String>,
    pub store_url_ios: Option<String>,
    pub store_url_android: Option<String>,
    pub maintenance_enabled: bool,
    pub maintenance_message_en: Option<String>,
    pub maintenance_message_vi: Option<String>,
    pub maintenance_ends_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}
