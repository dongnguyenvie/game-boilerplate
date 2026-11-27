//! The module list: every domain module of the process, in dependency order (a module
//! comes after the modules whose ports it consumes).
//!
//! Adding a module `<m>`:
//! 1. a registration file `modules/<m>.rs` with `pub(super) fn module(deps: &Deps) -> Box<dyn
//!    Module>`: it takes the [`Deps`] fields the module needs and the adapters of
//!    [`crate::adapters`] for the ports it consumes;
//! 2. `mod <m>;` below and one line `<m>::module(deps),` in [`build`].
//!
//! Each module edits only its own file and its own line, so parallel work merges cleanly.

use rb_kernel_platform::{Deps, Module};

use crate::AppRunError;

mod admin;
mod appconfig;
mod auth;
mod matchmaking;
mod users;

pub(crate) use users::consumers as users_consumers;

/// The modules of the process, in dependency order; each is built once (a module that binds a
/// guard validator fails a second build).
pub fn build(deps: &Deps) -> Result<Vec<Box<dyn Module>>, AppRunError> {
    Ok(vec![
        appconfig::module(deps),
        users::module(deps),
        auth::module(deps)?,
        admin::module(deps)?,
        matchmaking::module(deps),
    ])
}

/// The mail template boot check: every mail template a module sends is in the templates embedded in
/// the binary, so a build without them refuses to start instead of answering 500 on each mail
/// (`rb_app::run` and `rb_app::seed`).
pub fn check_mail_templates(
    mods: &[Box<dyn Module>],
    renderer: &rb_infra_mailer::Renderer,
) -> Result<(), AppRunError> {
    let names: Vec<&str> = mods
        .iter()
        .flat_map(|m| m.mail_templates().iter().copied())
        .collect();
    renderer
        .ensure(&names)
        .map_err(|e| AppRunError::component("mail templates", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Runtime, offline_config};

    /// Regression: the adapters take the admin and appconfig providers without building a second
    /// module, so the one build binds each validator once and a second build is a boot error.
    #[tokio::test]
    async fn each_module_is_built_once() {
        let rt = Runtime::offline(offline_config().unwrap()).unwrap();
        let mods = build(&rt.deps).expect("one build binds each validator once");
        assert!(mods.iter().any(|m| m.name() == "admin"));
        let again = build(&rt.deps).err().expect("a second build is refused");
        assert!(matches!(again, AppRunError::Bind(_)), "{again}");
        assert!(again.to_string().contains("already bound"), "{again}");
    }

    /// The boot refuses a build whose embedded export lacks a template a module sends.
    #[tokio::test]
    async fn boot_refuses_missing_mail_templates() {
        let rt = Runtime::offline(offline_config().unwrap()).unwrap();
        let mods = build(&rt.deps).unwrap();
        check_mail_templates(&mods, &rb_infra_mailer::Renderer::embedded())
            .expect("the export is embedded");
        let empty = rb_infra_mailer::Renderer::new("/nonexistent/rb-mail-templates");
        let e = check_mail_templates(&mods, &empty).unwrap_err().to_string();
        for name in ["otp-code", "admin-invite"] {
            assert!(e.contains(name), "{e}");
        }
    }
}
