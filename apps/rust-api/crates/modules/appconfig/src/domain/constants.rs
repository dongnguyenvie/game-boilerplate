use rb_kernel_core::enums::Locale;

/// Reported (and accepted) while no Terms / Privacy is published.
pub const UNPUBLISHED_LEGAL_VERSION: &str = "1";

/// The fallback of a legal document without the asked locale.
pub const DEFAULT_LEGAL_LOCALE: Locale = Locale::En;

/// Audit vocabulary of this module (the values of the admin audit log).
pub const AUDIT_ENTITY_APP_CONFIG: &str = "AppConfig";
pub const AUDIT_ENTITY_LEGAL_DOCUMENT: &str = "LegalDocument";
pub const AUDIT_ACTION_CONFIG_UPDATE: &str = "app_config.update";
pub const AUDIT_ACTION_LEGAL_PUBLISH: &str = "legal_document.publish";

/// Id of the single `app_configs` row.
pub const CONFIG_ROW_ID: &str = "default";
