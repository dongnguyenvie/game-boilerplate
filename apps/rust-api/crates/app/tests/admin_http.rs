//! HTTP tests of the 22 admin operations (admin-auth 8, admin-accounts 6, admin-audit 1,
//! admin-metrics 1, admin-users 2, admin-appconfig 4): success shapes, problem codes, the RBAC
//! matrix and the repository effects (sessions revoked in the same transaction, audit columns).
//! Needs a Postgres migrated by `rb_bin_cli migrate` (`TEST_DATABASE_URL`), skipped when unset.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod admin_common;

use admin_common::*;
use serde_json::{Value, json};

macro_rules! app {
    () => {
        match app().await {
            Some(a) => a,
            None => {
                eprintln!("skipped: set TEST_DATABASE_URL (after `rb_bin_cli migrate`)");
                return;
            }
        }
    };
}

async fn audit_of(a: &App, admin: &Staff, query: &str) -> Value {
    let r = a
        .call(
            "GET",
            &format!("/v1/admin/audit-log?{query}"),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    r.body
}

// ---- admin-auth ---------------------------------------------------------------------------

#[tokio::test]
async fn sign_in_enrol_confirm_verify_and_recovery() {
    let a = app!();
    let admin = a.staff("admin").await;
    // a staff account with no authenticator yet: sign-in answers an enrolment challenge
    let fresh = a.staff_with("moderator", false).await;
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&fresh)))
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["totpSetupRequired"], true);
    assert_eq!(r.body["totpRequired"], true);
    assert_eq!(r.body["mustChangePassword"], false);
    let challenge = r.body["challengeId"].as_str().unwrap().to_owned();
    // an enrolment challenge cannot verify; a bogus one is expired
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/setup",
            None,
            body(json!({"challengeId": "nope"})),
        )
        .await;
    assert_eq!(r.status, 401);
    assert_eq!(r.code(), "CHALLENGE_EXPIRED");
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/setup",
            None,
            body(json!({"challengeId": challenge})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let secret = r.body["secret"].as_str().unwrap().to_owned();
    let uri = r.body["otpauthUri"].as_str().unwrap();
    assert!(uri.starts_with("otpauth://totp/"), "{uri}");
    assert!(uri.contains(&format!("secret={secret}")));
    let pending: Option<String> =
        sqlx::query_scalar("SELECT totp_pending_enc FROM admin_accounts WHERE id = $1::uuid")
            .bind(&fresh.id)
            .fetch_one(a.pool())
            .await
            .unwrap();
    let pending = pending.expect("the pending secret is stored");
    assert!(!pending.contains(&secret), "stored encrypted, not raw");
    // a wrong code is refused, the right one enables TOTP with ten recovery codes
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/confirm",
            None,
            body(json!({"challengeId": challenge, "code": "000000"})),
        )
        .await;
    assert_eq!(r.status, 401);
    assert_eq!(r.code(), "INVALID_TOTP");
    let failures: i32 =
        sqlx::query_scalar("SELECT failed_attempts FROM admin_accounts WHERE id = $1::uuid")
            .bind(&fresh.id)
            .fetch_one(a.pool())
            .await
            .unwrap();
    assert_eq!(failures, 1, "a wrong confirm code counts as a failure");
    let code = App::code(&secret, 0);
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/confirm",
            None,
            body(json!({"challengeId": challenge, "code": code})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["recoveryCodes"].as_array().unwrap().len(), 10);
    assert_eq!(r.body["admin"]["role"], "moderator");
    assert_eq!(r.body["admin"]["totpEnabled"], true);
    let recovery: Vec<String> = r.body["recoveryCodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    let access = r.body["accessToken"].as_str().unwrap().to_owned();
    let me = a.call("GET", "/v1/admin/me", Some(&access), None).await;
    assert_eq!(me.status, 200, "{:?}", me.body);
    assert_eq!(me.body["admin"]["email"], fresh.email);
    // enrolled now: setup is refused, sign-in answers a verify challenge
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&fresh)))
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body["totpSetupRequired"], false);
    let ch2 = r.body["challengeId"].as_str().unwrap().to_owned();
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/setup",
            None,
            body(json!({"challengeId": ch2})),
        )
        .await;
    assert_eq!(
        r.status, 401,
        "a verify challenge cannot enrol: {:?}",
        r.body
    );
    assert_eq!(r.code(), "CHALLENGE_EXPIRED");
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/setup",
            None,
            body(json!({"challengeId": challenge})),
        )
        .await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.code(), "TOTP_ALREADY_ENROLLED");
    // the code of the next step opens a session; the same code again is a replay
    let next = App::code(&secret, 1);
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch2, "code": next})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert!(r.body["recoveryCodes"].is_null());
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch2, "code": next})),
        )
        .await;
    assert_eq!(r.status, 401, "{:?}", r.body);
    assert_eq!(r.code(), "INVALID_TOTP");
    // a recovery code works once, written with dashes or spaces and any case
    let rc = recovery[0].to_uppercase().replace('-', " ");
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch2, "code": rc})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch2, "code": recovery[0]})),
        )
        .await;
    assert_eq!(r.status, 401);
    assert_eq!(r.code(), "INVALID_TOTP");
    // what happened is in the audit log, newest first
    let log = audit_of(&a, &admin, &format!("first=100&actorId={}", fresh.id)).await;
    let actions = audit_actions(&log);
    for want in [
        "admin.totp_enrolled",
        "admin.sign_in",
        "admin.sign_in_failed",
    ] {
        assert!(
            actions.iter().any(|x| x == want),
            "{want} missing in {actions:?}"
        );
    }
}

#[tokio::test]
async fn sign_in_refusals_and_lockout() {
    let a = app!();
    let admin = a.staff("admin").await;
    let victim = a.staff("moderator").await;
    // unknown account and wrong password answer the same
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/sign-in",
            None,
            body(json!({"email": "nobody@example.test", "password": PASSWORD})),
        )
        .await;
    assert_eq!((r.status, r.code()), (401, "INVALID_CREDENTIALS"));
    assert_eq!(r.content_type, "application/problem+json");
    let wrong = json!({"email": victim.email, "password": "wrong-password-123"});
    for _ in 0..4 {
        let r = a
            .call("POST", "/v1/admin/auth/sign-in", None, body(wrong.clone()))
            .await;
        assert_eq!((r.status, r.code()), (401, "INVALID_CREDENTIALS"));
    }
    // the fifth failure locks the account for 15 minutes
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(wrong.clone()))
        .await;
    assert_eq!(r.status, 403, "{:?}", r.body);
    assert_eq!(r.code(), "ADMIN_LOCKED");
    assert_eq!(r.body["errors"][0]["location"], "until", "{:?}", r.body);
    // even the right password is refused while locked
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&victim)))
        .await;
    assert_eq!((r.status, r.code()), (403, "ADMIN_LOCKED"));
    let locked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events WHERE action = 'admin.locked' AND entity_id = $1",
    )
    .bind(&victim.id)
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert_eq!(locked, 1);
    // a disabled account looks like an unknown one
    sqlx::query("UPDATE admin_accounts SET status = 'DISABLED' WHERE id = $1::uuid")
        .bind(&admin.id)
        .execute(a.pool())
        .await
        .unwrap();
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&admin)))
        .await;
    assert_eq!((r.status, r.code()), (401, "INVALID_CREDENTIALS"));
    // bad payload
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/sign-in",
            None,
            body(json!({"email": "not-an-email", "password": ""})),
        )
        .await;
    assert_eq!(r.status, 422, "{:?}", r.body);
}

#[tokio::test]
async fn verify_totp_locks_after_five_failures() {
    let a = app!();
    let s = a.staff("admin").await;
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&s)))
        .await;
    let ch = r.body["challengeId"].as_str().unwrap().to_owned();
    for _ in 0..4 {
        let r = a
            .call(
                "POST",
                "/v1/admin/auth/totp/verify",
                None,
                body(json!({"challengeId": ch, "code": "000000"})),
            )
            .await;
        assert_eq!((r.status, r.code()), (401, "INVALID_TOTP"), "{:?}", r.body);
    }
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch, "code": "000000"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (403, "ADMIN_LOCKED"), "{:?}", r.body);
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": "garbage", "code": "000000"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (401, "CHALLENGE_EXPIRED"));
}

/// Calls `path` with `payload` until it answers 429; the number of calls let through before it.
/// The limit is a fixed window aligned to the minute, so a run that crosses a minute boundary lets
/// through up to twice the limit.
async fn calls_before_429(a: &App, path: &str, payload: Value, limit: usize) -> (usize, Resp) {
    for i in 0..=2 * limit + 1 {
        let r = a.call("POST", path, None, body(payload.clone())).await;
        if r.status == 429 {
            return (i, r);
        }
    }
    panic!("{path}: no 429 after {} calls", 2 * limit + 2);
}

#[tokio::test]
async fn sign_in_and_refresh_are_rate_limited() {
    // in process there is no peer address and TRUST_PROXY_HOPS is 0: every call of this app comes
    // from the same (empty) client address, and this app has its own limiter
    let a = app!();
    // sign-in: 10 a minute, then 429 RATE_LIMITED with Retry-After in whole seconds; the limit is
    // checked before the payload (a bad email is cheap: 422 without a password hash)
    let bad = json!({"email": "not-an-email", "password": "x"});
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(bad.clone()))
        .await;
    assert_eq!(r.status, 422, "{:?}", r.body);
    let (n, r) = calls_before_429(&a, "/v1/admin/auth/sign-in", bad, 10).await;
    assert!((9..=19).contains(&n), "sign-in let {} calls through", n + 1);
    assert_eq!(r.code(), "RATE_LIMITED", "{:?}", r.body);
    assert_eq!(r.content_type, "application/problem+json");
    let wait: u64 = r.retry_after.as_deref().unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    // The body carries the same wait as the header
    assert_eq!(r.body["extra"]["retryAfterSeconds"], wait, "{:?}", r.body);
    // refresh: 30 a minute, its own counter
    let never = json!({"refreshToken": "never-issued"});
    let (n, r) = calls_before_429(&a, "/v1/admin/auth/refresh", never, 30).await;
    assert!((30..=60).contains(&n), "refresh let {n} calls through");
    assert_eq!(r.code(), "RATE_LIMITED", "{:?}", r.body);
    assert!(r.retry_after.is_some());
}

#[tokio::test]
async fn saturated_password_hashing_answers_503_without_counting_a_failure() {
    // One hashing slot and a 1 ms wait, so concurrent sign-ins past the first are refused
    // at once instead of queueing a 64 MiB hash each
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipped: set TEST_DATABASE_URL (after `rb_bin_cli migrate`)");
        return;
    };
    let a = app_with(&[
        ("DATABASE_URL", url.as_str()),
        ("AUTH_OTP_SECRET", "otp-secret-otp-secret-otp-secret"),
        ("SMTP_HOST", ""),
        (
            "APP_ENCRYPTION_KEY",
            "MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=",
        ),
        ("PASSWORD_HASH_CONCURRENCY", "1"),
        ("PASSWORD_HASH_MAX_WAIT_MS", "1"),
    ])
    .await
    .unwrap();
    let s = a.staff("moderator").await;
    // below the sign-in rate limit (10 a minute from one address)
    let calls = (0..8).map(|_| a.call("POST", "/v1/admin/auth/sign-in", None, body(creds(&s))));
    let out = futures_util::future::join_all(calls).await;
    let ok = out.iter().filter(|r| r.status == 200).count();
    let busy: Vec<_> = out.iter().filter(|r| r.status == 503).collect();
    assert_eq!(
        ok + busy.len(),
        8,
        "only 200 or 503: {:?}",
        out.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    assert!(ok >= 1, "the slot ran");
    assert!(!busy.is_empty(), "the rest was refused, not queued");
    for r in busy {
        assert_eq!(r.code(), "TEMPORARILY_UNAVAILABLE", "{:?}", r.body);
        assert_eq!(r.body["extra"]["retryAfterSeconds"], 1, "{:?}", r.body);
    }
    // a refusal is not a wrong password: no failure recorded, the account is not locked
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events WHERE action = 'admin.sign_in_failed' AND entity_id = $1",
    )
    .bind(&s.id)
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert_eq!(failed, 0);
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&s)))
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
}

#[tokio::test]
async fn me_refresh_sign_out_change_password() {
    let a = app!();
    let s = a.staff("moderator").await;
    // me: role, permissions in the core order, flags
    let r = a.call("GET", "/v1/admin/me", Some(&s.token), None).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["admin"]["role"], "moderator");
    assert_eq!(r.body["admin"]["totpEnabled"], true);
    assert_eq!(r.body["admin"]["mustChangePassword"], false);
    assert_eq!(r.body["admin"]["permissions"][0], "user:read");
    assert_eq!(r.body["admin"]["permissions"].as_array().unwrap().len(), 2);
    for (path, m) in [("/v1/admin/me", "GET"), ("/v1/admin/auth/sign-out", "POST")] {
        let r = a.call(m, path, None, None).await;
        assert_eq!((r.status, r.code()), (401, "UNAUTHENTICATED"), "{path}");
        let r = a.call(m, path, Some("garbage"), None).await;
        assert_eq!((r.status, r.code()), (401, "UNAUTHENTICATED"), "{path}");
    }
    // a member token is not a staff token
    let member = rb_kernel_testkit::seed_user(&a.rt.deps.db, &rb_kernel_testkit::email("m")).await;
    let mut claims = rb_infra_security::Claims::new(
        &member,
        rb_kernel_core::ids::new_string(),
        rb_infra_security::AUDIENCE_MEMBER,
    );
    claims.id = rb_kernel_core::ids::new_string();
    let t =
        a.rt.deps
            .tokens
            .issue(claims, chrono::TimeDelta::minutes(5))
            .unwrap()
            .value;
    let r = a.call("GET", "/v1/admin/me", Some(&t), None).await;
    assert_eq!(r.status, 401, "{:?}", r.body);
    // refresh: sign in for a session whose refresh token we hold
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&s)))
        .await;
    let ch = r.body["challengeId"].as_str().unwrap().to_owned();
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch, "code": App::code(&s.secret, 0)})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let (access, refresh) = (
        r.body["accessToken"].as_str().unwrap().to_owned(),
        r.body["refreshToken"].as_str().unwrap().to_owned(),
    );
    let ends: String = sqlx::query_scalar(
        "SELECT expires_at::text FROM admin_sessions WHERE refresh_token_hash = $1",
    )
    .bind(rb_mod_admin::domain::secrets::refresh_hash(&refresh))
    .fetch_one(a.pool())
    .await
    .unwrap();
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/refresh",
            None,
            body(json!({"refreshToken": refresh})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let refresh2 = r.body["refreshToken"].as_str().unwrap().to_owned();
    assert_ne!(refresh2, refresh);
    let ends2: String = sqlx::query_scalar(
        "SELECT expires_at::text FROM admin_sessions WHERE refresh_token_hash = $1",
    )
    .bind(rb_mod_admin::domain::secrets::refresh_hash(&refresh2))
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert_eq!(ends, ends2, "refresh keeps the session end");
    // the previous token again: the session is revoked (reuse), and so is the new token
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/refresh",
            None,
            body(json!({"refreshToken": refresh})),
        )
        .await;
    assert_eq!(
        (r.status, r.code()),
        (401, "SESSION_REVOKED"),
        "{:?}",
        r.body
    );
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/refresh",
            None,
            body(json!({"refreshToken": refresh2})),
        )
        .await;
    assert_eq!(r.status, 401, "{:?}", r.body);
    let r = a.call("GET", "/v1/admin/me", Some(&access), None).await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/refresh",
            None,
            body(json!({"refreshToken": "never-issued"})),
        )
        .await;
    assert_eq!(r.status, 401);
    // change password: wrong current, weak new, then success revokes the other sessions
    let other = {
        let refresh = rb_kernel_core::ids::new_string();
        let sid = rb_kernel_testkit::seed_staff_session(
            &a.rt.deps.db,
            &s.id,
            &rb_mod_admin::domain::secrets::refresh_hash(&refresh),
        )
        .await;
        (sid.clone(), a.token_of(&s.id, &sid))
    };
    let url = "/v1/admin/auth/change-password";
    let r = a.call("POST", url, Some(&s.token), body(json!({"currentPassword": "nope-nope-nope-1", "newPassword": "Another-Long-Password-2"}))).await;
    assert_eq!(
        (r.status, r.code()),
        (401, "INVALID_CREDENTIALS"),
        "{:?}",
        r.body
    );
    let r = a
        .call(
            "POST",
            url,
            Some(&s.token),
            body(json!({"currentPassword": PASSWORD, "newPassword": "short"})),
        )
        .await;
    assert!(matches!(r.status, 422 | 400), "{:?}", r.body);
    let r = a
        .call(
            "POST",
            url,
            Some(&s.token),
            body(json!({"currentPassword": PASSWORD, "newPassword": "Another-Long-Password-2"})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["ok"], true);
    let r = a.call("GET", "/v1/admin/me", Some(&s.token), None).await;
    assert_eq!(r.status, 200, "the current session stays: {:?}", r.body);
    let r = a.call("GET", "/v1/admin/me", Some(&other.1), None).await;
    assert_eq!(
        (r.status, r.code()),
        (401, "SESSION_REVOKED"),
        "the other session is revoked"
    );
    let r = a
        .call("POST", "/v1/admin/auth/sign-in", None, body(creds(&s)))
        .await;
    assert_eq!(
        r.code(),
        "INVALID_CREDENTIALS",
        "old password no longer works"
    );
    // sign-out revokes this session and audits it
    let r = a
        .call("POST", "/v1/admin/auth/sign-out", Some(&s.token), None)
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a.call("GET", "/v1/admin/me", Some(&s.token), None).await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_audit_events WHERE actor_id = $1::uuid AND action IN ('admin.sign_out','admin.password_change')")
        .bind(&s.id)
        .fetch_one(a.pool())
        .await
        .unwrap();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn temporary_password_only_opens_me_change_password_and_sign_out() {
    let a = app!();
    let s = a.staff("admin").await;
    sqlx::query("UPDATE admin_accounts SET must_change_password = true WHERE id = $1::uuid")
        .bind(&s.id)
        .execute(a.pool())
        .await
        .unwrap();
    let r = a.call("GET", "/v1/admin/me", Some(&s.token), None).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body["admin"]["mustChangePassword"], true);
    for p in [
        "/v1/admin/accounts",
        "/v1/admin/audit-log",
        "/v1/admin/metrics",
        "/v1/admin/users",
        "/v1/admin/app-config",
    ] {
        let r = a.call("GET", p, Some(&s.token), None).await;
        assert_eq!(
            (r.status, r.code()),
            (403, "PASSWORD_CHANGE_REQUIRED"),
            "{p}"
        );
    }
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/change-password",
            Some(&s.token),
            body(json!({"currentPassword": PASSWORD, "newPassword": "Another-Long-Password-2"})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a
        .call("GET", "/v1/admin/accounts", Some(&s.token), None)
        .await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn disabled_or_unenrolled_account_loses_its_token() {
    let a = app!();
    let s = a.staff("moderator").await;
    sqlx::query("UPDATE admin_accounts SET status = 'DISABLED' WHERE id = $1::uuid")
        .bind(&s.id)
        .execute(a.pool())
        .await
        .unwrap();
    let r = a.call("GET", "/v1/admin/me", Some(&s.token), None).await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
    let u = a.staff_with("moderator", false).await;
    let r = a.call("GET", "/v1/admin/me", Some(&u.token), None).await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
    // expired session
    let s2 = a.staff("moderator").await;
    sqlx::query(
        "UPDATE admin_sessions SET expires_at = now() - interval '1 minute' WHERE id = $1::uuid",
    )
    .bind(&s2.session)
    .execute(a.pool())
    .await
    .unwrap();
    let r = a.call("GET", "/v1/admin/me", Some(&s2.token), None).await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
}

// ---- admin-accounts, admin-audit ----------------------------------------------------------

#[tokio::test]
async fn accounts_create_list_disable_enable_role_reset() {
    let a = app!();
    let admin = a.staff("admin").await;
    let other_admin = a.staff("admin").await; // keeps LAST_ADMIN away from these tests
    let _ = other_admin;
    let email = rb_kernel_testkit::email("Invitee");
    // create: 201, temporary password of 24 characters, must change it
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": email, "role": "moderator"})),
        )
        .await;
    assert_eq!(r.status, 201, "{:?}", r.body);
    let id = r.body["account"]["id"].as_str().unwrap().to_owned();
    assert_eq!(r.body["account"]["email"], email.to_lowercase());
    assert_eq!(r.body["account"]["role"], "moderator");
    assert_eq!(r.body["account"]["status"], "ACTIVE");
    assert_eq!(r.body["account"]["mustChangePassword"], true);
    assert_eq!(r.body["account"]["totpEnabled"], false);
    assert_eq!(r.body["temporaryPassword"].as_str().unwrap().len(), 24);
    assert!(r.body["inviteEmailQueued"].is_boolean());
    // duplicate, bad email, bad role
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": email.to_uppercase(), "role": "admin"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (409, "EMAIL_IN_USE"), "{:?}", r.body);
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": "nope", "role": "admin"})),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": rb_kernel_testkit::email("x"), "role": "owner"})),
        )
        .await;
    assert_eq!(r.status, 422);
    // the list holds it, oldest first
    let r = a
        .call("GET", "/v1/admin/accounts", Some(&admin.token), None)
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let list = r.body["accounts"].as_array().unwrap();
    assert!(list.iter().any(|x| x["id"] == id.as_str()));
    let times: Vec<&str> = list
        .iter()
        .map(|x| x["createdAt"].as_str().unwrap())
        .collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "oldest first");
    // role change: self refused, unknown role refused, success audited
    let r = a
        .call(
            "PUT",
            &format!("/v1/admin/accounts/{}/role", admin.id),
            Some(&admin.token),
            body(json!({"role": "moderator"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (403, "SELF_CHANGE"), "{:?}", r.body);
    let r = a
        .call(
            "PUT",
            &format!("/v1/admin/accounts/{id}/role"),
            Some(&admin.token),
            body(json!({"role": "owner"})),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = a
        .call(
            "PUT",
            &format!("/v1/admin/accounts/{id}/role"),
            Some(&admin.token),
            body(json!({"role": "admin"})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["role"], "admin");
    let r = a
        .call(
            "PUT",
            &format!(
                "/v1/admin/accounts/{}/role",
                rb_kernel_core::ids::new_string()
            ),
            Some(&admin.token),
            body(json!({"role": "admin"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (404, "NOT_FOUND"));
    // disable: self refused; success revokes the sessions in the same transaction
    let r = a
        .call(
            "POST",
            &format!("/v1/admin/accounts/{}/disable", admin.id),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!((r.status, r.code()), (403, "SELF_CHANGE"));
    let victim = a.staff("moderator").await;
    let r = a
        .call(
            "POST",
            &format!("/v1/admin/accounts/{}/disable", victim.id),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["status"], "DISABLED");
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_sessions WHERE admin_id = $1::uuid AND revoked_at IS NULL",
    )
    .bind(&victim.id)
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert_eq!(live, 0, "sessions revoked with the disable");
    let r = a
        .call("GET", "/v1/admin/me", Some(&victim.token), None)
        .await;
    assert_eq!((r.status, r.code()), (401, "SESSION_REVOKED"));
    // enable clears failed attempts and the lock
    sqlx::query("UPDATE admin_accounts SET failed_attempts = 5, locked_until = now() + interval '10 minutes' WHERE id = $1::uuid")
        .bind(&victim.id).execute(a.pool()).await.unwrap();
    let r = a
        .call(
            "POST",
            &format!("/v1/admin/accounts/{}/enable", victim.id),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["status"], "ACTIVE");
    assert!(r.body["lockedUntil"].is_null());
    let attempts: i32 =
        sqlx::query_scalar("SELECT failed_attempts FROM admin_accounts WHERE id = $1::uuid")
            .bind(&victim.id)
            .fetch_one(a.pool())
            .await
            .unwrap();
    assert_eq!(attempts, 0);
    // reset-totp clears the authenticator, the recovery codes and the sessions
    sqlx::query("INSERT INTO admin_recovery_codes (id, admin_id, code_hash) VALUES ($1::uuid, $2::uuid, 'h')")
        .bind(rb_kernel_core::ids::new_string()).bind(&victim.id).execute(a.pool()).await.unwrap();
    let r = a
        .call(
            "POST",
            &format!("/v1/admin/accounts/{}/reset-totp", victim.id),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["totpEnabled"], false);
    let (codes, secret): (i64, Option<String>) = (
        sqlx::query_scalar("SELECT count(*) FROM admin_recovery_codes WHERE admin_id = $1::uuid")
            .bind(&victim.id)
            .fetch_one(a.pool())
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT totp_secret_enc FROM admin_accounts WHERE id = $1::uuid")
            .bind(&victim.id)
            .fetch_one(a.pool())
            .await
            .unwrap(),
    );
    assert_eq!((codes, secret), (0, None));
    for (m, p) in [
        ("POST", "disable"),
        ("POST", "enable"),
        ("POST", "reset-totp"),
        ("PUT", "role"),
    ] {
        let rid = rb_kernel_core::ids::new_string();
        let b = if p == "role" {
            body(json!({"role": "admin"}))
        } else {
            None
        };
        let r = a
            .call(
                m,
                &format!("/v1/admin/accounts/{rid}/{p}"),
                Some(&admin.token),
                b,
            )
            .await;
        assert_eq!((r.status, r.code()), (404, "NOT_FOUND"), "{p}");
        let bad = if p == "role" {
            body(json!({"role": "admin"}))
        } else {
            None
        };
        let r = a
            .call(
                m,
                &format!("/v1/admin/accounts/not-a-uuid/{p}"),
                Some(&admin.token),
                bad,
            )
            .await;
        assert!(matches!(r.status, 404 | 422), "{p}: {}", r.status);
    }
    // the audit log of the admin shows every action with its action name
    let log = audit_of(&a, &admin, &format!("first=100&actorId={}", admin.id)).await;
    let actions = audit_actions(&log);
    for want in [
        "admin.create",
        "admin.disable",
        "admin.enable",
        "admin.totp_reset",
        "admin.role_set",
    ] {
        assert!(
            actions.iter().any(|x| x == want),
            "{want} missing in {actions:?}"
        );
    }
    let row = log["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["action"] == "admin.create")
        .unwrap();
    assert_eq!(row["entityType"], "AdminAccount");
    assert_eq!(row["actorEmail"], admin.email);
    assert_eq!(row["after"]["role"], "moderator");
}

#[tokio::test]
async fn create_account_mails_the_invitation() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipped: set TEST_DATABASE_URL (after `rb_bin_cli migrate`)");
        return;
    };
    let (a, mailer) = app_capturing_mail(&[
        ("DATABASE_URL", url.as_str()),
        ("AUTH_OTP_SECRET", "otp-secret-otp-secret-otp-secret"),
        ("SMTP_HOST", ""),
        (
            "APP_ENCRYPTION_KEY",
            "MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=",
        ),
        ("PUBLIC_WEB_URL", "https://web.example.test/"),
    ])
    .await
    .unwrap();
    let admin = a.staff("admin").await;
    let email = rb_kernel_testkit::email("invitee-mail").to_lowercase();
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": email, "role": "moderator"})),
        )
        .await;
    assert_eq!(r.status, 201, "{:?}", r.body);
    assert_eq!(r.body["inviteEmailQueued"], true, "{:?}", r.body);
    let temporary = r.body["temporaryPassword"].as_str().unwrap();
    // one admin-invite mail to the invitee: the role, the temporary password and the sign-in link
    // (PUBLIC_WEB_URL without its trailing slash, then /admin)
    let mail = mailer.to(&email);
    assert_eq!(mail.len(), 1, "{:?}", mailer.sent());
    let m = &mail[0];
    assert!(!m.subject.is_empty());
    for part in [&m.html, &m.text] {
        assert!(
            part.contains(temporary),
            "temporary password missing: {part}"
        );
        assert!(part.contains("moderator"), "role missing: {part}");
        assert!(
            part.contains("https://web.example.test/admin"),
            "sign-in link missing: {part}"
        );
        assert!(!part.contains("example.test//admin"), "{part}");
    }
    // a failing mailer keeps the account and answers inviteEmailQueued false
    mailer.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let other = rb_kernel_testkit::email("invitee-down").to_lowercase();
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": other, "role": "admin"})),
        )
        .await;
    assert_eq!(r.status, 201, "{:?}", r.body);
    assert_eq!(r.body["inviteEmailQueued"], false, "{:?}", r.body);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_accounts WHERE email = $1")
        .bind(&other)
        .fetch_one(a.pool())
        .await
        .unwrap();
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn audit_log_filters_order_and_cursor() {
    let a = app!();
    let admin = a.staff("admin").await;
    let _keep = a.staff("admin").await;
    for _ in 0..3 {
        let r = a
            .call(
                "POST",
                "/v1/admin/accounts",
                Some(&admin.token),
                body(json!({"email": rb_kernel_testkit::email("aud"), "role": "moderator"})),
            )
            .await;
        assert_eq!(r.status, 201);
    }
    let mine = format!("actorId={}", admin.id);
    let r = audit_of(&a, &admin, &format!("first=2&{mine}")).await;
    assert_eq!(r["data"].as_array().unwrap().len(), 2);
    assert_eq!(r["pageInfo"]["hasNextPage"], true);
    let c = r["pageInfo"]["endCursor"].as_str().unwrap();
    let next = audit_of(&a, &admin, &format!("first=2&{mine}&after={c}")).await;
    let ids: Vec<&str> = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .chain(next["data"].as_array().unwrap())
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.windows(2).all(|w| w[0] > w[1]),
        "newest first on the id: {ids:?}"
    );
    assert_eq!(next["data"].as_array().unwrap().len(), 1);
    assert_eq!(next["pageInfo"]["hasNextPage"], false);
    // action, target and range filters
    let only = audit_of(&a, &admin, &format!("first=100&{mine}&action=admin.create")).await;
    assert_eq!(only["data"].as_array().unwrap().len(), 3);
    let none = audit_of(
        &a,
        &admin,
        &format!("first=100&{mine}&action=admin.disable"),
    )
    .await;
    assert!(none["data"].as_array().unwrap().is_empty());
    let none = audit_of(
        &a,
        &admin,
        &format!("first=100&{mine}&from=2999-01-01T00:00:00Z"),
    )
    .await;
    assert!(none["data"].as_array().unwrap().is_empty());
    let none = audit_of(
        &a,
        &admin,
        &format!("first=100&{mine}&to=2000-01-01T00:00:00Z"),
    )
    .await;
    assert!(none["data"].as_array().unwrap().is_empty());
    let none = audit_of(
        &a,
        &admin,
        &format!(
            "first=100&targetUserId={}",
            rb_kernel_core::ids::new_string()
        ),
    )
    .await;
    assert!(none["data"].as_array().unwrap().is_empty());
    // refusals
    let r = a
        .call(
            "GET",
            "/v1/admin/audit-log?after=not-a-cursor",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(
        (r.status, r.code()),
        (400, "INVALID_CURSOR"),
        "{:?}",
        r.body
    );
    let r = a
        .call(
            "GET",
            "/v1/admin/audit-log?from=yesterday",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 422);
    let r = a
        .call(
            "GET",
            "/v1/admin/audit-log?first=0",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 422);
}

// ---- metrics, users, appconfig ------------------------------------------------------------

#[tokio::test]
async fn metrics_report_contract_and_refusals() {
    let a = app!();
    let admin = a.staff("admin").await;
    let r = a
        .call(
            "GET",
            "/v1/admin/metrics?from=2026-01-01&to=2026-01-03&metrics=SIGN_UPS",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["timeZone"], "Asia/Ho_Chi_Minh");
    for k in ["from", "to", "previousFrom", "previousTo"] {
        assert!(r.body[k].is_string(), "{k}");
    }
    let metrics = r.body["metrics"].as_array().unwrap();
    assert!(!metrics.is_empty());
    let dau = metrics.iter().find(|m| m["metric"] == "DAU");
    if let Some(m) = dau {
        assert_eq!(m["aggregation"], "AVERAGE");
    }
    // `metrics` without explode: the first key only is read, as a comma list.
    let r = a
        .call(
            "GET",
            "/v1/admin/metrics?from=2026-01-01&to=2026-01-03&metrics=SIGN_UPS,DAU&platform=IOS",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["from"], "2026-01-01");
    assert_eq!(r.body["to"], "2026-01-03");
    assert_eq!(r.body["previousFrom"], "2025-12-29");
    assert_eq!(r.body["metrics"].as_array().unwrap().len(), 2);
    // a day with stored values aggregates: SIGN_UPS sums
    sqlx::query("DELETE FROM daily_metrics WHERE date BETWEEN '2020-03-01' AND '2020-03-05'")
        .execute(a.pool())
        .await
        .unwrap();
    for (d, v) in [("2020-03-01", 2.0_f64), ("2020-03-02", 3.0)] {
        sqlx::query("INSERT INTO daily_metrics (id, date, metric, dimension_key, dimensions, value) VALUES ($1::uuid, $2::date, 'SIGN_UPS', '', '{}', $3)")
            .bind(rb_kernel_core::ids::new_string()).bind(d).bind(v).execute(a.pool()).await.unwrap();
    }
    let r = a
        .call(
            "GET",
            "/v1/admin/metrics?from=2020-03-01&to=2020-03-02&metrics=SIGN_UPS",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let series = &r.body["metrics"][0]["series"];
    assert_eq!(series[0]["value"], 5.0, "{:?}", r.body);
    // refusals
    for q in [
        "from=2026-02-01&to=2026-01-01",
        "from=2999-01-01&to=2999-01-02",
        "from=2024-01-01&to=2026-01-01",
        "from=nope",
        "metrics=NOPE",
    ] {
        let r = a
            .call(
                "GET",
                &format!("/v1/admin/metrics?{q}"),
                Some(&admin.token),
                None,
            )
            .await;
        assert!(
            matches!(r.status, 400 | 422),
            "{q}: {} {:?}",
            r.status,
            r.body
        );
    }
    let r = a
        .call(
            "GET",
            "/v1/admin/metrics?from=2024-01-01&to=2026-01-01&metrics=SIGN_UPS",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.code(), "INVALID_RANGE", "{:?}", r.body);
    // a moderator has metrics:read
    let m = a.staff("moderator").await;
    let r = a
        .call(
            "GET",
            "/v1/admin/metrics?from=2026-01-01&to=2026-01-03&metrics=SIGN_UPS",
            Some(&m.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a.call("GET", "/v1/admin/metrics", None, None).await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn member_search_and_detail() {
    let a = app!();
    let admin = a.staff("admin").await;
    let moderator = a.staff("moderator").await;
    let email = rb_kernel_testkit::email("directory");
    let uid = rb_kernel_testkit::seed_user(&a.rt.deps.db, &email).await;
    sqlx::query("UPDATE users SET first_name = 'Zelda' WHERE id = $1::uuid")
        .bind(&uid)
        .execute(a.pool())
        .await
        .unwrap();
    // by id and by name prefix
    let r = a
        .call(
            "GET",
            &format!("/v1/admin/users?query={uid}"),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["data"][0]["id"], uid.as_str());
    assert!(r.body["pageInfo"]["hasNextPage"].is_boolean());
    let r = a
        .call(
            "GET",
            "/v1/admin/users?query=Zelda&first=5",
            Some(&moderator.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert!(
        r.body["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["id"] == uid.as_str())
    );
    // an email query needs user:read_private: the moderator finds nothing, the admin finds it
    let by_email = |t: String| {
        let a = &a;
        let q = format!("/v1/admin/users?query={email}");
        async move { a.call("GET", &q, Some(&t), None).await }
    };
    let r = by_email(admin.token.clone()).await;
    assert!(
        r.body["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["id"] == uid.as_str()),
        "{:?}",
        r.body
    );
    let r = by_email(moderator.token.clone()).await;
    assert_eq!(
        (r.status, r.code()),
        (403, "PERMISSION_REQUIRED"),
        "{:?}",
        r.body
    );
    // filters and bad input
    let r = a
        .call(
            "GET",
            "/v1/admin/users?status=ACTIVE&first=3",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a
        .call(
            "GET",
            "/v1/admin/users?status=NOPE",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 422);
    let r = a
        .call(
            "GET",
            "/v1/admin/users?after=garbage",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(
        (r.status, r.code()),
        (400, "INVALID_CURSOR"),
        "{:?}",
        r.body
    );
    // detail
    let r = a
        .call(
            "GET",
            &format!("/v1/admin/users/{uid}"),
            Some(&moderator.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["id"], uid.as_str());
    assert!(r.body["sections"].is_object());
    let r = a
        .call(
            "GET",
            &format!("/v1/admin/users/{}", rb_kernel_core::ids::new_string()),
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!((r.status, r.code()), (404, "NOT_FOUND"));
}

#[tokio::test]
async fn appconfig_admin_operations() {
    let a = app!();
    let admin = a.staff("admin").await;
    let r = a
        .call("GET", "/v1/admin/app-config", Some(&admin.token), None)
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert!(r.body["appConfig"].is_object());
    // patch: set, then null clears, absent leaves
    let r = a
        .call(
            "PATCH",
            "/v1/admin/app-config",
            Some(&admin.token),
            body(json!({"minVersionIos": "1.2.3", "maintenanceMessageEn": "Back soon"})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["appConfig"]["minVersionIos"], "1.2.3");
    let r = a
        .call(
            "PATCH",
            "/v1/admin/app-config",
            Some(&admin.token),
            body(json!({"maintenanceMessageEn": null})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert!(r.body["appConfig"]["maintenanceMessageEn"].is_null());
    assert_eq!(r.body["appConfig"]["minVersionIos"], "1.2.3");
    let by: Option<String> =
        sqlx::query_scalar("SELECT updated_by_id::text FROM app_configs LIMIT 1")
            .fetch_one(a.pool())
            .await
            .unwrap();
    assert_eq!(by.as_deref(), Some(admin.id.as_str()));
    let r = a
        .call(
            "PATCH",
            "/v1/admin/app-config",
            Some(&admin.token),
            body(json!({"minVersionIos": "one.two"})),
        )
        .await;
    assert_eq!(
        (r.status, r.code()),
        (400, "INVALID_VERSION"),
        "{:?}",
        r.body
    );
    let r = a
        .call(
            "PATCH",
            "/v1/admin/app-config",
            Some(&admin.token),
            body(json!({"minVersionIos": null})),
        )
        .await;
    assert_eq!(r.status, 200);
    // legal documents: publish, read back, duplicate, bad version
    let version = format!("t{}", &rb_kernel_core::ids::new_string()[28..]);
    let doc = json!({"type": "TERMS", "locale": "en", "version": version, "content": "# Terms\nBe nice."});
    let r = a
        .call(
            "POST",
            "/v1/admin/legal-documents",
            Some(&admin.token),
            body(doc.clone()),
        )
        .await;
    assert_eq!(r.status, 201, "{:?}", r.body);
    assert_eq!(r.body["document"]["version"], version.as_str());
    let r = a
        .call(
            "GET",
            "/v1/admin/legal-documents/TERMS?locale=en",
            Some(&admin.token),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = a
        .call(
            "GET",
            "/v1/admin/legal-documents/NOPE?locale=en",
            Some(&admin.token),
            None,
        )
        .await;
    assert!(matches!(r.status, 404 | 422), "{}", r.status);
    let r = a
        .call(
            "POST",
            "/v1/admin/legal-documents",
            Some(&admin.token),
            body(doc),
        )
        .await;
    assert_eq!(
        (r.status, r.code()),
        (400, "VERSION_EXISTS"),
        "{:?}",
        r.body
    );
    let r = a
        .call(
            "POST",
            "/v1/admin/legal-documents",
            Some(&admin.token),
            body(
                json!({"type": "TERMS", "locale": "en", "version": "bad version!", "content": "x"}),
            ),
        )
        .await;
    assert!(matches!(r.status, 422 | 400), "{:?}", r.body);
    // the latest legal version is what consent is checked against: leave the table as found
    sqlx::query("DELETE FROM legal_documents WHERE version = $1")
        .bind(&version)
        .execute(a.pool())
        .await
        .unwrap();
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM admin_audit_events WHERE actor_id = $1::uuid")
            .bind(&admin.id)
            .fetch_one(a.pool())
            .await
            .unwrap();
    assert!(n >= 3, "config and legal changes are audited: {n}");
}

// ---- RBAC matrix --------------------------------------------------------------------------

#[tokio::test]
async fn rbac_matrix_every_role_and_operation() {
    let a = app!();
    let admin = a.staff("admin").await;
    let moderator = a.staff("moderator").await;
    let _keep = a.staff("admin").await;
    let id = rb_kernel_core::ids::new_string();
    // (method, path, body, moderator allowed)
    let ops: Vec<(&str, String, Option<Value>, bool)> = vec![
        ("GET", "/v1/admin/me".into(), None, true),
        ("GET", "/v1/admin/accounts".into(), None, false),
        (
            "POST",
            "/v1/admin/accounts".into(),
            body(json!({"email": rb_kernel_testkit::email("rb"), "role": "moderator"})),
            false,
        ),
        (
            "POST",
            format!("/v1/admin/accounts/{id}/disable"),
            None,
            false,
        ),
        (
            "POST",
            format!("/v1/admin/accounts/{id}/enable"),
            None,
            false,
        ),
        (
            "POST",
            format!("/v1/admin/accounts/{id}/reset-totp"),
            None,
            false,
        ),
        (
            "PUT",
            format!("/v1/admin/accounts/{id}/role"),
            body(json!({"role": "admin"})),
            false,
        ),
        ("GET", "/v1/admin/audit-log".into(), None, false),
        (
            "GET",
            "/v1/admin/metrics?from=2026-01-01&to=2026-01-03&metrics=SIGN_UPS".into(),
            None,
            true,
        ),
        ("GET", "/v1/admin/users".into(), None, true),
        ("GET", format!("/v1/admin/users/{id}"), None, true),
        ("GET", "/v1/admin/app-config".into(), None, false),
        (
            "PATCH",
            "/v1/admin/app-config".into(),
            body(json!({})),
            false,
        ),
        (
            "GET",
            "/v1/admin/legal-documents/TERMS?locale=en".into(),
            None,
            false,
        ),
        (
            "POST",
            "/v1/admin/legal-documents".into(),
            body(json!({"type": "TERMS", "locale": "en", "version": "v-rbac", "content": "x"})),
            false,
        ),
    ];
    for (m, p, b, mod_ok) in &ops {
        let none = a.call(m, p, None, b.clone()).await;
        assert_eq!(
            (none.status, none.code()),
            (401, "UNAUTHENTICATED"),
            "no token {m} {p}"
        );
        let mo = a.call(m, p, Some(&moderator.token), b.clone()).await;
        if *mod_ok {
            assert!(
                mo.status < 400 || mo.status == 404,
                "moderator {m} {p}: {} {:?}",
                mo.status,
                mo.body
            );
        } else {
            assert_eq!(
                (mo.status, mo.code()),
                (403, "PERMISSION_REQUIRED"),
                "moderator {m} {p}: {:?}",
                mo.body
            );
        }
        let ad = a.call(m, p, Some(&admin.token), b.clone()).await;
        assert_ne!(ad.status, 403, "admin {m} {p}: {:?}", ad.body);
        assert_ne!(ad.status, 401, "admin {m} {p}: {:?}", ad.body);
        assert_eq!(
            ad.content_type == "application/problem+json",
            ad.status >= 400,
            "{m} {p}"
        );
    }
    // the latest legal version is what consent is checked against: leave the table as found
    sqlx::query("DELETE FROM legal_documents WHERE version = 'v-rbac'")
        .execute(a.pool())
        .await
        .unwrap();
    // each refusal was audited as permission_denied {operation, required}
    let r = audit_of(
        &a,
        &admin,
        &format!(
            "first=100&actorId={}&action=permission_denied",
            moderator.id
        ),
    )
    .await;
    let rows = r["data"].as_array().unwrap();
    assert!(rows.len() >= 8, "{}", rows.len());
    assert!(
        rows.iter()
            .any(|x| x["after"]["operation"] == "adminAuditLog"
                && x["after"]["required"][0] == "audit:read"),
        "{rows:?}"
    );
}
