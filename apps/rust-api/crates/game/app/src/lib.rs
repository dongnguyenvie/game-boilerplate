//! The game server composition root (`docs/specs/server.md` §5.7): config, adapters, the mode
//! table and observability. `bins/game` adds runtimes, OS hooks and the allocator.

pub mod adapters;
mod config;
pub mod modes;
pub mod observe;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rb_game_host::{HostConfig, Providers, RoomDirectory};
use rb_game_net::{SessionConfig, WsConfig};
use rb_game_room::RoomDefaults;
use rb_game_shard::ShardConfig;
use rb_game_ticket::TicketVerifier;

pub use config::{DirectoryKind, GameConfig, LOADBOT_KIDS, parse_ticket_keys};

use crate::adapters::{
    CacheDirectory, DevDirectory, LogResultSink, NoopReplayStore, TicketJoinVerifier,
};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("config: {0}")]
    Config(String),
    #[error("observability: {0}")]
    Observability(String),
    #[error("directory: {0}")]
    Directory(String),
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Host config and adapters from `cfg`. Shard thread hooks (pinning, priority) are set by the
/// binary on the returned `ShardConfig`s.
pub async fn build(cfg: &GameConfig) -> Result<(HostConfig, Providers), AppError> {
    let verifier = TicketVerifier::new(&cfg.server_id, &cfg.ticket_keys)
        .map_err(|e| AppError::Config(format!("GAME_TICKET_KEYS: {e}")))?;
    let directory: Arc<dyn RoomDirectory> = match cfg.directory {
        DirectoryKind::Dev => {
            tracing::warn!(
                mode = cfg.dev_mode,
                "dev directory: any match id opens a room here"
            );
            Arc::new(DevDirectory {
                server_id: cfg.server_id.clone(),
                mode: cfg.dev_mode,
            })
        }
        DirectoryKind::Redis => {
            let cache = rb_infra_cache::redis_driver::RedisCache::connect(
                &cfg.redis_url,
                &cfg.redis_prefix,
            )
            .await
            .map_err(|e| AppError::Directory(e.to_string()))?;
            Arc::new(CacheDirectory(Arc::new(cache)))
        }
    };
    let providers = Providers {
        verifier: Arc::new(TicketJoinVerifier(verifier)),
        directory,
        results: Arc::new(LogResultSink),
        replays: Arc::new(NoopReplayStore),
        unix_ms: Arc::new(unix_ms),
    };
    let mut ws = WsConfig::new(cfg.bind);
    ws.allowed_origins = cfg.allowed_origins.clone();
    let shards = (0..cfg.shard_count())
        .map(|i| {
            let mut s = ShardConfig::new(i as u16);
            s.max_rooms = cfg.max_rooms_per_shard;
            s.spin_us = cfg.spin_us;
            s
        })
        .collect();
    let host = HostConfig {
        server_id: cfg.server_id.clone(),
        region: cfg.region.clone(),
        public_url: cfg.public_url.clone(),
        ws,
        session: SessionConfig::default(),
        admin_bind: cfg.admin_bind,
        shards,
        modes: modes::MODES,
        room_defaults: RoomDefaults {
            // Agent debug: rooms keep states for `/debug/desyncs` (`docs/debug.md`).
            keep_states: if cfg!(feature = "agent-debug") { 8 } else { 0 },
            ..RoomDefaults::default()
        },
        drain_grace: cfg.drain_grace,
        debug: observe::debug_logs(),
    };
    Ok((host, providers))
}
