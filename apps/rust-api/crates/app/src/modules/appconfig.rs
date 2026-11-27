//! Registration of `rb_mod_appconfig`: the audit of its staff operations goes through
//! the admin module's provider.

use std::sync::Arc;

use rb_kernel_platform::{Deps, Module};
use rb_mod_appconfig::AppConfigModule;

use crate::adapters::AppConfigAdmin;

pub(super) fn module(deps: &Deps) -> Box<dyn Module> {
    Box::new(AppConfigModule::new(
        deps,
        Arc::new(AppConfigAdmin::new(deps)),
    ))
}
