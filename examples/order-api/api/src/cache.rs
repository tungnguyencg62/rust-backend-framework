mod revocation;
use crate::error::AppError;
use redis::aio::ConnectionManager;
pub use revocation::{RedisRevocationStore, RevocationStore};

pub async fn connect(url: &str) -> Result<ConnectionManager, AppError> {
    let client = redis::Client::open(url)
        .map_err(|e| AppError::Internal(format!("URL Redis không hợp lệ: {e}")))?;

    client
        .get_connection_manager()
        .await
        .map_err(|e| AppError::Internal(format!("kết nối Redis thất bại: {e}")))
}

pub async fn ping(conn: &mut ConnectionManager) -> Result<(), AppError> {
    let _: String = redis::cmd("PING")
        .query_async(conn)
        .await
        .map_err(|e| AppError::Internal(format!("Ping Redis thất bại: {e}")))?;

    Ok(())
}


