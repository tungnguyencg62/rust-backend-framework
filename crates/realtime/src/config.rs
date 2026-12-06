use std::time::Duration;

use fw_kernel::{ConfigError, Env, Secret};

/// Minimum length of `CENTRIFUGO_TOKEN_SECRET`: HS256 needs at least 256 bits.
const MIN_SECRET_LEN: usize = 32;

/// Audience of every token signed for Centrifugo.
pub const TOKEN_AUDIENCE: &str = "centrifugo";

/// Realtime is enabled only when `CENTRIFUGO_API_URL` is set.
///
/// | Variable | Default |
/// |---|---|
/// | `CENTRIFUGO_API_URL` | unset: realtime disabled; e.g. `http://centrifugo:8000` |
/// | `CENTRIFUGO_API_KEY` | required when enabled |
/// | `CENTRIFUGO_TOKEN_SECRET` | required when enabled, at least 32 characters, different from `JWT_SECRET` |
/// | `CENTRIFUGO_API_TIMEOUT_SECS` | `3` |
/// | `CENTRIFUGO_BREAKER_FAILURES` | `5` |
/// | `CENTRIFUGO_BREAKER_COOLDOWN_SECS` | `5` |
/// | `REALTIME_CONNECTION_TTL_SECS` | `300` |
/// | `REALTIME_SUBSCRIPTION_TTL_SECS` | `300` |
/// | `REALTIME_EVENT_TTL_SECS` | `60`: events not delivered by then are dropped |
#[derive(Debug, Clone)]
pub struct RealtimeConfig {
    /// Without trailing slash.
    pub api_url: String,
    pub api_key: Secret,
    pub token_secret: Secret,
    pub api_timeout: Duration,
    pub breaker_failures: u32,
    pub breaker_cooldown: Duration,
    pub connection_ttl: Duration,
    pub subscription_ttl: Duration,
    pub event_ttl: Duration,
    /// `iss` of the tokens: the application name.
    pub issuer: String,
}

impl RealtimeConfig {
    /// `None` when `CENTRIFUGO_API_URL` is not set. `jwt_secret` is the
    /// GoTrue secret, which must differ from the Centrifugo one.
    pub fn from_env(issuer: &str, jwt_secret: &Secret) -> Result<Option<Self>, ConfigError> {
        let url = Env::parse(|env| env.optional::<String>("CENTRIFUGO_API_URL"))?;
        let Some(url) = url else {
            return Ok(None);
        };
        Env::parse(|env| {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                env.invalid("CENTRIFUGO_API_URL", "must start with http:// or https://");
            }
            let token_secret: Secret = env.required("CENTRIFUGO_TOKEN_SECRET");
            let secret = token_secret.expose();
            if !secret.is_empty() && secret.len() < MIN_SECRET_LEN {
                env.invalid(
                    "CENTRIFUGO_TOKEN_SECRET",
                    format!("must be at least {MIN_SECRET_LEN} characters"),
                );
            }
            if !secret.is_empty() && secret == jwt_secret.expose() {
                env.invalid("CENTRIFUGO_TOKEN_SECRET", "must differ from JWT_SECRET");
            }
            let positive = |env: &mut Env, key: &str, value: Duration| {
                if value.is_zero() {
                    env.invalid(key, "must be greater than 0");
                }
                value
            };
            let connection_ttl = env.secs("REALTIME_CONNECTION_TTL_SECS", 300);
            let subscription_ttl = env.secs("REALTIME_SUBSCRIPTION_TTL_SECS", 300);
            let event_ttl = env.secs("REALTIME_EVENT_TTL_SECS", 60);
            let api_timeout = env.secs("CENTRIFUGO_API_TIMEOUT_SECS", 3);
            RealtimeConfig {
                api_url: url.trim_end_matches('/').to_string(),
                api_key: env.required("CENTRIFUGO_API_KEY"),
                token_secret,
                api_timeout: positive(env, "CENTRIFUGO_API_TIMEOUT_SECS", api_timeout),
                breaker_failures: env.or("CENTRIFUGO_BREAKER_FAILURES", 5),
                breaker_cooldown: env.secs("CENTRIFUGO_BREAKER_COOLDOWN_SECS", 5),
                connection_ttl: positive(env, "REALTIME_CONNECTION_TTL_SECS", connection_ttl),
                subscription_ttl: positive(env, "REALTIME_SUBSCRIPTION_TTL_SECS", subscription_ttl),
                event_ttl: positive(env, "REALTIME_EVENT_TTL_SECS", event_ttl),
                issuer: issuer.to_string(),
            }
        })
        .map(Some)
    }
}
