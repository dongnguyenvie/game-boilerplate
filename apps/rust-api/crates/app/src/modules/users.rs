//! Registration of `rb_mod_users`.

use std::sync::Arc;

use rb_kernel_platform::{Deps, Module};
use rb_mod_users::{Consumers, UsersModule};

use crate::adapters::UsersAuth;

pub(super) fn module(deps: &Deps) -> Box<dyn Module> {
    Box::new(UsersModule::new(deps, consumers(deps)))
}

/// The providers the users module consumes; also used by `adapters::AuthUsers`, which builds the
/// users provider of the auth module.
pub(crate) fn consumers(deps: &Deps) -> Consumers {
    Consumers {
        consent: Arc::new(UsersAuth::new(deps)),
        accounts: Arc::new(UsersAuth::new(deps)),
    }
}
