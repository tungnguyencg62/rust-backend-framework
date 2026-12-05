//! Revocation list for access tokens.
//!
//! Access tokens are stateless and stay valid until they expire. To end them
//! earlier, the session id (logout) or the user id (ban) is stored here until
//! every token that could carry it has expired.

use std::time::Duration;

use async_trait::async_trait;
use fw_kernel::BoxError;
use fw_kernel::redis::{GuardError, RedisGuard};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
#[error("revocation store unavailable")]
pub struct RevocationError(#[source] pub BoxError);

impl RevocationError {
    /// True when Redis was not even called because its circuit breaker is
    /// open. Callers log these at `debug` to avoid one warning per request.
    pub fn is_breaker_open(&self) -> bool {
        matches!(self.0.downcast_ref::<GuardError>(), Some(GuardError::Open))
    }
}

#[async_trait]
pub trait RevocationStore: Send + Sync + 'static {
    /// True if either the session or the user is revoked.
    async fn is_revoked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, RevocationError>;
    async fn revoke_session(&self, session_id: Uuid, ttl: Duration) -> Result<(), RevocationError>;
    async fn revoke_user(&self, user_id: Uuid, ttl: Duration) -> Result<(), RevocationError>;
    /// Removes a user revocation, e.g. after an unban.
    async fn clear_user(&self, user_id: Uuid) -> Result<(), RevocationError>;
}

/// Keys: `fw:revoked:sid:<session_id>` and `fw:revoked:uid:<user_id>`.
///
/// Every call goes through the shared [`RedisGuard`] (timeout and circuit
/// breaker).
#[derive(Clone)]
pub struct RedisRevocationStore {
    guard: RedisGuard,
}

impl RedisRevocationStore {
    pub fn new(guard: RedisGuard) -> Self {
        Self { guard }
    }
}

fn session_key(id: Uuid) -> String {
    format!("fw:revoked:sid:{id}")
}

fn user_key(id: Uuid) -> String {
    format!("fw:revoked:uid:{id}")
}

fn store_error(e: GuardError) -> RevocationError {
    RevocationError(Box::new(e))
}

#[async_trait]
impl RevocationStore for RedisRevocationStore {
    /// Two single-key commands in one pipeline, so the keys may live on
    /// different cluster slots.
    async fn is_revoked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, RevocationError> {
        let (sid, uid) = (session_key(session_id), user_key(user_id));
        let (a, b): (i64, i64) = self
            .guard
            .run(|mut conn| async move {
                redis::pipe()
                    .exists(sid)
                    .exists(uid)
                    .query_async(&mut conn)
                    .await
            })
            .await
            .map_err(store_error)?;
        Ok(a + b > 0)
    }

    async fn revoke_session(&self, session_id: Uuid, ttl: Duration) -> Result<(), RevocationError> {
        self.set_with_ttl(session_key(session_id), ttl).await
    }

    async fn revoke_user(&self, user_id: Uuid, ttl: Duration) -> Result<(), RevocationError> {
        self.set_with_ttl(user_key(user_id), ttl).await
    }

    async fn clear_user(&self, user_id: Uuid) -> Result<(), RevocationError> {
        let key = user_key(user_id);
        self.guard
            .run(|mut conn| async move {
                redis::cmd("DEL")
                    .arg(key)
                    .query_async::<i64>(&mut conn)
                    .await
            })
            .await
            .map_err(store_error)?;
        Ok(())
    }
}

impl RedisRevocationStore {
    async fn set_with_ttl(&self, key: String, ttl: Duration) -> Result<(), RevocationError> {
        // Redis rejects EX 0; a revocation always lasts at least one second.
        let secs = ttl.as_secs().max(1);
        self.guard
            .run(|mut conn| async move {
                redis::cmd("SET")
                    .arg(key)
                    .arg(1)
                    .arg("EX")
                    .arg(secs)
                    .query_async::<()>(&mut conn)
                    .await
            })
            .await
            .map_err(store_error)
    }
}
