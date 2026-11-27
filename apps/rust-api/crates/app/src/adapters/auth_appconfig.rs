//! `rb_mod_auth` consumes the current legal versions of the appconfig module.

use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_platform::Deps;
use rb_mod_appconfig::LegalProvider;
use rb_mod_auth::{Legal, LegalVersions};

/// The appconfig `LegalProvider` as the auth module's [`Legal`].
pub struct AuthAppConfig {
    legal: Arc<LegalProvider>,
}

impl AuthAppConfig {
    /// The provider alone (`rb_mod_appconfig::legal_provider`): the appconfig module itself is
    /// built once, by `modules::appconfig`.
    pub fn new(deps: &Deps) -> Self {
        Self {
            legal: rb_mod_appconfig::legal_provider(
                deps,
                Arc::new(super::AppConfigAdmin::new(deps)),
            ),
        }
    }
}

#[async_trait]
impl Legal for AuthAppConfig {
    async fn consent_versions(&self) -> Result<LegalVersions, AppError> {
        let v = self.legal.consent_versions().await?;
        Ok(LegalVersions {
            terms: v.terms,
            privacy: v.privacy,
        })
    }
}
