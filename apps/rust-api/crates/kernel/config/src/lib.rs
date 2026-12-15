//! `rb_kernel_config`: the whole environment read once into typed structs, one per group, with the
//! variable names and defaults of `apps/rust-api/.env.example`.
//! There is no global: `Config::load()` returns the value and the
//! caller passes it down.

mod error;
mod groups;
mod secret;
mod validate;
mod vars;

pub use error::{ConfigError, ConfigErrors};
pub use groups::{
    App, Auth, Db, DeployMode, Driver, Drivers, Http, Limits, Mail, Matchmaking, Observability,
    Redis, Sms, SmsProvider, Storage,
};
pub use secret::Secret;
pub use vars::{Reader, Vars};

/// Every variable of the process, grouped.
#[derive(Debug, Clone)]
pub struct Config {
    pub app: App,
    pub http: Http,
    pub db: Db,
    pub redis: Redis,
    pub drivers: Drivers,
    pub auth: Auth,
    pub mail: Mail,
    pub sms: Sms,
    pub storage: Storage,
    pub observability: Observability,
    pub limits: Limits,
    pub matchmaking: Matchmaking,
}

impl Config {
    /// Reads `.env` (if present) under the process environment and checks what must hold at boot.
    pub fn load() -> Result<Self, ConfigErrors> {
        let vars = Vars::from_process().map_err(|e| ConfigErrors(vec![e]))?;
        Self::from_vars(&vars)
    }

    /// Builds the config from given variables (tests, tools).
    pub fn from_vars(vars: &Vars) -> Result<Self, ConfigErrors> {
        let mut r = Reader::new(vars);
        let cfg = Self {
            app: App::read(&mut r),
            http: Http::read(&mut r),
            db: Db::read(&mut r),
            redis: Redis::read(&mut r),
            drivers: Drivers::read(&mut r),
            auth: Auth::read(&mut r),
            mail: Mail::read(&mut r),
            sms: Sms::read(&mut r),
            storage: Storage::read(&mut r),
            observability: Observability::read(&mut r),
            limits: Limits::read(&mut r),
            matchmaking: Matchmaking::read(&mut r),
        };
        let mut errors = r.into_errors();
        if errors.is_empty() {
            errors.extend(cfg.validate());
        }
        if errors.is_empty() {
            Ok(cfg)
        } else {
            Err(ConfigErrors(errors))
        }
    }

    /// APP_ENV=production.
    pub fn is_production(&self) -> bool {
        self.app.app_env == "production"
    }

    /// DEPLOY_MODE=cluster.
    pub fn is_cluster(&self) -> bool {
        self.drivers.deploy_mode == DeployMode::Cluster
    }

    /// Boot logs the one-replica warning: DEPLOY_MODE=single in production.
    pub fn warn_single_replica(&self) -> bool {
        self.drivers.deploy_mode == DeployMode::Single && self.is_production()
    }

    /// Refuses workers off with the memory queue, whatever the mode: nothing would run the jobs.
    /// `workers` is the process's final choice (`--worker` over JOBS_WORKERS).
    pub fn check_workers(&self, workers: bool) -> Result<(), ConfigError> {
        if !workers && self.drivers.queue == Driver::Memory {
            return Err(ConfigError::Refused {
                var: "QUEUE_DRIVER",
                reason: "is memory with workers off (--worker=false or JOBS_WORKERS=off): nothing would run the jobs; use QUEUE_DRIVER=redis and the worker binary, or run the workers here".into(),
            });
        }
        Ok(())
    }

    /// Whether any component driver is redis.
    pub fn uses_redis(&self) -> bool {
        [self.drivers.cache, self.drivers.pubsub, self.drivers.queue].contains(&Driver::Redis)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const EXAMPLE: &str = include_str!("../../../../.env.example");

    const NO_DEFAULT: [&str; 9] = [
        "MATCHMAKING_GAME_SERVERS",
        "MATCHMAKING_TICKET_KEY",
        "SUPPORT_INBOX_EMAIL",
        "REDIS_URL",
        "S3_BUCKET",
        "S3_ENDPOINT",
        "S3_FORCE_PATH_STYLE",
        "S3_PUBLIC_URL",
        "S3_KEY_PREFIX",
    ];

    fn example_vars() -> Vars {
        let pairs = EXAMPLE
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            // Sample values for variables that have no default (an address, a bucket, a
            // placeholder prefix): the example fills them in, the code leaves them unset.
            .filter(|(k, _)| !NO_DEFAULT.contains(k))
            .map(|(k, v)| (k.to_owned(), v.trim_matches('"').to_owned()));
        Vars::from_pairs(pairs)
    }

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, ConfigErrors> {
        Config::from_vars(&Vars::from_pairs(pairs.iter().copied()))
    }

    fn vars_of(err: &ConfigErrors) -> Vec<&str> {
        err.0.iter().map(ConfigError::var).collect()
    }

    /// A production environment that passes every check.
    fn prod() -> Vec<(&'static str, &'static str)> {
        vec![
            ("APP_ENV", "production"),
            ("AUTH_OTP_SECRET", "s"),
            ("APP_ENCRYPTION_KEY", "s"),
            ("MARKETING_UNSUBSCRIBE_SECRET", "s"),
            ("JWT_PRIVATE_KEY", "priv"),
            ("JWT_PUBLIC_KEY", "pub"),
            ("MATCHMAKING_TICKET_KEY", "s"),
            ("SMS_PROVIDER", "twilio"),
            ("SMTP_HOST", "smtp.example.com"),
        ]
    }

    #[test]
    fn defaults_match_env_example() {
        let from_example = Config::from_vars(&example_vars()).expect("the example boots");
        let from_empty = cfg(&[]).expect("an empty environment boots on defaults");
        assert_eq!(format!("{from_example:?}"), format!("{from_empty:?}"));
        assert_eq!(from_empty.http.port, 7001);
        assert_eq!(from_empty.db.statement_timeout.as_millis(), 10_000);
        assert_eq!(from_empty.db.max_open_conns, 20);
        assert_eq!(from_empty.drivers.queue, Driver::Memory);
        assert_eq!(from_empty.drivers.deploy_mode, DeployMode::Single);
        assert!(from_empty.drivers.jobs_workers);
        assert_eq!(from_empty.redis.key_prefix, "app:");
        assert!(!from_empty.is_production());
    }

    #[test]
    fn cluster_refuses_memory_drivers() {
        let err = cfg(&[("DEPLOY_MODE", "cluster")]).unwrap_err();
        let v = vars_of(&err);
        for var in ["CACHE_DRIVER", "PUBSUB_DRIVER", "QUEUE_DRIVER"] {
            assert!(v.contains(&var), "{var} in {v:?}");
        }
        let err = cfg(&[
            ("DEPLOY_MODE", "cluster"),
            ("CACHE_DRIVER", "redis"),
            ("PUBSUB_DRIVER", "redis"),
            ("QUEUE_DRIVER", "redis"),
        ])
        .unwrap_err();
        assert_eq!(vars_of(&err), ["REDIS_URL"]);
        let ok = cfg(&[
            ("DEPLOY_MODE", "cluster"),
            ("CACHE_DRIVER", "redis"),
            ("PUBSUB_DRIVER", "redis"),
            ("QUEUE_DRIVER", "redis"),
            ("REDIS_URL", "redis://localhost:6379/0"),
        ])
        .unwrap();
        assert!(ok.is_cluster() && ok.uses_redis());
        // a postgres queue is not redis, so a cluster refuses it too
        let err = cfg(&[
            ("DEPLOY_MODE", "cluster"),
            ("CACHE_DRIVER", "redis"),
            ("PUBSUB_DRIVER", "redis"),
            ("QUEUE_DRIVER", "postgres"),
            ("REDIS_URL", "redis://x"),
        ])
        .unwrap_err();
        assert_eq!(vars_of(&err), ["QUEUE_DRIVER"]);
        // the postgres driver is for the queue only
        assert!(cfg(&[("CACHE_DRIVER", "postgres")]).is_err());
        assert!(cfg(&[("QUEUE_DRIVER", "postgres")]).is_ok());
        assert!(cfg(&[("DEPLOY_MODE", "swarm")]).is_err());
    }

    #[test]
    fn workers_off_memory_queue_refused() {
        let c = cfg(&[]).unwrap();
        assert!(c.check_workers(true).is_ok());
        let e = c.check_workers(false).unwrap_err();
        assert_eq!(e.var(), "QUEUE_DRIVER");
        let c = cfg(&[("QUEUE_DRIVER", "redis"), ("REDIS_URL", "redis://x")]).unwrap();
        assert!(c.check_workers(false).is_ok());
        let c = cfg(&[("QUEUE_DRIVER", "postgres")]).unwrap();
        assert!(c.check_workers(false).is_ok());
    }

    #[test]
    fn queue_cleanup_settings() {
        let r = cfg(&[]).unwrap().redis;
        assert_eq!(r.queue_cleanup_interval.as_secs(), 3600);
        assert_eq!(r.queue_done_retention.as_secs(), 86_400);
        assert_eq!(r.queue_dead_retention.as_secs(), 7 * 86_400);
        assert_eq!(r.queue_cleanup_batch, 500);
        let r = cfg(&[
            ("QUEUE_REDIS_CLEANUP_INTERVAL_S", "0"),
            ("QUEUE_DONE_RETENTION_S", "60"),
            ("QUEUE_DEAD_RETENTION_DAYS", "2"),
            ("QUEUE_REDIS_CLEANUP_BATCH", "5000"),
        ])
        .unwrap()
        .redis;
        assert!(r.queue_cleanup_interval.is_zero());
        assert_eq!(r.queue_done_retention.as_secs(), 60);
        assert_eq!(r.queue_dead_retention.as_secs(), 2 * 86_400);
        assert_eq!(r.queue_cleanup_batch, 1000, "the batch is capped");
    }

    #[test]
    fn production_refusals() {
        assert!(cfg(&prod()).is_ok());
        let c = cfg(&prod()).unwrap();
        assert!(c.is_production());
        assert!(c.warn_single_replica());

        let err = cfg(&[("APP_ENV", "production"), ("SMTP_HOST", "")]).unwrap_err();
        let v = vars_of(&err);
        for var in [
            "AUTH_OTP_SECRET",
            "APP_ENCRYPTION_KEY",
            "MARKETING_UNSUBSCRIBE_SECRET",
            "JWT_PRIVATE_KEY",
            "JWT_PUBLIC_KEY",
            "MATCHMAKING_TICKET_KEY",
            "SMS_PROVIDER",
        ] {
            assert!(v.contains(&var), "{var} in {v:?}");
        }
        // SMTP_HOST defaults to localhost when empty, so it is satisfied.
        for provider in ["stub", "email"] {
            let mut p = prod();
            p.push(("SMS_PROVIDER", provider));
            let err = cfg(&p).unwrap_err();
            assert_eq!(vars_of(&err), ["SMS_PROVIDER"], "{provider}");
        }
        // NODE_ENV alone selects production when APP_ENV is unset
        let mut p = prod();
        p.retain(|(k, _)| *k != "APP_ENV");
        p.push(("NODE_ENV", "production"));
        assert!(cfg(&p).unwrap().is_production());
        // development accepts missing secrets
        assert!(cfg(&[("APP_ENV", "development")]).is_ok());
    }

    #[test]
    fn production_refuses_the_sample_jwt_key() {
        let sample = "LS0tLS1CRUdJTiBQVUJMSUMgS0VZLS0tLS0KTUlJQklqQU5CZ2txaGtpRzl3MEJBUUVGQUFPQ0FROEFNSUlCQ2dLQ0FRRUF0VjNyNEhVT3VwQ0RxRHVKUkFpRgo4TVRsWkVmbnJFQlZSYXZ4SEdncmRkYk4wOWthMnBCQmtreFd3ZG0wTE1CK1VRK0hISDdXZzFQL1FsVS9jQTRzCmo1WjdENlZKRllUWkFyYS9ULzhnQ2x4Vzg4dUdER25PWEVULzFodkpLbUhPVTdibnlLeDc5VlZwalQzdTFRRkYKQmdyeWdTbWZXUWROeXp0L0tEd1BBQmRUaSt5Y0ZDSGRSaGNHVENST2VOcEtzN3BaNHNFNXFmb2pEODcyeHRENAo4ampvZnQrTDN3NDFnVTlHMWFHNFFmZ0d1cnkwOFJOQUo1ZkpQcDVTYWhmU2EydU53dG42SytycEs3MThocVVMCmVoYUtGZTl4ZW5OaU1RRytCMXBjbDRKWHZkZmNWZSswaXMvOEs0ZlFpM0d3a0FOT213OHNrMFcvNllPMGdFM1UKVFFJREFRQUIKLS0tLS1FTkQgUFVCTElDIEtFWS0tLS0tCg==";
        let mut p = prod();
        p.retain(|(k, _)| *k != "JWT_PUBLIC_KEY");
        p.push(("JWT_PUBLIC_KEY", sample));
        let err = cfg(&p).unwrap_err();
        assert_eq!(vars_of(&err), ["JWT_PUBLIC_KEY"]);
    }

    #[test]
    fn runtime_limits_are_checked() {
        assert!(cfg(&[("DB_STATEMENT_TIMEOUT_MS", "20000")]).is_err());
        assert!(cfg(&[("SHUTDOWN_DRAIN_MS", "15000")]).is_err());
        assert!(cfg(&[("DB_MAX_IDLE_CONNS", "30")]).is_err());
        assert!(cfg(&[("PASSWORD_HASH_MAX_WAIT_MS", "0")]).is_err());
        assert!(cfg(&[("PASSWORD_HASH_CONCURRENCY", "-1")]).is_err());
        let c = cfg(&[("PASSWORD_HASH_CONCURRENCY", "3")]).unwrap();
        assert_eq!(c.limits.password_hash_concurrency, 3);
        assert_eq!(
            c.limits.password_hash_max_wait,
            std::time::Duration::from_secs(2)
        );
        assert!(cfg(&[("DB_MAX_OPEN_CONNS", "0"), ("DB_MAX_IDLE_CONNS", "0")]).is_err());
        let err = cfg(&[("PORT", "abc"), ("JOBS_WORKERS", "off")]).unwrap_err();
        assert_eq!(vars_of(&err), ["PORT"], "every error names its variable");
    }

    #[test]
    fn secret_debug_redacted() {
        let s = Secret::new("hunter2".to_owned());
        assert_eq!(s.expose(), "hunter2");
        assert!(!format!("{s:?}").contains("hunter2"));
        assert!(format!("{s:?}").contains("redacted"));
        let c = cfg(&[("DATABASE_URL", "postgres://u:pw-secret@h/db")]).unwrap();
        assert!(!format!("{c:?}").contains("pw-secret"));
        assert_eq!(c.db.url.expose(), "postgres://u:pw-secret@h/db");
    }

    #[test]
    fn process_env_over_dotenv() {
        // `HOME` is in every process environment; the file sets it and another name too.
        let dir = std::env::temp_dir().join(format!("rb-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".env"),
            "HOME=from-dotenv\nRB_ONLY_IN_DOTENV=file-value\n",
        )
        .unwrap();
        let prev = std::env::current_dir().unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let loaded = Vars::from_process();
        std::env::set_current_dir(prev).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let vars = loaded.unwrap();
        let r = Reader::new(&vars);
        let home = std::env::var("HOME").unwrap();
        assert_eq!(r.plain("HOME"), home, "process env wins over .env");
        assert_eq!(
            r.plain("RB_ONLY_IN_DOTENV"),
            "file-value",
            "the file fills what is unset"
        );
    }
}
