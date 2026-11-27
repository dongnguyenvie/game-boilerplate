//! The sqlx repository (runtime queries, `FromRow`, no `query!` macros).

mod store;

pub use store::PgStore;
