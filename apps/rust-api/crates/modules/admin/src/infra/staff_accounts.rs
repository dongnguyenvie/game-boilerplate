//! The sqlx side of the staff account changes (List, Create, SetRole, Disable, Enable, ResetTotp,
//! CountOtherActiveAdmins). Ids are bound as text and cast to uuid; a malformed id finds nothing.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::{AdminStatus, RoleName};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError};

use super::store::{ACCOUNT_COLUMNS, AccountRow, PgStore, run};
use crate::app::StaffRepository;
use crate::domain::Account;

/// Runs `set` (an `UPDATE admin_accounts SET <set>, updated_at = $2 WHERE id = $1::uuid`) and
/// `extra` on the one connection, then reloads the account.
async fn update(
    conn: Conn<'_>,
    id: &str,
    at: DateTime<Utc>,
    set: &str,
    bind_text: Option<&str>,
    extra: &[&str],
) -> Result<Option<Account>, DbError> {
    if !ids::valid(id) {
        return Ok(None);
    }
    let mut g = conn.acquire().await?;
    let sql = format!("UPDATE admin_accounts SET {set}, updated_at = $2 WHERE id = $1::uuid");
    let mut q = sqlx::query(&sql).bind(id).bind(at);
    if let Some(t) = bind_text {
        q = q.bind(t);
    }
    run(&mut g, q).await?;
    for sql in extra {
        run(&mut g, sqlx::query(sql).bind(id).bind(at)).await?;
    }
    let sql = format!("SELECT {ACCOUNT_COLUMNS} FROM admin_accounts WHERE id = $1::uuid");
    let row = sqlx::query_as::<_, AccountRow>(&sql)
        .bind(id)
        .fetch_optional(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
    Ok(row.map(Into::into))
}

const REVOKE_SESSIONS: &str = "UPDATE admin_sessions SET revoked_at = $2 \
     WHERE admin_id = $1::uuid AND revoked_at IS NULL";

#[async_trait]
impl StaffRepository for PgStore {
    async fn list_accounts(&self, conn: Conn<'_>) -> Result<Vec<Account>, DbError> {
        let sql = format!("SELECT {ACCOUNT_COLUMNS} FROM admin_accounts ORDER BY created_at ASC");
        let mut g = conn.acquire().await?;
        let rows = sqlx::query_as::<_, AccountRow>(&sql)
            .fetch_all(&mut *g)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn create_account(
        &self,
        conn: Conn<'_>,
        a: &Account,
        created_by: &str,
    ) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        run(
            &mut g,
            sqlx::query(
                "INSERT INTO admin_accounts (id, email, password_hash, must_change_password, \
                 role, status, created_by_id, created_at, updated_at) \
                 VALUES ($1::uuid, $2, $3, $4, $5, $6, $7::uuid, $8, $9)",
            )
            .bind(&a.id)
            .bind(&a.email)
            .bind(&a.password_hash)
            .bind(a.must_change_password)
            .bind(&a.role)
            .bind(&a.status)
            .bind(created_by)
            .bind(a.created_at)
            .bind(a.updated_at),
        )
        .await?;
        Ok(())
    }

    async fn set_role(
        &self,
        conn: Conn<'_>,
        id: &str,
        role: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError> {
        update(conn, id, at, "role = $3", Some(role), &[]).await
    }

    async fn disable_account(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError> {
        update(
            conn,
            id,
            at,
            "status = $3",
            Some(AdminStatus::Disabled.as_str()),
            &[REVOKE_SESSIONS],
        )
        .await
    }

    async fn enable_account(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError> {
        update(
            conn,
            id,
            at,
            "status = $3, failed_attempts = 0, failed_window_start = NULL, locked_until = NULL",
            Some(AdminStatus::Active.as_str()),
            &[],
        )
        .await
    }

    async fn reset_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError> {
        update(
            conn,
            id,
            at,
            "totp_secret_enc = NULL, totp_pending_enc = NULL, totp_enabled_at = NULL, \
             totp_last_step = NULL",
            None,
            &[
                "DELETE FROM admin_recovery_codes WHERE admin_id = $1::uuid AND $2::timestamptz IS NOT NULL",
                REVOKE_SESSIONS,
            ],
        )
        .await
    }

    async fn count_other_active_admins(&self, conn: Conn<'_>, id: &str) -> Result<i64, DbError> {
        if !ids::valid(id) {
            return Ok(0);
        }
        let mut g = conn.acquire().await?;
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM admin_accounts \
             WHERE role = $2 AND status = $3 AND id <> $1::uuid",
        )
        .bind(id)
        .bind(RoleName::Admin.as_str())
        .bind(AdminStatus::Active.as_str())
        .fetch_one(&mut *g)
        .await
        .map_err(DbError::from_sqlx)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use rb_kernel_core::ids;

    use super::*;

    fn account(email: &str, role: &str) -> Account {
        let now = Utc::now();
        Account {
            id: ids::new_string(),
            email: email.into(),
            password_hash: "hash".into(),
            must_change_password: true,
            role: role.into(),
            status: "ACTIVE".into(),
            totp_secret_enc: None,
            totp_pending_enc: None,
            totp_enabled_at: None,
            failed_attempts: 0,
            failed_window_start: None,
            locked_until: None,
            last_sign_in_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    async fn live_sessions(db: &rb_kernel_db::Db, admin: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM admin_sessions WHERE admin_id = $1::uuid AND revoked_at IS NULL",
        )
        .bind(admin)
        .fetch_one(db.pool())
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn staff_accounts_repo() {
        let Some(db) = rb_kernel_testkit::db() else {
            return;
        };
        let repo = PgStore;
        let now = Utc::now();
        let creator =
            rb_kernel_testkit::seed_staff(&db, &rb_kernel_testkit::email("c"), "admin", "x", None)
                .await;

        // create + list + duplicate email.
        let email = rb_kernel_testkit::email("staff");
        let acc = account(&email, "moderator");
        repo.create_account(db.conn(), &acc, &creator)
            .await
            .unwrap();
        let listed = repo.list_accounts(db.conn()).await.unwrap();
        let got = listed.iter().find(|a| a.id == acc.id).unwrap();
        assert_eq!(
            (got.email.as_str(), got.role.as_str()),
            (email.as_str(), "moderator")
        );
        assert!(got.must_change_password);
        let dup = account(&email, "admin");
        let err = repo
            .create_account(db.conn(), &dup, &creator)
            .await
            .unwrap_err();
        assert_eq!(err.constraint(), Some("admin_accounts_email_key"));

        // set_role returns the updated account; unknown / malformed ids find nothing.
        let updated = repo
            .set_role(db.conn(), &acc.id, "admin", now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.role, "admin");
        assert!(
            repo.set_role(db.conn(), &ids::new_string(), "admin", now)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            repo.set_role(db.conn(), "nope", "admin", now)
                .await
                .unwrap()
                .is_none()
        );

        // disable revokes the sessions (one transaction), enable clears the lock.
        rb_kernel_testkit::seed_staff_session(&db, &acc.id, &ids::new_string()).await;
        assert_eq!(live_sessions(&db, &acc.id).await, 1);
        let mut tx = db.begin().await.unwrap();
        let d = repo
            .disable_account(tx.conn(), &acc.id, now)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(d.status, "DISABLED");
        assert_eq!(live_sessions(&db, &acc.id).await, 0);
        sqlx::query(
            "UPDATE admin_accounts SET failed_attempts = 5, failed_window_start = now(), \
             locked_until = now() + interval '1 hour' WHERE id = $1::uuid",
        )
        .bind(&acc.id)
        .execute(db.pool())
        .await
        .unwrap();
        let e = repo
            .enable_account(db.conn(), &acc.id, now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e.status, "ACTIVE");
        assert_eq!(e.failed_attempts, 0);
        assert!(e.failed_window_start.is_none() && e.locked_until.is_none());

        // reset_totp clears the authenticator and recovery codes and revokes the sessions.
        sqlx::query(
            "UPDATE admin_accounts SET totp_secret_enc = 's', totp_pending_enc = 'p', \
             totp_enabled_at = now(), totp_last_step = 7 WHERE id = $1::uuid",
        )
        .bind(&acc.id)
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO admin_recovery_codes (id, admin_id, code_hash) VALUES ($1::uuid, $2::uuid, 'h')",
        )
        .bind(ids::new_string())
        .bind(&acc.id)
        .execute(db.pool())
        .await
        .unwrap();
        rb_kernel_testkit::seed_staff_session(&db, &acc.id, &ids::new_string()).await;
        let mut tx = db.begin().await.unwrap();
        let r = repo
            .reset_totp(tx.conn(), &acc.id, now)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        assert!(r.totp_secret_enc.is_none() && r.totp_pending_enc.is_none());
        assert!(r.totp_enabled_at.is_none());
        assert_eq!(live_sessions(&db, &acc.id).await, 0);
        let codes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM admin_recovery_codes WHERE admin_id = $1::uuid",
        )
        .bind(&acc.id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(codes, 0);

        // count_other_active_admins excludes the given id and non-admin or disabled accounts.
        let before = repo
            .count_other_active_admins(db.conn(), &creator)
            .await
            .unwrap();
        let admin2 = account(&rb_kernel_testkit::email("a2"), "admin");
        repo.create_account(db.conn(), &admin2, &creator)
            .await
            .unwrap();
        assert_eq!(
            repo.count_other_active_admins(db.conn(), &creator)
                .await
                .unwrap(),
            before + 1
        );
        repo.disable_account(db.conn(), &admin2.id, now)
            .await
            .unwrap();
        assert_eq!(
            repo.count_other_active_admins(db.conn(), &creator)
                .await
                .unwrap(),
            before
        );
        assert_eq!(
            repo.count_other_active_admins(db.conn(), "nope")
                .await
                .unwrap(),
            0
        );

        // staff_emails: id to email of the staff accounts among the ids; malformed ids match nothing.
        use crate::app::StaffReads;
        let none: [String; 0] = [];
        assert!(
            repo.staff_emails(db.conn(), &none)
                .await
                .unwrap()
                .is_empty()
        );
        let wanted = [
            creator.clone(),
            admin2.id.clone(),
            "nope".to_owned(),
            ids::new_string(),
        ];
        let got = repo.staff_emails(db.conn(), &wanted).await.unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got.get(&admin2.id), Some(&admin2.email));
    }
}
