//! The sqlx repository of the admin module.

mod audit_events;
mod daily_metrics;
mod moderation_reads;
mod staff_accounts;
mod store;

pub use daily_metrics::PgDailyMetrics;
#[cfg(test)]
pub(crate) use daily_metrics::{clean_year, db_failure};
pub use store::PgStore;
