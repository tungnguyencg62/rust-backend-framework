//! Rate limiting with Redis, shared by every instance of the application.
//!
//! Three ways to use it:
//!
//! 1. **Global, per client IP**: `RATE_LIMIT_PER_MINUTE` (0 = off). Applies to
//!    every route except `/health` and `/ready`.
//! 2. **Per route**, set by a module, per client IP or per user:
//!    ```ignore
//!    let router = Router::new().route("/v1/contact", post(send_message));
//!    RateLimit::per_minute("contact.send", 5).apply(router)
//!    // Signed-in routes: per user, so mobile users sharing an IP (CGNAT)
//!    // do not limit each other.
//!    RateLimit::per_minute("notes.api", 120).per_user().apply(notes_router)
//!    ```
//! 3. **In a handler, with any key**, e.g. per user:
//!    ```ignore
//!    limiter.check("posts.create", user.id(), Quota::per_minute(10)).await?;
//!    ```
//!    `limiter` is `ctx.rate_limiter` in the `fw` crate.
//!
//! Over the limit: 429 `rate_limited` with `Retry-After` (seconds).
//!
//! # Algorithm: sliding window counter
//!
//! Each key keeps the count of the current fixed window and of the previous
//! one. The rate is estimated as
//! `previous × (share of the previous window still inside the last window) + current`.
//! A request is allowed while the estimate stays at or below the limit.
//! Rejected requests are not counted.
//!
//! This removes the fixed window's "twice the limit at the boundary" burst.
//! It is an estimate that assumes requests of the previous window were spread
//! evenly; real traffic can deviate slightly from the exact limit.
//!
//! # Option: token bucket (GCRA)
//!
//! `Quota::per_minute(60).burst(10)`: a bucket of 10 tokens refilled at 60 per
//! minute (one per second). A client may send 10 requests at once, then one
//! per second. Suited to API clients that send short bursts but must keep a
//! steady average.
//!
//! It is implemented as GCRA (generic cell rate algorithm): the key stores a
//! single number, the theoretical arrival time of the next request. No
//! background refill is needed, and `Retry-After` is exact.
//!
//! The time comes from Redis (`TIME`), so instances with skewed clocks agree.
//! Each script touches a single key passed in `KEYS`.
//!
//! If Redis fails, times out (`REDIS_GUARD_TIMEOUT_MS`) or its circuit
//! breaker is open, requests are allowed: rate limiting never takes the API
//! down.

use std::fmt::Display;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use fw_kernel::AppError;
use fw_kernel::redis::{GuardError, RedisGuard};

use crate::client_ip;

/// Paths never limited by the global limit: orchestrators probe them often,
/// often from one address.
const EXEMPT_PATHS: &[&str] = &["/health", "/ready"];

/// KEYS[1]: hash `{w: window index, c: count in w, p: count in w - 1}`.
/// ARGV: limit, window in ms. Returns `{allowed (0/1), retry after in ms}`.
const SLIDING_WINDOW_SCRIPT: &str = r"
local limit = tonumber(ARGV[1])
local win = tonumber(ARGV[2])
local t = redis.call('TIME')
local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)
local w = math.floor(now / win)

local data = redis.call('HMGET', KEYS[1], 'w', 'c', 'p')
local sw = tonumber(data[1])
local c = tonumber(data[2]) or 0
local p = tonumber(data[3]) or 0
if sw == w - 1 then
  p = c
  c = 0
elseif sw ~= w then
  p = 0
  c = 0
end

local elapsed = (now - w * win) / win
if p * (1 - elapsed) + c + 1 > limit then
  local allow_at
  if c + 1 <= limit then
    -- the previous window's weight must shrink enough within this window
    allow_at = w * win + (1 - (limit - c - 1) / p) * win
  else
    -- next window: today's count becomes the previous one
    allow_at = (w + 1) * win + (1 - (limit - 1) / c) * win
  end
  return {0, math.max(1, math.ceil(allow_at - now))}
end

redis.call('HSET', KEYS[1], 'w', w, 'c', c + 1, 'p', p)
redis.call('PEXPIRE', KEYS[1], win * 2)
return {1, 0}
";

/// KEYS[1]: theoretical arrival time (TAT) in ms. ARGV: emission interval in
/// ms (window / limit), burst. Returns `{allowed (0/1), retry after in ms}`.
const TOKEN_BUCKET_SCRIPT: &str = r"
local interval = tonumber(ARGV[1])
local burst = tonumber(ARGV[2])
local t = redis.call('TIME')
local now = tonumber(t[1]) * 1000 + tonumber(t[2]) / 1000

local tat = tonumber(redis.call('GET', KEYS[1])) or now
if tat < now then tat = now end

-- a request is allowed once at most `burst` intervals are pending
local allow_at = tat + interval - burst * interval
if now < allow_at then
  return {0, math.max(1, math.ceil(allow_at - now))}
end

local new_tat = tat + interval
redis.call('SET', KEYS[1], string.format('%.3f', new_tat), 'PX', math.max(1, math.ceil(new_tat - now)))
return {1, 0}
";

/// How many requests a key may make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    limit: u32,
    window: Duration,
    /// `Some`: token bucket of this capacity; `None`: sliding window.
    burst: Option<u32>,
}

impl Quota {
    /// `limit` requests per `window`, sliding window. A limit of 0 is
    /// treated as 1.
    pub const fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit: if limit == 0 { 1 } else { limit },
            window,
            burst: None,
        }
    }

    /// Switches to a token bucket of `burst` tokens, refilled at
    /// `limit` per `window`. A burst of 0 is treated as 1.
    pub const fn burst(mut self, burst: u32) -> Self {
        self.burst = Some(if burst == 0 { 1 } else { burst });
        self
    }

    pub const fn burst_size(&self) -> Option<u32> {
        self.burst
    }

    pub const fn per_second(limit: u32) -> Self {
        Self::new(limit, Duration::from_secs(1))
    }

    pub const fn per_minute(limit: u32) -> Self {
        Self::new(limit, Duration::from_secs(60))
    }

    pub const fn per_hour(limit: u32) -> Self {
        Self::new(limit, Duration::from_secs(3600))
    }

    pub const fn limit(&self) -> u32 {
        self.limit
    }

    pub const fn window(&self) -> Duration {
        self.window
    }
}

/// Cheap to clone; all clones share one Redis connection and breaker.
#[derive(Clone)]
pub struct RateLimiter {
    inner: Arc<Inner>,
}

struct Inner {
    redis: RedisGuard,
    sliding_window: redis::Script,
    token_bucket: redis::Script,
}

impl RateLimiter {
    pub fn new(redis: RedisGuard) -> Self {
        Self {
            inner: Arc::new(Inner {
                redis,
                sliding_window: redis::Script::new(SLIDING_WINDOW_SCRIPT),
                token_bucket: redis::Script::new(TOKEN_BUCKET_SCRIPT),
            }),
        }
    }

    /// Counts one request for `key` in `bucket`; over `quota` answers 429.
    ///
    /// `bucket` names the limit (e.g. `posts.create`), so different limits on
    /// the same key do not share a counter.
    pub async fn check(
        &self,
        bucket: &str,
        key: impl Display,
        quota: Quota,
    ) -> Result<(), AppError> {
        let window_ms = quota.window.as_millis().max(1) as u64;
        // The algorithm is part of the key: switching a bucket's algorithm
        // never meets a value of the other type.
        let (script, redis_key, args) = match quota.burst {
            None => (
                &self.inner.sliding_window,
                format!("fw:rl:sw:{bucket}:{key}"),
                [quota.limit.to_string(), window_ms.to_string()],
            ),
            Some(burst) => (
                &self.inner.token_bucket,
                format!("fw:rl:tb:{bucket}:{key}"),
                [
                    (window_ms as f64 / f64::from(quota.limit)).to_string(),
                    burst.to_string(),
                ],
            ),
        };
        let outcome = self
            .inner
            .redis
            .run(|mut conn| async move {
                let mut invocation = script.key(redis_key);
                invocation.arg(&args[0]).arg(&args[1]);
                invocation.invoke_async::<(u8, u64)>(&mut conn).await
            })
            .await;
        decide(bucket, outcome)
    }
}

fn decide(bucket: &str, outcome: Result<(u8, u64), GuardError>) -> Result<(), AppError> {
    match outcome {
        Ok((1, _)) => Ok(()),
        Ok((_, retry_ms)) => {
            tracing::debug!(bucket, retry_ms, "rate limit exceeded");
            Err(AppError::rate_limited(Duration::from_millis(retry_ms)))
        }
        Err(GuardError::Open) => {
            tracing::debug!(bucket, "redis breaker open, rate limit skipped");
            Ok(())
        }
        Err(e) => {
            tracing::warn!(bucket, error = %e, "rate limit check failed, request allowed");
            Ok(())
        }
    }
}

/// A limit for the routes of one router, per client IP, or per user with
/// [`per_user`](RateLimit::per_user).
#[derive(Debug, Clone, Copy)]
pub struct RateLimit {
    bucket: &'static str,
    quota: Quota,
    per_user: bool,
}

impl RateLimit {
    pub const fn new(bucket: &'static str, quota: Quota) -> Self {
        Self {
            bucket,
            quota,
            per_user: false,
        }
    }

    /// Counts per user instead of per IP. The bearer token is fully verified
    /// first (signature, revocation), so nobody can use up someone else's
    /// quota; requests without a valid token are counted per IP, under a
    /// separate key, and the handler still answers 401. The verified user is
    /// kept in the request, so `AuthUser` and `Principal` do not verify again.
    pub const fn per_user(mut self) -> Self {
        self.per_user = true;
        self
    }

    pub const fn per_minute(bucket: &'static str, limit: u32) -> Self {
        Self::new(bucket, Quota::per_minute(limit))
    }

    /// Token bucket instead of sliding window, see [`Quota::burst`].
    pub const fn burst(mut self, burst: u32) -> Self {
        self.quota = self.quota.burst(burst);
        self
    }

    /// Limits every route of `router` (call after adding the routes). All
    /// routes of `router` share one counter per client IP (or per user).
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
    let (key, req) = if limit.per_user {
        let (mut parts, body) = req.into_parts();
        let key = user_key(&mut parts).await;
        (key, Request::from_parts(parts, body))
    } else {
        (ip_key(&req), req)
    };
    if let Err(e) = limiter.check(limit.bucket, key, limit.quota).await {
        return e.into_response();
    }
    next.run(req).await
}

/// `u:<user_id>` for a valid token, `ip:<ip>` otherwise (no token, invalid,
/// expired or revoked token: the handler answers 401 itself).
async fn user_key(parts: &mut axum::http::request::Parts) -> String {
    use axum::extract::OptionalFromRequestParts;
    match <fw_auth::AuthUser as OptionalFromRequestParts<()>>::from_request_parts(parts, &()).await
    {
        Ok(Some(user)) => format!("u:{}", user.id()),
        _ => {
            let ip = client_ip::client_ip(parts)
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            format!("ip:{ip}")
        }
    }
}

/// Global per-IP limit.
pub(crate) async fn global(
    State((limiter, quota)): State<(RateLimiter, Quota)>,
    req: Request,
    next: Next,
) -> Response {
    if EXEMPT_PATHS.contains(&req.uri().path()) {
        return next.run(req).await;
    }
    let key = ip_key(&req);
    if let Err(e) = limiter.check("global", key, quota).await {
        return e.into_response();
    }
    next.run(req).await
}

fn ip_key(req: &Request) -> String {
    client_ip::from_request(req)
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use async_trait::async_trait;
    use axum::http::Request as HttpRequest;
    use fw_auth::{Auth, AuthConfig, AuthUser, FailMode, RevocationError, RevocationStore};
    use fw_kernel::Secret;
    use uuid::Uuid;

    use super::user_key;

    const SECRET: &str = "per-user-test-secret-0123456789abcdef";

    struct NothingRevoked;

    #[async_trait]
    impl RevocationStore for NothingRevoked {
        async fn is_revoked(&self, _: Uuid, _: Uuid) -> Result<bool, RevocationError> {
            Ok(false)
        }
        async fn revoke_session(&self, _: Uuid, _: Duration) -> Result<(), RevocationError> {
            Ok(())
        }
        async fn revoke_user(&self, _: Uuid, _: Duration) -> Result<(), RevocationError> {
            Ok(())
        }
        async fn clear_user(&self, _: Uuid) -> Result<(), RevocationError> {
            Ok(())
        }
    }

    fn auth() -> Auth {
        let config = AuthConfig {
            jwt_secret: Secret::new(SECRET),
            jwt_audience: "authenticated".into(),
            jwt_max_lifetime: Duration::from_secs(300),
            jwt_leeway: Duration::from_secs(30),
            gotrue_url: "http://127.0.0.1:1".into(),
            gotrue_timeout: Duration::from_secs(1),
            revocation_fail_mode: FailMode::Open,
        };
        Auth::new(config, Arc::new(NothingRevoked)).unwrap()
    }

    fn token(user: Uuid) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let claims = serde_json::json!({
            "sub": user, "session_id": Uuid::now_v7(), "role": "authenticated",
            "aud": "authenticated", "iat": now, "exp": now + 300,
        });
        jsonwebtoken::encode(
            &jsonwebtoken::Header::default(),
            &claims,
            &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()).unwrap(),
        )
        .unwrap()
    }

    async fn key_for(authorization: Option<&str>) -> (String, bool) {
        let mut builder = HttpRequest::builder()
            .uri("/")
            .header("x-forwarded-for", "203.0.113.9");
        if let Some(value) = authorization {
            builder = builder.header("authorization", value);
        }
        let (mut parts, ()) = builder.body(()).unwrap().into_parts();
        parts.extensions.insert(auth());
        parts.extensions.insert(crate::client_ip::TrustedProxies(1));
        let key = user_key(&mut parts).await;
        (key, parts.extensions.get::<AuthUser>().is_some())
    }

    #[tokio::test]
    async fn valid_tokens_count_per_user_and_are_kept_for_the_handler() {
        let user = Uuid::now_v7();
        let (key, cached) = key_for(Some(&format!("Bearer {}", token(user)))).await;
        assert_eq!(key, format!("u:{user}"));
        assert!(
            cached,
            "the verified user is reused by AuthUser and Principal"
        );
    }

    #[tokio::test]
    async fn requests_without_a_valid_token_count_per_ip() {
        assert_eq!(key_for(None).await, ("ip:203.0.113.9".to_string(), false));
        assert_eq!(
            key_for(Some("Bearer not-a-jwt")).await,
            ("ip:203.0.113.9".to_string(), false)
        );
        assert_eq!(
            key_for(Some("Basic abc")).await,
            ("ip:203.0.113.9".to_string(), false)
        );
    }
}
