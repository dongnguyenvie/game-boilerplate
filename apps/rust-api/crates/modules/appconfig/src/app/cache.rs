//! Typed JSON values on the byte [`Cache`]. The cache is an optimisation: every failure (backend
//! down, a value that no longer decodes) is a miss, never an error.

use std::time::Duration;

use rb_infra_cache::Cache;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Keys are namespaced by module so two modules never share one.
pub(super) const SETTINGS_KEY: &str = "appconfig:snapshot:current";
pub(super) const SETTINGS_TTL: Duration = Duration::from_secs(60);
pub(super) const VERSIONS_KEY: &str = "appconfig:versions:versions";
pub(super) const VERSIONS_TTL: Duration = Duration::from_secs(5 * 60);

pub(super) async fn get<T: DeserializeOwned>(cache: &dyn Cache, key: &str) -> Option<T> {
    let bytes = cache.get(key).await.ok()??;
    serde_json::from_slice(&bytes).ok()
}

pub(super) async fn set<T: Serialize>(cache: &dyn Cache, key: &str, value: &T, ttl: Duration) {
    if let Ok(bytes) = serde_json::to_vec(value) {
        let _ = cache.set(key, &bytes, ttl).await;
    }
}
