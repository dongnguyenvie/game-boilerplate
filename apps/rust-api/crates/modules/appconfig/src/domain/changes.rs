use chrono::{DateTime, Utc};

/// A field of a partial update: absent leaves the value, `Some(None)` clears it.
pub type Patch<T> = Option<Option<T>>;

/// A partial update of the settings row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsChanges {
    pub min_version_ios: Patch<String>,
    pub min_version_android: Patch<String>,
    pub latest_version_ios: Patch<String>,
    pub latest_version_android: Patch<String>,
    pub store_url_ios: Patch<String>,
    pub store_url_android: Patch<String>,
    /// A null changes nothing: the flag cannot be cleared.
    pub maintenance_enabled: Option<bool>,
    pub maintenance_message_en: Patch<String>,
    pub maintenance_message_vi: Patch<String>,
    pub maintenance_ends_at: Patch<DateTime<Utc>>,
}

/// Whether `v` is `major.minor.patch`.
pub fn is_semver(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `v` is a legal document version, `^[A-Za-z0-9._-]{1,32}$`.
pub fn is_legal_version(v: &str) -> bool {
    (1..=32).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl SettingsChanges {
    /// A version that is set must be a semver; a null clears.
    pub fn validate(&self) -> bool {
        [
            &self.min_version_ios,
            &self.min_version_android,
            &self.latest_version_ios,
            &self.latest_version_android,
        ]
        .into_iter()
        .all(|p| match p {
            Some(Some(v)) => is_semver(v),
            _ => true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_shapes() {
        assert!(
            is_semver("1.2.3") && !is_semver("1.2") && !is_semver("1.2.3-b") && !is_semver("a.b.c")
        );
        assert!(
            is_legal_version("2026-11-01") && !is_legal_version("") && !is_legal_version("a b")
        );
        assert!(!is_legal_version(&"a".repeat(33)));
    }
}
