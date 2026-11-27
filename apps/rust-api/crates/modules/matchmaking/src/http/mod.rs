//! The HTTP layer: one file per operation, named after its `operationId` in snake_case.

mod cancel_matchmaking_request;
mod create_matchmaking_request;
mod matchmaking_request;
mod rejoin_match;
mod schemas;

use std::sync::Arc;

use rb_kernel_http::{ModuleRouter, OpenApiRouter, routes};

use crate::app::UseCases;

/// The module's routes and their contract, the use cases applied as state.
pub fn router(cases: Arc<UseCases>) -> ModuleRouter {
    OpenApiRouter::new()
        .routes(routes!(
            create_matchmaking_request::create_matchmaking_request
        ))
        .routes(routes!(
            matchmaking_request::matchmaking_request,
            cancel_matchmaking_request::cancel_matchmaking_request
        ))
        .routes(routes!(rejoin_match::rejoin_match))
        // gen:operations
        .with_state(cases)
}
