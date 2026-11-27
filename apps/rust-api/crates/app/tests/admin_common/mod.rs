//! Shared harness of the admin suites: the real modules on the memory drivers and a
//! Postgres migrated by `rb_bin_cli migrate` (`TEST_DATABASE_URL`, skipped when unset), driven in
//! process through tower `oneshot`; staff are seeded straight in Postgres and given a signed staff
//! token.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use rb_app::{Runtime, modules};
use rb_infra_security::{AUDIENCE_ADMIN, Claims};
use rb_kernel_config::{Config, Vars};
use rb_kernel_http::{HttpSettings, Readiness};
use rb_mod_admin::domain::totp;
use serde_json::{Value, json};
use tower::ServiceExt;

pub const PASSWORD: &str = "Correct-Horse-Battery-1";

pub struct App {
    pub router: Router,
    pub rt: Runtime,
}

pub struct Resp {
    pub status: u16,
    pub body: Value,
    pub content_type: String,
    /// The `Retry-After` header, when there is one.
    pub retry_after: Option<String>,
}

impl Resp {
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or("")
    }
}

pub struct Staff {
    pub id: String,
    pub email: String,
    pub role: String,
    pub secret: String,
    pub token: String,
    pub session: String,
}

pub async fn app() -> Option<App> {
    let url = std::env::var("TEST_DATABASE_URL").ok()?;
    let pairs = [
        ("DATABASE_URL", url.as_str()),
        ("AUTH_OTP_SECRET", "otp-secret-otp-secret-otp-secret"),
        ("SMTP_HOST", ""),
        (
            "APP_ENCRYPTION_KEY",
            "MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=",
        ),
    ];
    app_with(&pairs).await
}

/// The app on explicit config pairs.
pub async fn app_with(pairs: &[(&str, &str)]) -> Option<App> {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter("warn")
        .try_init();
    let pairs = pairs.to_vec();
    let cfg = Config::from_vars(&Vars::from_pairs(pairs)).unwrap();
    let rt = Runtime::build(cfg).await.unwrap();
    let mods = modules::build(&rt.deps).unwrap();
    let settings = HttpSettings::from_config(&rt.deps.config);
    let routers = mods.iter().map(|m| m.router()).collect();
    let (router, _) = rb_kernel_http::build(&settings, routers, &Readiness::new(vec![]));
    std::mem::forget(mods);
    Some(App { router, rt })
}

/// The app on `pairs` with the mailer replaced by a [`CaptureMailer`] (templates rendered), and
/// that mailer.
pub async fn app_capturing_mail(
    pairs: &[(&str, &str)],
) -> Option<(App, std::sync::Arc<rb_kernel_testkit::CaptureMailer>)> {
    let pairs = pairs.to_vec();
    let cfg = Config::from_vars(&Vars::from_pairs(pairs)).unwrap();
    let rt = Runtime::build(cfg).await.unwrap();
    let mailer = std::sync::Arc::new(rb_kernel_testkit::CaptureMailer::new());
    let mut deps = rt.deps.clone();
    deps.mailer = mailer.clone();
    deps.mail = std::sync::Arc::new(rb_infra_mailer::TemplatedMailer::new(
        rb_infra_mailer::Renderer::embedded(),
        mailer.clone(),
    ));
    let mods = modules::build(&deps).unwrap();
    let settings = HttpSettings::from_config(&deps.config);
    let routers = mods.iter().map(|m| m.router()).collect();
    let (router, _) = rb_kernel_http::build(&settings, routers, &Readiness::new(vec![]));
    std::mem::forget(mods);
    Some((App { router, rt }, mailer))
}

fn octet() -> u8 {
    (rb_kernel_core::ids::new().as_u128() % 250) as u8 + 1
}

impl App {
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Resp {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-forwarded-for", format!("203.0.{}.{}", octet(), octet()));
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
        let retry_after = resp
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22)
            .await
            .unwrap();
        Resp {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            content_type,
            retry_after,
        }
    }

    pub fn pool(&self) -> &sqlx::PgPool {
        self.rt.deps.db.pool()
    }

    /// A staff account with an enrolled authenticator, a live session and a signed access token.
    pub async fn staff(&self, role: &str) -> Staff {
        self.staff_with(role, true).await
    }

    /// Like [`Self::staff`]; `enrolled` false leaves the authenticator unset (no token works).
    pub async fn staff_with(&self, role: &str, enrolled: bool) -> Staff {
        let email = rb_kernel_testkit::email(&format!("staff-{}", role.to_lowercase()));
        let hash = self.rt.deps.hasher.hash(PASSWORD).await.unwrap();
        let secret = totp::new_totp_secret();
        let enc = self.rt.deps.cipher.encrypt(&secret).unwrap();
        let db = &self.rt.deps.db;
        let id = rb_kernel_testkit::seed_staff(
            db,
            &email,
            role,
            &hash,
            enrolled.then_some(enc.as_str()),
        )
        .await;
        let refresh = rb_kernel_core::ids::new_string();
        let session = rb_kernel_testkit::seed_staff_session(
            db,
            &id,
            &rb_mod_admin::domain::secrets::refresh_hash(&refresh),
        )
        .await;
        let token = self.token_of(&id, &session);
        Staff {
            id,
            email,
            role: role.to_owned(),
            secret,
            token,
            session,
        }
    }

    pub fn token_of(&self, admin: &str, session: &str) -> String {
        let mut claims = Claims::new(admin, session, AUDIENCE_ADMIN);
        claims.id = rb_kernel_core::ids::new_string();
        claims.issued_at = Some(chrono::Utc::now());
        self.rt
            .deps
            .tokens
            .issue(claims, chrono::TimeDelta::minutes(10))
            .unwrap()
            .value
    }

    /// The TOTP code of `secret` at `offset` steps from now.
    pub fn code(secret: &str, offset: i64) -> String {
        let key = totp::base32_decode(secret).unwrap();
        let step = chrono::Utc::now().timestamp() / totp::TOTP_PERIOD + offset;
        totp::hotp(&key, step as u64)
    }
}

pub fn audit_actions(rows: &Value) -> Vec<String> {
    rows["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["action"].as_str().unwrap().to_owned())
        .collect()
}

pub fn body(v: Value) -> Option<Value> {
    Some(v)
}

pub fn creds(s: &Staff) -> Value {
    json!({"email": s.email, "password": PASSWORD})
}
