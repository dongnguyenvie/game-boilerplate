//! One typed struct per group of variables; names and defaults are those of
//! `apps/rust-api/.env.example`.

use std::time::Duration;

use crate::{Reader, Secret};

type Sec = Option<Secret<String>>;

/// Component driver (CACHE_DRIVER, PUBSUB_DRIVER, QUEUE_DRIVER). `Postgres` is accepted by
/// QUEUE_DRIVER only (apalis-sql on the app database; the tables come from a SQL migration).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Driver {
    #[default]
    Memory,
    Redis,
    Postgres,
}

/// DEPLOY_MODE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeployMode {
    #[default]
    Single,
    Cluster,
}

/// SMS_PROVIDER.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmsProvider {
    #[default]
    Stub,
    Twilio,
    Email,
}

#[derive(Debug, Clone)]
pub struct App {
    pub node_env: String,
    /// APP_ENV, falling back to NODE_ENV.
    pub app_env: String,
    /// TZ: the process time zone pin; cron schedules run in UTC whatever it is.
    pub tz: String,
    pub support_inbox_email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Http {
    pub port: u16,
    pub cors_allowed_origins: Vec<String>,
    pub public_web_url: String,
    pub public_api_url: String,
    /// Serve /docs and /openapi.* in production too.
    pub public_api_docs: bool,
    /// Reverse-proxy hops in front of the API; 0 = exposed directly.
    pub trust_proxy_hops: u32,
}

#[derive(Debug, Clone)]
pub struct Db {
    pub url: Secret<String>,
    /// Postgres statement_timeout of every connection.
    pub statement_timeout: Duration,
    pub max_open_conns: u32,
    pub max_idle_conns: u32,
    pub conn_max_lifetime: Duration,
}

#[derive(Debug, Clone)]
pub struct Redis {
    /// Required when any driver is redis.
    pub url: Sec,
    pub key_prefix: String,
    /// QUEUE_REDIS_CLEANUP_INTERVAL_S: how often the Redis queue drops its finished jobs (0 = never).
    pub queue_cleanup_interval: Duration,
    /// QUEUE_DONE_RETENTION_S: how long a finished job stays in Redis before the cleanup removes it.
    pub queue_done_retention: Duration,
    /// QUEUE_DEAD_RETENTION_DAYS: the same for a dead job.
    pub queue_dead_retention: Duration,
    /// QUEUE_REDIS_CLEANUP_BATCH: jobs removed per script call (1..=1000).
    pub queue_cleanup_batch: u32,
}

/// Drivers, deploy mode and the workers switch.
#[derive(Debug, Clone)]
pub struct Drivers {
    pub cache: Driver,
    pub pubsub: Driver,
    pub queue: Driver,
    pub deploy_mode: DeployMode,
    /// JOBS_WORKERS=on.
    pub jobs_workers: bool,
}

#[derive(Debug, Clone)]
pub struct Auth {
    pub jwt_private_key: Sec,
    pub jwt_public_key: Sec,
    /// JWT_EXPIRES_IN_S: admin access token lifetime.
    pub admin_access_ttl: Duration,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
    pub max_sessions: u32,
    pub otp_secret: Sec,
    /// AUTH_EMAIL_BYPASS: TEMPORARY. `POST /v1/auth/email-bypass` signs anyone in as any email
    /// without a code. Default off; remove before real users (docs/decisions.md).
    pub email_bypass: bool,
    pub google_client_id_ios: Option<String>,
    pub google_client_id_android: Option<String>,
    pub google_client_id_web: Option<String>,
    pub facebook_app_id: Option<String>,
    pub facebook_app_secret: Sec,
    pub apple_bundle_id: Option<String>,
    pub apple_services_id: Option<String>,
    pub apple_team_id: Option<String>,
    pub apple_key_id: Option<String>,
    /// Base64 of the .p8.
    pub apple_private_key: Sec,
    /// Test seam: overrides of the identity providers' endpoints; unset in production.
    pub idp_google_certs_url: Option<String>,
    pub idp_apple_base: Option<String>,
    pub idp_facebook_base: Option<String>,
    pub idp_graph_base: Option<String>,
    /// AES-256-GCM key, base64 of 32 bytes.
    pub encryption_key: Sec,
    /// Seed only; not read by the running API.
    pub admin_email: Option<String>,
    pub admin_password: Sec,
}

#[derive(Debug, Clone)]
pub struct Mail {
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: Option<String>,
    pub smtp_password: Sec,
    pub smtp_secure: bool,
    pub from: String,
    pub marketing_from: String,
    pub marketing_unsubscribe_secret: Sec,
    pub email_webhook_secret: Sec,
    pub ses_sns_topic_arns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Sms {
    pub provider: SmsProvider,
    pub allowed_countries: Vec<String>,
    pub email_domain: String,
    pub twilio_account_sid: Option<String>,
    pub twilio_auth_token: Sec,
    pub twilio_messaging_service_sid: Option<String>,
    pub twilio_from: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Storage {
    pub bucket: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Sec,
    pub region: String,
    pub endpoint: Option<String>,
    pub force_path_style: bool,
    pub key_prefix: String,
    pub presign_ttl: Duration,
    pub public_url: Option<String>,
    /// When set, photo URLs are `<PHOTO_CDN_URL>/<key>` instead of presigned.
    pub photo_cdn_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Observability {
    pub log_level: String,
    pub otlp_endpoint: Option<String>,
    pub service_name: String,
    pub sentry_dsn: Sec,
    pub sentry_environment: Option<String>,
    pub sentry_release: Option<String>,
    /// None = 0.1 in production, 1 elsewhere.
    pub sentry_traces_sample_rate: Option<f64>,
    pub posthog_key: Sec,
    pub posthog_host: String,
}

/// Deadlines and shutdown budget.
#[derive(Debug, Clone)]
pub struct Limits {
    pub request_timeout: Duration,
    pub shutdown_timeout: Duration,
    /// After SIGTERM /readyz answers 503 and the process keeps serving this long.
    pub shutdown_drain: Duration,
    /// `PASSWORD_HASH_CONCURRENCY`: Argon2id runs at once per process; 0 = the CPU count.
    pub password_hash_concurrency: usize,
    /// `PASSWORD_HASH_MAX_WAIT_MS`: wait for a hashing slot before 503.
    pub password_hash_max_wait: Duration,
}

impl App {
    pub(crate) fn read(r: &mut Reader) -> Self {
        let node_env = r.string("NODE_ENV", "development");
        Self {
            app_env: r.string("APP_ENV", &node_env),
            node_env,
            tz: r.string("TZ", "UTC"),
            support_inbox_email: r.opt("SUPPORT_INBOX_EMAIL"),
        }
    }
}

impl Http {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            port: r.parse("PORT", "7001"),
            cors_allowed_origins: r.list(
                "CORS_ALLOWED_ORIGINS",
                "http://localhost:3000,http://localhost:3001",
            ),
            public_web_url: r.string("PUBLIC_WEB_URL", "http://localhost:3001"),
            public_api_url: r.string("PUBLIC_API_URL", "http://localhost:7001"),
            public_api_docs: r.bool("PUBLIC_API_DOCS", false),
            trust_proxy_hops: r.parse("TRUST_PROXY_HOPS", "0"),
        }
    }
}

impl Db {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            url: Secret::new(r.string(
                "DATABASE_URL",
                "postgresql://user:password@localhost:5432/boilerplate?sslmode=disable",
            )),
            statement_timeout: r.millis("DB_STATEMENT_TIMEOUT_MS", 10_000),
            max_open_conns: r.parse("DB_MAX_OPEN_CONNS", "20"),
            max_idle_conns: r.parse("DB_MAX_IDLE_CONNS", "10"),
            conn_max_lifetime: r.seconds("DB_CONN_MAX_LIFETIME_S", 1800),
        }
    }
}

impl Redis {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            url: r.secret("REDIS_URL"),
            key_prefix: r.string("REDIS_KEY_PREFIX", "app:"),
            queue_cleanup_interval: r.seconds("QUEUE_REDIS_CLEANUP_INTERVAL_S", 3600),
            queue_done_retention: r.seconds("QUEUE_DONE_RETENTION_S", 86_400),
            queue_dead_retention: r.days("QUEUE_DEAD_RETENTION_DAYS", 7),
            queue_cleanup_batch: r
                .parse::<u32>("QUEUE_REDIS_CLEANUP_BATCH", "500")
                .clamp(1, 1000),
        }
    }
}

/// Values a component driver variable accepts, with their driver.
const COMPONENT_DRIVERS: &[(&str, Driver)] =
    &[("memory", Driver::Memory), ("redis", Driver::Redis)];
const QUEUE_DRIVERS: &[(&str, Driver)] = &[
    ("memory", Driver::Memory),
    ("redis", Driver::Redis),
    ("postgres", Driver::Postgres),
];

fn driver(r: &mut Reader, name: &'static str, accepted: &[(&str, Driver)]) -> Driver {
    let value = r.string(name, "memory");
    if let Some((_, d)) = accepted.iter().find(|(k, _)| *k == value) {
        return *d;
    }
    let names: Vec<&str> = accepted.iter().map(|(k, _)| *k).collect();
    r.push(crate::ConfigError::Invalid {
        var: name,
        value,
        reason: format!("is not implemented ({})", names.join(", ")),
    });
    Driver::Memory
}

impl Drivers {
    pub(crate) fn read(r: &mut Reader) -> Self {
        let deploy_mode = match r.string("DEPLOY_MODE", "single").as_str() {
            "single" => DeployMode::Single,
            "cluster" => DeployMode::Cluster,
            other => {
                r.push(crate::ConfigError::Invalid {
                    var: "DEPLOY_MODE",
                    value: other.to_string(),
                    reason: "is not one of single, cluster".into(),
                });
                DeployMode::Single
            }
        };
        Self {
            cache: driver(r, "CACHE_DRIVER", COMPONENT_DRIVERS),
            pubsub: driver(r, "PUBSUB_DRIVER", COMPONENT_DRIVERS),
            queue: driver(r, "QUEUE_DRIVER", QUEUE_DRIVERS),
            deploy_mode,
            jobs_workers: !r.string("JOBS_WORKERS", "on").eq_ignore_ascii_case("off"),
        }
    }
}

impl Auth {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            jwt_private_key: r.secret("JWT_PRIVATE_KEY"),
            jwt_public_key: r.secret("JWT_PUBLIC_KEY"),
            admin_access_ttl: r.seconds("JWT_EXPIRES_IN_S", 86_400),
            access_ttl: r.seconds("AUTH_ACCESS_TTL_S", 900),
            refresh_ttl: r.days("AUTH_REFRESH_TTL_DAYS", 30),
            max_sessions: r.parse("AUTH_MAX_SESSIONS", "10"),
            otp_secret: r.secret("AUTH_OTP_SECRET"),
            email_bypass: r.bool("AUTH_EMAIL_BYPASS", false),
            google_client_id_ios: r.opt("GOOGLE_CLIENT_ID_IOS"),
            google_client_id_android: r.opt("GOOGLE_CLIENT_ID_ANDROID"),
            google_client_id_web: r.opt("GOOGLE_CLIENT_ID_WEB"),
            facebook_app_id: r.opt("FACEBOOK_APP_ID"),
            facebook_app_secret: r.secret("FACEBOOK_APP_SECRET"),
            apple_bundle_id: r.opt("APPLE_BUNDLE_ID"),
            apple_services_id: r.opt("APPLE_SERVICES_ID"),
            apple_team_id: r.opt("APPLE_TEAM_ID"),
            apple_key_id: r.opt("APPLE_KEY_ID"),
            apple_private_key: r.secret("APPLE_PRIVATE_KEY"),
            idp_google_certs_url: r.opt("IDP_GOOGLE_CERTS_URL"),
            idp_apple_base: r.opt("IDP_APPLE_BASE_URL"),
            idp_facebook_base: r.opt("IDP_FACEBOOK_BASE_URL"),
            idp_graph_base: r.opt("IDP_GRAPH_BASE_URL"),
            encryption_key: r.secret("APP_ENCRYPTION_KEY"),
            admin_email: r.opt("ADMIN_EMAIL"),
            admin_password: r.secret("ADMIN_PASSWORD"),
        }
    }
}

impl Mail {
    pub(crate) fn read(r: &mut Reader) -> Self {
        // An unset SMTP_HOST is the Mailpit host; an explicit empty one stays empty so production
        // can refuse it (the log mailer would write one-time codes to the logs).
        let smtp_host = if r.is_set("SMTP_HOST") {
            r.plain("SMTP_HOST")
        } else {
            "localhost".into()
        };
        Self {
            smtp_host,
            smtp_port: r.parse("SMTP_PORT", "1025"),
            smtp_user: r.opt("SMTP_USER"),
            smtp_password: r.secret("SMTP_PASSWORD"),
            smtp_secure: r.bool("SMTP_SECURE", false),
            from: r.string(
                "MAIL_FROM",
                "Boilerplate <no-reply@boilerplate.example.com>",
            ),
            marketing_from: r.string(
                "MARKETING_MAIL_FROM",
                "Boilerplate <hello@boilerplate.example.com>",
            ),
            marketing_unsubscribe_secret: r.secret("MARKETING_UNSUBSCRIBE_SECRET"),
            email_webhook_secret: r.secret("EMAIL_WEBHOOK_SECRET"),
            ses_sns_topic_arns: r.list("SES_SNS_TOPIC_ARNS", ""),
        }
    }
}

impl Sms {
    pub(crate) fn read(r: &mut Reader) -> Self {
        let provider = match r.string("SMS_PROVIDER", "stub").as_str() {
            "stub" => SmsProvider::Stub,
            "twilio" => SmsProvider::Twilio,
            "email" => SmsProvider::Email,
            other => {
                r.push(crate::ConfigError::Invalid {
                    var: "SMS_PROVIDER",
                    value: other.to_string(),
                    reason: "is not one of stub, twilio, email".into(),
                });
                SmsProvider::Stub
            }
        };
        Self {
            provider,
            allowed_countries: r.list("SMS_ALLOWED_COUNTRIES", "VN"),
            email_domain: r.string("SMS_EMAIL_DOMAIN", "phone.test"),
            twilio_account_sid: r.opt("TWILIO_ACCOUNT_SID"),
            twilio_auth_token: r.secret("TWILIO_AUTH_TOKEN"),
            twilio_messaging_service_sid: r.opt("TWILIO_MESSAGING_SERVICE_SID"),
            twilio_from: r.opt("TWILIO_FROM"),
        }
    }
}

impl Storage {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            bucket: r.opt("S3_BUCKET"),
            access_key_id: r.opt("S3_ACCESS_KEY_ID"),
            secret_access_key: r.secret("S3_SECRET_ACCESS_KEY"),
            region: r.string("S3_REGION", "us-east-1"),
            endpoint: r.opt("S3_ENDPOINT"),
            force_path_style: r.bool("S3_FORCE_PATH_STYLE", false),
            key_prefix: r.plain("S3_KEY_PREFIX"),
            presign_ttl: r.seconds("S3_PRESIGN_TTL_S", 900),
            public_url: r.opt("S3_PUBLIC_URL"),
            photo_cdn_url: r.opt("PHOTO_CDN_URL"),
        }
    }
}

impl Observability {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            log_level: r.string("LOG_LEVEL", "info"),
            otlp_endpoint: r.opt("OTEL_EXPORTER_OTLP_ENDPOINT"),
            service_name: r.string("OTEL_SERVICE_NAME", "api"),
            sentry_dsn: r.secret("SENTRY_DSN"),
            sentry_environment: r.opt("SENTRY_ENVIRONMENT"),
            sentry_release: r.opt("SENTRY_RELEASE"),
            sentry_traces_sample_rate: r.parse_opt("SENTRY_TRACES_SAMPLE_RATE"),
            posthog_key: r.secret("POSTHOG_KEY"),
            posthog_host: r.string("POSTHOG_HOST", "https://eu.i.posthog.com"),
        }
    }
}

impl Limits {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            request_timeout: r.millis("REQUEST_TIMEOUT_MS", 15_000),
            shutdown_timeout: r.millis("SHUTDOWN_TIMEOUT_MS", 15_000),
            shutdown_drain: r.millis("SHUTDOWN_DRAIN_MS", 5_000),
            password_hash_concurrency: r.parse("PASSWORD_HASH_CONCURRENCY", "0"),
            password_hash_max_wait: r.millis("PASSWORD_HASH_MAX_WAIT_MS", 2_000),
        }
    }
}

/// Matchmaking and join tickets (`docs/specs/server.md` §5.9).
#[derive(Debug, Clone)]
pub struct Matchmaking {
    /// The game server ids whose `game:srv:<id>` status the picker reads (D8).
    pub game_servers: Vec<String>,
    /// Base64 32-byte Ed25519 seed of the ticket key; required in production.
    pub ticket_key: Sec,
    pub ticket_kid: u8,
    /// The netcode protocol a picked server must speak.
    pub game_proto: u16,
    /// How long a bot-filled mode waits for more players before it forms with bots, counted from
    /// the oldest queued request. Zero forms on enqueue.
    pub fill_wait: Duration,
}

impl Matchmaking {
    pub(crate) fn read(r: &mut Reader) -> Self {
        Self {
            game_servers: r.list("MATCHMAKING_GAME_SERVERS", ""),
            ticket_key: r.secret("MATCHMAKING_TICKET_KEY"),
            ticket_kid: r.parse("MATCHMAKING_TICKET_KID", "1"),
            game_proto: r.parse("MATCHMAKING_GAME_PROTO", "1"),
            fill_wait: r.millis("MATCHMAKING_FILL_WAIT_MS", 1_000),
        }
    }
}
