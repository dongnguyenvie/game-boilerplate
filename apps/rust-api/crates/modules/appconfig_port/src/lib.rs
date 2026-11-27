//! `rb_mod_appconfig_port`: what other modules may use of the appconfig module: DTOs only.
//! A consumer never depends on `rb_mod_appconfig`; it declares the trait it needs in
//! its own crate, and `rb_app` adapts `rb_mod_appconfig::LegalProvider` to it in
//! `adapters/<consumer>_appconfig.rs`.

/// The Terms and Privacy versions a member must have accepted; `"1"` for a type
/// with nothing published yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentVersions {
    pub terms: String,
    pub privacy: String,
}
