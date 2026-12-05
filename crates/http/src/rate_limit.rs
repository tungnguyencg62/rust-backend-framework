//! Rate limiting with Redis, shared by every instance of the application.
//!
//! Three ways to use it:
//!
//! 1. **Global, per client IP**: `RATE_LIMIT_PER_MINUTE` (0 = off). Applies to
//!    every route except `/health` and `/ready`.
//! 2. **Per route, per client IP**, set by a module:
//!    ```ignore
//!    let router = Router::new().route("/v1/contact", post(send_message));
//!    RateLimit::per_minute("contact.send", 5).apply(router)
//!    ```
//! 3. **In a handler, with any key**, e.g. per user:
//!    ```ignore
//!    limiter.check("posts.create", user.id(), 10, Duration::from_secs(60)).await?;
//!    ```
//!    `limiter` is `ctx.rate_limiter` in the `fw` crate.
//!
//! Over the limit: 429 `rate_limited` with `Retry-After` (seconds).
//!
//! Algorithm: fixed window per key, starting at the key's first request.
//! Right at a window boundary a client can send up to twice the limit.
//!
//! If Redis fails or is slower than `RATE_LIMIT_TIMEOUT_MS`, requests are
//! allowed and a warning is logged: rate limiting never takes the API down.

use std::fmt::Display;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use fw_kernel::AppError;
use redis::aio::ConnectionManager;

use crate::client_ip;

/// Paths never limited by the global limit: orchestrators probe them often,
/// often from one address.
const EXEMPT_PATHS: &[&str] = &["/health", "/ready"];

const HIT_SCRIPT: &str = r"
local count = redis.call('INCR', KEYS[1])
if count == 1 then redis.call('PEXPIRE', KEYS[1], ARGV[1]) end
return {count, redis.call('PTTL', KEYS[1])}
";

/// Cheap to clone; all clones share one Redis connection.
#[derive(Clone)]
pub struct RateLimiter {
    inner: Arc<Inner>,
}

struct Inner {
    redis: ConnectionManager,
    timeout: Duration,
    script: redis::Script,
}

impl RateLimiter {
    pub fn new(redis: ConnectionManager, timeout: Duration) -> Self {
        Self {
            inner: Arc::new(Inner {
                redis,
                timeout,
                script: redis::Script::new(HIT_SCRIPT),
            }),
        }
    }

    /// Counts one request for `key` in `bucket`. More than `limit` requests
    /// within `window` answer 429.
    ///
    /// `bucket` names the limit (e.g. `posts.create`), so different limits on
    /// the same key do not share a counter.
    pub async fn check(
        &self,
        bucket: &str,
        key: impl Display,
        limit: u32,
        window: Duration,
    ) -> Result<(), AppError> {
        let redis_key = format!("fw:rl:{bucket}:{key}");
        let window_ms = window.as_millis().max(1) as u64;
        let mut conn = self.inner.redis.clone();
        let mut invocation = self.inner.script.key(&redis_key);
        invocation.arg(window_ms);
        let hit = invocation.invoke_async::<(u64, i64)>(&mut conn);

        match tokio::time::timeout(self.inner.timeout, hit).await {
            Ok(Ok((count, ttl_ms))) if count > u64::from(limit) => {
                let retry_after = Duration::from_millis(ttl_ms.max(0) as u64);
                tracing::debug!(bucket, count, limit, "rate limit exceeded");
                Err(AppError::rate_limited(retry_after))
            }
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => {
                tracing::warn!(bucket, error = %e, "rate limit check failed, request allowed");
                Ok(())
            }
            Err(_) => {
                tracing::warn!(bucket, "rate limit check timed out, request allowed");
                Ok(())
            }
        }
    }
}

/// A per-IP limit for the routes of one router.
#[derive(Debug, Clone, Copy)]
pub struct RateLimit {
    bucket: &'static str,
    limit: u32,
    window: Duration,
}

impl RateLimit {
    pub const fn new(bucket: &'static str, limit: u32, window: Duration) -> Self {
        Self {
            bucket,
            limit,
            window,
        }
    }

    pub const fn per_minute(bucket: &'static str, limit: u32) -> Self {
        Self::new(bucket, limit, Duration::from_secs(60))
    }

    /// Limits every route of `router` (call after adding the routes). All
    /// routes of `router` share one counter per client IP.
    pub fn apply<S>(self, router: Router<S>) -> Router<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        router.route_layer(middleware::from_fn_with_state(self, per_route))
    }
}

async fn per_route(State(limit): State<RateLimit>, req: Request, next: Next) -> Response {
    let Some(limiter) = req.extensions().get::<RateLimiter>().cloned() else {
        tracing::warn!(
            bucket = limit.bucket,
            "no RateLimiter in extensions, not limiting"
        );
        return next.run(req).await;
    };
    let key = ip_key(&req);
    if let Err(e) = limiter
        .check(limit.bucket, key, limit.limit, limit.window)
        .await
    {
        return e.into_response();
    }
    next.run(req).await
}

/// Global per-IP limit; `state` is (limiter, requests per minute).
pub(crate) async fn global(
    State((limiter, per_minute)): State<(RateLimiter, u32)>,
    req: Request,
    next: Next,
) -> Response {
    if EXEMPT_PATHS.contains(&req.uri().path()) {
        return next.run(req).await;
    }
    let key = ip_key(&req);
    if let Err(e) = limiter
        .check("global", key, per_minute, Duration::from_secs(60))
        .await
    {
        return e.into_response();
    }
    next.run(req).await
}

fn ip_key(req: &Request) -> String {
    client_ip::from_request(req)
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}
