//! `rb_bin_cli migrate`: the sqlx migrations embedded in `rb_kernel_db::MIGRATOR`.

use std::path::Path;

use anyhow::{Context, bail};
use rb_kernel_config::Config;
use rb_kernel_db::{Db, DbOptions, MigrationState};

/// The folder `migrate new` writes to, relative to `apps/rust-api` (where pnpm runs the script).
const DIR: &str = "migrations";

/// A pool for migrations: few connections, no statement timeout (a migration may be long).
pub fn db(cfg: &Config) -> anyhow::Result<Db> {
    let mut o = DbOptions::new(cfg.db.url.expose().as_str());
    o.max_connections = 2;
    o.min_connections = 0;
    o.statement_timeout = None;
    Db::connect_lazy(&o).context("database")
}

/// `migrate up`: every pending migration, each in its own transaction.
pub async fn up(cfg: &Config) -> anyhow::Result<()> {
    let db = db(cfg)?;
    let before = pending(&db).await?;
    rb_kernel_db::migrate_up(&db).await.context("migrate up")?;
    println!("migrate up: {before} migration(s) applied");
    db.close().await;
    Ok(())
}

async fn pending(db: &Db) -> anyhow::Result<usize> {
    let rows = rb_kernel_db::status(db).await.context("migrate status")?;
    Ok(rows
        .iter()
        .filter(|r| r.state == MigrationState::Pending)
        .count())
}

/// `migrate status`: one line per migration; exits 1 when one is changed, failed or unknown.
pub async fn status(cfg: &Config) -> anyhow::Result<()> {
    let db = db(cfg)?;
    let rows = rb_kernel_db::status(&db).await.context("migrate status")?;
    db.close().await;
    let mut bad = 0;
    for r in &rows {
        println!("{:<8} {} {}", r.state.as_str(), r.version, r.description);
        if matches!(
            r.state,
            MigrationState::Changed | MigrationState::Failed | MigrationState::Unknown
        ) {
            bad += 1;
        }
    }
    if bad > 0 {
        bail!("{bad} migration(s) changed, failed or without a file");
    }
    Ok(())
}

/// `migrate new <module>_<what>`: an empty migration with the current UTC timestamp, one second
/// past the newest file when the clock is behind it.
pub fn new(name: &str) -> anyhow::Result<()> {
    let ok = name.split('_').count() >= 2
        && name.split('_').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
        && name.starts_with(|c: char| c.is_ascii_lowercase());
    if !ok {
        bail!(
            "name is <module>_<what> in lowercase snake_case (e.g. badges_add_level), got {name:?}"
        );
    }
    let dir = Path::new(DIR);
    if !dir.is_dir() {
        bail!("{DIR}/ not found: run from apps/rust-api (pnpm --filter rust-api db:new <name>)");
    }
    let newest = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_str()?.get(..14)?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let now: u64 = chrono::Utc::now()
        .format("%Y%m%d%H%M%S")
        .to_string()
        .parse()?;
    let stamp = now.max(newest + 1);
    let file = dir.join(format!("{stamp}_{name}.sql"));
    let (module, what) = name.split_once('_').unwrap_or((name, ""));
    let what = what.replace('_', " ");
    let mut chars = what.chars();
    let what: String = chars
        .next()
        .map(|c| c.to_ascii_uppercase())
        .into_iter()
        .chain(chars)
        .collect();
    std::fs::write(
        &file,
        format!(
            "-- {} ({module}). TODO: spec reference.\n-- Never edit this file once it is applied: a later change is a new migration.\n\n-- TODO: the change, e.g. ALTER TABLE … ADD COLUMN …;\nSELECT 1;\n",
            what
        ),
    )
    .with_context(|| format!("write {}", file.display()))?;
    println!("created {}", file.display());
    println!(
        "next: pnpm --filter rust-api db:migrate; a table with a member-id column goes in the user-data registry (check:user-data)"
    );
    Ok(())
}
