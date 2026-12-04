//! Redis connection.
//!
//! [`ConnectionManager`] reconnects automatically and is cheap to clone, so one
//! instance is shared by the whole application.

use std::time::Duration;

use async_trait::async_trait;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};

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
