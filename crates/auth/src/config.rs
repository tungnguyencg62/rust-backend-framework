//! Authentication settings.

use std::str::FromStr;
use std::time::Duration;

use fw_kernel::{ConfigError, Env, Secret};

/// Minimum length of `JWT_SECRET`. HS256 needs at least 256 bits of key.
const MIN_SECRET_LEN: usize = 32;

/// What to do when the revocation store (Redis) cannot be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailMode {
    /// Treat the token as not revoked. Availability first: a revoked token
    /// stays usable at most until it expires.
    Open,
    /// Reject the request with 503. Security first.
    Closed,
}

impl FromStr for FailMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "open" => Ok(FailMode::Open),
            "closed" => Ok(FailMode::Closed),
            _ => Err(()),
        }
    }
}

/// | Variable | Default |
/// |---|---|
/// | `JWT_SECRET` | required, at least 32 characters, same value as GoTrue |
/// | `JWT_AUDIENCE` | `authenticated` |
/// | `JWT_MAX_LIFETIME_SECS` | `300`, must equal `GOTRUE_JWT_EXP` |
/// | `JWT_LEEWAY_SECS` | `30` |
/// | `GOTRUE_URL` | required, e.g. `http://auth:9999` |
/// | `GOTRUE_TIMEOUT_SECS` | `5` |
/// | `AUTH_REVOCATION_FAIL_MODE` | `open` (`open` or `closed`) |
/// | `AUTH_REVOCATION_TIMEOUT_MS` | `100` |
#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub jwt_secret: Secret,
    pub jwt_audience: String,
    /// Longest lifetime (`exp - iat`) a token may have. Tokens living longer
    /// are rejected, because revocation entries only last this long.
    pub jwt_max_lifetime: Duration,
    /// Clock skew tolerated when checking `exp`.
    pub jwt_leeway: Duration,
    pub gotrue_url: String,
    pub gotrue_timeout: Duration,
    pub revocation_fail_mode: FailMode,
    pub revocation_timeout: Duration,
}

impl AuthConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| {
            let jwt_secret: Secret = env.required("JWT_SECRET");
            if !jwt_secret.expose().is_empty() && jwt_secret.expose().len() < MIN_SECRET_LEN {
                env.invalid(
                    "JWT_SECRET",
                    format!("must be at least {MIN_SECRET_LEN} characters"),
                );
            }

            let gotrue_url: String = env.required("GOTRUE_URL");
            if !gotrue_url.is_empty()
                && !(gotrue_url.starts_with("http://") || gotrue_url.starts_with("https://"))
            {
                env.invalid("GOTRUE_URL", "must start with http:// or https://");
            }

            let jwt_max_lifetime = env.secs("JWT_MAX_LIFETIME_SECS", 300);
            if jwt_max_lifetime.is_zero() {
                env.invalid("JWT_MAX_LIFETIME_SECS", "must be greater than 0");
            }

            AuthConfig {
                jwt_secret,
                jwt_audience: env.or("JWT_AUDIENCE", "authenticated".to_string()),
                jwt_max_lifetime,
                jwt_leeway: env.secs("JWT_LEEWAY_SECS", 30),
                gotrue_url: gotrue_url.trim_end_matches('/').to_string(),
                gotrue_timeout: env.secs("GOTRUE_TIMEOUT_SECS", 5),
                revocation_fail_mode: env.or("AUTH_REVOCATION_FAIL_MODE", FailMode::Open),
                revocation_timeout: Duration::from_millis(
                    env.or("AUTH_REVOCATION_TIMEOUT_MS", 100),
                ),
            }
        })
    }

    /// How long a revocation entry must live to outlast every token that can
    /// carry the revoked session or user.
    ///
    /// Logout and ban write the entry first, then call GoTrue. Until GoTrue
    /// answers, the client may still refresh and receive a new token, which
    /// lives `jwt_max_lifetime` (+ `jwt_leeway`) from then. The GoTrue call
    /// takes at most `gotrue_timeout`, so the entry covers all three.
    pub fn revocation_ttl(&self) -> Duration {
        self.jwt_max_lifetime + self.jwt_leeway + self.gotrue_timeout
    }
}
