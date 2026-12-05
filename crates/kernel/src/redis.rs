//! Redis connection and [`RedisGuard`].
//!
//! [`ConnectionManager`] reconnects automatically and is cheap to clone, so one
//! instance is shared by the whole application.
//!
//! The framework only supports a single Redis endpoint (standalone or a
//! managed service in non-cluster mode). Every key and script is written so
//! that it would also work on Redis Cluster: scripts touch only keys passed in
//! `KEYS`, each script uses a single key.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};

use crate::breaker::{Admission, Breaker, Transition};
use crate::config::RedisConfig;
use crate::error::BoxError;
use crate::health::HealthCheck;

pub use redis::RedisError;

/// Connects and verifies the connection with `PING`.
pub async fn connect(config: &RedisConfig) -> Result<ConnectionManager, RedisError> {
    let client = redis::Client::open(config.url.expose())?;
    let manager_config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(config.timeout))
        .set_response_timeout(Some(config.timeout));
    let mut conn = client
        .get_connection_manager_with_config(manager_config)
        .await?;
    ping(&mut conn).await?;
    Ok(conn)
}

pub async fn ping(conn: &mut ConnectionManager) -> Result<(), RedisError> {
    let _: String = redis::cmd("PING").query_async(conn).await?;
    Ok(())
}

pub struct RedisCheck(pub ConnectionManager);

#[async_trait]
impl HealthCheck for RedisCheck {
    fn name(&self) -> &'static str {
        "redis"
    }

    async fn check(&self) -> Result<(), BoxError> {
        ping(&mut self.0.clone()).await?;
        Ok(())
    }
}

/// Default timeout for connecting and for each command.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

/// Shared timeout and circuit breaker for Redis calls that have a fallback.
///
/// When Redis hangs, every call would wait for the timeout. After
/// `REDIS_BREAKER_FAILURES` consecutive failures the breaker opens and calls
/// fail at once with [`GuardError::Open`]; each caller then applies its own
/// fallback (fail-open revocation, database read, allowing the request).
/// After `REDIS_BREAKER_COOLDOWN_SECS` one probe call goes through; its
/// success closes the breaker.
///
/// One guard is shared by revocation, the permission cache and the rate
/// limiter, so a failure seen by one of them protects the others too.
///
/// Only infrastructure errors (timeout, I/O, refused or dropped connection)
/// count as failures. A command error such as `WRONGTYPE` is returned but
/// does not open the breaker.
#[derive(Clone)]
pub struct RedisGuard {
    inner: Arc<GuardInner>,
}

struct GuardInner {
    conn: ConnectionManager,
    timeout: Duration,
    breaker: Breaker,
    cooldown: Duration,
    started: Instant,
}

#[derive(Debug, thiserror::Error)]
pub enum GuardError {
    /// The breaker is open; Redis was not called.
    #[error("redis circuit breaker open")]
    Open,
    #[error("redis call timed out")]
    Timeout,
    #[error(transparent)]
    Redis(RedisError),
}

impl RedisGuard {
    pub fn new(conn: ConnectionManager, config: &RedisConfig) -> Self {
        let cooldown_ms = config.breaker_cooldown.as_millis() as u64;
        Self {
            inner: Arc::new(GuardInner {
                conn,
                timeout: config.guard_timeout,
                breaker: Breaker::new(config.breaker_failures, cooldown_ms),
                cooldown: config.breaker_cooldown,
                started: Instant::now(),
            }),
        }
    }

    /// Runs `call` with a clone of the shared connection, unless the breaker
    /// is open, and with the guard timeout.
    pub async fn run<T, F, Fut>(&self, call: F) -> Result<T, GuardError>
    where
        F: FnOnce(ConnectionManager) -> Fut,
        Fut: Future<Output = Result<T, RedisError>>,
    {
        let breaker = &self.inner.breaker;
        let admission = breaker.admit(self.now_ms());
        if admission == Admission::Rejected {
            return Err(GuardError::Open);
        }

        let outcome = tokio::time::timeout(self.inner.timeout, call(self.inner.conn.clone())).await;
        let result = match outcome {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => Err(GuardError::Redis(e)),
            Err(_) => Err(GuardError::Timeout),
        };

        let transition = match &result {
            Err(e) if e.is_infrastructure() => breaker.on_failure(admission, self.now_ms()),
            _ => breaker.on_success(admission),
        };
        self.log(transition, result.as_ref().err());
        result
    }

    pub fn is_open(&self) -> bool {
        self.inner.breaker.is_open()
    }

    fn now_ms(&self) -> u64 {
        self.inner.started.elapsed().as_millis() as u64 + 1
    }

    fn log(&self, transition: Option<Transition>, error: Option<&GuardError>) {
        let cooldown_secs = self.inner.cooldown.as_secs();
        match transition {
            Some(Transition::Opened) => tracing::warn!(
                error = error.map(tracing::field::display),
                cooldown_secs,
                "redis circuit breaker opened, skipping redis until a probe succeeds"
            ),
            Some(Transition::Reopened) => tracing::warn!(
                error = error.map(tracing::field::display),
                cooldown_secs,
                "redis probe failed, circuit breaker stays open"
            ),
            Some(Transition::Closed) => tracing::info!("redis circuit breaker closed"),
            None => {}
        }
    }
}

impl GuardError {
    /// True for failures that say Redis is unreachable or too slow.
    pub fn is_infrastructure(&self) -> bool {
        match self {
            GuardError::Open | GuardError::Timeout => true,
            GuardError::Redis(e) => {
                e.is_io_error()
                    || e.is_timeout()
                    || e.is_connection_dropped()
                    || e.is_connection_refusal()
            }
        }
    }
}

impl fmt::Debug for RedisGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisGuard")
            .field("timeout", &self.inner.timeout)
            .field("open", &self.is_open())
            .finish()
    }
}
