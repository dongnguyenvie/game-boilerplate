//! [`Runtime`]: the [`Deps`] of the process built from config, with the driver of each component,
//! and what the process closes at shutdown.
//!
//! Providers are plain structs of `Arc<dyn Trait>`: a module takes the fields it needs. Nothing
//! dials at build time but the redis drivers and the redis / postgres queue, which `QUEUE_DRIVER`,
//! `CACHE_DRIVER` and `PUBSUB_DRIVER` ask for; the database is a lazy pool that opens its first
//! connection on first use, so the API boots (`/readyz` 503) while Postgres is down.

use std::sync::Arc;
use std::time::Duration;

use rb_infra_events::{MemoryOutbox, Outbox, PostgresOutbox};
use rb_infra_queue::{
    CleanupOptions, PostgresOptions, Queue, QueueDriver, QueueService, RedisOptions,
};
use rb_infra_security::{Claims, Token, TokenError, TokenProvider};
use rb_kernel_config::{Config, Driver, Secret, SmsProvider};
use rb_kernel_core::{Clock, SystemClock};
use rb_kernel_db::{Db, DbOptions};
use rb_kernel_platform::Deps;
use tokio::time::Instant;

use crate::AppRunError;

/// Entries of the in-process cache.
const MEMORY_CACHE_CAPACITY: u64 = 100_000;

/// The built process: the [`Deps`] handed to modules, the queue's worker role and the outbox the
/// relay drains.
pub struct Runtime {
    /// What modules receive.
    pub deps: Deps,
    /// The queue component, for the worker role ([`QueueService::start`]).
    pub queue: QueueService,
    /// The events outbox: the publisher in [`Deps::events`], the router of every module's
    /// listeners and what the relay drains.
    pub outbox: Arc<dyn Outbox>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

/// The parts that differ between the online and the offline build.
struct Drivers {
    cache: Arc<dyn rb_infra_cache::Cache>,
    pubsub: Arc<dyn rb_infra_pubsub::PubSub>,
    queue: QueueService,
    outbox: Arc<dyn Outbox>,
    mailer: Arc<dyn rb_infra_mailer::Mailer>,
    sms: Arc<dyn rb_infra_sms::Sender>,
    audit: Arc<dyn rb_infra_audit::AuditWriter>,
    analytics: Arc<dyn rb_infra_observability::Analytics>,
}

impl Runtime {
    /// The process build: each component on the driver its config names.
    pub async fn build(cfg: Config) -> Result<Self, AppRunError> {
        let db = lazy_db(&cfg)?;
        let cache: Arc<dyn rb_infra_cache::Cache> = match cfg.drivers.cache {
            Driver::Memory => Arc::new(rb_infra_cache::memory::MemoryCache::new(
                MEMORY_CACHE_CAPACITY,
            )),
            Driver::Redis => Arc::new(
                rb_infra_cache::redis_driver::RedisCache::connect(
                    redis_url(&cfg)?,
                    &cfg.redis.key_prefix,
                )
                .await
                .map_err(|e| AppRunError::component("cache", e))?,
            ),
            Driver::Postgres => return Err(unsupported("cache", "CACHE_DRIVER")),
        };
        let pubsub: Arc<dyn rb_infra_pubsub::PubSub> = match cfg.drivers.pubsub {
            Driver::Memory => Arc::new(rb_infra_pubsub::memory::MemoryPubSub::new(
                rb_infra_pubsub::DEFAULT_BUFFER,
            )),
            Driver::Redis => Arc::new(
                rb_infra_pubsub::redis_driver::RedisPubSub::connect(
                    redis_url(&cfg)?,
                    &cfg.redis.key_prefix,
                    rb_infra_pubsub::DEFAULT_BUFFER,
                )
                .await
                .map_err(|e| AppRunError::component("pubsub", e))?,
            ),
            Driver::Postgres => return Err(unsupported("pubsub", "PUBSUB_DRIVER")),
        };
        let queue = match cfg.drivers.queue {
            Driver::Memory => QueueService::memory(),
            Driver::Postgres => {
                QueueService::connect(QueueDriver::Postgres(PostgresOptions::new(
                    cfg.db.url.expose().as_str(),
                )))
                .await?
            }
            Driver::Redis => {
                let mut o = RedisOptions::new(redis_url(&cfg)?, cfg.redis.key_prefix.as_str());
                o.cleanup = CleanupOptions {
                    interval: cfg.redis.queue_cleanup_interval,
                    done_retention: cfg.redis.queue_done_retention,
                    dead_retention: cfg.redis.queue_dead_retention,
                    batch: cfg.redis.queue_cleanup_batch,
                };
                QueueService::connect(QueueDriver::Redis(o)).await?
            }
        };
        let jobs: Arc<dyn Queue> = Arc::new(queue.clone());
        let outbox: Arc<dyn Outbox> = Arc::new(PostgresOutbox::new(db.clone(), jobs));
        let mailer = mailer(&cfg)?;
        let sms = sms(&cfg, Arc::clone(&mailer))?;
        let analytics = analytics(&cfg)?;
        let drivers = Drivers {
            cache,
            pubsub,
            queue,
            outbox,
            mailer,
            sms,
            audit: Arc::new(rb_infra_audit::PostgresAuditWriter),
            analytics,
        };
        Self::assemble(cfg, db, drivers)
    }

    /// The offline build (`rb_bin_cli openapi`, tools): memory and log drivers, a lazy pool,
    /// nothing dialled, nothing sent.
    pub fn offline(cfg: Config) -> Result<Self, AppRunError> {
        let db = lazy_db(&cfg)?;
        let queue = QueueService::memory();
        let jobs: Arc<dyn Queue> = Arc::new(queue.clone());
        let mailer: Arc<dyn rb_infra_mailer::Mailer> = Arc::new(rb_infra_mailer::LogMailer);
        let drivers = Drivers {
            cache: Arc::new(rb_infra_cache::memory::MemoryCache::new(1_000)),
            pubsub: Arc::new(rb_infra_pubsub::memory::MemoryPubSub::new(
                rb_infra_pubsub::DEFAULT_BUFFER,
            )),
            queue,
            outbox: Arc::new(MemoryOutbox::new(Some(jobs))),
            mailer,
            sms: Arc::new(rb_infra_sms::StubSender),
            audit: Arc::new(rb_infra_audit::MemoryAuditWriter::new()),
            analytics: Arc::new(rb_infra_observability::NoopAnalytics),
        };
        Self::assemble(cfg, db, drivers)
    }

    fn assemble(cfg: Config, db: Db, d: Drivers) -> Result<Self, AppRunError> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let cipher = rb_infra_security::AesGcmCipher::new(secret(&cfg.auth.encryption_key))
            .map_err(|e| AppRunError::component("cipher", e))?;
        let storage = rb_infra_storage::s3::S3Store::new(rb_infra_storage::s3::S3Options {
            bucket: cfg.storage.bucket.clone().unwrap_or_default(),
            region: cfg.storage.region.clone(),
            access_key_id: cfg.storage.access_key_id.clone(),
            secret_access_key: cfg
                .storage
                .secret_access_key
                .as_ref()
                .map(|s| s.expose().clone()),
            endpoint: cfg.storage.endpoint.clone(),
            key_prefix: cfg.storage.key_prefix.clone(),
        })
        .map_err(|e| AppRunError::component("storage", e))?;
        let mail = Arc::new(rb_infra_mailer::TemplatedMailer::new(
            rb_infra_mailer::Renderer::embedded(),
            Arc::clone(&d.mailer),
        ));
        // Argon2id behind a semaphore: bounded memory, fast 503 when saturated.
        let hasher = Arc::new(rb_infra_security::BoundedHasher::new(
            Arc::new(rb_infra_security::Argon2idHasher::new(
                rb_infra_security::Params::default(),
            )),
            rb_infra_security::Bounds {
                concurrency: cfg.limits.password_hash_concurrency,
                max_wait: cfg.limits.password_hash_max_wait,
            },
        ));
        let deps = Deps {
            tokens: tokens(&cfg)?,
            config: Arc::new(cfg),
            db,
            clock,
            ratelimit: Arc::new(rb_infra_ratelimit::FixedWindow::new(
                Arc::clone(&d.cache),
                "",
            )),
            cache: d.cache,
            pubsub: d.pubsub,
            events: Arc::clone(&d.outbox) as Arc<dyn rb_infra_events::Publisher>,
            jobs: Arc::new(d.queue.clone()),
            hasher,
            cipher: Arc::new(cipher),
            storage: Arc::new(storage),
            mailer: d.mailer,
            mail,
            sms: d.sms,
            audit: d.audit,
            analytics: d.analytics,
            guards: Arc::new(rb_kernel_http::Guards::new()),
        };
        Ok(Self {
            deps,
            queue: d.queue,
            outbox: d.outbox,
        })
    }

    /// Closes what the process owns, in reverse build order, each within what is left of
    /// `deadline` (the last step of the shutdown). The hub and the queue workers are closed before by
    /// [`run`](crate::run) in their own steps.
    pub async fn close(self, deadline: Instant) {
        let d = self.deps;
        step("analytics", deadline, async {
            d.analytics.close().await;
            Ok::<(), String>(())
        })
        .await;
        step("pubsub", deadline, async {
            d.pubsub.close().await.map_err(|e| e.to_string())
        })
        .await;
        step("cache", deadline, async {
            d.cache.close().await.map_err(|e| e.to_string())
        })
        .await;
        step("db", deadline, async {
            d.db.close().await;
            Ok::<(), String>(())
        })
        .await;
    }
}

/// Runs one close step within what is left of `deadline`; logs a failure or a timeout.
pub(crate) async fn step(
    name: &'static str,
    deadline: Instant,
    fut: impl Future<Output = Result<(), String>>,
) {
    match tokio::time::timeout_at(deadline, fut).await {
        Ok(Ok(())) => tracing::debug!(component = name, "closed"),
        Ok(Err(e)) => tracing::warn!(component = name, err = %e, "close failed"),
        Err(_) => tracing::warn!(
            component = name,
            "close: past the shutdown deadline, dropped"
        ),
    }
}

fn lazy_db(cfg: &Config) -> Result<Db, AppRunError> {
    let mut o = DbOptions::new(cfg.db.url.expose().as_str());
    o.max_connections = cfg.db.max_open_conns.max(1);
    // A lazy pool keeps no idle connection at boot: the process starts with Postgres down and
    // `/readyz` reports it.
    o.min_connections = 0;
    o.max_lifetime = Some(cfg.db.conn_max_lifetime).filter(|d| !d.is_zero());
    o.statement_timeout = Some(cfg.db.statement_timeout).filter(|d| !d.is_zero());
    o.acquire_timeout = Duration::from_secs(5);
    Db::connect_lazy(&o).map_err(|e| AppRunError::component("db", e))
}

fn secret(s: &Option<Secret<String>>) -> &str {
    s.as_ref().map(|s| s.expose().as_str()).unwrap_or("")
}

fn redis_url(cfg: &Config) -> Result<&str, AppRunError> {
    match secret(&cfg.redis.url) {
        "" => Err(AppRunError::component("redis", "REDIS_URL is not set")),
        url => Ok(url),
    }
}

fn unsupported(component: &'static str, var: &str) -> AppRunError {
    AppRunError::component(
        component,
        format!("{var}=postgres is not a driver of {component}"),
    )
}

/// The JWT provider. Outside production with both JWT keys empty, a throwaway RS256 pair is made at
/// boot: access tokens end at restart. Otherwise without `JWT_PUBLIC_KEY` a provider that
/// refuses every token, so the process (and `cli openapi`) boots and auth answers 401 (production
/// refuses the empty keys in `rb_kernel_config`).
fn tokens(cfg: &Config) -> Result<Arc<dyn TokenProvider>, AppRunError> {
    let private = secret(&cfg.auth.jwt_private_key);
    let public = secret(&cfg.auth.jwt_public_key);
    if private.trim().is_empty() && public.trim().is_empty() && !cfg.is_production() {
        let pair = rb_infra_security::generate_key_pair()
            .map_err(|e| AppRunError::component("tokens", e))?;
        let provider = rb_infra_security::JwtProvider::new(&pair.private_b64, &pair.public_b64)
            .map_err(|e| AppRunError::component("tokens", e))?;
        return Ok(Arc::new(provider));
    }
    if public.trim().is_empty() {
        return Ok(Arc::new(MissingKeys));
    }
    let provider = rb_infra_security::JwtProvider::new(private, public)
        .map_err(|e| AppRunError::component("tokens", e))?;
    Ok(Arc::new(provider))
}

/// A [`TokenProvider`] with no key: signs and verifies nothing.
#[derive(Debug)]
struct MissingKeys;

impl TokenProvider for MissingKeys {
    fn issue(&self, _claims: Claims, _ttl: chrono::Duration) -> Result<Token, TokenError> {
        Err(TokenError::Key("JWT_PRIVATE_KEY is not set".into()))
    }

    fn parse(&self, _token: &str, _audience: &str) -> Result<Claims, TokenError> {
        Err(TokenError::Key("JWT_PUBLIC_KEY is not set".into()))
    }
}

/// `SMTP_HOST` empty: mail is logged (dev); otherwise SMTP.
fn mailer(cfg: &Config) -> Result<Arc<dyn rb_infra_mailer::Mailer>, AppRunError> {
    let m = &cfg.mail;
    if m.smtp_host.trim().is_empty() {
        return Ok(Arc::new(rb_infra_mailer::LogMailer));
    }
    let smtp = rb_infra_mailer::SmtpMailer::new(&rb_infra_mailer::SmtpOptions {
        host: m.smtp_host.clone(),
        port: m.smtp_port,
        user: m.smtp_user.clone().unwrap_or_default(),
        password: secret(&m.smtp_password).to_owned(),
        secure: m.smtp_secure,
        from: m.from.clone(),
    })
    .map_err(|e| AppRunError::component("mailer", e))?;
    Ok(Arc::new(smtp))
}

/// `SMS_PROVIDER`: stub, email (a catch-all SMTP sandbox only) or twilio.
fn sms(
    cfg: &Config,
    mailer: Arc<dyn rb_infra_mailer::Mailer>,
) -> Result<Arc<dyn rb_infra_sms::Sender>, AppRunError> {
    let s = &cfg.sms;
    Ok(match s.provider {
        SmsProvider::Stub => Arc::new(rb_infra_sms::StubSender),
        SmsProvider::Email => {
            if !rb_infra_sms::allowed_smtp_host(&cfg.mail.smtp_host) {
                return Err(AppRunError::component(
                    "sms",
                    "SMS_PROVIDER=email needs SMTP_HOST of a catch-all sandbox (Mailpit)",
                ));
            }
            Arc::new(rb_infra_sms::EmailSandboxSender::new(
                mailer,
                &s.email_domain,
            ))
        }
        SmsProvider::Twilio => Arc::new(rb_infra_sms::TwilioSender::new(
            rb_infra_sms::TwilioOptions {
                account_sid: s.twilio_account_sid.clone().unwrap_or_default(),
                auth_token: secret(&s.twilio_auth_token).to_owned(),
                from: s
                    .twilio_messaging_service_sid
                    .clone()
                    .or_else(|| s.twilio_from.clone())
                    .unwrap_or_default(),
            },
        )),
    })
}

/// PostHog when `POSTHOG_KEY` is set, otherwise nothing is captured.
fn analytics(cfg: &Config) -> Result<Arc<dyn rb_infra_observability::Analytics>, AppRunError> {
    let key = secret(&cfg.observability.posthog_key);
    if key.trim().is_empty() {
        return Ok(Arc::new(rb_infra_observability::NoopAnalytics));
    }
    let ph = rb_infra_observability::PostHog::new(rb_infra_observability::PostHogOptions {
        key: key.to_owned(),
        host: cfg.observability.posthog_host.clone(),
    })
    .map_err(|e| AppRunError::component("analytics", e))?;
    Ok(Arc::new(ph))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;
    use tracing::Level;

    use super::{Runtime, step};
    use crate::AppRunError;
    use crate::testutil::*;

    const DEAD_DB: (&str, &str) = (
        "DATABASE_URL",
        "postgres://postgres:pw@127.0.0.1:1/none?sslmode=disable",
    );

    #[tokio::test]
    async fn offline_builds() {
        // Unreachable database, no network: the offline build only builds.
        let rt = Runtime::offline(cfg(&[DEAD_DB])).unwrap();
        assert!(
            rt.deps.db.pool().acquire().await.is_err(),
            "the pool is lazy and Postgres is down"
        );
        rt.close(Instant::now() + Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn build_memory_without_db() {
        // The process build on the memory drivers boots with Postgres down.
        let rt = Runtime::build(cfg(&[DEAD_DB])).await.unwrap();
        rt.deps
            .cache
            .set("k", b"v", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(
            rt.deps.cache.get("k").await.unwrap().as_deref(),
            Some(&b"v"[..])
        );
        rt.close(Instant::now() + Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn drivers_that_need_redis_refuse_without_a_url() {
        // The config refuses it first; the build refuses an empty URL too.
        assert!(try_cfg(&[("CACHE_DRIVER", "redis")]).is_err());
    }

    #[tokio::test]
    async fn sms_email_refuses_real_smtp() {
        let real = cfg(&[("SMS_PROVIDER", "email"), ("SMTP_HOST", "smtp.gmail.com")]);
        let err = Runtime::build(real).await.unwrap_err();
        assert!(
            matches!(
                &err,
                AppRunError::Component {
                    component: "sms",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("catch-all sandbox"), "{err}");
        // A sandbox host is accepted.
        let sandbox = cfg(&[("SMS_PROVIDER", "email"), ("SMTP_HOST", "localhost")]);
        let rt = Runtime::build(sandbox).await.unwrap();
        rt.close(Instant::now() + Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn close_reverse_order() {
        let (sub, buf) = capture(Level::DEBUG);
        let _guard = tracing::subscriber::set_default(sub);
        let rt = Runtime::offline(cfg(&[])).unwrap();
        let started = std::time::Instant::now();
        rt.close(Instant::now() + Duration::from_secs(5)).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        let log = buf.text();
        let at = |name: &str| {
            log.find(&format!("component=\"{name}\""))
                .or_else(|| log.find(&format!("component={name}")))
                .unwrap_or_else(|| panic!("no step {name} in:\n{log}"))
        };
        // Reverse of the build: analytics, pubsub, cache, database.
        assert!(at("analytics") < at("pubsub"), "{log}");
        assert!(at("pubsub") < at("cache"), "{log}");
        assert!(at("cache") < at("db"), "{log}");
        // A dependency may warn while building (the S3 client does); rb_app must not.
        assert!(!log.contains("WARN rb_app"), "{log}");
    }

    #[tokio::test]
    async fn step_past_the_deadline_is_dropped() {
        let (sub, buf) = capture(Level::DEBUG);
        let _guard = tracing::subscriber::set_default(sub);
        let deadline = Instant::now() + Duration::from_millis(50);
        step(
            "stuck",
            deadline,
            std::future::pending::<Result<(), String>>(),
        )
        .await;
        step("fails", deadline + Duration::from_secs(5), async {
            Err("boom".to_owned())
        })
        .await;
        let log = buf.text();
        assert!(log.contains("past the shutdown deadline"), "{log}");
        assert!(
            log.contains("close failed") && log.contains("boom"),
            "{log}"
        );
    }
}
