//! The HTTP layer: one file per operation, named after its `operationId` in snake_case, each with
//! its handler and its query / path / response DTOs. `router` lists them; `rb_app` nests the
//! result under `/v1`. Shapes are checked by `pnpm check:rust-contract`.

mod admin_app_config;
mod admin_legal_document;
mod admin_publish_legal_document;
mod admin_update_app_config;
mod app_status;
mod legal_document;
mod legal_document_versions;
mod schemas;

use std::sync::Arc;

use rb_kernel_http::{ModuleRouter, OpenApiRouter, routes};

use crate::app::UseCases;

/// The module's routes and their contract, the use cases applied as state.
pub fn router(cases: Arc<UseCases>) -> ModuleRouter {
    OpenApiRouter::new()
        .routes(routes!(app_status::app_status))
        .routes(routes!(legal_document_versions::legal_document_versions))
        .routes(routes!(legal_document::legal_document))
        .routes(routes!(admin_app_config::admin_app_config))
        .routes(routes!(admin_update_app_config::admin_update_app_config))
        .routes(routes!(
            admin_publish_legal_document::admin_publish_legal_document
        ))
        .routes(routes!(admin_legal_document::admin_legal_document))
        .with_state(cases)
}
