//! Outbox drivers: `memory` always, `postgres` behind its feature.

pub(crate) mod memory;
#[cfg(feature = "postgres")]
pub(crate) mod postgres;
