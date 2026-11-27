//! The OpenAPI 3.1 document: the info and security schemes (title `API`, version
//! `1.0.0`, no servers, `memberBearer` / `adminBearer`), the `Problem` and `FieldError` components,
//! and a `default` problem response on every operation. Modules contribute their
//! paths through their `OpenApiRouter`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityRequirement, SecurityScheme};
use utoipa::openapi::{
    Components, Content, InfoBuilder, OpenApi, OpenApiBuilder, Ref, RefOr, ResponseBuilder,
};
use utoipa::{PartialSchema, ToSchema};

/// Version of the API contract (`info.version`).
pub const VERSION: &str = "1.0.0";

/// Security scheme of member operations.
pub const SCHEME_MEMBER: &str = "memberBearer";
/// Security scheme of staff operations.
pub const SCHEME_ADMIN: &str = "adminBearer";

/// The `security` of a member operation (`[{memberBearer: []}]`).
/// In `#[utoipa::path]` the same is written `security(("memberBearer" = []))`.
pub fn member_security() -> Vec<SecurityRequirement> {
    vec![SecurityRequirement::new(
        SCHEME_MEMBER,
        Vec::<String>::new(),
    )]
}

/// The `security` of a staff operation (`[{adminBearer: []}]`).
/// In `#[utoipa::path]` the same is written `security(("adminBearer" = []))`.
pub fn admin_security() -> Vec<SecurityRequirement> {
    vec![SecurityRequirement::new(SCHEME_ADMIN, Vec::<String>::new())]
}

// The schema of `rb_kernel_core::FieldError` (kernel/core has no utoipa dependency); a plain
// comment, so the component has no description.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = FieldError)]
pub struct FieldErrorSchema {
    #[serde(default)]
    location: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    value: serde_json::Value,
}

// The schema of `rb_kernel_core::Problem`, field for field (no description).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schema(as = Problem)]
pub struct ProblemSchema {
    /// Stable error code (`rb_kernel_core::codes`); clients branch on it
    #[schema(examples("NOT_FOUND"))]
    code: String,
    /// Human-readable explanation, never parsed by clients
    #[serde(default)]
    detail: String,
    /// Per-field details (validation)
    #[serde(default)]
    errors: Option<Vec<FieldErrorSchema>>,
    /// Code-specific members (retryAfterSeconds, purgeAt, ...)
    #[serde(default)]
    extra: HashMap<String, serde_json::Value>,
    /// Request id, also in the X-Request-Id header
    #[serde(default)]
    request_id: String,
    /// HTTP status code
    status: i64,
    /// HTTP status text
    title: String,
    /// A URI reference for the problem type
    #[serde(rename = "type", default)]
    #[schema(default = "about:blank")]
    type_: String,
}

/// The base document: info, the two bearer schemes, the problem components.
pub fn base() -> OpenApi {
    let mut components = Components::new();
    components.add_security_scheme(SCHEME_MEMBER, bearer("Member access token"));
    components.add_security_scheme(SCHEME_ADMIN, bearer("Admin access token"));
    components.schemas.insert(
        <ProblemSchema as ToSchema>::name().into_owned(),
        <ProblemSchema as PartialSchema>::schema(),
    );
    components.schemas.insert(
        <FieldErrorSchema as ToSchema>::name().into_owned(),
        <FieldErrorSchema as PartialSchema>::schema(),
    );
    OpenApiBuilder::new()
        .info(InfoBuilder::new().title("API").version(VERSION).build())
        .components(Some(components))
        .build()
}

fn bearer(description: &str) -> SecurityScheme {
    let mut http = Http::new(HttpAuthScheme::Bearer);
    http.bearer_format = Some("JWT".to_owned());
    http.description = Some(description.to_owned());
    SecurityScheme::Http(http)
}

/// Adds the `default` problem response (`application/problem+json`, `Problem`) to every operation
/// that has none.
pub fn add_default_problem(doc: &mut OpenApi) {
    for item in doc.paths.paths.values_mut() {
        let ops = [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.options,
            &mut item.head,
            &mut item.patch,
            &mut item.trace,
        ];
        for op in ops.into_iter().flatten() {
            op.responses
                .responses
                .entry("default".to_owned())
                .or_insert_with(|| {
                    RefOr::T(
                        ResponseBuilder::new()
                            .description("Error")
                            .content(
                                rb_kernel_core::problem::CONTENT_TYPE,
                                Content::new(Some(Ref::from_schema_name("Problem"))),
                            )
                            .build(),
                    )
                });
        }
    }
}

/// The document as YAML (`rb_bin_cli openapi`, `/openapi.yaml`).
pub fn to_yaml(doc: &OpenApi) -> Result<String, String> {
    doc.to_yaml().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{SCHEME_ADMIN, SCHEME_MEMBER, VERSION, add_default_problem, base};
    use crate::router::document;
    use crate::testutil::module;

    #[test]
    fn base_document() {
        let v = serde_json::to_value(base()).unwrap();
        assert_eq!(v["info"]["title"], "API");
        assert_eq!(v["info"]["version"], VERSION);
        assert_eq!(VERSION, "1.0.0");
        assert!(
            v.get("servers")
                .is_none_or(|s| s.as_array().is_some_and(Vec::is_empty))
        );
        let schemes = &v["components"]["securitySchemes"];
        assert_eq!(schemes[SCHEME_MEMBER]["scheme"], "bearer");
        assert_eq!(schemes[SCHEME_MEMBER]["bearerFormat"], "JWT");
        assert_eq!(schemes[SCHEME_ADMIN]["scheme"], "bearer");
        let schemas = &v["components"]["schemas"];
        assert!(schemas.get("Problem").is_some() && schemas.get("FieldError").is_some());
        for f in ["code", "status", "title"] {
            assert!(
                schemas["Problem"]["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r == f)
            );
        }
        assert!(schemas["Problem"]["properties"].get("requestId").is_some());
    }

    #[test]
    fn default_problem_response() {
        let mut doc = document(vec![module()]);
        add_default_problem(&mut doc); // idempotent: never replaces
        let v = serde_json::to_value(&doc).unwrap();
        let paths = v["paths"].as_object().unwrap();
        assert!(!paths.is_empty());
        for (path, item) in paths {
            for (method, op) in item.as_object().unwrap() {
                let d = &op["responses"]["default"];
                assert_eq!(
                    d["content"]["application/problem+json"]["schema"]["$ref"],
                    "#/components/schemas/Problem",
                    "{method} {path}"
                );
            }
        }
    }
}
