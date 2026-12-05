use std::time::Duration;

use fw_kernel::{ConfigError, Env};

/// | Variable | Default |
/// |---|---|
/// | `HTTP_BODY_LIMIT_BYTES` | `2097152` (2 MiB) |
/// | `HTTP_REQUEST_TIMEOUT_SECS` | `30`, `0` disables |
/// | `CORS_ALLOWED_ORIGINS` | empty: no CORS headers (same-origin only); comma-separated origins, or `*` |
/// | `CORS_MAX_AGE_SECS` | `600` |
/// | `RATE_LIMIT_PER_MINUTE` | `0` (off): global limit per client IP |
/// | `RATE_LIMIT_TIMEOUT_MS` | `100` |
/// | `TRUSTED_PROXY_HOPS` | `0`: number of reverse proxies in front of the app |
#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// Largest request body accepted by the body extractors.
    pub body_limit: usize,
    /// Requests taking longer are cancelled and answered with 503.
    pub request_timeout: Duration,
    pub cors: CorsConfig,
    /// Global requests per minute per client IP; 0 disables the global limit.
    pub rate_limit_per_minute: u32,
    /// Redis slower than this is skipped and the request allowed.
    pub rate_limit_timeout: Duration,
    /// See [`crate::client_ip`].
    pub trusted_proxy_hops: usize,
}

#[derive(Debug, Clone, Default)]
pub struct CorsConfig {
    pub allowed_origins: CorsOrigins,
    /// How long browsers may cache a preflight answer.
    pub max_age: Duration,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CorsOrigins {
    /// No CORS headers: browsers only allow same-origin calls.
    #[default]
    None,
    /// `*`: any website may call the API (tokens are never sent automatically,
    /// so this is safe for bearer-token APIs, but rarely what you want).
    Any,
    /// Exact origins such as `https://app.example.com`.
    List(Vec<String>),
}

impl HttpConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| {
            let body_limit = env.or("HTTP_BODY_LIMIT_BYTES", 2 * 1024 * 1024usize);
            if body_limit == 0 {
                env.invalid("HTTP_BODY_LIMIT_BYTES", "must be greater than 0");
            }
            let origins: String = env.or("CORS_ALLOWED_ORIGINS", String::new());
            let allowed_origins = match parse_origins(&origins) {
                Ok(origins) => origins,
                Err(reason) => {
                    env.invalid("CORS_ALLOWED_ORIGINS", reason);
                    CorsOrigins::None
                }
            };
            HttpConfig {
                body_limit,
                request_timeout: env.secs("HTTP_REQUEST_TIMEOUT_SECS", 30),
                cors: CorsConfig {
                    allowed_origins,
                    max_age: env.secs("CORS_MAX_AGE_SECS", 600),
                },
                rate_limit_per_minute: env.or("RATE_LIMIT_PER_MINUTE", 0),
                rate_limit_timeout: Duration::from_millis(env.or("RATE_LIMIT_TIMEOUT_MS", 100)),
                trusted_proxy_hops: env.or("TRUSTED_PROXY_HOPS", 0),
            }
        })
    }
}

fn parse_origins(raw: &str) -> Result<CorsOrigins, String> {
    let items: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    match items.as_slice() {
        [] => Ok(CorsOrigins::None),
        ["*"] => Ok(CorsOrigins::Any),
        _ => {
            for origin in &items {
                let valid = (origin.starts_with("http://") || origin.starts_with("https://"))
                    && !origin.ends_with('/')
                    && origin.bytes().all(|b| b.is_ascii_graphic());
                if !valid {
                    return Err(format!(
                        "'{origin}' must look like https://app.example.com (scheme, host, optional port, no path)"
                    ));
                }
            }
            Ok(CorsOrigins::List(
                items.into_iter().map(str::to_owned).collect(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(parse_origins(""), Ok(CorsOrigins::None));
        assert_eq!(parse_origins(" * "), Ok(CorsOrigins::Any));
        assert_eq!(
            parse_origins("http://localhost:5173, https://app.example.com"),
            Ok(CorsOrigins::List(vec![
                "http://localhost:5173".into(),
                "https://app.example.com".into()
            ]))
        );
        assert!(parse_origins("app.example.com").is_err());
        assert!(parse_origins("https://app.example.com/").is_err());
        assert!(parse_origins("*, https://a.com").is_err());
    }
}
