//! `rb_kernel_http`: the axum layer every module and binary shares.
//! Same headers, CORS, deadlines and problem body on every route.
//!
//! - [`error`]: [`HttpError`] (an [`AppError`](rb_kernel_core::AppError) as an
//!   `application/problem+json` response).
//! - [`extract`]: [`Json`], [`Query`], [`Path`] whose rejections are problems (422
//!   `VALIDATION_FAILED` with `errors`, or the transport code of the status).
//! - [`guard`]: [`MemberAuth`] / [`AdminAuth`] extractors over [`Guards`], whose validators are
//!   bound after the modules are built.
//! - [`context`]: [`RequestContext`] (request id, client IP, user agent) and its middleware.
//! - [`middleware`]: access log, request deadline, panic catch, CORS, the 404 / 405 fallbacks.
//! - [`health`]: `/healthz` (in the contract) and `/readyz` ([`Readiness`], outside it).
//! - [`openapi`]: the base document (info, security schemes, `Problem`) and its assembly.
//! - [`router`]: [`build`] (module routers under `/v1` plus the probes and the middleware stack).
//! - [`server`]: [`serve`] with the HTTP steps of the shutdown, and [`shutdown_signal`].

pub mod ack;
pub mod context;
pub mod error;
pub mod extract;
pub mod guard;
pub mod health;
pub mod middleware;
pub mod openapi;
pub mod page_info;
pub mod router;
pub mod server;

pub use ack::{OkAckOutputBody, OkOutputBody};
pub use context::{Client, HEADER_REQUEST_ID, RequestContext};
pub use error::{HttpError, HttpResult};
pub use extract::{Json, Path, Query};
pub use guard::{
    AdminAuth, AdminPrincipal, AdminValidator, AlreadyBound, GuardState, Guards, MemberAuth,
    MemberPrincipal, MemberValidator, ValidateFuture,
};
pub use health::{CheckFuture, Readiness, ReadyCheck};
pub use page_info::PageInfoBody;
pub use router::{BASE_PATH, HttpSettings, ModuleRouter, build};
pub use server::{ShutdownBudget, serve, shutdown_signal};

/// Re-exported so module crates name one OpenAPI router type and the `routes!` macro.
pub use utoipa_axum::{router::OpenApiRouter, routes};

#[cfg(test)]
pub(crate) mod testutil;
