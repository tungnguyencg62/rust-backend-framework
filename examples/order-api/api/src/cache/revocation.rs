use crate::error::AppError;
use async_trait::async_trait;
use redis::aio::ConnectionManager;
use uuid::Uuid;

#[async_trait]
pub trait RevocationStore: Send + Sync {
    async fn is_session_revoked(&self, session_id: Uuid) -> Result<bool, AppError>;
    async fn is_user_revoked(&self, user_id: Uuid) -> Result<bool, AppError>;
    async fn is_revoked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, AppError>;
    async fn revoke_session(&self, session_id: Uuid, ttl_secs: i64) -> Result<(), AppError>;
    async fn revoke_user(&self, user_id: Uuid, ttl_secs: i64) -> Result<(), AppError>;
}

pub struct RedisRevocationStore {
    conn: ConnectionManager,
}
impl RedisRevocationStore {
    pub fn new(conn: ConnectionManager) -> Self {
        Self { conn }
    }
}

#[async_trait]
impl RevocationStore for RedisRevocationStore {
    async fn is_session_revoked(&self, session_id: Uuid) -> Result<bool, AppError> {
        is_revoked(&mut self.conn.clone(), &format!("revoked:sid:{session_id}")).await
    }

    async fn is_user_revoked(&self, user_id: Uuid) -> Result<bool, AppError> {
        is_revoked(&mut self.conn.clone(), &format!("revoked:uid:{user_id}")).await
    }

    async fn is_revoked(&self, session_id: Uuid, user_id: Uuid) -> Result<bool, AppError> {
        let sid_key = format!("revoked:sid:{session_id}");
        let uid_key = format!("revoked:uid:{user_id}");

        let count: i64 = redis::cmd("EXISTS")
            .arg(&sid_key)
            .arg(&uid_key)
            .query_async(&mut self.conn.clone())
            .await
            .map_err(|e| AppError::Internal(format!("kiểm tra Redis thất bại: {e}")))?;
        Ok(count > 0)
    }

    async fn revoke_session(&self, session_id: Uuid, ttl_secs: i64) -> Result<(), AppError> {
        set_revoked(
            &mut self.conn.clone(),
            &format!("revoked:sid:{session_id}"),
            ttl_secs,
        )
        .await
    }

    async fn revoke_user(&self, user_id: Uuid, ttl_secs: i64) -> Result<(), AppError> {
        set_revoked(
            &mut self.conn.clone(),
            &format!("revoked:uid:{user_id}"),
            ttl_secs,
        )
        .await
    }
}

async fn is_revoked(conn: &mut ConnectionManager, key: &str) -> Result<bool, AppError> {
    let exists: i64 = redis::cmd("EXISTS")
        .arg(key)
        .query_async(conn)
        .await
        .map_err(|e| AppError::Internal(format!("kiểm tra Redis thất bại: {e}")))?;
    Ok(exists > 0)
}

async fn set_revoked(
    conn: &mut ConnectionManager,
    key: &str,
    ttl_secs: i64,
) -> Result<(), AppError> {
    let _: () = redis::cmd("SET")
        .arg(key)
        .arg("1")
        .arg("EX")
        .arg(ttl_secs)
        .query_async(conn)
        .await
        .map_err(|e| AppError::Internal(format!("ghi vào Redis thất bại: {e}")))?;
    Ok(())
}
