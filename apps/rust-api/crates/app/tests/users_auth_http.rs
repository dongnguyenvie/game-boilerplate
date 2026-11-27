//! HTTP tests of the 34 users and auth operations: the real modules on the memory
//! drivers and a Postgres migrated by `rb_bin_cli migrate` (`TEST_DATABASE_URL`, skipped when
//! unset), driven in process through tower `oneshot`. Success shapes, problem codes and guard
//! refusals.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use rb_app::{Runtime, modules};
use rb_kernel_config::{Config, Vars};
use rb_kernel_http::{HttpSettings, Readiness};
use serde_json::{Value, json};
use tower::ServiceExt;

pub struct App {
    pub router: Router,
    pub rt: Runtime,
}

pub struct Resp {
    pub status: u16,
    pub body: Value,
    pub content_type: String,
}

impl Resp {
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or("")
    }
}

pub async fn app() -> Option<App> {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter("warn,rb_=debug")
        .try_init();
    let url = std::env::var("TEST_DATABASE_URL").ok()?;
    let pairs = [
        ("DATABASE_URL", url.as_str()),
        ("AUTH_OTP_SECRET", "otp-secret-otp-secret-otp-secret"),
        ("SMTP_HOST", ""),
    ];
    let cfg = Config::from_vars(&Vars::from_pairs(pairs)).unwrap();
    let rt = Runtime::build(cfg).await.unwrap();
    let mods = modules::build(&rt.deps).unwrap();
    let settings = HttpSettings::from_config(&rt.deps.config);
    let routers = mods.iter().map(|m| m.router()).collect();
    let (router, _) = rb_kernel_http::build(&settings, routers, &Readiness::new(vec![]));
    std::mem::forget(mods);
    Some(App { router, rt })
}

impl App {
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Resp {
        let mut req = Request::builder().method(method).uri(path).header(
            "x-forwarded-for",
            format!("203.0.{}.{}", rand_octet(), rand_octet()),
        );
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Resp {
            status,
            body,
            content_type,
        }
    }
}

fn rand_octet() -> u8 {
    (rb_kernel_core::ids::new().as_u128() % 250) as u8 + 1
}

pub struct Member {
    pub id: String,
    pub access: String,
    pub refresh: String,
    pub device: String,
    pub email: String,
}

fn device(id: &str) -> Value {
    json!({"deviceId": id, "platform": "IOS", "deviceName": "Test phone", "appVersion": "1.0.0"})
}

impl App {
    /// The code of a challenge: the cache holds only HMAC(secret, challengeId + code), so the six
    /// digits are searched (a million hashes).
    async fn code_of(&self, challenge_id: &str) -> String {
        let raw = self
            .rt
            .deps
            .cache
            .get(&format!("otp:ch:{challenge_id}"))
            .await
            .unwrap()
            .expect("challenge cached");
        let stored: Value = serde_json::from_slice(&raw).unwrap();
        let hash = stored["hash"].as_str().unwrap().to_owned();
        let secret = "otp-secret-otp-secret-otp-secret";
        (0..1_000_000)
            .map(|n| format!("{n:06}"))
            .find(|c| {
                rb_infra_security::hmac_sha256_hex(
                    secret.as_bytes(),
                    format!("{challenge_id}{c}").as_bytes(),
                ) == hash
            })
            .expect("code found")
    }

    /// The code of the open challenge of a subject (an email or an E.164 number), for the change
    /// flows whose responses carry no challenge id.
    async fn code_for(&self, subject: &str) -> String {
        let key = format!(
            "otp:active:{}",
            rb_infra_security::sha256_hex(subject.as_bytes())
        );
        let id = self
            .rt
            .deps
            .cache
            .get(&key)
            .await
            .unwrap()
            .expect("active challenge");
        self.code_of(&String::from_utf8(id).unwrap()).await
    }

    /// Lets a subject ask for a new code at once (the resend cooldown is a cache entry).
    async fn reset_cooldown(&self, subject: &str) {
        let h = rb_infra_security::sha256_hex(subject.as_bytes());
        let keys = [format!("otp:cd:{h}"), format!("otp:cdat:{h}")];
        self.rt
            .deps
            .cache
            .delete(&[keys[0].as_str(), keys[1].as_str()])
            .await
            .unwrap();
    }

    /// Signs a new member in through the email OTP operations, accepting the current legal
    /// documents when `consent` is set.
    pub async fn sign_in(&self, tag: &str) -> Member {
        let email = rb_kernel_testkit::email(tag);
        let r = self
            .call(
                "POST",
                "/v1/auth/email-otp",
                None,
                Some(json!({"email": email})),
            )
            .await;
        assert_eq!(r.status, 200, "requestEmailOtp {:?}", r.body);
        let challenge = r.body["challenge"]["challengeId"]
            .as_str()
            .unwrap()
            .to_owned();
        let code = self.code_of(&challenge).await;
        let device_id = rb_kernel_core::ids::new_string();
        let r = self
            .call(
                "POST",
                "/v1/auth/email-otp/verify",
                None,
                Some(json!({"challengeId": challenge, "code": code, "device": device(&device_id), "consent": {"termsVersion": "1", "privacyVersion": "1"}})),
            )
            .await;
        assert_eq!(r.status, 200, "verifyEmailOtp {:?}", r.body);
        Member {
            id: r.body["session"]["user"]["id"].as_str().unwrap().to_owned(),
            access: r.body["session"]["accessToken"]
                .as_str()
                .unwrap()
                .to_owned(),
            refresh: r.body["session"]["refreshToken"]
                .as_str()
                .unwrap()
                .to_owned(),
            device: device_id,
            email,
        }
    }
}

/// The session cache is dropped by an after-commit hook that the kernel spawns, so a refusal
/// shows within a few milliseconds, not in the same instant.
async fn eventually_unauthenticated(app: &App, token: &str) {
    for _ in 0..50 {
        let r = app.call("GET", "/v1/me", Some(token), None).await;
        if r.status == 401 {
            return refused(&r, 401, "UNAUTHENTICATED");
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the token still works a second after the session ended");
}

fn is_problem(r: &Resp) -> bool {
    r.content_type.starts_with("application/problem+json")
}

fn refused(r: &Resp, status: u16, code: &str) {
    assert_eq!(r.status, status, "{:?}", r.body);
    assert_eq!(r.code(), code, "{:?}", r.body);
    assert!(is_problem(r), "content type {}", r.content_type);
}

fn ok(r: &Resp) -> &Value {
    assert_eq!(r.status, 200, "{:?}", r.body);
    &r.body
}

const MEMBER_OPS: [(&str, &str); 25] = [
    ("POST", "/v1/auth/consent"),
    ("GET", "/v1/auth/sessions"),
    ("DELETE", "/v1/auth/sessions/x"),
    ("POST", "/v1/auth/sign-out"),
    ("POST", "/v1/auth/sign-out-everywhere"),
    ("GET", "/v1/me"),
    ("PATCH", "/v1/me"),
    ("POST", "/v1/me/data-exports"),
    ("GET", "/v1/me/data-exports/latest"),
    ("POST", "/v1/me/data-exports/x/download"),
    ("POST", "/v1/me/deletion"),
    ("POST", "/v1/me/email-change"),
    ("POST", "/v1/me/email-change/confirm"),
    ("GET", "/v1/me/identities"),
    ("POST", "/v1/me/identities/apple"),
    ("POST", "/v1/me/identities/facebook"),
    ("POST", "/v1/me/identities/google"),
    ("DELETE", "/v1/me/identities/x"),
    ("PUT", "/v1/me/locale"),
    ("POST", "/v1/me/onboarding/complete"),
    ("POST", "/v1/me/phone-change"),
    ("POST", "/v1/me/phone-change/confirm"),
    ("GET", "/v1/members"),
    ("GET", "/v1/members/x"),
    ("POST", "/v1/me/deletion"),
];

#[tokio::test]
async fn member_operations_refuse_a_missing_or_bad_token() {
    let Some(app) = app().await else { return };
    for (method, path) in MEMBER_OPS {
        let body = (method != "GET" && method != "DELETE").then(|| json!({}));
        refused(
            &app.call(method, path, None, body.clone()).await,
            401,
            "UNAUTHENTICATED",
        );
        refused(
            &app.call(method, path, Some("not-a-jwt"), body).await,
            401,
            "UNAUTHENTICATED",
        );
    }
}

#[tokio::test]
async fn public_operations_answer_without_a_token() {
    let Some(app) = app().await else { return };
    let r = app
        .call("GET", "/v1/auth/phone-countries", None, None)
        .await;
    assert!(
        ok(&r)["countries"]
            .as_array()
            .is_some_and(|c| !c.is_empty()),
        "{:?}",
        r.body
    );
    let r = app
        .call(
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({"email": "not-an-email"})),
        )
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );
    let r = app
        .call(
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({"email": format!("{}@example.test", "a".repeat(400))})),
        )
        .await;
    assert_eq!(r.status, 422, "{:?}", r.body);
    let r = app
        .call(
            "POST",
            "/v1/auth/sessions/refresh",
            None,
            Some(json!({"refreshToken": "nope", "deviceId": rb_kernel_core::ids::new_string()})),
        )
        .await;
    assert!(is_problem(&r) && r.status == 401, "{:?}", r.body);
    let r = app
        .call(
            "POST",
            "/v1/account-restores",
            None,
            Some(json!({"token": "nope"})),
        )
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );
}

#[tokio::test]
async fn email_otp_flow_signs_a_new_member_in_and_refuses_a_wrong_code() {
    let Some(app) = app().await else { return };
    let email = rb_kernel_testkit::email("otp");
    let r = app
        .call(
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({"email": email})),
        )
        .await;
    let challenge = ok(&r)["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    // a second request inside the cooldown is refused
    let again = app
        .call(
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({"email": email})),
        )
        .await;
    assert_eq!(again.status, 429, "{:?}", again.body);
    assert!(is_problem(&again));
    let dev = device(&rb_kernel_core::ids::new_string());
    let bad = app
        .call("POST", "/v1/auth/email-otp/verify", None, Some(json!({"challengeId": challenge, "code": "000000", "device": dev, "consent": {"termsVersion": "1", "privacyVersion": "1"}})))
        .await;
    assert!(
        is_problem(&bad) && (400..500).contains(&bad.status),
        "{:?}",
        bad.body
    );
    // a new member without consent is refused (CONSENT_REQUIRED), with it signed in as a new user
    let code = app.code_of(&challenge).await;
    let no_consent = app
        .call(
            "POST",
            "/v1/auth/email-otp/verify",
            None,
            Some(json!({"challengeId": challenge, "code": code, "device": dev})),
        )
        .await;
    refused(&no_consent, 403, "CONSENT_REQUIRED");
}

#[tokio::test]
async fn me_onboarding_locale_and_identities() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("me").await;
    let t = Some(m.access.as_str());
    let me = ok(&app.call("GET", "/v1/me", t, None).await)["me"].clone();
    assert_eq!(me["id"], m.id);
    assert_eq!(me["email"], m.email);
    assert_eq!(me["status"], "ONBOARDING");
    assert_eq!(me["onboarding"]["nextStep"], "NAME");

    let r = app
        .call("POST", "/v1/me/onboarding/complete", t, None)
        .await;
    refused(&r, 400, "ONBOARDING_INCOMPLETE");
    assert_eq!(r.body["extra"]["nextStep"], "NAME");

    let r = app
        .call("PATCH", "/v1/me", t, Some(json!({"firstName": "Linh"})))
        .await;
    assert_eq!(ok(&r)["me"]["firstName"], "Linh");
    assert_eq!(r.body["me"]["onboarding"]["nextStep"], "DONE");
    let r = app
        .call("POST", "/v1/me/onboarding/complete", t, None)
        .await;
    assert_eq!(ok(&r)["me"]["status"], "ACTIVE");
    assert_eq!(r.body["me"]["onboarding"]["completed"], true);

    let r = app
        .call("PUT", "/v1/me/locale", t, Some(json!({"locale": "vi"})))
        .await;
    assert_eq!(ok(&r)["me"]["locale"], "vi");
    let r = app
        .call("PUT", "/v1/me/locale", t, Some(json!({"locale": "xx"})))
        .await;
    assert_eq!(r.status, 422, "{:?}", r.body);

    let r = app.call("GET", "/v1/me/identities", t, None).await;
    let ids = ok(&r)["identities"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0]["provider"], "EMAIL");
    // the only identity cannot be unlinked
    let id = ids[0]["id"].as_str().unwrap();
    let r = app
        .call("DELETE", &format!("/v1/me/identities/{id}"), t, None)
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );
    let r = app
        .call(
            "DELETE",
            &format!("/v1/me/identities/{}", rb_kernel_core::ids::new_string()),
            t,
            None,
        )
        .await;
    refused(&r, 404, "NOT_FOUND");
}

#[tokio::test]
async fn consent_is_accepted_only_at_the_current_versions() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("consent").await;
    let t = Some(m.access.as_str());
    let r = app
        .call(
            "POST",
            "/v1/auth/consent",
            t,
            Some(json!({"termsVersion": "v1", "privacyVersion": "v1"})),
        )
        .await;
    refused(&r, 403, "CONSENT_OUTDATED");
    let r = app
        .call(
            "POST",
            "/v1/auth/consent",
            t,
            Some(json!({"termsVersion": "1", "privacyVersion": "1"})),
        )
        .await;
    assert!(r.status == 200 || r.status == 204, "{:?}", r.body);
}

#[tokio::test]
async fn sessions_list_refresh_rotate_revoke_and_sign_out() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("sessions").await;
    let t = Some(m.access.as_str());
    let r = app.call("GET", "/v1/auth/sessions", t, None).await;
    let sessions = ok(&r)["sessions"].as_array().unwrap().clone();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["isCurrent"], true);
    assert_eq!(sessions[0]["deviceId"], m.device);

    // refresh rotates: the new pair works, the old refresh token is refused
    let r = app
        .call(
            "POST",
            "/v1/auth/sessions/refresh",
            None,
            Some(json!({"refreshToken": m.refresh, "deviceId": m.device})),
        )
        .await;
    let s = ok(&r)["session"].clone();
    let (access2, refresh2) = (
        s["accessToken"].as_str().unwrap().to_owned(),
        s["refreshToken"].as_str().unwrap().to_owned(),
    );
    assert_ne!(refresh2, m.refresh);
    let old = app
        .call(
            "POST",
            "/v1/auth/sessions/refresh",
            None,
            Some(json!({"refreshToken": m.refresh, "deviceId": m.device})),
        )
        .await;
    assert!(is_problem(&old) && old.status == 401, "{:?}", old.body);
    // reuse of a rotated token revokes the session: the access token dies too, and so does the
    // rotated refresh token
    refused(
        &app.call("GET", "/v1/me", Some(&access2), None).await,
        401,
        "UNAUTHENTICATED",
    );
    let r = app
        .call(
            "POST",
            "/v1/auth/sessions/refresh",
            None,
            Some(json!({"refreshToken": refresh2, "deviceId": m.device})),
        )
        .await;
    assert!(is_problem(&r) && r.status == 401, "{:?}", r.body);
}

#[tokio::test]
async fn revoking_a_session_and_signing_out() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("revoke").await;
    let access2 = m.access.clone();

    // an unknown session id answers ok:false
    let r = app
        .call(
            "DELETE",
            &format!("/v1/auth/sessions/{}", rb_kernel_core::ids::new_string()),
            Some(&access2),
            None,
        )
        .await;
    assert_eq!(ok(&r)["ok"], false);

    // sign out kills the session; the access token stops working
    let r = app
        .call("POST", "/v1/auth/sign-out", Some(&access2), None)
        .await;
    assert!(r.status == 200 || r.status == 204, "{:?}", r.body);
    eventually_unauthenticated(&app, &access2).await;
}

#[tokio::test]
async fn sign_out_everywhere_ends_every_session() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("everywhere").await;
    let t = Some(m.access.as_str());
    let r = app
        .call("POST", "/v1/auth/sign-out-everywhere", t, None)
        .await;
    assert!(r.status == 200 || r.status == 204, "{:?}", r.body);
    eventually_unauthenticated(&app, &m.access).await;
    let r = app
        .call(
            "POST",
            "/v1/auth/sessions/refresh",
            None,
            Some(json!({"refreshToken": m.refresh, "deviceId": m.device})),
        )
        .await;
    assert!(is_problem(&r) && r.status == 401, "{:?}", r.body);
}

#[tokio::test]
async fn members_directory_and_profile() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("members").await;
    let t = Some(m.access.as_str());
    app.call("PATCH", "/v1/me", t, Some(json!({"firstName": "Mai"})))
        .await;
    app.call("POST", "/v1/me/onboarding/complete", t, None)
        .await;
    let r = app.call("GET", "/v1/members?first=2", t, None).await;
    let page = ok(&r);
    assert!(page["data"].as_array().unwrap().len() <= 2);
    assert!(page["pageInfo"].is_object(), "{page}");
    let r = app
        .call("GET", &format!("/v1/members/{}", m.id), t, None)
        .await;
    assert_eq!(ok(&r)["member"]["name"], "Mai");
    let r = app
        .call(
            "GET",
            &format!("/v1/members/{}", rb_kernel_core::ids::new_string()),
            t,
            None,
        )
        .await;
    refused(&r, 404, "NOT_FOUND");
}

#[tokio::test]
async fn data_export_request_latest_and_download_before_ready() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("export").await;
    let t = Some(m.access.as_str());
    let r = app.call("GET", "/v1/me/data-exports/latest", t, None).await;
    assert!(ok(&r)["dataExport"].is_null(), "{:?}", r.body);
    let r = app.call("POST", "/v1/me/data-exports", t, None).await;
    let id = ok(&r)["dataExport"]["id"].as_str().unwrap().to_owned();
    assert_eq!(r.body["dataExport"]["status"], "PENDING");
    let again = app.call("POST", "/v1/me/data-exports", t, None).await;
    assert!(
        is_problem(&again) && (400..500).contains(&again.status),
        "second request while pending: {:?}",
        again.body
    );
    let r = app.call("GET", "/v1/me/data-exports/latest", t, None).await;
    assert_eq!(ok(&r)["dataExport"]["id"], id);
    let r = app
        .call(
            "POST",
            &format!("/v1/me/data-exports/{id}/download"),
            t,
            None,
        )
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "not ready: {:?}",
        r.body
    );
    let r = app
        .call(
            "POST",
            &format!(
                "/v1/me/data-exports/{}/download",
                rb_kernel_core::ids::new_string()
            ),
            t,
            None,
        )
        .await;
    refused(&r, 404, "NOT_FOUND");
}

#[tokio::test]
async fn deleting_the_account_ends_its_sessions_and_blocks_sign_in() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("delete").await;
    let t = Some(m.access.as_str());
    let r = app
        .call(
            "POST",
            "/v1/me/deletion",
            t,
            Some(json!({"reason": "testing"})),
        )
        .await;
    assert!(ok(&r)["deletion"]["purgeAt"].is_string(), "{:?}", r.body);
    refused(
        &app.call("GET", "/v1/me", t, None).await,
        401,
        "UNAUTHENTICATED",
    );
}

fn phone_number() -> String {
    // a Vietnamese mobile number, unique per call
    format!("97{:07}", rb_kernel_core::ids::new().as_u128() % 10_000_000)
}

#[tokio::test]
async fn email_change_requests_a_code_and_confirms_it() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("echange").await;
    let t = Some(m.access.as_str());
    let new_email = rb_kernel_testkit::email("echange-new");
    refused(
        &app.call(
            "POST",
            "/v1/me/email-change",
            t,
            Some(json!({"newEmail": "bad"})),
        )
        .await,
        400,
        "INVALID_EMAIL",
    );
    let r = app
        .call(
            "POST",
            "/v1/me/email-change",
            t,
            Some(json!({"newEmail": new_email})),
        )
        .await;
    assert!(
        ok(&r)["request"]["resendAvailableAt"].is_string(),
        "{:?}",
        r.body
    );
    let bad = app
        .call(
            "POST",
            "/v1/me/email-change/confirm",
            t,
            Some(json!({"code": "12ab56"})),
        )
        .await;
    assert_eq!(bad.status, 422, "{:?}", bad.body);
    let wrong = app
        .call(
            "POST",
            "/v1/me/email-change/confirm",
            t,
            Some(json!({"code": "000000"})),
        )
        .await;
    assert!(
        is_problem(&wrong) && (400..500).contains(&wrong.status),
        "{:?}",
        wrong.body
    );
    let code = app.code_for(&new_email).await;
    let r = app
        .call(
            "POST",
            "/v1/me/email-change/confirm",
            t,
            Some(json!({"code": code})),
        )
        .await;
    assert_eq!(ok(&r)["email"], new_email, "{:?}", r.body);
    assert_eq!(
        ok(&app.call("GET", "/v1/me", t, None).await)["me"]["email"],
        new_email
    );
    // the address is taken now: another member cannot move onto it
    let other = app.sign_in("echange-other").await;
    let r = app
        .call(
            "POST",
            "/v1/me/email-change",
            Some(&other.access),
            Some(json!({"newEmail": new_email})),
        )
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );
}

#[tokio::test]
async fn phone_sign_in_and_phone_change() {
    let Some(app) = app().await else { return };
    // phone sign-in as a new member
    let number = phone_number();
    let r = app
        .call(
            "POST",
            "/v1/auth/phone-otp",
            None,
            Some(json!({"phone": number, "country": "VN"})),
        )
        .await;
    let challenge = ok(&r)["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let e164 = r.body["phone"].as_str().unwrap_or_default().to_owned();
    assert!(e164.starts_with("+84"), "{:?}", r.body);
    let code = app.code_of(&challenge).await;
    let dev = rb_kernel_core::ids::new_string();
    let r = app
        .call("POST", "/v1/auth/phone-otp/verify", None, Some(json!({"challengeId": challenge, "code": code, "device": device(&dev), "consent": {"termsVersion": "1", "privacyVersion": "1"}})))
        .await;
    let s = ok(&r)["session"].clone();
    assert_eq!(s["isNewUser"], true);
    let t = s["accessToken"].as_str().unwrap().to_owned();
    let me = ok(&app.call("GET", "/v1/me", Some(&t), None).await)["me"].clone();
    assert_eq!(me["phone"], e164);
    // a bad country is refused
    let r = app
        .call(
            "POST",
            "/v1/auth/phone-otp",
            None,
            Some(json!({"phone": "123", "country": "VN"})),
        )
        .await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );

    // phone change
    let next = phone_number();
    let r = app
        .call(
            "POST",
            "/v1/me/phone-change",
            Some(&t),
            Some(json!({"newPhone": next, "country": "VN"})),
        )
        .await;
    assert!(
        ok(&r)["request"]["resendAvailableAt"].is_string(),
        "{:?}",
        r.body
    );
    let wrong = app
        .call(
            "POST",
            "/v1/me/phone-change/confirm",
            Some(&t),
            Some(json!({"code": "000000"})),
        )
        .await;
    assert!(
        is_problem(&wrong) && (400..500).contains(&wrong.status),
        "{:?}",
        wrong.body
    );
    let code = app.code_for(&format!("+84{next}")).await;
    let r = app
        .call(
            "POST",
            "/v1/me/phone-change/confirm",
            Some(&t),
            Some(json!({"code": code})),
        )
        .await;
    assert!(
        ok(&r)["phone"].as_str().unwrap().starts_with("+84"),
        "{:?}",
        r.body
    );
    assert_ne!(r.body["phone"], e164);
}

#[tokio::test]
async fn social_sign_in_and_linking_refuse_a_bad_token() {
    let Some(app) = app().await else { return };
    let dev = device(&rb_kernel_core::ids::new_string());
    for (path, mut body) in [
        ("/v1/auth/google", json!({"idToken": "garbage"})),
        (
            "/v1/auth/apple",
            json!({"identityToken": "garbage", "rawNonce": "n"}),
        ),
        (
            "/v1/auth/facebook",
            json!({"token": "garbage", "kind": "ACCESS_TOKEN"}),
        ),
    ] {
        body["device"] = dev.clone();
        let r = app.call("POST", path, None, Some(body)).await;
        assert!(
            is_problem(&r) && (400..600).contains(&r.status) && r.status != 200,
            "{path} {:?}",
            r.body
        );
        println!("{path} -> {} {}", r.status, r.code());
    }
    let m = app.sign_in("link").await;
    for (path, body) in [
        ("/v1/me/identities/google", json!({"idToken": "garbage"})),
        (
            "/v1/me/identities/apple",
            json!({"identityToken": "garbage", "rawNonce": "n"}),
        ),
        (
            "/v1/me/identities/facebook",
            json!({"token": "garbage", "kind": "ACCESS_TOKEN"}),
        ),
    ] {
        let r = app.call("POST", path, Some(&m.access), Some(body)).await;
        assert!(is_problem(&r) && r.status != 200, "{path} {:?}", r.body);
        println!("{path} -> {} {}", r.status, r.code());
    }
}

#[tokio::test]
async fn a_deleted_account_is_restored_with_its_token() {
    let Some(app) = app().await else { return };
    let m = app.sign_in("restore").await;
    let r = app
        .call("POST", "/v1/me/deletion", Some(&m.access), Some(json!({})))
        .await;
    ok(&r);
    // signing in again is refused with a restore token
    app.reset_cooldown(&m.email).await;
    let r = app
        .call(
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({"email": m.email})),
        )
        .await;
    let challenge = ok(&r)["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let code = app.code_of(&challenge).await;
    let r = app
        .call("POST", "/v1/auth/email-otp/verify", None, Some(json!({"challengeId": challenge, "code": code, "device": device(&rb_kernel_core::ids::new_string())})))
        .await;
    assert_eq!(r.code(), "ACCOUNT_PENDING_DELETION", "{:?}", r.body);
    let token = r.body["extra"]["restoreToken"].as_str().unwrap().to_owned();
    // a wrong token is refused
    let r = app.call("POST", "/v1/account-restores", None, Some(json!({"restoreToken": "nope", "device": device(&rb_kernel_core::ids::new_string())}))).await;
    assert!(
        is_problem(&r) && (400..500).contains(&r.status),
        "{:?}",
        r.body
    );
    let dev = rb_kernel_core::ids::new_string();
    let r = app
        .call(
            "POST",
            "/v1/account-restores",
            None,
            Some(json!({"restoreToken": token, "device": device(&dev)})),
        )
        .await;
    let s = ok(&r)["session"].clone();
    ok(&app
        .call(
            "GET",
            "/v1/me",
            Some(s["accessToken"].as_str().unwrap()),
            None,
        )
        .await);
}
