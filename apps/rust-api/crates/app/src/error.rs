//! [`AppRunError`]: why the process could not boot or stopped with an error.

/// A boot or run failure of the wiring; the binaries print it and exit 1.
#[derive(Debug, thiserror::Error)]
pub enum AppRunError {
    /// A deploy refusal (deploy mode, workers, drivers).
    #[error("{0}")]
    Refused(#[from] rb_kernel_config::ConfigError),
    /// A component could not be built from its config.
    #[error("{component}: {reason}")]
    Component {
        component: &'static str,
        reason: String,
    },
    /// A module's jobs, schedules or listeners could not be registered, or the workers refused to
    /// start.
    #[error("{0}")]
    Queue(#[from] rb_infra_queue::QueueError),
    /// The HTTP listener failed.
    #[error("http: {0}")]
    Http(#[from] std::io::Error),
    /// A module that binds a guard validator was built twice.
    #[error("{0}")]
    Bind(#[from] rb_kernel_http::AlreadyBound),
    /// A module's seeder failed.
    #[error("seed {module}: {reason}")]
    Seed {
        module: &'static str,
        reason: String,
    },
    /// Anything else of the build.
    #[error("{0}")]
    Build(String),
}

impl AppRunError {
    pub(crate) fn component(component: &'static str, reason: impl std::fmt::Display) -> Self {
        Self::Component {
            component,
            reason: reason.to_string(),
        }
    }
}
