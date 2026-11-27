//! `PgStore` and `PgDataExports` on a Postgres migrated by `rb_bin_cli migrate`:
//! `TEST_DATABASE_URL`; skipped when it is not set.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration as Std;

use chrono::{Duration, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{ConstraintKind, Db};
use rb_kernel_testkit::{count_of, db, email, fetch_string, seed_user, seed_user_with};
use rb_mod_users::app::{DataExportRepository, Repository};
use rb_mod_users::domain::purged_email;
use rb_mod_users::infra::{PgDataExports, PgStore};
use rb_mod_users_port::AuthMember;
use rb_mod_users_port::notifications::MailAudienceQuery;

fn auth_member(mail: &str) -> AuthMember {
    AuthMember {
        id: ids::new_string(),
        email: mail.to_owned(),
        phone: None,
        name: Some("Tester".into()),
        status: "ONBOARDING".into(),
        suspended_until: None,
        deleted_at: None,
        purge_after: None,
        purged_at: None,
        onboarding_completed_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

async fn active_named(db: &Db, name: &str) -> String {
    let id = seed_user(db, &email("dir")).await;
    PgStore
        .set_first_name(db.conn(), &id, name, Utc::now())
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn find_and_fields() {
    let Some(db) = db() else { return };
    let (s, now) = (PgStore, Utc::now());
    let (mail, id) = {
        let m = email("find");
        (m.clone(), seed_user(&db, &m).await)
    };
    let u = s.find_user(db.conn(), &id).await.unwrap().unwrap();
    assert_eq!(
        (u.email.as_str(), u.status.as_str(), u.locale.as_str()),
        (mail.as_str(), "ACTIVE", "en")
    );
    assert!(
        s.find_user(db.conn(), "nope").await.unwrap().is_none(),
        "malformed id is no row"
    );
    assert!(
        s.find_user(db.conn(), &ids::new_string())
            .await
            .unwrap()
            .is_none()
    );
    let other = seed_user(&db, &email("find")).await;
    let both = s
        .find_users(db.conn(), &[id.clone(), other.clone(), "x".into()])
        .await
        .unwrap();
    assert_eq!(both.len(), 2);
    s.set_first_name(db.conn(), &id, "Linh", now).await.unwrap();
    s.set_locale(db.conn(), &id, "vi", now).await.unwrap();
    let new_mail = email("find2");
    s.set_email(db.conn(), &id, &new_mail, now).await.unwrap();
    s.set_phone(db.conn(), &id, "+84901234567", now)
        .await
        .unwrap();
    let u = s.find_user(db.conn(), &id).await.unwrap().unwrap();
    assert_eq!(
        (
            u.first_name.as_deref(),
            u.locale.as_str(),
            u.email.as_str(),
            u.phone.as_deref()
        ),
        (Some("Linh"), "vi", new_mail.as_str(), Some("+84901234567"))
    );
    // Conflicts are unique violations; email_taken ignores the member's own address.
    let err = s
        .set_email(db.conn(), &other, &new_mail, now)
        .await
        .unwrap_err();
    assert_eq!(err.constraint_kind(), Some(ConstraintKind::Unique));
    assert!(s.email_taken(db.conn(), &other, &new_mail).await.unwrap());
    assert!(!s.email_taken(db.conn(), &id, &new_mail).await.unwrap());
    // Unlink: email set, phone cleared.
    let unlinked = email("find3");
    s.set_contact_after_unlink(db.conn(), &id, Some(&unlinked), true, now)
        .await
        .unwrap();
    let u = s.find_user(db.conn(), &id).await.unwrap().unwrap();
    assert_eq!((u.email.as_str(), u.phone), (unlinked.as_str(), None));
    assert_eq!(
        s.mail_member_id_by_email(db.conn(), &unlinked.to_uppercase())
            .await
            .unwrap(),
        Some(id.clone())
    );
    let mm = s
        .mail_members(db.conn(), std::slice::from_ref(&id))
        .await
        .unwrap();
    assert_eq!((mm.len(), mm[0].first_name.as_deref()), (1, Some("Linh")));
}

#[tokio::test]
async fn complete_onboarding_once() {
    let Some(db) = db() else { return };
    let (s, now) = (PgStore, Utc::now());
    let onboarding = seed_user_with(&db, &email("ob"), "ONBOARDING").await;
    assert!(
        s.complete_onboarding(db.conn(), &onboarding, now)
            .await
            .unwrap()
    );
    let u = s.find_user(db.conn(), &onboarding).await.unwrap().unwrap();
    assert_eq!(u.status, "ACTIVE");
    assert!(u.onboarding_completed_at.is_some());
    assert!(
        !s.complete_onboarding(db.conn(), &onboarding, now)
            .await
            .unwrap(),
        "only once"
    );
    let banned = seed_user_with(&db, &email("ob"), "BANNED").await;
    assert!(
        !s.complete_onboarding(db.conn(), &banned, now)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn list_directory() {
    let Some(db) = db() else { return };
    let s = PgStore;
    let tag = ids::new_string()[24..].to_owned();
    let (a, b, c) = (
        active_named(&db, &format!("Zed{tag}a")).await,
        active_named(&db, &format!("Zed{tag}b")).await,
        active_named(&db, &format!("Zed{tag}c")).await,
    );
    let hidden = seed_user_with(&db, &email("dir"), "BANNED").await;
    s.set_first_name(db.conn(), &hidden, &format!("Zed{tag}x"), Utc::now())
        .await
        .unwrap();
    let q = |viewer: &str, after| rb_mod_users::app::ports::DirectoryQuery {
        viewer_id: viewer.to_owned(),
        query: format!("zed{tag}"),
        after,
        limit: 10,
    };
    // ACTIVE only, name contains (case-insensitive), the viewer left out, newest first.
    let all = s.list_directory(db.conn(), &q(&a, None)).await.unwrap();
    assert_eq!(
        all.iter().map(|u| u.id.clone()).collect::<Vec<_>>(),
        vec![c.clone(), b.clone()]
    );
    // Keyset after the first row.
    let first = &all[0];
    let page2 = s
        .list_directory(
            db.conn(),
            &q(&a, Some((first.created_at, first.id.clone()))),
        )
        .await
        .unwrap();
    assert_eq!(
        page2.iter().map(|u| u.id.clone()).collect::<Vec<_>>(),
        vec![b.clone()]
    );
    // `%` is literal, not a wildcard.
    let mut lit = q(&a, None);
    lit.query = "%".into();
    assert!(
        s.list_directory(db.conn(), &lit)
            .await
            .unwrap()
            .iter()
            .all(|u| u.first_name.as_deref().unwrap_or("").contains('%'))
    );
}

#[tokio::test]
async fn directory_and_name_search_have_their_indexes() {
    // The directory order is a partial btree on active members and the name
    // searches (`ILIKE '%q%'`, admin `ILIKE 'q%'`) a pg_trgm GIN index.
    let Some(db) = db() else { return };
    let def = |name: &'static str| {
        let db = db.clone();
        async move {
            fetch_string(
                &db,
                "SELECT indexdef FROM pg_indexes WHERE tablename = 'users' AND indexname = $1",
                &[name.into()],
            )
            .await
        }
    };
    let dir = def("users_directory_idx").await;
    assert!(
        dir.contains("(created_at DESC, id DESC)")
            && dir.contains("WHERE (status = 'ACTIVE'::text)"),
        "{dir}"
    );
    let trgm = def("users_first_name_trgm_idx").await;
    assert!(
        trgm.contains("USING gin (first_name gin_trgm_ops)"),
        "{trgm}"
    );
}

#[tokio::test]
async fn auth_member_create_and_touch() {
    let Some(db) = db() else { return };
    let (s, now) = (PgStore, Utc::now());
    let m = auth_member(&email("am"));
    s.create_auth_member(db.conn(), &m).await.unwrap();
    let stored = s.find_user(db.conn(), &m.id).await.unwrap().unwrap();
    assert_eq!(
        (stored.email.as_str(), stored.status.as_str()),
        (m.email.as_str(), "ONBOARDING")
    );
    // A taken address is a unique violation (the port maps it to Conflict).
    let dup = auth_member(&m.email);
    let err = s.create_auth_member(db.conn(), &dup).await.unwrap_err();
    assert_eq!(err.constraint_kind(), Some(ConstraintKind::Unique));
    s.set_auth_member_name(db.conn(), &m.id, "Renamed", now)
        .await
        .unwrap();
    assert_eq!(
        s.find_user(db.conn(), &m.id)
            .await
            .unwrap()
            .unwrap()
            .name
            .as_deref(),
        Some("Renamed")
    );
    // touch_last_active writes once per window.
    let window = Std::from_secs(600);
    s.touch_last_active(db.conn(), &m.id, now, window)
        .await
        .unwrap();
    let t1 = s
        .find_user(db.conn(), &m.id)
        .await
        .unwrap()
        .unwrap()
        .last_active_at
        .unwrap();
    s.touch_last_active(db.conn(), &m.id, now + Duration::minutes(5), window)
        .await
        .unwrap();
    let t2 = s
        .find_user(db.conn(), &m.id)
        .await
        .unwrap()
        .unwrap()
        .last_active_at
        .unwrap();
    assert_eq!(t1, t2, "inside the window");
    s.touch_last_active(db.conn(), &m.id, now + Duration::minutes(11), window)
        .await
        .unwrap();
    let t3 = s
        .find_user(db.conn(), &m.id)
        .await
        .unwrap()
        .unwrap()
        .last_active_at
        .unwrap();
    assert!(t3 > t2, "past the window");
}

#[tokio::test]
async fn lifecycle_delete_restore_purge() {
    let Some(db) = db() else { return };
    let (s, now) = (PgStore, Utc::now());
    let id = seed_user_with(&db, &email("life"), "SUSPENDED").await;
    let due = now + Duration::days(30);
    assert!(
        s.mark_deleted(db.conn(), &id, now, due, Some("tired"))
            .await
            .unwrap()
    );
    assert!(
        !s.mark_deleted(db.conn(), &id, now, due, None)
            .await
            .unwrap(),
        "already deleted"
    );
    let u = s.find_user(db.conn(), &id).await.unwrap().unwrap();
    assert_eq!(
        (
            u.status.as_str(),
            u.status_before_deletion.as_deref(),
            u.deletion_reason.as_deref()
        ),
        ("DELETED", Some("SUSPENDED"), Some("tired"))
    );
    // Not overdue yet; overdue once `before` passes purge_after.
    let before = |t| s.overdue_purges(db.conn(), t, 1000);
    assert!(!before(now).await.unwrap().iter().any(|(i, _)| *i == id));
    assert!(
        before(due + Duration::seconds(1))
            .await
            .unwrap()
            .iter()
            .any(|(i, _)| *i == id)
    );
    // Restore sets the previous status back, once.
    assert!(s.restore(db.conn(), &id, "SUSPENDED", now).await.unwrap());
    assert!(!s.restore(db.conn(), &id, "SUSPENDED", now).await.unwrap());
    // Purge deletes data_exports and tombstones the row.
    s.mark_deleted(db.conn(), &id, now, due, None)
        .await
        .unwrap();
    let exports = PgDataExports;
    exports
        .create_export(db.conn(), &ids::new_string(), &id, now)
        .await
        .unwrap();
    let ready = ids::new_string();
    exports
        .create_export(db.conn(), &ready, &id, now)
        .await
        .unwrap();
    exports
        .mark_export_ready(db.conn(), &ready, now, due, "exports/key.zip", "bucket", 12)
        .await
        .unwrap();
    assert_eq!(
        s.export_storage_keys(db.conn(), &id).await.unwrap(),
        vec!["exports/key.zip".to_owned()]
    );
    s.purge_user(db.conn(), &id, now).await.unwrap();
    let u = s.find_user(db.conn(), &id).await.unwrap().unwrap();
    assert_eq!(u.email, purged_email(&id));
    assert!(
        u.purged_at.is_some() && u.phone.is_none() && u.name.is_none() && u.first_name.is_none()
    );
    assert_eq!(count_of(&db, "data_exports", "user_id", &id).await, 0);
    assert!(
        !s.restore(db.conn(), &id, "ACTIVE", now).await.unwrap(),
        "purged accounts stay purged"
    );
    assert!(
        !before(due + Duration::days(1))
            .await
            .unwrap()
            .iter()
            .any(|(i, _)| *i == id)
    );
}

#[tokio::test]
async fn mail_audience_filter_and_keyset() {
    let Some(db) = db() else { return };
    let (s, now) = (PgStore, Utc::now());
    let q = MailAudienceQuery {
        inactive_before: Some(now + Duration::days(1)),
        onboarding_created_before: None,
    };
    let (a, b) = (
        seed_user(&db, &email("aud")).await,
        seed_user(&db, &email("aud")).await,
    );
    let onboarding = seed_user_with(&db, &email("aud"), "ONBOARDING").await;
    for id in [&a, &b] {
        sqlx::query("UPDATE users SET onboarding_completed_at = now() - interval '10 days' WHERE id = $1::uuid")
            .bind(id).execute(db.pool()).await.unwrap();
    }
    let rows = s.mail_audience(db.conn(), &q, "", 100_000).await.unwrap();
    let pos = |id: &str| rows.iter().position(|r| r.id == id);
    assert!(pos(&a).is_some() && pos(&b).is_some());
    assert!(
        pos(&onboarding).is_none(),
        "an onboarding member is not inactive"
    );
    assert!(rows.windows(2).all(|w| w[0].id < w[1].id), "id order");
    let low = a.clone().min(b.clone());
    let after = s.mail_audience(db.conn(), &q, &low, 100_000).await.unwrap();
    assert!(after.iter().all(|r| r.id > low));
    assert!(
        !after.iter().any(|r| r.id == low),
        "the keyset is exclusive"
    );
    let onb = MailAudienceQuery {
        inactive_before: None,
        onboarding_created_before: Some(now + Duration::days(1)),
    };
    let rows = s.mail_audience(db.conn(), &onb, "", 100_000).await.unwrap();
    assert!(rows.iter().any(|r| r.id == onboarding) && !rows.iter().any(|r| r.id == a));
}

#[tokio::test]
async fn data_exports_repo() {
    let Some(db) = db() else { return };
    let (x, now) = (PgDataExports, Utc::now());
    let u = seed_user(&db, &email("exp")).await;
    assert!(x.latest_export(db.conn(), &u).await.unwrap().is_none());
    let (e1, e2) = (ids::new_string(), ids::new_string());
    x.create_export(db.conn(), &e1, &u, now - Duration::hours(2))
        .await
        .unwrap();
    x.create_export(db.conn(), &e2, &u, now - Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(
        x.latest_export(db.conn(), &u).await.unwrap().unwrap().id,
        e2
    );
    // FAILED only while PENDING; the cooldown read skips FAILED rows.
    x.mark_export_failed(db.conn(), &e2).await.unwrap();
    assert_eq!(
        x.find_export(db.conn(), &e2).await.unwrap().unwrap().status,
        "FAILED"
    );
    assert_eq!(
        x.latest_export(db.conn(), &u).await.unwrap().unwrap().id,
        e2
    );
    assert_eq!(
        x.latest_counted_export(db.conn(), &u)
            .await
            .unwrap()
            .unwrap()
            .id,
        e1
    );
    assert!(x.find_export(db.conn(), "nope").await.unwrap().is_none());
    // READY past expires_at is due; not-yet-expired and PENDING/FAILED rows are not.
    x.mark_export_ready(
        db.conn(),
        &e1,
        now,
        now - Duration::minutes(1),
        "k/1.zip",
        "b",
        5,
    )
    .await
    .unwrap();
    x.mark_export_failed(db.conn(), &e1).await.unwrap();
    assert_eq!(
        x.find_export(db.conn(), &e1).await.unwrap().unwrap().status,
        "READY",
        "failed only changes PENDING"
    );
    let due = x.due_exports(db.conn(), now, 10_000).await.unwrap();
    assert!(due.iter().any(|d| d.id == e1) && !due.iter().any(|d| d.id == e2));
    let fresh = ids::new_string();
    x.create_export(db.conn(), &fresh, &u, now).await.unwrap();
    x.mark_export_ready(
        db.conn(),
        &fresh,
        now,
        now + Duration::days(1),
        "k/2.zip",
        "b",
        5,
    )
    .await
    .unwrap();
    assert!(
        !x.due_exports(db.conn(), now, 10_000)
            .await
            .unwrap()
            .iter()
            .any(|d| d.id == fresh)
    );
    x.mark_export_expired(db.conn(), &e1).await.unwrap();
    let gone = x.find_export(db.conn(), &e1).await.unwrap().unwrap();
    assert_eq!((gone.status.as_str(), gone.storage_key), ("EXPIRED", None));
    let bucket: Option<String> =
        sqlx::query_scalar("SELECT bucket FROM data_exports WHERE id = $1::uuid")
            .bind(&e1)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(bucket, None);
}

#[tokio::test]
async fn data_exports_archive_reads() {
    let Some(db) = db() else { return };
    let u = seed_user(&db, &email("arch")).await;
    sqlx::query("INSERT INTO identities (id, user_id, provider, provider_user_id, email, email_verified, created_at, updated_at) VALUES ($1::uuid, $2::uuid, 'EMAIL', $3, $3, true, now(), now())")
        .bind(ids::new_string()).bind(&u).bind(email("arch-id")).execute(db.pool()).await.unwrap();
    sqlx::query("INSERT INTO consents (id, user_id, document, version, accepted_at, created_at) VALUES ($1::uuid, $2::uuid, 'TERMS', 'v1', now(), now())")
        .bind(ids::new_string()).bind(&u).execute(db.pool()).await.unwrap();
    let x = PgDataExports;
    let ids_ = x.identities_of(db.conn(), &u).await.unwrap();
    assert_eq!((ids_.len(), ids_[0].provider.as_str()), (1, "EMAIL"));
    let cons = x.consents_of(db.conn(), &u).await.unwrap();
    assert_eq!(
        (
            cons.len(),
            cons[0].document.as_str(),
            cons[0].version.as_str()
        ),
        (1, "TERMS", "v1")
    );
}
