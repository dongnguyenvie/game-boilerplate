//! Registration of `rb_mod_admin`.

use rb_kernel_platform::{Deps, Module};
use rb_mod_admin::AdminModule;

use crate::AppRunError;
use crate::adapters::metric_sources;

/// The one build of the admin module: it binds the staff validator, so a second build is a boot
/// error.
pub(super) fn module(deps: &Deps) -> Result<Box<dyn Module>, AppRunError> {
    Ok(Box::new(AdminModule::with_sources(
        deps,
        crate::adapters::admin_users_consumers(deps),
        metric_sources(deps),
    )?))
}
