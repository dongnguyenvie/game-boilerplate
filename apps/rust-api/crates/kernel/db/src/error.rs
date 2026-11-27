//! [`DbError`]: the database failures a caller may branch on, and the constraint mapping.

use sqlx::error::ErrorKind;

/// The kind of constraint a write violated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstraintKind {
    /// Unique index or primary key.
    Unique,
    /// Foreign key (inside one module only).
    ForeignKey,
    /// `CHECK` constraint.
    Check,
}

/// A database failure. Repositories return it; the use case turns it into its `AppError` at the
/// `app` boundary, by constraint name with [`map_constraint`] or with `From<DbError>`
/// for everything else (500 `INTERNAL`).
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// A write violated a named constraint.
    #[error("{kind:?} constraint {constraint} violated")]
    Constraint {
        /// Which kind of constraint.
        kind: ConstraintKind,
        /// The constraint (or index) name as Postgres reports it.
        constraint: String,
        /// The driver error.
        #[source]
        source: sqlx::Error,
    },
    /// Any other failure (connection, timeout, decode, a bug in the query).
    #[error("database error")]
    Other(#[source] sqlx::Error),
}

impl DbError {
    /// Classifies a driver error: a unique, foreign key or check violation with a constraint name
    /// becomes [`DbError::Constraint`], everything else [`DbError::Other`].
    pub fn from_sqlx(err: sqlx::Error) -> Self {
        let classified = match &err {
            sqlx::Error::Database(db) => {
                let kind = match db.kind() {
                    ErrorKind::UniqueViolation => Some(ConstraintKind::Unique),
                    ErrorKind::ForeignKeyViolation => Some(ConstraintKind::ForeignKey),
                    ErrorKind::CheckViolation => Some(ConstraintKind::Check),
                    _ => None,
                };
                kind.zip(db.constraint().map(str::to_owned))
            }
            _ => None,
        };
        match classified {
            Some((kind, constraint)) => DbError::Constraint {
                kind,
                constraint,
                source: err,
            },
            None => DbError::Other(err),
        }
    }

    /// The violated constraint's name, when this is a constraint violation.
    pub fn constraint(&self) -> Option<&str> {
        match self {
            DbError::Constraint { constraint, .. } => Some(constraint),
            DbError::Other(_) => None,
        }
    }

    /// The violated constraint's kind, when this is a constraint violation.
    pub fn constraint_kind(&self) -> Option<ConstraintKind> {
        match self {
            DbError::Constraint { kind, .. } => Some(*kind),
            DbError::Other(_) => None,
        }
    }
}

impl From<sqlx::Error> for DbError {
    fn from(err: sqlx::Error) -> Self {
        DbError::from_sqlx(err)
    }
}

/// Any database failure that no constraint rule claimed is a 500 `INTERNAL` whose cause is logged,
/// never returned.
impl From<DbError> for rb_kernel_core::AppError {
    fn from(err: DbError) -> Self {
        rb_kernel_core::AppError::internal(err)
    }
}

/// One line of a [`map_constraint`] table: a constraint name and the error it means.
pub type ConstraintRule<E> = (&'static str, fn() -> E);

/// Turns a constraint violation into the caller's error by constraint name; any other failure
/// (or an unlisted constraint) goes through `E: From<DbError>`.
///
/// ```no_run
/// # use rb_kernel_db::{DbError, map_constraint};
/// # #[derive(Debug, PartialEq)] enum AppError { EmailTaken, Internal }
/// # impl From<DbError> for AppError { fn from(_: DbError) -> Self { AppError::Internal } }
/// fn email_taken() -> AppError { AppError::EmailTaken }
///
/// fn on_insert_error(err: DbError) -> AppError {
///     map_constraint(err, &[("users_email_key", email_taken)])
/// }
/// ```
pub fn map_constraint<E>(err: DbError, map: &[ConstraintRule<E>]) -> E
where
    E: From<DbError>,
{
    if let Some(name) = err.constraint()
        && let Some((_, build)) = map.iter().find(|(c, _)| *c == name)
    {
        return build();
    }
    E::from(err)
}
