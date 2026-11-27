//! Boot refusals.

use crate::{Config, ConfigError, DeployMode, Driver, SmsProvider};

/// The public half of the RS256 pair `.env.example` once shipped; its private half is
/// public, so production refuses it.
const SAMPLE_JWT_PUBLIC_KEY: &str = "LS0tLS1CRUdJTiBQVUJMSUMgS0VZLS0tLS0KTUlJQklqQU5CZ2txaGtpRzl3MEJBUUVGQUFPQ0FROEFNSUlCQ2dLQ0FRRUF0VjNyNEhVT3VwQ0RxRHVKUkFpRgo4TVRsWkVmbnJFQlZSYXZ4SEdncmRkYk4wOWthMnBCQmtreFd3ZG0wTE1CK1VRK0hISDdXZzFQL1FsVS9jQTRzCmo1WjdENlZKRllUWkFyYS9ULzhnQ2x4Vzg4dUdER25PWEVULzFodkpLbUhPVTdibnlLeDc5VlZwalQzdTFRRkYKQmdyeWdTbWZXUWROeXp0L0tEd1BBQmRUaSt5Y0ZDSGRSaGNHVENST2VOcEtzN3BaNHNFNXFmb2pEODcyeHRENAo4ampvZnQrTDN3NDFnVTlHMWFHNFFmZ0d1cnkwOFJOQUo1ZkpQcDVTYWhmU2EydU53dG42SytycEs3MThocVVMCmVoYUtGZTl4ZW5OaU1RRytCMXBjbDRKWHZkZmNWZSswaXMvOEs0ZlFpM0d3a0FOT213OHNrMFcvNllPMGdFM1UKVFFJREFRQUIKLS0tLS1FTkQgUFVCTElDIEtFWS0tLS0tCg==";

impl Config {
    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errs = Vec::new();
        if self.is_production() {
            let required: [(&'static str, bool); 6] = [
                ("AUTH_OTP_SECRET", self.auth.otp_secret.is_none()),
                ("APP_ENCRYPTION_KEY", self.auth.encryption_key.is_none()),
                (
                    "MARKETING_UNSUBSCRIBE_SECRET",
                    self.mail.marketing_unsubscribe_secret.is_none(),
                ),
                ("JWT_PRIVATE_KEY", self.auth.jwt_private_key.is_none()),
                ("JWT_PUBLIC_KEY", self.auth.jwt_public_key.is_none()),
                (
                    "MATCHMAKING_TICKET_KEY",
                    self.matchmaking.ticket_key.is_none(),
                ),
            ];
            for (var, missing) in required {
                if missing {
                    errs.push(ConfigError::Required {
                        var,
                        when: "in production",
                    });
                }
            }
            if self
                .auth
                .jwt_public_key
                .as_ref()
                .is_some_and(|k| k.expose().trim() == SAMPLE_JWT_PUBLIC_KEY)
            {
                errs.push(ConfigError::Refused {
                    var: "JWT_PUBLIC_KEY",
                    reason: "is the sample key; generate a pair".into(),
                });
            }
            if matches!(self.sms.provider, SmsProvider::Stub | SmsProvider::Email) {
                errs.push(ConfigError::Refused {
                    var: "SMS_PROVIDER",
                    reason: "stub and email are refused in production".into(),
                });
            }
            if self.mail.smtp_host.is_empty() {
                errs.push(ConfigError::Required {
                    var: "SMTP_HOST",
                    when: "in production (an empty one logs mails, one-time codes included)",
                });
            }
        }
        self.validate_runtime(&mut errs);
        if self.drivers.deploy_mode == DeployMode::Cluster {
            for (var, d) in [
                ("CACHE_DRIVER", self.drivers.cache),
                ("PUBSUB_DRIVER", self.drivers.pubsub),
                ("QUEUE_DRIVER", self.drivers.queue),
            ] {
                if d != Driver::Redis {
                    errs.push(ConfigError::Refused {
                        var,
                        reason: "must be redis with DEPLOY_MODE=cluster".into(),
                    });
                }
            }
        }
        if self.uses_redis() && self.redis.url.is_none() {
            errs.push(ConfigError::Required {
                var: "REDIS_URL",
                when: "when a driver is redis",
            });
        }
        errs
    }

    /// Every limit positive, statement timeout below the request deadline, the drain
    /// inside the shutdown budget, idle connections within the pool.
    fn validate_runtime(&self, errs: &mut Vec<ConfigError>) {
        let positive = |errs: &mut Vec<ConfigError>, var: &'static str, ok: bool| {
            if !ok {
                errs.push(ConfigError::Refused {
                    var,
                    reason: "must be positive".into(),
                });
            }
        };
        positive(
            errs,
            "SHUTDOWN_TIMEOUT_MS",
            !self.limits.shutdown_timeout.is_zero(),
        );
        positive(
            errs,
            "PASSWORD_HASH_MAX_WAIT_MS",
            !self.limits.password_hash_max_wait.is_zero(),
        );
        positive(
            errs,
            "REQUEST_TIMEOUT_MS",
            !self.limits.request_timeout.is_zero(),
        );
        positive(
            errs,
            "DB_STATEMENT_TIMEOUT_MS",
            !self.db.statement_timeout.is_zero(),
        );
        positive(errs, "DB_MAX_OPEN_CONNS", self.db.max_open_conns > 0);
        positive(
            errs,
            "DB_CONN_MAX_LIFETIME_S",
            !self.db.conn_max_lifetime.is_zero(),
        );
        if self.limits.shutdown_drain >= self.limits.shutdown_timeout {
            errs.push(ConfigError::Refused {
                var: "SHUTDOWN_DRAIN_MS",
                reason: "must be below SHUTDOWN_TIMEOUT_MS".into(),
            });
        }
        if self.db.statement_timeout >= self.limits.request_timeout {
            errs.push(ConfigError::Refused {
                var: "DB_STATEMENT_TIMEOUT_MS",
                reason: "must be below REQUEST_TIMEOUT_MS".into(),
            });
        }
        if self.db.max_idle_conns > self.db.max_open_conns {
            errs.push(ConfigError::Refused {
                var: "DB_MAX_IDLE_CONNS",
                reason: "must be between 0 and DB_MAX_OPEN_CONNS".into(),
            });
        }
    }
}
