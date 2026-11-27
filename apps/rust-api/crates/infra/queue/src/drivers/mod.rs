//! One module per driver.

pub(crate) mod memory;
#[cfg(feature = "postgres")]
pub(crate) mod postgres;
#[cfg(feature = "redis")]
pub(crate) mod redis;

/// The apalis task function of the postgres and redis drivers: hand the job to the dispatcher and
/// always acknowledge, since retries and dead letters are the wrapper's (crate docs).
#[cfg(any(feature = "postgres", feature = "redis"))]
pub(crate) async fn handle(
    env: crate::job::Envelope,
    dispatcher: apalis::prelude::Data<std::sync::Arc<crate::backend::Dispatcher>>,
) -> Result<(), apalis::prelude::Error> {
    dispatcher.dispatch(env).await;
    Ok(())
}

/// A worker name unique per process (apalis registers workers by name).
#[cfg(any(feature = "postgres", feature = "redis"))]
pub(crate) fn worker_name(driver: &str) -> String {
    format!("rb-queue-{driver}-{}", uuid::Uuid::now_v7())
}
