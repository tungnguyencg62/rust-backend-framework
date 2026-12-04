//! Revocation list for access tokens.
//!
//! Access tokens are stateless and stay valid until they expire. To end them
//! earlier, the session id (logout) or the user id (ban) is stored here until
//! every token that could carry it has expired.

use std::time::Duration;

use async_trait::async_trait;
use fw_kernel::BoxError;
use redis::aio::ConnectionManager;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
#[error("revocation store unavailable")]
pub struct RevocationError(#[source] pub BoxError);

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
#[derive(Clone)]
pub struct RedisRevocationStore {
    conn: ConnectionManager,
}

impl RedisRevocationStore {
    pub fn new(conn: ConnectionManager) -> Self {
        Self { conn }
    }
}

fn session_key(id: Uuid) -> String {
    format!("fw:revoked:sid:{id}")
}

fn user_key(id: Uuid) -> String {
    format!("fw:revoked:uid:{id}")
}

fn store_error(e: redis::RedisError) -> RevocationError {
    RevocationError(Box::new(e))
}

#[async_trait]
impl RevocationStore for RedisRevocationStore {
    async fn is_revoked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, RevocationError> {
        let count: i64 = redis::cmd("EXISTS")
            .arg(session_key(session_id))
            .arg(user_key(user_id))
            .query_async(&mut self.conn.clone())
            .await
            .map_err(store_error)?;
        Ok(count > 0)
    }

    async fn revoke_session(&self, session_id: Uuid, ttl: Duration) -> Result<(), RevocationError> {
        set_with_ttl(&mut self.conn.clone(), &session_key(session_id), ttl).await
    }

    async fn revoke_user(&self, user_id: Uuid, ttl: Duration) -> Result<(), RevocationError> {
        set_with_ttl(&mut self.conn.clone(), &user_key(user_id), ttl).await
    }

    async fn clear_user(&self, user_id: Uuid) -> Result<(), RevocationError> {
        let _: i64 = redis::cmd("DEL")
            .arg(user_key(user_id))
            .query_async(&mut self.conn.clone())
            .await
            .map_err(store_error)?;
        Ok(())
    }
}

async fn set_with_ttl(
    conn: &mut ConnectionManager,
    key: &str,
    ttl: Duration,
) -> Result<(), RevocationError> {
    // Redis rejects EX 0; a revocation always lasts at least one second.
    let secs = ttl.as_secs().max(1);
    let _: () = redis::cmd("SET")
        .arg(key)
        .arg(1)
        .arg("EX")
        .arg(secs)
        .query_async(conn)
        .await
        .map_err(store_error)?;
    Ok(())
}
