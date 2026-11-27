//! Registration of `rb_mod_auth`.

use std::sync::Arc;

use rb_kernel_platform::{Deps, Module};
use rb_mod_auth::{AuthModule, Consumers};

use crate::AppRunError;
use crate::adapters::{AuthAppConfig, AuthUsers};

/// The one build of the auth module: it binds the member validator, so a second build is a boot
/// error.
pub(super) fn module(deps: &Deps) -> Result<Box<dyn Module>, AppRunError> {
    Ok(Box::new(AuthModule::new(
        deps,
        Consumers {
            members: Arc::new(AuthUsers::new(deps)),
            legal: Arc::new(AuthAppConfig::new(deps)),
        },
    )?))
}
