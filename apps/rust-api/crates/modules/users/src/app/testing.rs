//! The `UseCases` harness of the unit tests, same pattern as the auth harness: in-memory
//! fakes for the repository and the consumer traits, a fixed clock and a lazy pool that is never
//! queried (fakes ignore `Conn`). A test that needs a transaction runs against Postgres instead.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use rb_infra_cache::Cache;
use rb_infra_cache::memory::MemoryCache;
use rb_infra_mailer::{Renderer, TemplatedMailer};
use rb_infra_observability::NoopAnalytics;
use rb_infra_queue::{BoxFuture, EnqueueOptions, Queue, QueueError};
use rb_infra_ratelimit::FixedWindow;
use rb_kernel_core::AppError;
pub use rb_kernel_core::Clock;
use rb_kernel_core::enums::{FacebookTokenKind, Locale};
use rb_kernel_db::{Conn, Db, DbError, DbOptions};
use rb_kernel_http::Guards;
use rb_kernel_testkit::{CaptureMailer, MemoryStore};
use rb_mod_auth_port::{
    AuthPayload, ClientMeta, DeviceInput, OtpChallenge, ParsedPhone, UserIdentity, UserSession,
    VerifiedIdentity,
};
use rb_mod_users_port::AuthMember;
use rb_mod_users_port::notifications::{MailAudienceMember, MailAudienceQuery, MailMember};
use serde_json::Value;

use super::exports::{ExportConsent, ExportIdentity};
use super::*;
use crate::domain::User;

/// A clock that only moves when the test says so.
pub struct FixedClock(pub Mutex<DateTime<Utc>>);

impl FixedClock {
    pub fn at_noon() -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            Utc.with_ymd_and_hms(2026, 11, 8, 12, 0, 0).unwrap(),
        )))
    }
    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += chrono::Duration::from_std(by).unwrap();
    }
}

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// An ACTIVE, named, onboarded member; tests change the fields they care about.
pub fn user(id: &str) -> User {
    let at = Utc.with_ymd_and_hms(2026, 11, 1, 9, 0, 0).unwrap();
    User {
        id: id.to_owned(),
        email: format!("{id}@example.test"),
        phone: None,
        name: None,
        status: "ACTIVE".into(),
        suspended_until: None,
        first_name: Some("Lan".into()),
        last_active_at: None,
        time_zone: "UTC".into(),
        locale: "en".into(),
        onboarding_completed_at: Some(at),
        deleted_at: None,
        purge_after: None,
        purged_at: None,
        deletion_reason: None,
        status_before_deletion: None,
        created_at: at,
        updated_at: at,
    }
}

/// `users` in memory; the methods no unit test reaches are a test bug when called.
#[derive(Default)]
pub struct FakeRepo {
    pub users: Mutex<Vec<User>>,
    pub overdue: Mutex<Vec<(String, DateTime<Utc>)>>,
    pub overdue_asked: Mutex<Vec<(DateTime<Utc>, i64)>>,
    pub directory_queries: Mutex<Vec<DirectoryQuery>>,
    /// The ids `email_taken` answers true for.
    pub taken_emails: Mutex<HashSet<String>>,
}

impl FakeRepo {
    pub fn put(&self, u: User) {
        self.users.lock().unwrap().push(u);
    }
    pub fn get(&self, id: &str) -> User {
        self.users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
            .unwrap()
    }
}

#[async_trait]
impl Repository for FakeRepo {
    async fn find_user(&self, _: Conn<'_>, id: &str) -> Result<Option<User>, DbError> {
        Ok(self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned())
    }
    async fn find_users(&self, _: Conn<'_>, _: &[String]) -> Result<Vec<User>, DbError> {
        unimplemented!("find_users")
    }
    async fn mail_members(&self, _: Conn<'_>, _: &[String]) -> Result<Vec<MailMember>, DbError> {
        unimplemented!("mail_members")
    }
    async fn mail_member_id_by_email(
        &self,
        _: Conn<'_>,
        _: &str,
    ) -> Result<Option<String>, DbError> {
        unimplemented!("mail_member_id_by_email")
    }
    async fn mail_audience(
        &self,
        _: Conn<'_>,
        _: &MailAudienceQuery,
        _: &str,
        _: i64,
    ) -> Result<Vec<MailAudienceMember>, DbError> {
        unimplemented!("mail_audience")
    }
    async fn set_first_name(
        &self,
        _: Conn<'_>,
        id: &str,
        first_name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        for u in self.users.lock().unwrap().iter_mut().filter(|u| u.id == id) {
            u.first_name = Some(first_name.to_owned());
            u.updated_at = now;
        }
        Ok(())
    }
    async fn email_taken(&self, _: Conn<'_>, user_id: &str, email: &str) -> Result<bool, DbError> {
        let _ = user_id;
        Ok(self.taken_emails.lock().unwrap().contains(email))
    }
    async fn set_email(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<(), DbError> {
        unimplemented!("set_email")
    }
    async fn set_phone(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<(), DbError> {
        unimplemented!("set_phone")
    }
    async fn set_contact_after_unlink(
        &self,
        _: Conn<'_>,
        _: &str,
        _: Option<&str>,
        _: bool,
        _: DateTime<Utc>,
    ) -> Result<(), DbError> {
        unimplemented!("set_contact_after_unlink")
    }
    async fn set_locale(
        &self,
        _: Conn<'_>,
        id: &str,
        locale: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        for u in self.users.lock().unwrap().iter_mut().filter(|u| u.id == id) {
            u.locale = locale.to_owned();
            u.updated_at = now;
        }
        Ok(())
    }
    async fn complete_onboarding(
        &self,
        _: Conn<'_>,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        unimplemented!("complete_onboarding")
    }
    async fn list_directory(&self, _: Conn<'_>, q: &DirectoryQuery) -> Result<Vec<User>, DbError> {
        self.directory_queries.lock().unwrap().push(q.clone());
        let mut v: Vec<User> = self
            .users
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.status == "ACTIVE" && u.id != q.viewer_id)
            .filter(|u| match &q.after {
                Some((at, id)) => (u.created_at, &u.id) < (*at, id),
                None => true,
            })
            .cloned()
            .collect();
        v.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        v.truncate(usize::try_from(q.limit).unwrap());
        Ok(v)
    }
    async fn search_users(&self, _: Conn<'_>, _: &AdminUserQuery) -> Result<Vec<User>, DbError> {
        unimplemented!("search_users")
    }
    async fn create_auth_member(&self, _: Conn<'_>, _: &AuthMember) -> Result<(), DbError> {
        unimplemented!("create_auth_member")
    }
    async fn set_auth_member_name(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<(), DbError> {
        unimplemented!("set_auth_member_name")
    }
    async fn touch_last_active(
        &self,
        _: Conn<'_>,
        _: &str,
        _: DateTime<Utc>,
        _: Duration,
    ) -> Result<(), DbError> {
        unimplemented!("touch_last_active")
    }
    async fn mark_deleted(
        &self,
        _: Conn<'_>,
        _: &str,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
        _: Option<&str>,
    ) -> Result<bool, DbError> {
        unimplemented!("mark_deleted")
    }
    async fn restore(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        unimplemented!("restore")
    }
    async fn overdue_purges(
        &self,
        _: Conn<'_>,
        before: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<(String, DateTime<Utc>)>, DbError> {
        self.overdue_asked.lock().unwrap().push((before, limit));
        let mut v: Vec<_> = self
            .overdue
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, at)| *at < before)
            .cloned()
            .collect();
        v.sort_by_key(|(_, at)| *at);
        v.truncate(usize::try_from(limit).unwrap());
        Ok(v)
    }
    async fn export_storage_keys(&self, _: Conn<'_>, _: &str) -> Result<Vec<String>, DbError> {
        unimplemented!("export_storage_keys")
    }
    async fn purge_user(&self, _: Conn<'_>, _: &str, _: DateTime<Utc>) -> Result<(), DbError> {
        unimplemented!("purge_user")
    }
}

/// `data_exports` in memory.
#[derive(Default)]
pub struct FakeExports {
    pub rows: Mutex<Vec<DataExport>>,
    pub expired: Mutex<Vec<String>>,
}

#[async_trait]
impl DataExportRepository for FakeExports {
    async fn latest_export(
        &self,
        _: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.user_id == user_id)
            .max_by_key(|r| r.requested_at)
            .cloned())
    }
    async fn latest_counted_export(
        &self,
        _: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.user_id == user_id && r.status != "FAILED")
            .max_by_key(|r| r.requested_at)
            .cloned())
    }
    async fn create_export(
        &self,
        _: Conn<'_>,
        id: &str,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        self.rows.lock().unwrap().push(DataExport {
            id: id.to_owned(),
            user_id: user_id.to_owned(),
            status: "PENDING".into(),
            requested_at: now,
            ready_at: None,
            expires_at: None,
            storage_key: None,
        });
        Ok(())
    }
    async fn find_export(&self, _: Conn<'_>, id: &str) -> Result<Option<DataExport>, DbError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.id == id)
            .cloned())
    }
    async fn mark_export_ready(
        &self,
        _: Conn<'_>,
        _: &str,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
        _: &str,
        _: &str,
        _: i32,
    ) -> Result<(), DbError> {
        unimplemented!("mark_export_ready")
    }
    async fn mark_export_failed(&self, _: Conn<'_>, _: &str) -> Result<(), DbError> {
        unimplemented!("mark_export_failed")
    }
    async fn due_exports(
        &self,
        _: Conn<'_>,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<DataExport>, DbError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.status == "READY" && r.expires_at.is_some_and(|t| t <= now))
            .take(usize::try_from(limit).unwrap())
            .cloned()
            .collect())
    }
    async fn mark_export_expired(&self, _: Conn<'_>, id: &str) -> Result<(), DbError> {
        for r in self.rows.lock().unwrap().iter_mut().filter(|r| r.id == id) {
            r.status = "EXPIRED".into();
            r.storage_key = None;
        }
        self.expired.lock().unwrap().push(id.to_owned());
        Ok(())
    }
    async fn identities_of(&self, _: Conn<'_>, _: &str) -> Result<Vec<ExportIdentity>, DbError> {
        unimplemented!("identities_of")
    }
    async fn consents_of(&self, _: Conn<'_>, _: &str) -> Result<Vec<ExportConsent>, DbError> {
        unimplemented!("consents_of")
    }
}

/// One enqueued job.
#[derive(Debug, Clone)]
pub struct Enqueued {
    pub name: String,
    pub payload: Value,
    pub delay: Option<Duration>,
    pub dedupe_id: Option<String>,
}

/// A queue that records what was enqueued.
#[derive(Default)]
pub struct RecordingQueue {
    pub jobs: Mutex<Vec<Enqueued>>,
}

impl Queue for RecordingQueue {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        let id = opts.dedupe_id.clone().unwrap_or_else(|| "job".into());
        self.jobs.lock().unwrap().push(Enqueued {
            name: name.to_owned(),
            payload,
            delay: opts.delay,
            dedupe_id: opts.dedupe_id,
        });
        Box::pin(std::future::ready(Ok(id)))
    }
    fn cancel<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

struct NoEvents;
impl rb_infra_events::Publisher for NoEvents {
    fn publish<'a, 'c>(
        &'a self,
        _: &'a mut rb_kernel_db::Tx<'c>,
        _: &'a str,
        _: Value,
    ) -> BoxFuture<'a, Result<(), rb_infra_events::EventsError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The auth module as the users module sees it: identities, challenges, all in memory.
#[derive(Default)]
pub struct FakeAccounts {
    /// Addresses and numbers held by another member's identity.
    pub taken_emails: Mutex<HashSet<String>>,
    pub taken_phones: Mutex<HashSet<String>>,
    pub identities: Mutex<Vec<UserIdentity>>,
    pub verified: Mutex<Option<VerifiedIdentity>>,
    pub otp_requests: Mutex<Vec<(String, Locale)>>,
    pub parsed: Mutex<Vec<(String, String)>>,
    pub apple_grants_stored: Mutex<Vec<(String, String, String)>>,
    pub revoked_grants: Mutex<Vec<(String, String)>>,
    pub fail_revoke: AtomicBool,
    pub resend_at: Mutex<Option<DateTime<Utc>>>,
    /// Postgres suites: restore token -> member id, redeemed once.
    pub restore_tokens: Mutex<HashMap<String, String>>,
    pub revoked_sessions: Mutex<Vec<String>>,
    pub started_sessions: Mutex<Vec<String>>,
    pub apple_grant: Mutex<Option<AppleGrant>>,
    pub purged_members: Mutex<Vec<String>>,
    /// What `verify_email_otp` / `verify_phone_otp` answer.
    pub otp_email: Mutex<Option<String>>,
    pub otp_phone: Mutex<Option<String>>,
    /// The identity address / number the upsert replaced.
    pub previous_email: Mutex<String>,
    pub previous_phone: Mutex<String>,
    pub email_identity_calls: Mutex<Vec<(String, String)>>,
    pub phone_identity_calls: Mutex<Vec<(String, String)>>,
    pub identity_locks: Mutex<Vec<String>>,
    pub deleted_identities: Mutex<Vec<String>>,
    pub phone_notices: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl Accounts for FakeAccounts {
    async fn revoke_all_sessions(&self, user_id: &str) -> Result<(), AppError> {
        self.revoked_sessions
            .lock()
            .unwrap()
            .push(user_id.to_owned());
        Ok(())
    }
    async fn redeem_restore_token(&self, token: &str) -> Result<Option<String>, AppError> {
        Ok(self.restore_tokens.lock().unwrap().remove(token))
    }
    async fn start_session(
        &self,
        user_id: &str,
        _: &DeviceInput,
        _: &ClientMeta,
    ) -> Result<AuthPayload, AppError> {
        self.started_sessions
            .lock()
            .unwrap()
            .push(user_id.to_owned());
        Ok(AuthPayload {
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            access_token_expires_at: Utc.with_ymd_and_hms(2026, 11, 8, 12, 15, 0).unwrap(),
            user: rb_mod_auth_port::AuthUser {
                id: user_id.to_owned(),
                email: None,
                name: None,
                status: "ACTIVE".into(),
            },
            is_new_user: false,
            needs_consent: false,
        })
    }
    async fn apple_grant_of(&self, _: &str) -> Result<Option<AppleGrant>, AppError> {
        Ok(self.apple_grant.lock().unwrap().clone())
    }
    async fn revoke_apple_grant(&self, enc: &str, client_id: &str) -> Result<(), AppError> {
        self.revoked_grants
            .lock()
            .unwrap()
            .push((enc.to_owned(), client_id.to_owned()));
        if self.fail_revoke.load(Ordering::SeqCst) {
            return Err(AppError::internal("apple down"));
        }
        Ok(())
    }
    async fn purge_member(&self, _: Conn<'_>, id: &str) -> Result<(), AppError> {
        self.purged_members.lock().unwrap().push(id.to_owned());
        Ok(())
    }
    async fn verify_google(&self, _: &str) -> Result<VerifiedIdentity, AppError> {
        Ok(self.verified.lock().unwrap().clone().unwrap())
    }
    async fn verify_apple(&self, _: &str, _: &str) -> Result<VerifiedIdentity, AppError> {
        Ok(self.verified.lock().unwrap().clone().unwrap())
    }
    async fn verify_facebook(
        &self,
        _: &str,
        _: FacebookTokenKind,
        _: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        Ok(self.verified.lock().unwrap().clone().unwrap())
    }
    async fn store_apple_grant(&self, subject: &str, code: &str, client_id: &str) {
        self.apple_grants_stored.lock().unwrap().push((
            subject.to_owned(),
            code.to_owned(),
            client_id.to_owned(),
        ));
    }
    async fn request_email_otp(
        &self,
        email: &str,
        locale: Locale,
        _: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.otp_requests
            .lock()
            .unwrap()
            .push((email.to_owned(), locale));
        Ok(OtpChallenge {
            challenge_id: "chal-1".into(),
            resend_available_at: self.resend_at.lock().unwrap().unwrap(),
        })
    }
    async fn verify_email_otp(&self, _: &str, _: &str) -> Result<String, AppError> {
        Ok(self.otp_email.lock().unwrap().clone().unwrap())
    }
    fn parse_phone(&self, raw: &str, country: &str) -> Result<ParsedPhone, AppError> {
        self.parsed
            .lock()
            .unwrap()
            .push((raw.to_owned(), country.to_owned()));
        Ok(ParsedPhone {
            e164: "+84912345678".into(),
            country: country.to_owned(),
            prefix: "849123".into(),
        })
    }
    async fn request_phone_otp(
        &self,
        phone: &ParsedPhone,
        locale: Locale,
        _: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.otp_requests
            .lock()
            .unwrap()
            .push((phone.e164.clone(), locale));
        Ok(OtpChallenge {
            challenge_id: "chal-2".into(),
            resend_available_at: self.resend_at.lock().unwrap().unwrap(),
        })
    }
    async fn verify_phone_otp(&self, _: &str, _: &str) -> Result<String, AppError> {
        Ok(self.otp_phone.lock().unwrap().clone().unwrap())
    }
    async fn send_phone_changed_notice(&self, previous: &str, new: &str, _: Locale) {
        self.phone_notices
            .lock()
            .unwrap()
            .push((previous.to_owned(), new.to_owned()));
    }
    async fn identities(&self, _: Conn<'_>, user_id: &str) -> Result<Vec<UserIdentity>, AppError> {
        let mut v: Vec<_> = self
            .identities
            .lock()
            .unwrap()
            .iter()
            .filter(|i| i.user_id == user_id)
            .cloned()
            .collect();
        v.sort_by_key(|i| i.created_at);
        Ok(v)
    }
    async fn user_ids_by_subject(&self, _: Conn<'_>, _: &str) -> Result<Vec<String>, AppError> {
        Ok(Vec::new())
    }
    async fn active_sessions(&self, _: Conn<'_>, _: &str) -> Result<Vec<UserSession>, AppError> {
        unimplemented!("active_sessions")
    }
    async fn identity_by_subject(
        &self,
        _: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<UserIdentity>, AppError> {
        Ok(self
            .identities
            .lock()
            .unwrap()
            .iter()
            .find(|i| i.provider == provider && i.provider_user_id == subject)
            .cloned())
    }
    async fn create_identity(&self, _: Conn<'_>, identity: UserIdentity) -> Result<(), AppError> {
        self.identities.lock().unwrap().push(identity);
        Ok(())
    }
    async fn lock_identities(&self, _: Conn<'_>, user_id: &str) -> Result<(), AppError> {
        self.identity_locks.lock().unwrap().push(user_id.to_owned());
        Ok(())
    }
    async fn delete_identity(&self, _: Conn<'_>, id: &str) -> Result<(), AppError> {
        self.deleted_identities.lock().unwrap().push(id.to_owned());
        self.identities.lock().unwrap().retain(|i| i.id != id);
        Ok(())
    }
    async fn set_email_identity(
        &self,
        _: Conn<'_>,
        user_id: &str,
        email: &str,
        _: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.email_identity_calls
            .lock()
            .unwrap()
            .push((user_id.to_owned(), email.to_owned()));
        Ok(self.previous_email.lock().unwrap().clone())
    }
    async fn set_phone_identity(
        &self,
        _: Conn<'_>,
        user_id: &str,
        phone: &str,
        _: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.phone_identity_calls
            .lock()
            .unwrap()
            .push((user_id.to_owned(), phone.to_owned()));
        Ok(self.previous_phone.lock().unwrap().clone())
    }
    async fn email_taken(&self, _: Conn<'_>, _: &str, email: &str) -> Result<bool, AppError> {
        Ok(self.taken_emails.lock().unwrap().contains(email))
    }
    async fn phone_taken(&self, _: Conn<'_>, _: &str, phone: &str) -> Result<bool, AppError> {
        Ok(self.taken_phones.lock().unwrap().contains(phone))
    }
}

/// The consent answer the test sets.
pub struct FakeConsent(pub AtomicBool);

#[async_trait]
impl ConsentCheck for FakeConsent {
    async fn has_current_consent(&self, _: &str) -> Result<bool, AppError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

/// A folder with a manifest of the two templates the suites mail, so `CaptureMailer` sees them.
fn mail_fixture() -> std::path::PathBuf {
    // Written once: parallel tests rewriting the files would let one read a half-written file.
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(write_mail_fixture).clone()
}

fn write_mail_fixture() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rb-users-mail-{}", std::process::id()));
    let t = dir.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"email-changed-notice":{"dir":"t","dims":["locale"],"keys":["locale"]},
            "data-export-ready":{"dir":"t","dims":["locale"],"keys":["locale","downloadUrl","expiresAt"]}}"#,
    )
    .unwrap();
    for l in ["en", "vi"] {
        std::fs::write(t.join(format!("{l}.html")), "<p>{{.downloadUrl}}</p>").unwrap();
        std::fs::write(t.join(format!("{l}.txt")), "{{.downloadUrl}}").unwrap();
        std::fs::write(t.join(format!("{l}_subject.txt")), "subject").unwrap();
    }
    dir
}

/// The `users.*` outbox rows of `user_id` on `topic`.
pub async fn outbox_count(db: &Db, topic: &str, user_id: &str) -> i64 {
    rb_kernel_testkit::fetch_i64(
        db,
        "SELECT count(*) FROM outbox_events WHERE topic = $1 AND payload->>'userId' = $2",
        &[topic.into(), user_id.into()],
    )
    .await
}

/// A member row in `status` that finished onboarding, named, so restores come back ACTIVE.
pub async fn seed_member(db: &Db, status: &str) -> String {
    let id = rb_kernel_testkit::seed_user_with(db, &rb_kernel_testkit::email("pg"), status).await;
    rb_kernel_testkit::exec(
        db,
        "UPDATE users SET first_name = 'Lan', onboarding_completed_at = now() WHERE id = $1::uuid",
        &[(&id).into()],
    )
    .await;
    id
}

/// The use cases and the fakes a test reads back.
pub struct Harness {
    pub cases: Arc<UseCases>,
    pub repo: Arc<FakeRepo>,
    pub exports: Arc<FakeExports>,
    pub accounts: Arc<FakeAccounts>,
    pub consent: Arc<FakeConsent>,
    pub clock: Arc<FixedClock>,
    pub cache: Arc<MemoryCache>,
    pub queue: Arc<RecordingQueue>,
    pub storage: Arc<MemoryStore>,
    pub mail: Arc<CaptureMailer>,
}

impl Harness {
    pub fn new() -> Self {
        let db = Db::connect_lazy(&DbOptions::new("postgres://u:p@127.0.0.1:1/none")).unwrap();
        Self::build(db, None)
    }

    /// The use cases on the Postgres of `TEST_DATABASE_URL` (`PgStore`, `PgDataExports`, the
    /// Postgres outbox); the auth module, queue, storage and mail stay fakes. `None` when the
    /// variable is not set (the test returns, as the testkit suites do).
    pub fn pg() -> Option<(Self, Db)> {
        let db = rb_kernel_testkit::db()?;
        Some((Self::build(db.clone(), Some(db.clone())), db))
    }

    fn build(db: Db, pg: Option<Db>) -> Self {
        let repo = Arc::new(FakeRepo::default());
        let exports = Arc::new(FakeExports::default());
        let accounts = Arc::new(FakeAccounts::default());
        *accounts.resend_at.lock().unwrap() =
            Some(Utc.with_ymd_and_hms(2026, 11, 8, 12, 1, 0).unwrap());
        let consent = Arc::new(FakeConsent(AtomicBool::new(true)));
        let clock = FixedClock::at_noon();
        let cache = Arc::new(MemoryCache::new(1000));
        let queue = Arc::new(RecordingQueue::default());
        let storage = Arc::new(MemoryStore::new());
        let mail = Arc::new(CaptureMailer::new());
        let cache_dyn: Arc<dyn Cache> = cache.clone();
        let (repo_dyn, exports_dyn, events): (
            Arc<dyn Repository>,
            Arc<dyn DataExportRepository>,
            Arc<dyn rb_infra_events::Publisher>,
        ) = match &pg {
            Some(db) => (
                Arc::new(crate::infra::PgStore),
                Arc::new(crate::infra::PgDataExports),
                Arc::new(rb_infra_events::PostgresOutbox::new(
                    db.clone(),
                    queue.clone(),
                )),
            ),
            None => (repo.clone(), exports.clone(), Arc::new(NoEvents)),
        };
        let cases = Arc::new(UseCases::new(Components {
            repo: repo_dyn,
            db,
            clock: clock.clone(),
            jobs: queue.clone(),
            limiter: Arc::new(FixedWindow::new(cache_dyn.clone(), "rl")),
            storage: storage.clone(),
            events,
            analytics: Arc::new(NoopAnalytics),
            guards: Arc::new(Guards::new()),
            consumers: Consumers {
                accounts: accounts.clone(),
                consent: consent.clone(),
            },
            exports_repo: exports_dyn,
            mail: Arc::new(TemplatedMailer::new(
                Renderer::new(if pg.is_some() {
                    mail_fixture()
                } else {
                    std::path::PathBuf::from("/nonexistent")
                }),
                mail.clone(),
            )),
            cache: cache_dyn,
            public_web_url: "https://app.example.test".into(),
        }));
        Self {
            cases,
            repo,
            exports,
            accounts,
            consent,
            clock,
            cache,
            queue,
            storage,
            mail,
        }
    }

    /// A harness holding one ACTIVE member `id`.
    pub fn with_user(id: &str) -> Self {
        let h = Self::new();
        h.repo.put(user(id));
        h
    }
}
