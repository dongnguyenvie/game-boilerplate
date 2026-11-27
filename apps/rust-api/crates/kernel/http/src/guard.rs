//! Member and staff guards.
//!
//! [`Guards`] holds the two validators, bound late: `rb_app` builds one `Guards` into `Deps` before
//! any module, the auth module binds the [`MemberValidator`] and the admin module the
//! [`AdminValidator`] in their constructors, so the module order is free. A handler asks for the
//! signed-in caller with the [`MemberAuth`] or [`AdminAuth`] extractor, which reads `Authorization:
//! Bearer <token>` and calls the bound validator:
//!
//! - no header, or not the `bearer ` scheme (case-insensitive): 401 `UNAUTHENTICATED`
//!   (`missing bearer token`);
//! - no validator bound: 500 `INTERNAL`;
//! - the validator refuses: its [`AppError`] as is (`SESSION_REVOKED`, `ACCOUNT_BANNED`, ...).
//!
//! The router state gives the extractor the `Guards` through [`GuardState`]: a module implements it
//! on its own state (its use cases keep the `Arc<Guards>` of `Deps`). The realtime upgrade reads
//! its token from the subprotocol and stays in `rb_infra_realtime`.
//!
//! An operation declares its scheme exactly: `security(("memberBearer" = []))` or
//! `security(("adminBearer" = []))` in `#[utoipa::path]` (the names are
//! [`SCHEME_MEMBER`](crate::openapi::SCHEME_MEMBER) and [`SCHEME_ADMIN`](crate::openapi::SCHEME_ADMIN)).
//!
//! ```ignore
//! #[utoipa::path(get, path = "/me", tag = "users", security(("memberBearer" = [])), ...)]
//! async fn me(State(cases): State<Arc<UseCases>>, MemberAuth(me): MemberAuth) -> HttpResult<...> {
//!     cases.me(&me.user_id).await
//! }
//! ```

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use rb_kernel_core::AppError;

use crate::error::HttpError;

/// What a validator returns.
pub type ValidateFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;

/// The signed-in member of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberPrincipal {
    pub user_id: String,
    pub session_id: String,
    /// The account status (`ACTIVE`, `PENDING_DELETION`, ...).
    pub status: String,
}

/// The signed-in staff account of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminPrincipal {
    pub admin_id: String,
    pub session_id: String,
    /// The role name (`rb_kernel_core` `RoleName`).
    pub role: String,
}

/// Checks a member access token (implemented by the auth module). A refusal is an
/// [`AppError`] the guard answers as is.
pub trait MemberValidator: Send + Sync {
    fn validate_member_token<'a>(&'a self, token: &'a str) -> ValidateFuture<'a, MemberPrincipal>;
}

/// Checks an admin access token (implemented by the admin module).
pub trait AdminValidator: Send + Sync {
    fn validate_admin_token<'a>(&'a self, token: &'a str) -> ValidateFuture<'a, AdminPrincipal>;
}

/// A second bind of the same validator: a boot error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyBound(pub &'static str);

impl fmt::Display for AlreadyBound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "guards: the {} validator is already bound", self.0)
    }
}

impl std::error::Error for AlreadyBound {}

/// The validators of the guards, each bound once after the modules are built. One instance in
/// `Deps`, no global.
#[derive(Default)]
pub struct Guards {
    member: OnceLock<Arc<dyn MemberValidator>>,
    admin: OnceLock<Arc<dyn AdminValidator>>,
}

impl fmt::Debug for Guards {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Guards")
            .field("member", &self.member.get().is_some())
            .field("admin", &self.admin.get().is_some())
            .finish()
    }
}

impl Guards {
    /// Guards with no validator bound.
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds the member validator; a second bind fails.
    pub fn bind_member(&self, v: Arc<dyn MemberValidator>) -> Result<(), AlreadyBound> {
        self.member.set(v).map_err(|_| AlreadyBound("member"))
    }

    /// Binds the admin validator; a second bind fails.
    pub fn bind_admin(&self, v: Arc<dyn AdminValidator>) -> Result<(), AlreadyBound> {
        self.admin.set(v).map_err(|_| AlreadyBound("admin"))
    }

    /// The member of `authorization` (the raw header).
    pub async fn member(&self, authorization: Option<&str>) -> Result<MemberPrincipal, AppError> {
        let token = bearer(authorization).ok_or_else(missing)?;
        let v = self.member.get().ok_or_else(unbound)?;
        v.validate_member_token(token).await
    }

    /// The staff account of `authorization` (the raw header).
    pub async fn admin(&self, authorization: Option<&str>) -> Result<AdminPrincipal, AppError> {
        let token = bearer(authorization).ok_or_else(missing)?;
        let v = self.admin.get().ok_or_else(unbound)?;
        v.validate_admin_token(token).await
    }
}

fn missing() -> AppError {
    AppError::unauthenticated("missing bearer token")
}

fn unbound() -> AppError {
    AppError::internal("middleware: no validator bound")
}

/// The token of an `Authorization` header: the `bearer ` scheme in any case, then the rest trimmed
/// (a header no longer than the prefix is refused).
fn bearer(header: Option<&str>) -> Option<&str> {
    const PREFIX: &str = "bearer ";
    let h = header?;
    if h.len() <= PREFIX.len() || !h.is_char_boundary(PREFIX.len()) {
        return None;
    }
    let (scheme, rest) = h.split_at(PREFIX.len());
    scheme.eq_ignore_ascii_case(PREFIX).then(|| rest.trim())
}

/// A router state that gives the guard extractors the [`Guards`] of `Deps`.
pub trait GuardState {
    fn guards(&self) -> &Guards;
}

impl GuardState for Guards {
    fn guards(&self) -> &Guards {
        self
    }
}

impl<T: GuardState + ?Sized> GuardState for Arc<T> {
    fn guards(&self) -> &Guards {
        (**self).guards()
    }
}

fn authorization(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
}

/// The signed-in member; refuses the request otherwise.
#[derive(Debug, Clone)]
pub struct MemberAuth(pub MemberPrincipal);

impl<S> FromRequestParts<S> for MemberAuth
where
    S: GuardState + Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let m = state.guards().member(authorization(parts)).await?;
        Ok(Self(m))
    }
}

/// The signed-in staff account; refuses the request otherwise.
#[derive(Debug, Clone)]
pub struct AdminAuth(pub AdminPrincipal);

impl<S> FromRequestParts<S> for AdminAuth
where
    S: GuardState + Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let a = state.guards().admin(authorization(parts)).await?;
        Ok(Self(a))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::Router;
    use axum::extract::State;
    use axum::http::Request;
    use axum::routing::get;
    use rb_kernel_core::{AppError, codes};

    use super::{
        AdminAuth, AdminPrincipal, AdminValidator, AlreadyBound, GuardState, Guards, MemberAuth,
        MemberPrincipal, MemberValidator, ValidateFuture, bearer,
    };
    use crate::testutil::{call, capture_logs, json_of, settings};
    use crate::{Json, ModuleRouter, OpenApiRouter, Readiness, build};

    /// A module state holding the `Guards` of `Deps`, as a module's use cases do.
    struct Cases {
        guards: Arc<Guards>,
    }

    impl GuardState for Cases {
        fn guards(&self) -> &Guards {
            &self.guards
        }
    }

    async fn me(State(_): State<Arc<Cases>>, MemberAuth(m): MemberAuth) -> Json<String> {
        Json(m.user_id)
    }

    async fn staff(AdminAuth(a): AdminAuth) -> Json<String> {
        Json(a.role)
    }

    /// The extractors in handlers of a module router (the acceptance sample).
    fn sample(guards: Arc<Guards>) -> ModuleRouter {
        OpenApiRouter::new()
            .route("/me", get(me))
            .route("/staff", get(staff))
            .with_state(Arc::new(Cases { guards }))
    }

    fn serve(guards: Arc<Guards>) -> Router {
        build(&settings(), vec![sample(guards)], &Readiness::default()).0
    }

    /// Accepts any token but `revoked`, which it refuses with `SESSION_REVOKED`; the principal
    /// carries the token it was given.
    struct Validator;

    fn check(token: &str) -> Result<(), AppError> {
        if token == "revoked" {
            return Err(AppError::new(
                401,
                codes::SESSION_REVOKED,
                "session revoked",
            ));
        }
        Ok(())
    }

    impl MemberValidator for Validator {
        fn validate_member_token<'a>(
            &'a self,
            token: &'a str,
        ) -> ValidateFuture<'a, MemberPrincipal> {
            Box::pin(async move {
                check(token)?;
                Ok(MemberPrincipal {
                    user_id: token.to_owned(),
                    session_id: "s".to_owned(),
                    status: "ACTIVE".to_owned(),
                })
            })
        }
    }

    impl AdminValidator for Validator {
        fn validate_admin_token<'a>(
            &'a self,
            token: &'a str,
        ) -> ValidateFuture<'a, AdminPrincipal> {
            Box::pin(async move {
                check(token)?;
                Ok(AdminPrincipal {
                    admin_id: "a".to_owned(),
                    session_id: "s".to_owned(),
                    role: format!("role-of-{token}"),
                })
            })
        }
    }

    /// Guards with both validators bound.
    fn bound() -> Arc<Guards> {
        let g = Guards::new();
        g.bind_member(Arc::new(Validator)).unwrap();
        g.bind_admin(Arc::new(Validator)).unwrap();
        Arc::new(g)
    }

    /// GET `path` with the `Authorization` header `auth` (none when `None`): status, code, body.
    async fn get_with(
        app: &Router,
        path: &str,
        auth: Option<&str>,
    ) -> (u16, String, serde_json::Value) {
        let mut req = Request::builder().uri(path);
        if let Some(a) = auth {
            req = req.header("authorization", a);
        }
        let res = call(app, req.body(axum::body::Body::empty()).unwrap()).await;
        let (status, _, body) = json_of(res).await;
        let code = body["code"].as_str().unwrap_or("").to_owned();
        (status.as_u16(), code, body)
    }

    #[test]
    fn bearer_parses_like_go() {
        assert_eq!(bearer(Some("Bearer abc")), Some("abc"));
        assert_eq!(bearer(Some("bearer abc")), Some("abc"));
        assert_eq!(bearer(Some("BEARER abc")), Some("abc"));
        assert_eq!(bearer(Some("bEaReR   abc  ")), Some("abc"));
        // the scheme alone, with or without its space, has no token
        assert_eq!(bearer(Some("Bearer ")), None);
        assert_eq!(bearer(Some("Bearer")), None);
        // only blanks after the scheme: an empty token, which the validator refuses
        assert_eq!(bearer(Some("Bearer    ")), Some(""));
        assert_eq!(bearer(Some("Basic dXNlcjpwYXNz")), None);
        assert_eq!(bearer(Some("Bearerabc")), None);
        assert_eq!(bearer(Some("Token abc")), None);
        assert_eq!(bearer(Some("")), None);
        assert_eq!(bearer(None), None);
        // a multi-byte character across the prefix boundary is refused, not a panic
        assert_eq!(bearer(Some("Bearer\u{e9}xyz")), None);
    }

    #[tokio::test]
    async fn missing_header() {
        let app = serve(bound());
        for path in ["/v1/me", "/v1/staff"] {
            let (status, code, body) = get_with(&app, path, None).await;
            assert_eq!(
                (status, code.as_str()),
                (401, codes::UNAUTHENTICATED),
                "{path}"
            );
            assert_eq!(body["detail"], "missing bearer token", "{path}: {body}");
        }
        let g = Guards::new();
        let err = g.member(None).await.unwrap_err();
        assert_eq!((err.status(), err.code()), (401, codes::UNAUTHENTICATED));
        let err = g.admin(None).await.unwrap_err();
        assert_eq!((err.status(), err.code()), (401, codes::UNAUTHENTICATED));
    }

    #[tokio::test]
    async fn wrong_scheme() {
        let app = serve(bound());
        for path in ["/v1/me", "/v1/staff"] {
            for auth in ["Basic dXNlcjpwYXNz", "Bearer ", "Token abc"] {
                let (status, code, _) = get_with(&app, path, Some(auth)).await;
                assert_eq!(
                    (status, code.as_str()),
                    (401, codes::UNAUTHENTICATED),
                    "{path} {auth}"
                );
            }
        }
        // the bearer scheme in any case reaches the validator with the trimmed token
        let (status, _, body) = get_with(&app, "/v1/me", Some("bearer  tok-1 ")).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, "tok-1");
        let (status, _, body) = get_with(&app, "/v1/staff", Some("BEARER tok-2")).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body, "role-of-tok-2");
    }

    #[tokio::test]
    async fn unbound_validator() {
        // the 500 is logged: a subscriber on this thread keeps the log callsite enabled for the
        // other tests that capture it (error::tests::server_error_hides_cause)
        let (logs, _g) = capture_logs();
        let app = serve(Arc::new(Guards::new()));
        for path in ["/v1/me", "/v1/staff"] {
            let (status, code, _) = get_with(&app, path, Some("Bearer tok")).await;
            assert_eq!((status, code.as_str()), (500, codes::INTERNAL), "{path}");
        }
        assert!(
            logs.text().contains("no validator bound"),
            "the log carries the cause"
        );
        // one validator bound leaves the other unbound
        let g = Guards::new();
        g.bind_member(Arc::new(Validator)).unwrap();
        let app = serve(Arc::new(g));
        let (status, _, _) = get_with(&app, "/v1/me", Some("Bearer tok")).await;
        assert_eq!(status, 200);
        let (status, code, _) = get_with(&app, "/v1/staff", Some("Bearer tok")).await;
        assert_eq!((status, code.as_str()), (500, codes::INTERNAL));
        // a missing header is still answered 401 before the validator is looked up
        let (status, code, _) = get_with(&app, "/v1/staff", None).await;
        assert_eq!((status, code.as_str()), (401, codes::UNAUTHENTICATED));
    }

    #[tokio::test]
    async fn refusal_passes_through() {
        let app = serve(bound());
        for path in ["/v1/me", "/v1/staff"] {
            let (status, code, _) = get_with(&app, path, Some("Bearer revoked")).await;
            assert_eq!(
                (status, code.as_str()),
                (401, codes::SESSION_REVOKED),
                "{path}"
            );
        }
        let err = bound().member(Some("Bearer revoked")).await.unwrap_err();
        assert_eq!((err.status(), err.code()), (401, codes::SESSION_REVOKED));
    }

    #[test]
    fn second_bind_fails() {
        let g = bound();
        assert_eq!(
            g.bind_member(Arc::new(Validator)),
            Err(AlreadyBound("member"))
        );
        assert_eq!(
            g.bind_admin(Arc::new(Validator)),
            Err(AlreadyBound("admin"))
        );
        assert_eq!(
            AlreadyBound("admin").to_string(),
            "guards: the admin validator is already bound"
        );
    }
}
