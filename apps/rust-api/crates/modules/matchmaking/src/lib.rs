//! `rb_mod_matchmaking` (`docs/specs/server.md` §5.9): queues, match forming and join tickets.
//! It writes match specs to the game directory in the shared cache and never calls a game node.
//!
//! Layout as every module: [`domain`] (no IO), [`app`] (one use case per file, ports),
//! [`infra`] (sqlx, cache, ticket key), [`http`] (one file per operation).

pub mod app;
pub mod domain;
pub mod http;
pub mod infra;

use std::sync::Arc;

use rb_infra_queue::HandlerOptions;
use rb_kernel_platform::{Deps, EventRouter, JobRegistry, Module, ModuleRouter, QueueError};
use serde::{Deserialize, Serialize};

use crate::app::UseCases;
use crate::domain::{FORM_MATCHES_JOB, RECORD_RESULT_JOB};

/// The module name: the tag of its operations.
pub const NAME: &str = "matchmaking";

/// The payload of `matchmaking.record-result`, fixed here; M7 adds its handler in bins/worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordResultPayload {
    pub match_id: String,
    pub end_tick: u32,
    pub aborted: bool,
    pub winner_slot: Option<u8>,
    pub scores: Vec<i32>,
}

/// The job name of [`RecordResultPayload`].
pub const RECORD_RESULT: &str = RECORD_RESULT_JOB;

/// The seed of the dev pair in `.env.example` (DEV ONLY, public): used when no key is set, which
/// production refuses at boot.
const DEV_SEED: [u8; 32] = [
    85, 144, 240, 167, 114, 50, 239, 7, 141, 190, 41, 250, 209, 108, 8, 10, 232, 129, 80, 62, 29,
    85, 107, 97, 120, 121, 64, 115, 213, 59, 225, 170,
];

pub struct MatchmakingModule {
    cases: Arc<UseCases>,
}

impl MatchmakingModule {
    /// Wires the adapters on the shared components; no query, no dial.
    pub fn new(deps: &Deps) -> Self {
        let mm = &deps.config.matchmaking;
        let kid = mm.ticket_kid;
        let minter = mm
            .ticket_key
            .as_ref()
            .and_then(|k| match infra::Ed25519TicketMinter::from_base64_seed(kid, k.expose()) {
                Ok(m) => Some(m),
                Err(e) => {
                    tracing::error!(error = %e, "bad MATCHMAKING_TICKET_KEY; using the dev key");
                    None
                }
            })
            .unwrap_or_else(|| infra::Ed25519TicketMinter::from_seed(kid, &DEV_SEED));
        let minter: Arc<dyn app::TicketMinter> = Arc::new(minter);
        let cases = UseCases::new(
            Arc::new(infra::PgStore),
            Arc::new(infra::CacheServerPicker::new(
                deps.cache.clone(),
                mm.game_servers.clone(),
                mm.game_proto,
            )),
            Arc::new(infra::CacheMatchSpecWriter(deps.cache.clone())),
            minter,
            Arc::new(infra::CacheOpenSeats(deps.cache.clone())),
            deps.db.clone(),
            deps.clock.clone(),
            deps.guards.clone(),
            deps.config.is_production(),
            mm.fill_wait,
        );
        Self {
            cases: Arc::new(cases),
        }
    }
}

impl Module for MatchmakingModule {
    fn name(&self) -> &'static str {
        NAME
    }

    fn router(&self) -> ModuleRouter {
        http::router(self.cases.clone())
    }

    fn jobs(&self, jobs: &mut JobRegistry, _outbox: &dyn EventRouter) -> Result<(), QueueError> {
        let cases = self.cases.clone();
        jobs.register_typed(
            FORM_MATCHES_JOB,
            HandlerOptions::default(),
            move |_payload: serde_json::Value, _job| {
                let cases = cases.clone();
                async move { cases.run_form_matches().await }
            },
        )?;
        // Six fields: every second.
        jobs.schedule(
            FORM_MATCHES_JOB,
            "* * * * * *",
            FORM_MATCHES_JOB,
            &serde_json::Value::Null,
        )?;
        Ok(())
    }
}
