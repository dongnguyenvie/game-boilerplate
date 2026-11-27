//! The raw variables and the typed reader over them.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::Duration;

use figment::{Figment, providers::Serialized};

use crate::{ConfigError, Secret};

/// All variables as strings: `.env` values under the process environment. A value stays a string
/// (figment's env provider would turn `007` into a number), so each group parses its own.
#[derive(Debug, Clone, Default)]
pub struct Vars(BTreeMap<String, String>);

impl Vars {
    /// Reads the process environment over the `.env` file of the working directory (if any). It
    /// never writes the process environment.
    pub fn from_process() -> Result<Self, ConfigError> {
        let mut file = BTreeMap::new();
        match dotenvy::dotenv_iter() {
            Ok(iter) => {
                for item in iter {
                    let (k, v) = item.map_err(|e| ConfigError::DotEnv(e.to_string()))?;
                    file.insert(k, v);
                }
            }
            Err(e) if e.not_found() => {}
            Err(e) => return Err(ConfigError::DotEnv(e.to_string())),
        }
        Ok(Self::layered(file, std::env::vars().collect()))
    }

    /// Variables from pairs, for tests and tools.
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }

    fn layered(file: BTreeMap<String, String>, process: BTreeMap<String, String>) -> Self {
        let merged: Result<BTreeMap<String, String>, _> = Figment::from(Serialized::defaults(file))
            .merge(Serialized::defaults(process))
            .extract();
        // Two string maps always merge; the fallback keeps the process values.
        Self(merged.unwrap_or_default())
    }

    fn raw(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// Whether the variable is set at all, even empty.
    pub fn is_set(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// Parses variables into typed values, collecting every error instead of stopping at the first.
pub struct Reader<'a> {
    vars: &'a Vars,
    errors: Vec<ConfigError>,
}

impl<'a> Reader<'a> {
    pub fn new(vars: &'a Vars) -> Self {
        Self {
            vars,
            errors: Vec::new(),
        }
    }

    pub fn into_errors(self) -> Vec<ConfigError> {
        self.errors
    }

    pub fn push(&mut self, e: ConfigError) {
        self.errors.push(e);
    }

    pub fn is_set(&self, name: &str) -> bool {
        self.vars.is_set(name)
    }

    /// The value, or `default` when unset or empty.
    pub fn string(&self, name: &'static str, default: &str) -> String {
        match self.vars.raw(name) {
            Some(v) if !v.is_empty() => v.to_string(),
            _ => default.to_string(),
        }
    }

    /// The value, "" when unset.
    pub fn plain(&self, name: &'static str) -> String {
        self.string(name, "")
    }

    /// `None` when unset or empty.
    pub fn opt(&self, name: &'static str) -> Option<String> {
        Some(self.plain(name)).filter(|v| !v.is_empty())
    }

    pub fn secret(&self, name: &'static str) -> Option<Secret<String>> {
        self.opt(name).map(Secret::new)
    }

    /// Comma separated; items trimmed, empty items dropped.
    pub fn list(&self, name: &'static str, default: &str) -> Vec<String> {
        self.string(name, default)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn parse<T: FromStr + Default>(&mut self, name: &'static str, default: &str) -> T {
        let raw = self.string(name, default);
        match raw.trim().parse::<T>() {
            Ok(v) => v,
            Err(_) => {
                self.errors.push(ConfigError::Invalid {
                    var: name,
                    value: raw,
                    reason: format!("not a valid {}", short_type::<T>()),
                });
                T::default()
            }
        }
    }

    /// `None` when unset or empty, an error when set and unparsable.
    pub fn parse_opt<T: FromStr>(&mut self, name: &'static str) -> Option<T> {
        let raw = self.opt(name)?;
        match raw.trim().parse::<T>() {
            Ok(v) => Some(v),
            Err(_) => {
                self.errors.push(ConfigError::Invalid {
                    var: name,
                    value: raw,
                    reason: format!("not a valid {}", short_type::<T>()),
                });
                None
            }
        }
    }

    pub fn bool(&mut self, name: &'static str, default: bool) -> bool {
        let raw = self.string(name, if default { "true" } else { "false" });
        match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" => false,
            _ => {
                self.errors.push(ConfigError::Invalid {
                    var: name,
                    value: raw,
                    reason: "not a boolean (true or false)".into(),
                });
                default
            }
        }
    }

    pub fn millis(&mut self, name: &'static str, default_ms: u64) -> Duration {
        Duration::from_millis(self.parse::<u64>(name, &default_ms.to_string()))
    }

    pub fn seconds(&mut self, name: &'static str, default_s: u64) -> Duration {
        Duration::from_secs(self.parse::<u64>(name, &default_s.to_string()))
    }

    pub fn days(&mut self, name: &'static str, default_d: u64) -> Duration {
        Duration::from_secs(self.parse::<u64>(name, &default_d.to_string()) * 86_400)
    }
}

fn short_type<T>() -> &'static str {
    let full = std::any::type_name::<T>();
    full.rsplit("::").next().unwrap_or(full)
}
