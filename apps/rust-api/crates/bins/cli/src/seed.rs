//! The reference data of `rb_bin_cli seed` placeholder legal
//! documents (v1, EN and VI), the default app config row and the first admin (`ADMIN_EMAIL` /
//! `ADMIN_PASSWORD`). Idempotent: nothing that exists is changed. Staff roles and permissions are
//! code, not rows.

use anyhow::{Context, bail};
use rb_infra_security::{Argon2idHasher, Hasher, Params};
use rb_kernel_config::Config;
use rb_kernel_core::enums::{AdminStatus, LegalDocumentType, RoleName};
use rb_kernel_core::{ids, validate};
use rb_kernel_db::Db;

const LEGAL_TITLES: [(LegalDocumentType, &str, &str); 3] = [
    (
        LegalDocumentType::Terms,
        "Terms of Service",
        "Điều khoản dịch vụ",
    ),
    (
        LegalDocumentType::Privacy,
        "Privacy Policy",
        "Chính sách quyền riêng tư",
    ),
    (
        LegalDocumentType::CommunityGuidelines,
        "Community Guidelines",
        "Quy tắc cộng đồng",
    ),
];

const LEGAL_BODY_EN: &str =
    "Placeholder published by the development seed. Replace it from Admin → Legal documents.";
const LEGAL_BODY_VI: &str =
    "Bản tạm do seed phát triển đăng. Hãy thay trong Admin → Tài liệu pháp lý.";

/// Writes the reference data in order: legal documents, app config, the first admin.
pub async fn reference(cfg: &Config) -> anyhow::Result<()> {
    let db = crate::migrate::db(cfg)?;
    legal_documents(&db).await.context("legal documents")?;
    app_config(&db).await.context("app config")?;
    match (
        cfg.auth.admin_email.as_deref().filter(|e| !e.is_empty()),
        cfg.auth
            .admin_password
            .as_ref()
            .map(|p| p.expose().as_str())
            .filter(|p| !p.is_empty()),
    ) {
        (Some(email), Some(password)) => admin(&db, email, password).await.context("admin")?,
        _ => tracing::info!("admin skipped: ADMIN_EMAIL / ADMIN_PASSWORD not set"),
    }
    db.close().await;
    Ok(())
}

/// A placeholder v1 of each document in EN and VI, only where that type and locale has none, so a
/// version published from the console is never overwritten (WEB-12c).
async fn legal_documents(db: &Db) -> anyhow::Result<()> {
    let mut created = 0;
    for (doc_type, en, vi) in LEGAL_TITLES {
        let doc_type = doc_type.as_str();
        for (locale, title, body) in [("en", en, LEGAL_BODY_EN), ("vi", vi, LEGAL_BODY_VI)] {
            let res = sqlx::query(
                "INSERT INTO legal_documents (id, type, locale, version, content) \
                 SELECT $1, $2, $3, '1', $4 \
                 WHERE NOT EXISTS (SELECT 1 FROM legal_documents WHERE type = $2 AND locale = $3)",
            )
            .bind(ids::new())
            .bind(doc_type)
            .bind(locale)
            .bind(format!("# {title}\n\n{body}"))
            .execute(db.pool())
            .await?;
            created += res.rows_affected();
        }
    }
    tracing::info!(placeholders_published = created, "legal documents");
    Ok(())
}

/// The single `default` row; an existing row is never touched.
async fn app_config(db: &Db) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO app_configs (id, maintenance_enabled, updated_at) VALUES ('default', false, now()) \
         ON CONFLICT (id) DO NOTHING",
    )
    .execute(db.pool())
    .await?;
    tracing::info!("app config: default row present");
    Ok(())
}

/// The first admin. An existing admin with that email is left alone, so this never resets a
/// password or an enrolled authenticator; TOTP is enrolled at the first sign-in.
async fn admin(db: &Db, email: &str, password: &str) -> anyhow::Result<()> {
    let email = validate::normalize_email(email);
    if password.chars().count() < rb_app::ADMIN_PASSWORD_MIN_LENGTH {
        bail!(
            "ADMIN_PASSWORD needs at least {} characters",
            rb_app::ADMIN_PASSWORD_MIN_LENGTH
        );
    }
    if !validate::email(&email) || email.contains(' ') {
        bail!("ADMIN_EMAIL is not an email");
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_accounts WHERE email = $1")
        .bind(&email)
        .fetch_one(db.pool())
        .await?;
    if n > 0 {
        tracing::info!(%email, "admin already exists; nothing changed");
        return Ok(());
    }
    let hash = Argon2idHasher::new(Params::default())
        .hash(password)
        .map_err(|e| anyhow::anyhow!("hash: {e}"))?;
    sqlx::query(
        "INSERT INTO admin_accounts (id, email, password_hash, role, status, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now(), now())",
    )
    .bind(ids::new())
    .bind(&email)
    .bind(hash)
    .bind(RoleName::Admin.as_str())
    .bind(AdminStatus::Active.as_str())
    .execute(db.pool())
    .await?;
    tracing::info!(%email, "created admin; TOTP enrolment happens at first sign-in");
    Ok(())
}
