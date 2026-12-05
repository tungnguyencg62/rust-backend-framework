//! Reading configuration from environment variables.
//!
//! [`Env::parse`] collects every problem (missing or invalid variables) and
//! reports them together, so a misconfigured deployment shows all mistakes at
//! once instead of one per restart.
//!
//! ```
//! use fw_kernel::config::{Env, Secret};
//!
//! struct MailConfig {
//!     api_key: Secret,
//!     from: String,
//!     retries: u32,
//! }
//!
//! let config = Env::parse(|env| MailConfig {
//!     api_key: env.required("MAIL_API_KEY"),
//!     from: env.or("MAIL_FROM", "noreply@example.com".to_string()),
//!     retries: env.or("MAIL_RETRIES", 3),
//! });
//! ```

use std::env::VarError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;
use std::time::Duration;

use crate::logging::LogFormat;

/// One or more configuration problems found by [`Env::parse`].
#[derive(Debug, thiserror::Error)]
#[error("invalid configuration:\n  - {}", .problems.join("\n  - "))]
pub struct ConfigError {
    pub problems: Vec<String>,
}

/// Collects values and problems while a config struct is being built.
///
/// Use it only through [`Env::parse`]. Missing required values are replaced by
/// `T::default()` while parsing continues, but `parse` discards the result if
/// any problem was recorded, so placeholder values never escape.
pub struct Env {
    problems: Vec<String>,
}

impl Env {
    /// Runs `build`, then returns its result only if no problem was recorded.
    pub fn parse<T>(build: impl FnOnce(&mut Env) -> T) -> Result<T, ConfigError> {
        let mut env = Env {
            problems: Vec::new(),
        };
        let value = build(&mut env);
        if env.problems.is_empty() {
            Ok(value)
        } else {
            Err(ConfigError {
                problems: env.problems,
            })
        }
    }

    /// A variable that must be set. Empty values count as not set.
    pub fn required<T: FromStr + Default>(&mut self, key: &str) -> T {
        match self.raw(key) {
            Some(value) => self.parse_value(key, &value).unwrap_or_default(),
            None => {
                self.problems.push(format!("{key}: required but not set"));
                T::default()
            }
        }
    }

    /// A variable that may be absent.
    pub fn optional<T: FromStr>(&mut self, key: &str) -> Option<T> {
        let value = self.raw(key)?;
        self.parse_value(key, &value)
    }

    /// A variable with a default value.
    pub fn or<T: FromStr>(&mut self, key: &str, default: T) -> T {
        match self.raw(key) {
            Some(value) => self.parse_value(key, &value).unwrap_or(default),
            None => default,
        }
    }

    /// A duration given in whole seconds, with a default.
    pub fn secs(&mut self, key: &str, default_secs: u64) -> Duration {
        Duration::from_secs(self.or(key, default_secs))
    }

    /// Records a custom validation problem, e.g. a value out of range.
    pub fn invalid(&mut self, key: &str, reason: impl fmt::Display) {
        self.problems.push(format!("{key}: {reason}"));
    }

    fn raw(&mut self, key: &str) -> Option<String> {
        match std::env::var(key) {
            Ok(value) if value.trim().is_empty() => None,
            Ok(value) => Some(value),
            Err(VarError::NotPresent) => None,
            Err(VarError::NotUnicode(_)) => {
                self.problems
                    .push(format!("{key}: value is not valid UTF-8"));
                None
            }
        }
    }

    fn parse_value<T: FromStr>(&mut self, key: &str, value: &str) -> Option<T> {
        match value.trim().parse() {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                // The value itself is not printed: it may be a secret.
                self.problems.push(format!("{key}: invalid value"));
                None
            }
        }
    }
}

/// A string that must not appear in logs. `Debug` prints `<redacted>`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl FromStr for Secret {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(s.to_string()))
    }
}

/// Deployment environment, read from `APP_ENV`. Changes some defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppEnv {
    #[default]
    Development,
    Production,
}

impl AppEnv {
    pub fn is_production(self) -> bool {
        self == AppEnv::Production
    }
}

impl FromStr for AppEnv {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "development" | "dev" => Ok(AppEnv::Development),
            "production" | "prod" => Ok(AppEnv::Production),
            _ => Err(()),
        }
    }
}

/// Settings every application needs.
///
/// | Variable | Default |
/// |---|---|
/// | `APP_ENV` | `development` (`development` or `production`) |
/// | `HOST` | `0.0.0.0` |
/// | `PORT` | `3000` |
/// | `LOG_FORMAT` | `pretty` in development, `json` in production |
/// | `SHUTDOWN_TIMEOUT_SECS` | `30` |
/// | `DATABASE_URL` | required |
/// | `DB_MAX_CONNECTIONS` | `10` |
/// | `DB_ACQUIRE_TIMEOUT_SECS` | `5` |
/// | `DB_MIGRATE_ON_START` | `true` |
/// | `REDIS_URL` | required |
/// | `REDIS_TIMEOUT_MS` | `2000` |
/// | `REDIS_GUARD_TIMEOUT_MS` | `50` |
/// | `REDIS_BREAKER_FAILURES` | `5` |
/// | `REDIS_BREAKER_COOLDOWN_SECS` | `5` |
///
/// The log filter comes from `RUST_LOG` (default
/// [`DEFAULT_FILTER`](crate::logging::DEFAULT_FILTER)).
#[derive(Debug, Clone)]
pub struct KernelConfig {
    pub env: AppEnv,
    pub host: IpAddr,
    pub port: u16,
    pub log_format: LogFormat,
    /// How long to wait for in-flight work after a shutdown signal.
    pub shutdown_timeout: Duration,
    pub db: DbConfig,
    pub redis: RedisConfig,
}

#[derive(Debug, Clone)]
pub struct RedisConfig {
    pub url: Secret,
    /// Timeout for connecting, and upper bound for every command.
    pub timeout: Duration,
    /// Timeout of calls made through [`RedisGuard`](crate::redis::RedisGuard):
    /// calls that have a fallback (revocation check, permission cache, rate
    /// limit), so waiting long for them is worse than skipping them.
    pub guard_timeout: Duration,
    /// Consecutive failures that open the circuit breaker.
    pub breaker_failures: u32,
    /// How long the breaker stays open before one probe call is allowed.
    pub breaker_cooldown: Duration,
}

#[derive(Debug, Clone)]
pub struct DbConfig {
    pub url: Secret,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
    pub migrate_on_start: bool,
}

impl KernelConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| {
            let app_env: AppEnv = env.or("APP_ENV", AppEnv::Development);
            let default_log_format = if app_env.is_production() {
                LogFormat::Json
            } else {
                LogFormat::Pretty
            };

            let max_connections = env.or("DB_MAX_CONNECTIONS", 10u32);
            if max_connections == 0 {
                env.invalid("DB_MAX_CONNECTIONS", "must be at least 1");
            }

            KernelConfig {
                env: app_env,
                host: env.or("HOST", IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
                port: env.or("PORT", 3000),
                log_format: env.or("LOG_FORMAT", default_log_format),
                shutdown_timeout: env.secs("SHUTDOWN_TIMEOUT_SECS", 30),
                db: DbConfig {
                    url: env.required("DATABASE_URL"),
                    max_connections,
                    acquire_timeout: env.secs("DB_ACQUIRE_TIMEOUT_SECS", 5),
                    migrate_on_start: env.or("DB_MIGRATE_ON_START", true),
                },
                redis: RedisConfig {
                    url: env.required("REDIS_URL"),
                    timeout: Duration::from_millis(env.or(
                        "REDIS_TIMEOUT_MS",
                        crate::redis::DEFAULT_TIMEOUT.as_millis() as u64,
                    )),
                    guard_timeout: Duration::from_millis(env.or("REDIS_GUARD_TIMEOUT_MS", 50)),
                    breaker_failures: env.or("REDIS_BREAKER_FAILURES", 5),
                    breaker_cooldown: env.secs("REDIS_BREAKER_COOLDOWN_SECS", 5),
                },
            }
        })
    }
}
