//! The process role and the deploy refusals.
//!
//! - `DEPLOY_MODE=single`: one `rb_bin_api` process with the workers on (the default).
//! - `DEPLOY_MODE=cluster`: any number of `rb_bin_api --worker=false` plus `rb_bin_worker`
//!   processes on the redis drivers (`rb_kernel_config` refuses cluster on memory drivers or
//!   without `REDIS_URL`).
//! - Workers off with `QUEUE_DRIVER=memory` refuses to boot whatever the mode: nothing would run
//!   the jobs.

use rb_kernel_config::Config;

use crate::AppRunError;

/// What this process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Role {
    /// Serves the HTTP API.
    pub http: bool,
    /// Runs the queue workers, the events relay and the schedules.
    pub worker: bool,
}

impl Role {
    /// `rb_bin_api`: HTTP, and the workers when `worker`.
    pub fn api(worker: bool) -> Self {
        Self { http: true, worker }
    }

    /// `rb_bin_worker`: the workers, no HTTP.
    pub fn worker() -> Self {
        Self {
            http: false,
            worker: true,
        }
    }
}

/// Reads `--worker`, `--worker=true` or `--worker=false` (also `1` / `0`, `on` / `off`) from
/// `args` (without the program name); `default` (JOBS_WORKERS) when absent. Refuses any other
/// argument.
pub fn worker_flag(
    args: impl IntoIterator<Item = String>,
    default: bool,
) -> Result<bool, AppRunError> {
    let mut worker = default;
    for arg in args {
        let value = match arg.as_str() {
            "--worker" => "true",
            a => match a.strip_prefix("--worker=") {
                Some(v) => v,
                None => {
                    return Err(AppRunError::Build(format!(
                        "unknown argument {a:?} (usage: rb_bin_api [--worker[=true|false]])"
                    )));
                }
            },
        };
        worker = match value.to_ascii_lowercase().as_str() {
            "true" | "1" | "on" => true,
            "false" | "0" | "off" => false,
            other => {
                return Err(AppRunError::Build(format!(
                    "--worker={other}: want true or false"
                )));
            }
        };
    }
    Ok(worker)
}

/// The deploy refusals and warnings for a process whose workers are `workers`.
pub fn check_deploy(cfg: &Config, workers: bool) -> Result<(), AppRunError> {
    cfg.check_workers(workers)?;
    if cfg.warn_single_replica() {
        tracing::warn!(
            cache = ?cfg.drivers.cache,
            pubsub = ?cfg.drivers.pubsub,
            queue = ?cfg.drivers.queue,
            "DEPLOY_MODE=single in production: run exactly one replica (memory drivers are per process); scale with DEPLOY_MODE=cluster"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tracing::Level;

    use super::{Role, check_deploy, worker_flag};
    use crate::testutil::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn worker_flag_parses() {
        // Absent: the default (JOBS_WORKERS).
        assert!(worker_flag(args(&[]), true).unwrap());
        assert!(!worker_flag(args(&[]), false).unwrap());
        // Bare `--worker` is true; the value forms, any case.
        assert!(worker_flag(args(&["--worker"]), false).unwrap());
        assert!(!worker_flag(args(&["--worker=false"]), true).unwrap());
        assert!(!worker_flag(args(&["--worker=0"]), true).unwrap());
        assert!(!worker_flag(args(&["--worker=OFF"]), true).unwrap());
        assert!(worker_flag(args(&["--worker=True"]), false).unwrap());
        assert!(worker_flag(args(&["--worker=on"]), false).unwrap());
        // The last one wins.
        assert!(!worker_flag(args(&["--worker", "--worker=false"]), true).unwrap());
        // Anything else is refused, with the usage.
        let e = worker_flag(args(&["--workers"]), true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("unknown argument") && e.contains("usage"), "{e}");
        assert!(worker_flag(args(&["serve"]), true).is_err());
        let e = worker_flag(args(&["--worker=maybe"]), true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("want true or false"), "{e}");
    }

    #[test]
    fn roles() {
        assert_eq!(
            Role::api(true),
            Role {
                http: true,
                worker: true
            }
        );
        assert_eq!(
            Role::api(false),
            Role {
                http: true,
                worker: false
            }
        );
        assert_eq!(
            Role::worker(),
            Role {
                http: false,
                worker: true
            }
        );
    }

    #[test]
    fn workers_off_memory_refused() {
        // Memory queue (the default) with workers off: nothing would run the jobs.
        let memory = cfg(&[]);
        let e = check_deploy(&memory, false).unwrap_err().to_string();
        assert!(
            e.contains("QUEUE_DRIVER") && e.contains("workers off"),
            "{e}"
        );
        assert!(check_deploy(&memory, true).is_ok());
        // Redis queue: workers off is the cluster API replica, allowed.
        let redis = cfg(&[
            ("QUEUE_DRIVER", "redis"),
            ("REDIS_URL", "redis://localhost:6379"),
        ]);
        assert!(check_deploy(&redis, false).is_ok());
        assert!(check_deploy(&redis, true).is_ok());
    }

    #[test]
    fn cluster_refusals() {
        // Cluster on memory drivers, and a redis driver without REDIS_URL, never load.
        let e = try_cfg(&[("DEPLOY_MODE", "cluster")])
            .unwrap_err()
            .to_string();
        for var in ["CACHE_DRIVER", "PUBSUB_DRIVER", "QUEUE_DRIVER"] {
            assert!(e.contains(var), "{var} in {e}");
        }
        let e = try_cfg(&[
            ("DEPLOY_MODE", "cluster"),
            ("CACHE_DRIVER", "redis"),
            ("PUBSUB_DRIVER", "redis"),
            ("QUEUE_DRIVER", "redis"),
        ])
        .unwrap_err()
        .to_string();
        assert!(e.contains("REDIS_URL"), "{e}");
        let ok = cfg(&[
            ("DEPLOY_MODE", "cluster"),
            ("CACHE_DRIVER", "redis"),
            ("PUBSUB_DRIVER", "redis"),
            ("QUEUE_DRIVER", "redis"),
            ("REDIS_URL", "redis://localhost:6379"),
        ]);
        assert!(check_deploy(&ok, false).is_ok());
        assert!(!ok.warn_single_replica());
    }

    #[test]
    fn single_in_production_warns() {
        let mut pairs = PRODUCTION.to_vec();
        pairs.push(("DEPLOY_MODE", "single"));
        let prod = cfg(&pairs);
        let (sub, buf) = capture(Level::WARN);
        tracing::subscriber::with_default(sub, || {
            check_deploy(&prod, true).unwrap();
        });
        let log = buf.text();
        assert_eq!(
            log.matches("DEPLOY_MODE=single in production").count(),
            1,
            "{log}"
        );
        assert!(log.contains("WARN"), "{log}");

        // Not in production, or cluster: silent.
        let dev = cfg(&[]);
        let (sub, buf) = capture(Level::WARN);
        tracing::subscriber::with_default(sub, || check_deploy(&dev, true).unwrap());
        assert_eq!(buf.text(), "");
    }
}
