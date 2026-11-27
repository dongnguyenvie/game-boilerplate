//! The HTTP layer: one file per operation, named after its `operationId` in snake_case, each with
//! its handler and its query / path / body DTOs. `router` lists them; `rb_app` nests the result
//! under `/v1`.

mod admin_accounts;
mod admin_audit_log;
mod admin_change_password;
mod admin_confirm_totp;
mod admin_create_account;
mod admin_disable_account;
mod admin_enable_account;
mod admin_me;
mod admin_metrics;
mod admin_refresh;
mod admin_reset_totp;
mod admin_set_account_role;
mod admin_setup_totp;
mod admin_sign_in;
mod admin_sign_out;
mod admin_user;
mod admin_users;
mod admin_verify_totp;
mod schemas;
mod staff_schemas;
mod user_sections;

use std::sync::Arc;

use rb_kernel_http::{ModuleRouter, OpenApiRouter, routes};

use crate::app::{Metrics, UseCases};

/// The module's routes and their contract, the use cases applied as state.
pub fn router(cases: Arc<UseCases>, metrics: Arc<Metrics>) -> ModuleRouter {
    let metrics_routes: ModuleRouter = OpenApiRouter::new()
        .routes(routes!(admin_metrics::admin_metrics))
        .with_state(metrics);
    OpenApiRouter::new()
        .routes(routes!(admin_sign_in::admin_sign_in))
        .routes(routes!(admin_refresh::admin_refresh))
        .routes(routes!(admin_sign_out::admin_sign_out))
        .routes(routes!(admin_me::admin_me))
        .routes(routes!(admin_change_password::admin_change_password))
        .routes(routes!(admin_setup_totp::admin_setup_totp))
        .routes(routes!(admin_confirm_totp::admin_confirm_totp))
        .routes(routes!(admin_verify_totp::admin_verify_totp))
        .routes(routes!(admin_accounts::admin_accounts))
        .routes(routes!(admin_create_account::admin_create_account))
        .routes(routes!(admin_disable_account::admin_disable_account))
        .routes(routes!(admin_enable_account::admin_enable_account))
        .routes(routes!(admin_reset_totp::admin_reset_totp))
        .routes(routes!(admin_set_account_role::admin_set_account_role))
        .routes(routes!(admin_audit_log::admin_audit_log))
        .routes(routes!(admin_users::admin_users))
        .routes(routes!(admin_user::admin_user))
        // gen:operations
        .with_state(cases)
        .merge(metrics_routes)
}
