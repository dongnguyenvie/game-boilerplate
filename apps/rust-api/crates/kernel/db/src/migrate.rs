//! The schema: the sqlx migrations of `apps/rust-api/migrations`, embedded at compile time.
//! `rb_bin_cli migrate up|status` runs them; the test stack migrates with the same
//! [`MIGRATOR`]. A migration that already ran is never edited (`check:migrations`): sqlx stores
//! each file's checksum in `_sqlx_migrations` and refuses a changed one.

use sqlx::migrate::{MigrateError, Migrator};

use crate::pool::Db;

/// Every migration of `apps/rust-api/migrations`, in version order.
pub static MIGRATOR: Migrator = sqlx::migrate!("../../../migrations");

/// The state of one migration in a database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationState {
    /// Ran, and the file still has the checksum it ran with.
    Applied,
    /// Not run yet.
    Pending,
    /// Ran, but the file changed since (an edit of an applied migration).
    Changed,
    /// Started and failed: the database needs a hand fix before `migrate up`.
    Failed,
    /// In the database, but no file has this version (a file was deleted or renamed).
    Unknown,
}

impl MigrationState {
    /// The word `rb_bin_cli migrate status` prints.
    pub fn as_str(&self) -> &'static str {
        match self {
            MigrationState::Applied => "applied",
            MigrationState::Pending => "pending",
            MigrationState::Changed => "changed",
            MigrationState::Failed => "failed",
            MigrationState::Unknown => "unknown",
        }
    }
}

/// One row of [`status`].
#[derive(Clone, Debug)]
pub struct MigrationStatus {
    pub version: i64,
    pub description: String,
    pub state: MigrationState,
}

/// Runs every pending migration, each in its own transaction.
pub async fn migrate_up(db: &Db) -> Result<(), MigrateError> {
    MIGRATOR.run(db.pool()).await
}

/// The state of every embedded migration and of every applied version without a file. Reads
/// only: a database that never ran a migration lists everything as pending.
pub async fn status(db: &Db) -> Result<Vec<MigrationStatus>, sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(db.pool())
        .await?;
    let applied: Vec<(i64, Vec<u8>, bool)> = if exists {
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(db.pool())
            .await?
    } else {
        Vec::new()
    };
    let mut out: Vec<MigrationStatus> = MIGRATOR
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
        .map(|m| {
            let state = match applied.iter().find(|(v, _, _)| *v == m.version) {
                None => MigrationState::Pending,
                Some((_, _, false)) => MigrationState::Failed,
                Some((_, sum, true)) if sum.as_slice() != &*m.checksum => MigrationState::Changed,
                Some(_) => MigrationState::Applied,
            };
            MigrationStatus {
                version: m.version,
                description: m.description.to_string(),
                state,
            }
        })
        .collect();
    for (version, _, _) in &applied {
        if !MIGRATOR.iter().any(|m| m.version == *version) {
            out.push(MigrationStatus {
                version: *version,
                description: String::new(),
                state: MigrationState::Unknown,
            });
        }
    }
    out.sort_by_key(|s| s.version);
    Ok(out)
}
