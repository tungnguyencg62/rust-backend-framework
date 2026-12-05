use std::time::Duration;

use fw_kernel::{ConfigError, Env};

/// | Variable | Default |
/// |---|---|
/// | `JOBS_CONCURRENCY` | `4` |
/// | `JOBS_POLL_INTERVAL_MS` | `500` |
/// | `JOBS_DB_MAX_CONNECTIONS` | `JOBS_CONCURRENCY + 2` |
/// | `JOBS_RETENTION_DAYS` | `7`: `done` and `cancelled` jobs older than this are deleted |
#[derive(Debug, Clone)]
pub struct JobsConfig {
    /// Jobs running at the same time in one process.
    pub concurrency: usize,
    /// Pause between two claims when the queue is empty.
    pub poll_interval: Duration,
    /// Size of the worker's own pool, also used by job states.
    pub db_max_connections: u32,
    pub retention: Duration,
}

impl JobsConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Env::parse(|env| {
            let concurrency: usize = env.or("JOBS_CONCURRENCY", 4);
            if concurrency == 0 {
                env.invalid("JOBS_CONCURRENCY", "must be at least 1");
            }
            let poll_ms: u64 = env.or("JOBS_POLL_INTERVAL_MS", 500);
            if poll_ms == 0 {
                env.invalid("JOBS_POLL_INTERVAL_MS", "must be at least 1");
            }
            let db_max_connections: u32 = env.or("JOBS_DB_MAX_CONNECTIONS", concurrency as u32 + 2);
            if db_max_connections < 2 {
                env.invalid("JOBS_DB_MAX_CONNECTIONS", "must be at least 2");
            }
            let days: u64 = env.or("JOBS_RETENTION_DAYS", 7);
            JobsConfig {
                concurrency,
                poll_interval: Duration::from_millis(poll_ms),
                db_max_connections,
                retention: Duration::from_secs(days * 24 * 3600),
            }
        })
    }
}
