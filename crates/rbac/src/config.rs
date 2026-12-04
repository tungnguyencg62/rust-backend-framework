use std::time::Duration;

use fw_kernel::{ConfigError, Env};

/// | Variable | Default |
/// |---|---|
/// | `RBAC_CACHE_TTL_SECS` | `60`, `0` disables the cache |
/// | `RBAC_CACHE_TIMEOUT_MS` | `100` |
#[derive(Debug, Clone)]
pub struct RbacConfig {
    /// How long a user's roles and permissions stay in the Redis cache.
    /// Admin changes invalidate the cache immediately; the TTL only limits
    /// memory use and the effect of a failed invalidation.
    pub cache_ttl: Duration,
    /// Redis slower than this is skipped and the database is read instead.
    pub cache_timeout: Duration,
}

impl RbacConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| RbacConfig {
            cache_ttl: env.secs("RBAC_CACHE_TTL_SECS", 60),
            cache_timeout: Duration::from_millis(env.or("RBAC_CACHE_TIMEOUT_MS", 100)),
        })
    }
}
