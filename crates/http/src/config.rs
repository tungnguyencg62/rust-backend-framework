use std::time::Duration;

use fw_kernel::{ConfigError, Env};

/// | Variable | Default |
/// |---|---|
/// | `HTTP_BODY_LIMIT_BYTES` | `2097152` (2 MiB) |
/// | `HTTP_REQUEST_TIMEOUT_SECS` | `30`, `0` disables |
#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// Largest request body accepted by the body extractors.
    pub body_limit: usize,
    /// Requests taking longer are cancelled and answered with 503.
    pub request_timeout: Duration,
}

impl HttpConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| {
            let body_limit = env.or("HTTP_BODY_LIMIT_BYTES", 2 * 1024 * 1024usize);
            if body_limit == 0 {
                env.invalid("HTTP_BODY_LIMIT_BYTES", "must be greater than 0");
            }
            HttpConfig {
                body_limit,
                request_timeout: env.secs("HTTP_REQUEST_TIMEOUT_SECS", 30),
            }
        })
    }
}
