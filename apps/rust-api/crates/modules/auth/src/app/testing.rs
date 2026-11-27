//! The `UseCases` harness of the unit tests: in-memory fakes for the repository and the
//! consumer traits, a fixed clock and a lazy pool that is never queried (fakes ignore `Conn`).
//! A test that needs a transaction runs against Postgres in `crates/app/tests` instead.
#![allow(dead_code)]

use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use rb_infra_cache::Cache;
use rb_infra_cache::memory::MemoryCache;
use rb_infra_mailer::{Renderer, TemplatedMailer};
use rb_infra_observability::NoopAnalytics;
use rb_infra_queue::{BoxFuture, EnqueueOptions, Queue, QueueError};
use rb_infra_ratelimit::FixedWindow;
use rb_infra_security::JwtProvider;
use rb_infra_sms::{Sender, SmsError};
use rb_kernel_core::{AppError, Clock};
use rb_kernel_db::{Conn, Db, DbError, DbOptions};
use rb_kernel_http::Guards;
use rb_kernel_testkit::CaptureMailer;
use rb_mod_auth_port::VerifiedIdentity;
use rb_mod_users_port::{AuthMember, CreateAuthMemberError};

use super::*;
use crate::domain::{Consent, Identity, Session};
use rb_mod_auth_port::{ClientMeta, DeviceInput};

/// A clock that only moves when the test says so.
pub struct FixedClock(pub Mutex<DateTime<Utc>>);

impl FixedClock {
    pub fn at_noon() -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            Utc.with_ymd_and_hms(2026, 11, 8, 12, 0, 0).unwrap(),
        )))
    }
    pub fn advance(&self, by: Duration) {
        let mut t = self.0.lock().unwrap();
        *t += chrono::Duration::from_std(by).unwrap();
    }
}

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// `sessions` and `consents` in memory; every other method is a test bug when reached.
#[derive(Default)]
pub struct FakeRepo {
    pub sessions: Mutex<Vec<Session>>,
    pub consents: Mutex<Vec<Consent>>,
    pub consent_reads: Mutex<usize>,
    pub identities: Mutex<Vec<Identity>>,
}

#[async_trait]
impl Repository for FakeRepo {
    async fn create_session(
        &self,
        _: Conn<'_>,
        row: &Session,
        max: usize,
    ) -> Result<Vec<String>, DbError> {
        let mut all = self.sessions.lock().unwrap();
        all.push(row.clone());
        // the oldest live sessions over `max` are revoked
        let mut live: Vec<usize> = (0..all.len())
            .filter(|&i| all[i].user_id == row.user_id && all[i].revoked_at.is_none())
            .collect();
        live.sort_by_key(|&i| all[i].last_used_at);
        let mut dropped = vec![];
        while live.len() > max {
            let i = live.remove(0);
            all[i].revoked_at = Some(row.created_at);
            dropped.push(all[i].id.clone());
        }
        Ok(dropped)
    }
    async fn find_session(&self, _: Conn<'_>, id: &str) -> Result<Option<Session>, DbError> {
        Ok(self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned())
    }
    async fn find_session_by_refresh_hash(
        &self,
        _: Conn<'_>,
        hash: &str,
    ) -> Result<Option<Session>, DbError> {
        Ok(self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| {
                s.refresh_token_hash == hash
                    || s.previous_refresh_token_hash.as_deref() == Some(hash)
            })
            .cloned())
    }
    async fn find_live_session(
        &self,
        _: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Session>, DbError> {
        Ok(self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id && s.revoked_at.is_none() && s.expires_at > now)
            .cloned())
    }
    async fn rotate_session(
        &self,
        _: Conn<'_>,
        row: &Session,
        old_hash: &str,
    ) -> Result<bool, DbError> {
        let mut all = self.sessions.lock().unwrap();
        let Some(s) = all
            .iter_mut()
            .find(|s| s.id == row.id && s.refresh_token_hash == old_hash)
        else {
            return Ok(false);
        };
        let mut next = row.clone();
        next.previous_refresh_token_hash = Some(old_hash.to_owned());
        *s = next;
        Ok(true)
    }
    async fn revoke_session(
        &self,
        _: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        for s in self.sessions.lock().unwrap().iter_mut() {
            if s.id == id && s.revoked_at.is_none() {
                s.revoked_at = Some(now);
            }
        }
        Ok(())
    }
    async fn revoke_own_session(
        &self,
        _: Conn<'_>,
        user_id: &str,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        for s in self.sessions.lock().unwrap().iter_mut() {
            if s.id == id && s.user_id == user_id && s.revoked_at.is_none() {
                s.revoked_at = Some(now);
                return Ok(true);
            }
        }
        Ok(false)
    }
    async fn revoke_all_sessions(
        &self,
        _: Conn<'_>,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, DbError> {
        let mut out = vec![];
        for s in self.sessions.lock().unwrap().iter_mut() {
            if s.user_id == user_id && s.revoked_at.is_none() {
                s.revoked_at = Some(now);
                out.push(s.id.clone());
            }
        }
        Ok(out)
    }
    async fn list_active_sessions(
        &self,
        _: Conn<'_>,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<Session>, DbError> {
        let mut v: Vec<Session> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.user_id == user_id && s.revoked_at.is_none() && s.expires_at > now)
            .cloned()
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.last_used_at));
        Ok(v)
    }
    async fn has_consent(
        &self,
        _: Conn<'_>,
        user_id: &str,
        document: &str,
        version: &str,
    ) -> Result<bool, DbError> {
        *self.consent_reads.lock().unwrap() += 1;
        Ok(self
            .consents
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.user_id == user_id && c.document == document && c.version == version))
    }
    async fn create_consents(&self, _: Conn<'_>, rows: &[Consent]) -> Result<(), DbError> {
        self.consents.lock().unwrap().extend_from_slice(rows);
        Ok(())
    }
    async fn shares_device(&self, _: Conn<'_>, _: &str, _: &str) -> Result<bool, DbError> {
        unimplemented!()
    }
    async fn user_ids_by_subject(&self, _: Conn<'_>, _: &str) -> Result<Vec<String>, DbError> {
        unimplemented!()
    }
    async fn find_identity(
        &self,
        _: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<Identity>, DbError> {
        Ok(self
            .identities
            .lock()
            .unwrap()
            .iter()
            .find(|i| i.provider == provider && i.provider_user_id == subject)
            .cloned())
    }
    async fn find_identity_by_verified_email(
        &self,
        _: Conn<'_>,
        email: &str,
    ) -> Result<Option<Identity>, DbError> {
        Ok(self
            .identities
            .lock()
            .unwrap()
            .iter()
            .find(|i| i.email_verified && i.email.as_deref() == Some(email))
            .cloned())
    }
    async fn create_identity(&self, _: Conn<'_>, row: &Identity) -> Result<(), DbError> {
        self.identities.lock().unwrap().push(row.clone());
        Ok(())
    }
    async fn list_identities(&self, _: Conn<'_>, _: &str) -> Result<Vec<Identity>, DbError> {
        unimplemented!()
    }
    async fn lock_identities(&self, _: Conn<'_>, _: &str) -> Result<(), DbError> {
        unimplemented!()
    }
    async fn delete_identity(&self, _: Conn<'_>, _: &str) -> Result<(), DbError> {
        unimplemented!()
    }
    async fn set_email_identity(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<String, DbError> {
        unimplemented!()
    }
    async fn set_phone_identity(
        &self,
        _: Conn<'_>,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<String, DbError> {
        unimplemented!()
    }
    async fn email_taken(&self, _: Conn<'_>, _: &str, _: &str) -> Result<bool, DbError> {
        unimplemented!()
    }
    async fn phone_taken(&self, _: Conn<'_>, _: &str, _: &str) -> Result<bool, DbError> {
        unimplemented!()
    }
    async fn apple_grant_of(
        &self,
        _: Conn<'_>,
        _: &str,
    ) -> Result<Option<(String, String)>, DbError> {
        unimplemented!()
    }
    async fn purge_member(&self, _: Conn<'_>, _: &str) -> Result<(), DbError> {
        unimplemented!()
    }
}

/// The current legal versions, changeable by the test.
pub struct FakeLegal(pub Mutex<LegalVersions>);

#[async_trait]
impl Legal for FakeLegal {
    async fn consent_versions(&self) -> Result<LegalVersions, AppError> {
        Ok(self.0.lock().unwrap().clone())
    }
}

/// Members in memory. `conflicts` makes the next creates fail as a lost race, after the winner
/// (`winner`) is inserted; `touch_fail` makes the last-active stamp fail.
#[derive(Default)]
pub struct FakeMembers {
    pub rows: Mutex<Vec<AuthMember>>,
    pub winner: Mutex<Option<AuthMember>>,
    pub conflicts: std::sync::atomic::AtomicUsize,
    pub creates: std::sync::atomic::AtomicUsize,
    pub touched: Mutex<Vec<String>>,
    pub touch_fail: std::sync::atomic::AtomicBool,
}

impl FakeMembers {
    pub fn put(&self, m: AuthMember) {
        self.rows.lock().unwrap().push(m);
    }
}

#[async_trait]
impl Members for FakeMembers {
    async fn find(&self, _: Conn<'_>, id: &str) -> Result<Option<AuthMember>, AppError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.id == id)
            .cloned())
    }
    async fn create(&self, _: Conn<'_>, m: &AuthMember) -> Result<(), CreateAuthMemberError> {
        use std::sync::atomic::Ordering::SeqCst;
        self.creates.fetch_add(1, SeqCst);
        if self.conflicts.load(SeqCst) > 0 {
            self.conflicts.fetch_sub(1, SeqCst);
            if let Some(w) = self.winner.lock().unwrap().take() {
                self.rows.lock().unwrap().push(w);
            }
            return Err(CreateAuthMemberError::Conflict);
        }
        self.rows.lock().unwrap().push(m.clone());
        Ok(())
    }
    async fn set_name(&self, _: Conn<'_>, id: &str, name: &str) -> Result<(), AppError> {
        for m in self.rows.lock().unwrap().iter_mut() {
            if m.id == id {
                m.name = Some(name.to_owned());
            }
        }
        Ok(())
    }
    async fn touch_last_active(&self, _: Conn<'_>, id: &str, _: Duration) -> Result<(), AppError> {
        if self.touch_fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::internal("touch failed"));
        }
        self.touched.lock().unwrap().push(id.to_owned());
        Ok(())
    }
}

/// Events published inside a transaction; kept only when it commits (like the outbox).
#[derive(Default)]
pub struct FakeEvents(pub Arc<Mutex<Vec<(String, serde_json::Value)>>>);

impl FakeEvents {
    pub fn topics(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().map(|e| e.0.clone()).collect()
    }
}

impl rb_infra_events::Publisher for FakeEvents {
    fn publish<'a, 'c>(
        &'a self,
        tx: &'a mut rb_kernel_db::Tx<'c>,
        topic: &'a str,
        payload: serde_json::Value,
    ) -> rb_infra_queue::BoxFuture<'a, Result<(), rb_infra_events::EventsError>> {
        let sink = self.0.clone();
        let topic = topic.to_owned();
        tx.after_commit(async move { sink.lock().unwrap().push((topic, payload)) });
        Box::pin(std::future::ready(Ok(())))
    }
}

/// A member row for the tests.
pub fn member(id: &str, email: &str, status: &str) -> AuthMember {
    let now = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
    AuthMember {
        id: id.into(),
        email: email.into(),
        phone: None,
        name: None,
        status: status.into(),
        suspended_until: None,
        deleted_at: None,
        purge_after: None,
        purged_at: None,
        onboarding_completed_at: None,
        created_at: now,
        updated_at: now,
    }
}

/// RS256 keys made once per process with `openssl` (as the booted tests do).
fn keys() -> &'static (String, String) {
    static KEYS: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        use base64::Engine;
        let dir = std::env::temp_dir().join(format!("rb-auth-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("k.pem");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("openssl")
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "openssl {args:?}");
            out.stdout
        };
        let k = key.to_str().unwrap();
        run(&[
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
            k,
        ]);
        let public = run(&["pkey", "-in", k, "-pubout"]);
        let private = std::fs::read(&key).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let b = base64::engine::general_purpose::STANDARD;
        (b.encode(private), b.encode(public))
    })
}

/// Texts kept in order; `fail` makes the next sends fail.
#[derive(Default)]
pub struct CaptureSms {
    pub sent: Mutex<Vec<(String, String)>>,
    pub fail: std::sync::atomic::AtomicBool,
}

impl Sender for CaptureSms {
    fn send<'a>(
        &'a self,
        to: &'a str,
        body: &'a str,
    ) -> rb_infra_sms::BoxFuture<'a, Result<(), SmsError>> {
        let failed = self.fail.load(std::sync::atomic::Ordering::SeqCst);
        if !failed {
            self.sent.lock().unwrap().push((to.into(), body.into()));
        }
        Box::pin(std::future::ready(if failed {
            Err(SmsError::Send("fake sms down".into()))
        } else {
            Ok(())
        }))
    }
}

/// A template folder with `otp-code` (dim locale) written once per process.
fn template_dir() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(write_templates).clone()
}

fn write_templates() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rb-auth-templates-{}", std::process::id()));
    let _ = std::fs::create_dir_all(dir.join("otp"));
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"otp-code":{"dir":"otp","dims":["locale"],"keys":["code","expiresInMinutes","locale"]}}"#,
    )
    .unwrap();
    for loc in ["en", "vi"] {
        let body = "code={{.code}} minutes={{.expiresInMinutes}} locale={{.locale}}";
        std::fs::write(dir.join(format!("otp/{loc}.html")), body).unwrap();
        std::fs::write(dir.join(format!("otp/{loc}.txt")), body).unwrap();
        std::fs::write(
            dir.join(format!("otp/{loc}_subject.txt")),
            format!("subject {loc}"),
        )
        .unwrap();
    }
    dir
}

/// A verifier that answers the identity the test set, or fails.
#[derive(Default)]
pub struct FakeVerifier(pub Mutex<Option<VerifiedIdentity>>);

impl FakeVerifier {
    fn answer(&self) -> Result<VerifiedIdentity, IdpError> {
        self.0
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "verifier refused".into())
    }
}

#[async_trait]
impl IdentityVerifier for FakeVerifier {
    async fn google(&self, _: &str, _: &[String]) -> Result<VerifiedIdentity, IdpError> {
        self.answer()
    }
    async fn apple(&self, _: &str, _: &str, _: &[String]) -> Result<VerifiedIdentity, IdpError> {
        self.answer()
    }
    async fn facebook_limited(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<VerifiedIdentity, IdpError> {
        self.answer()
    }
    async fn facebook_access_token(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<VerifiedIdentity, IdpError> {
        self.answer()
    }
}

/// Apple: the exchange answers `exchanged` (empty = nothing); calls are kept.
#[derive(Default)]
pub struct FakeGrants {
    pub exchanged: Mutex<String>,
    pub exchange_calls: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl AppleGrants for FakeGrants {
    async fn exchange(&self, code: &str, client_id: &str) -> String {
        self.exchange_calls
            .lock()
            .unwrap()
            .push((code.into(), client_id.into()));
        self.exchanged.lock().unwrap().clone()
    }
    async fn revoke(&self, _: &str, _: &str) -> Result<(), IdpError> {
        Ok(())
    }
}

#[derive(Default)]
pub struct FakeGrantStore {
    pub stored: Mutex<Vec<(String, String, String)>>,
    pub fail: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl AppleGrantStore for FakeGrantStore {
    async fn set_apple_grant(
        &self,
        _: Conn<'_>,
        subject: &str,
        enc: &str,
        client_id: &str,
        _: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::infra::db_failure());
        }
        self.stored
            .lock()
            .unwrap()
            .push((subject.into(), enc.into(), client_id.into()));
        Ok(())
    }
}

/// A sign-in context with the current consent pair and one device.
pub fn sign_in_ctx(device_id: &str) -> SignInContext {
    SignInContext {
        consent: Some(LegalVersions {
            terms: "t1".into(),
            privacy: "p1".into(),
        }),
        device: DeviceInput {
            device_id: device_id.into(),
            platform: "ios".into(),
            device_name: None,
            app_version: None,
        },
        meta: ClientMeta {
            ip: "1.1.1.1".into(),
            user_agent: "ua".into(),
        },
    }
}

/// A live session row (refresh token `token`, one day left).
pub fn session_row(h: &Harness, id: &str, user: &str, device: &str, token: &str) -> Session {
    let now = h.clock.now();
    Session {
        id: id.into(),
        user_id: user.into(),
        device_id: device.into(),
        device_name: None,
        platform: "ios".into(),
        app_version: None,
        refresh_token_hash: crate::domain::hash_token(token),
        previous_refresh_token_hash: None,
        expires_at: now + chrono::Duration::days(1),
        last_used_at: now,
        revoked_at: None,
        ip: None,
        user_agent: None,
        created_at: now,
        updated_at: now,
    }
}

/// The use cases and the fakes a test reads back.
pub struct Harness {
    pub cases: Arc<UseCases>,
    pub grants: Arc<FakeGrants>,
    pub grant_store: Arc<FakeGrantStore>,
    pub repo: Arc<FakeRepo>,
    pub clock: Arc<FixedClock>,
    pub cache: Arc<MemoryCache>,
    pub legal: Arc<FakeLegal>,
    pub verifier: Arc<FakeVerifier>,
    pub mail: Arc<CaptureMailer>,
    pub sms: Arc<CaptureSms>,
    pub members: Arc<FakeMembers>,
    pub events: Arc<FakeEvents>,
    pub tokens: Arc<JwtProvider>,
    pub jobs: Arc<OtpQueue>,
}

/// The queue of the harness: records every job; with `inline` on (the default harness) it runs an
/// `auth.otp-mail` job at once, so a test reads the mailed code right after the request.
#[derive(Default)]
pub struct OtpQueue {
    inline: bool,
    cases: OnceLock<Weak<UseCases>>,
    jobs: Mutex<Vec<(String, serde_json::Value)>>,
}

impl OtpQueue {
    /// Takes the recorded jobs of one name.
    pub fn taken(&self, name: &str) -> Vec<serde_json::Value> {
        let mut jobs = self.jobs.lock().unwrap();
        let (hit, rest): (Vec<_>, Vec<_>) = jobs.drain(..).partition(|(n, _)| n == name);
        *jobs = rest;
        hit.into_iter().map(|(_, v)| v).collect()
    }
}

impl Queue for OtpQueue {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        _: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        Box::pin(async move {
            let cases = self.cases.get().and_then(Weak::upgrade);
            if self.inline
                && name == crate::domain::jobs::OTP_MAIL
                && let Some(cases) = cases
            {
                let p = serde_json::from_value(payload)
                    .map_err(|e| QueueError::Payload(e.to_string()))?;
                // a failed send is the queue's to retry: the request already answered
                let _ = cases.run_otp_mail(p).await;
            } else {
                self.jobs.lock().unwrap().push((name.to_owned(), payload));
            }
            Ok(rb_kernel_core::ids::new_string())
        })
    }

    fn cancel<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async { Ok(()) })
    }
}

/// A Postgres for the tests that open a transaction (the fakes ignore it): `TEST_DATABASE_URL`.
/// Without it the test is skipped, as the booted tests are.
pub fn database_url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL")
        .ok()
        .filter(|u| !u.is_empty())
}

impl Harness {
    /// For tests that never open a transaction (the pool is never queried).
    pub fn new() -> Self {
        Self::build(
            IdpSettings::default(),
            vec![],
            "postgres://u:p@127.0.0.1:1/none",
        )
    }

    pub fn with(idp: IdpSettings, allowed_countries: Vec<String>) -> Self {
        Self::build(idp, allowed_countries, "postgres://u:p@127.0.0.1:1/none")
    }

    /// For tests that open a transaction: `None` (skip) without `TEST_DATABASE_URL`.
    pub fn with_db() -> Option<Self> {
        let url = database_url()?;
        Some(Self::build(IdpSettings::default(), vec![], &url))
    }

    /// `with_db` with provider settings; skips (panics) only when called without a database.
    pub fn with_db_and(idp: IdpSettings) -> Self {
        let url = database_url().expect("TEST_DATABASE_URL");
        Self::build(idp, vec![], &url)
    }

    /// Code mails stay in [`Harness::jobs`] until the test runs them.
    pub fn queued() -> Self {
        Self::build_with(
            IdpSettings::default(),
            vec![],
            "postgres://u:p@127.0.0.1:1/none",
            false,
            true,
        )
    }

    /// [`Harness::queued`] with no mail templates at all.
    pub fn queued_without_templates() -> Self {
        Self::build_with(
            IdpSettings::default(),
            vec![],
            "postgres://u:p@127.0.0.1:1/none",
            false,
            false,
        )
    }

    fn build(idp: IdpSettings, allowed_countries: Vec<String>, url: &str) -> Self {
        Self::build_with(idp, allowed_countries, url, true, true)
    }

    fn build_with(
        idp: IdpSettings,
        allowed_countries: Vec<String>,
        url: &str,
        inline: bool,
        templates: bool,
    ) -> Self {
        let repo = Arc::new(FakeRepo::default());
        let clock = FixedClock::at_noon();
        let cache = Arc::new(MemoryCache::new(1000));
        let legal = Arc::new(FakeLegal(Mutex::new(LegalVersions {
            terms: "t1".into(),
            privacy: "p1".into(),
        })));
        let verifier = Arc::new(FakeVerifier::default());
        let mail = Arc::new(CaptureMailer::new());
        let sms = Arc::new(CaptureSms::default());
        let members = Arc::new(FakeMembers::default());
        let events = Arc::new(FakeEvents::default());
        let (private, public) = keys();
        let tokens = Arc::new(JwtProvider::new(private, public).unwrap());
        let mut opts = DbOptions::new(url);
        opts.min_connections = 0;
        opts.max_connections = 4;
        let db = Db::connect_lazy(&opts).unwrap();
        let cache_dyn: Arc<dyn Cache> = cache.clone();
        let grants = Arc::new(FakeGrants::default());
        let grant_store = Arc::new(FakeGrantStore::default());
        let jobs = Arc::new(OtpQueue {
            inline,
            ..OtpQueue::default()
        });
        let cases = UseCases::new(Components {
            repo: repo.clone(),
            db: db.clone(),
            clock: clock.clone(),
            cache: cache_dyn.clone(),
            events: events.clone(),
            limiter: Arc::new(FixedWindow::new(cache_dyn.clone(), "rl")),
            tokens: tokens.clone(),
            guards: Arc::new(Guards::new()),
            mail: Arc::new(TemplatedMailer::new(
                if templates {
                    Renderer::new(template_dir())
                } else {
                    Renderer::new(std::env::temp_dir().join("rb-auth-no-templates"))
                },
                mail.clone(),
            )),
            jobs: jobs.clone(),
            sms: sms.clone(),
            analytics: Arc::new(NoopAnalytics),
            settings: Settings {
                access_ttl: Duration::from_secs(900),
                refresh_ttl: Duration::from_secs(86400),
                max_sessions: 5,
                otp_secret: "secret".into(),
                allowed_countries,
                email_bypass: false,
            },
            consents: Arc::new(ConsentProvider::new(
                repo.clone(),
                db,
                cache_dyn,
                legal.clone(),
            )),
            consumers: Consumers {
                members: members.clone(),
                legal: legal.clone(),
            },
            idp: Idp {
                settings: idp,
                verifier: verifier.clone(),
                grants: grants.clone(),
            },
            grant_store: grant_store.clone(),
        });
        let cases = Arc::new(cases);
        let _ = jobs.cases.set(Arc::downgrade(&cases));
        Self {
            jobs,
            cases,
            grants,
            grant_store,
            repo,
            clock,
            cache,
            legal,
            verifier,
            mail,
            sms,
            members,
            events,
            tokens,
        }
    }
}

impl Harness {
    pub fn accounts(&self) -> AccountsProvider {
        AccountsProvider::new(self.cases.clone())
    }
}

impl Harness {
    /// The six digits of the last mail sent to `to`.
    pub fn mailed_code(&self, to: &str) -> String {
        let m = self.mail.to(to).pop().expect("a mail was sent");
        m.text
            .split("code=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap()
            .to_owned()
    }

    /// Lets `subject` ask for a new code at once.
    pub async fn clear_cooldown(&self, subject: &str) {
        use super::otp::{cooldown_at, cooldown_gate};
        self.cache
            .delete(&[
                cooldown_gate(subject).as_str(),
                cooldown_at(subject).as_str(),
            ])
            .await
            .unwrap();
    }

    /// Waits for work queued with `Tx::after_commit` (it runs on a detached task).
    pub async fn until(&self, what: &str, cond: impl Fn() -> bool) {
        for _ in 0..200 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }
}
