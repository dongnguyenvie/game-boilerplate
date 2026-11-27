//! Typed boot errors; each names its variable.

use std::fmt;

/// One reason the environment cannot boot the process.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// A value cannot be read as its type.
    #[error("config: {var}={value:?} is invalid: {reason}")]
    Invalid {
        var: &'static str,
        value: String,
        reason: String,
    },
    /// A variable that must be set is empty (production secrets, REDIS_URL with a redis driver).
    #[error("config: {var} is required {when}")]
    Required {
        var: &'static str,
        when: &'static str,
    },
    /// A value or a combination that boot refuses.
    #[error("config: {var} {reason}")]
    Refused { var: &'static str, reason: String },
    /// The `.env` file exists but cannot be read.
    #[error("config: .env cannot be read: {0}")]
    DotEnv(String),
}

impl ConfigError {
    /// The variable the error is about ("" for the `.env` file).
    pub fn var(&self) -> &str {
        match self {
            Self::Invalid { var, .. } | Self::Required { var, .. } | Self::Refused { var, .. } => {
                var
            }
            Self::DotEnv(_) => "",
        }
    }
}

/// Every refusal found in one pass.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct ConfigErrors(pub Vec<ConfigError>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}
