//! `rb_kernel_testkit`: builders for the Postgres suites. A suite reads
//! `TEST_DATABASE_URL` through [`db`] (a database migrated by `pnpm --filter rust-api db:migrate`)
//! or [`migrated_db`] (runs the embedded sqlx migrations, `rb_kernel_db::MIGRATOR`, once per test
//! process) and is skipped when it is not set. Every builder uses a fresh
//! UUID v7 and a unique address, so suites never clean up and never collide.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod doubles;

pub use doubles::{CaptureMailer, MemoryStore};

use chrono::{DateTime, Duration, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{ConstraintKind, Db, DbError, DbOptions};

/// The pool of `TEST_DATABASE_URL`, or `None` (the suite prints that it is skipped).
pub fn db() -> Option<Db> {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipped: set TEST_DATABASE_URL (a Postgres migrated by rb_bin_cli migrate up)");
        return None;
    };
    let mut opts = DbOptions::new(url);
    opts.min_connections = 0;
    opts.max_connections = 5;
    Some(Db::connect_lazy(&opts).expect("TEST_DATABASE_URL"))
}

/// The pool of `TEST_DATABASE_URL` after the sqlx migrations ran on it (once per test process;
/// a migrated database is left as it is), or `None` (the suite prints that it is skipped).
pub async fn migrated_db() -> Option<Db> {
    static MIGRATED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    let db = db()?;
    MIGRATED
        .get_or_init(|| async {
            rb_kernel_db::migrate_up(&db)
                .await
                .expect("migrate TEST_DATABASE_URL");
        })
        .await;
    Some(db)
}

/// A unique-constraint failure as Postgres reports it, for in-memory repositories that fake a
/// lost insert race (module tests keep sqlx out of `app`).
pub fn unique_violation() -> DbError {
    DbError::Constraint {
        kind: ConstraintKind::Unique,
        constraint: "unique".into(),
        source: sqlx::Error::RowNotFound,
    }
}

/// A bind value of [`exec`] and the `fetch_*` helpers (module tests keep sqlx out of `app`).
pub enum Arg<'a> {
    Str(&'a str),
    Time(DateTime<Utc>),
}

impl<'a> From<&'a str> for Arg<'a> {
    fn from(v: &'a str) -> Self {
        Arg::Str(v)
    }
}

impl<'a> From<&'a String> for Arg<'a> {
    fn from(v: &'a String) -> Self {
        Arg::Str(v.as_str())
    }
}

impl From<DateTime<Utc>> for Arg<'_> {
    fn from(v: DateTime<Utc>) -> Self {
        Arg::Time(v)
    }
}

macro_rules! bind_all {
    ($q:expr, $args:expr) => {{
        let mut q = $q;
        for a in $args {
            q = match a {
                Arg::Str(v) => q.bind(*v),
                Arg::Time(v) => q.bind(*v),
            };
        }
        q
    }};
}

/// Runs one statement with positional binds (`$1`, `$2`, ...).
pub async fn exec(db: &Db, sql: &str, args: &[Arg<'_>]) {
    bind_all!(sqlx::query(sql), args)
        .execute(db.pool())
        .await
        .expect("exec");
}

/// The one text value of a query.
pub async fn fetch_string(db: &Db, sql: &str, args: &[Arg<'_>]) -> String {
    bind_all!(sqlx::query_scalar(sql), args)
        .fetch_one(db.pool())
        .await
        .expect("fetch_string")
}

/// The one count of a query.
pub async fn fetch_i64(db: &Db, sql: &str, args: &[Arg<'_>]) -> i64 {
    bind_all!(sqlx::query_scalar(sql), args)
        .fetch_one(db.pool())
        .await
        .expect("fetch_i64")
}

/// The one (text, bool) row of a query.
pub async fn fetch_string_bool(db: &Db, sql: &str, args: &[Arg<'_>]) -> (String, bool) {
    bind_all!(sqlx::query_as(sql), args)
        .fetch_one(db.pool())
        .await
        .expect("fetch_string_bool")
}

/// A unique address in the `example.test` domain.
pub fn email(tag: &str) -> String {
    format!("{tag}-{}@example.test", ids::new_string())
}

/// A user row; returns its id. Status `ACTIVE`, onboarded.
pub async fn seed_user(db: &Db, email: &str) -> String {
    seed_user_with(db, email, "ACTIVE").await
}

/// A user row in `status`; returns its id.
pub async fn seed_user_with(db: &Db, email: &str, status: &str) -> String {
    let id = ids::new_string();
    sqlx::query(
        "INSERT INTO users (id, email, status, created_at, updated_at) \
         VALUES ($1::uuid, $2, $3, now(), now())",
    )
    .bind(&id)
    .bind(email)
    .bind(status)
    .execute(db.pool())
    .await
    .expect("seed user");
    id
}

/// A live session row of `user_id` on `device_id`; returns its id.
pub async fn seed_session(
    db: &Db,
    user_id: &str,
    device_id: &str,
    refresh_hash: &str,
    last_used_at: DateTime<Utc>,
) -> String {
    let id = ids::new_string();
    sqlx::query(
        "INSERT INTO sessions (id, user_id, device_id, platform, refresh_token_hash, expires_at, \
         last_used_at, created_at, updated_at) \
         VALUES ($1::uuid, $2::uuid, $3, 'IOS', $4, $5, $6, now(), now())",
    )
    .bind(&id)
    .bind(user_id)
    .bind(device_id)
    .bind(refresh_hash)
    .bind(Utc::now() + Duration::days(30))
    .bind(last_used_at)
    .execute(db.pool())
    .await
    .expect("seed session");
    id
}

/// The row count of `SELECT count(*) FROM <table> WHERE <column> = $1::uuid`.
pub async fn count_of(db: &Db, table: &str, column: &str, id: &str) -> i64 {
    sqlx::query_scalar(&format!(
        "SELECT count(*) FROM {table} WHERE {column} = $1::uuid"
    ))
    .bind(id)
    .fetch_one(db.pool())
    .await
    .expect("count")
}

/// A staff account row (`admin_accounts`); returns its id. `password_hash` and the optional
/// encrypted TOTP secret come from the caller (it owns the hasher and the cipher); a secret also
/// sets `totp_enabled_at`, so the account counts as enrolled.
pub async fn seed_staff(
    db: &Db,
    email: &str,
    role: &str,
    password_hash: &str,
    totp_secret_enc: Option<&str>,
) -> String {
    let id = ids::new_string();
    sqlx::query(
        "INSERT INTO admin_accounts (id, email, password_hash, role, status, totp_secret_enc, \
         totp_enabled_at, created_at, updated_at) \
         VALUES ($1::uuid, $2, $3, $4, 'ACTIVE', $5, CASE WHEN $5::text IS NULL THEN NULL ELSE now() END, now(), now())",
    )
    .bind(&id)
    .bind(email)
    .bind(password_hash)
    .bind(role)
    .bind(totp_secret_enc)
    .execute(db.pool())
    .await
    .expect("seed staff");
    id
}

/// A live staff session row of `admin_id` valid for a day; returns its id.
pub async fn seed_staff_session(db: &Db, admin_id: &str, refresh_hash: &str) -> String {
    let id = ids::new_string();
    sqlx::query(
        "INSERT INTO admin_sessions (id, admin_id, refresh_token_hash, expires_at, last_used_at, created_at) \
         VALUES ($1::uuid, $2::uuid, $3, $4, now(), now())",
    )
    .bind(&id)
    .bind(admin_id)
    .bind(refresh_hash)
    .bind(Utc::now() + Duration::days(1))
    .execute(db.pool())
    .await
    .expect("seed staff session");
    id
}
