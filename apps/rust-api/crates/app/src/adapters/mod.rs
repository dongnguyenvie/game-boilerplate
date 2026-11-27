//! Adapters between modules: a consumer declares in its own crate the trait it needs;
//! the adapter here implements that trait on the provider module's `*_port`, so modules never
//! depend on each other. One file per consumer–provider pair: `adapters/<consumer>_<provider>.rs`.

mod admin_metrics;
mod admin_users;
mod appconfig_admin;
mod auth_appconfig;
mod auth_users;
mod users_auth;

pub use admin_metrics::metric_sources;
pub use admin_users::consumers as admin_users_consumers;
pub use appconfig_admin::AppConfigAdmin;
pub use auth_appconfig::AuthAppConfig;
pub use auth_users::AuthUsers;
pub use users_auth::UsersAuth;
