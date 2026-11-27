//! Entities and rules of the module (no IO): the settings row and its rules, the legal documents.

mod changes;
mod constants;
mod legal;
mod maintenance;
mod settings;
mod version;

pub use changes::{Patch, SettingsChanges, is_legal_version, is_semver};
pub use constants::{
    AUDIT_ACTION_CONFIG_UPDATE, AUDIT_ACTION_LEGAL_PUBLISH, AUDIT_ENTITY_APP_CONFIG,
    AUDIT_ENTITY_LEGAL_DOCUMENT, CONFIG_ROW_ID, DEFAULT_LEGAL_LOCALE, UNPUBLISHED_LEGAL_VERSION,
};
pub use legal::{LegalDocument, Version};
pub use maintenance::{Maintenance, is_below_minimum, is_maintenance_active, maintenance_view};
pub use settings::Settings;
pub use version::is_below;
