//! The HTTP layer: one file per operation, named after its `operationId` in snake_case, each with
//! its handler and its query / path / body DTOs. `router` lists them; `rb_app` nests the result
//! under `/v1`.

mod complete_onboarding;
mod confirm_email_change;
mod confirm_phone_change;
mod delete_account;
mod download_data_export;
mod link_apple_identity;
mod link_facebook_identity;
mod link_google_identity;
mod me;
mod member;
mod members;
mod my_data_export;
mod my_identities;
mod request_data_export;
mod request_email_change;
mod request_phone_change;
mod restore_account;
mod schemas;
mod unlink_identity;
mod update_locale;
mod update_onboarding;

use std::sync::Arc;

use rb_kernel_http::{ModuleRouter, OpenApiRouter, routes};

use crate::app::UseCases;

/// The module's routes and their contract, the use cases applied as state.
pub fn router(cases: Arc<UseCases>) -> ModuleRouter {
    OpenApiRouter::new()
        .routes(routes!(me::me))
        .routes(routes!(update_onboarding::update_onboarding))
        .routes(routes!(complete_onboarding::complete_onboarding))
        .routes(routes!(update_locale::update_locale))
        .routes(routes!(members::members))
        .routes(routes!(member::member))
        .routes(routes!(delete_account::delete_account))
        .routes(routes!(restore_account::restore_account))
        .routes(routes!(request_data_export::request_data_export))
        .routes(routes!(my_data_export::my_data_export))
        .routes(routes!(download_data_export::download_data_export))
        .routes(routes!(my_identities::my_identities))
        .routes(routes!(link_apple_identity::link_apple_identity))
        .routes(routes!(link_facebook_identity::link_facebook_identity))
        .routes(routes!(link_google_identity::link_google_identity))
        .routes(routes!(unlink_identity::unlink_identity))
        .routes(routes!(request_email_change::request_email_change))
        .routes(routes!(confirm_email_change::confirm_email_change))
        .routes(routes!(request_phone_change::request_phone_change))
        .routes(routes!(confirm_phone_change::confirm_phone_change))
        // gen:operations
        .with_state(cases)
}
