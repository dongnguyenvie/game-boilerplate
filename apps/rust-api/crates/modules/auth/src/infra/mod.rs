//! The sqlx repository of the auth module.

mod apple_grants;
pub mod idp;
pub mod platforms;
mod store;

pub use store::PgStore;

/// A driver failure for the fakes of `app` tests, which may not name the driver.
#[cfg(test)]
pub(crate) fn db_failure() -> rb_kernel_db::DbError {
    rb_kernel_db::DbError::from_sqlx(sqlx::Error::PoolTimedOut)
}
