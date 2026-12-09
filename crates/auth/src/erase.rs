//! Deleting what the application stores about a user when their account is
//! deleted (`DELETE /v1/auth/me`).
//!
//! The framework deletes the GoTrue user and the user's roles. Every module,
//! and every framework crate that keeps per-user data, registers a
//! [`UserDataEraser`] for the rest. All erasers run in one transaction, which
//! is retried until it succeeds.

use std::sync::Arc;

use async_trait::async_trait;
use fw_kernel::BoxError;
use sqlx::PgConnection;
use uuid::Uuid;

/// Deletes one kind of data of a deleted user.
///
/// Must be idempotent: after a failure the whole deletion runs again,
/// including erasers that already succeeded. `conn` is the deletion's
/// transaction; data in other systems (files, search index) can be removed
/// from here too, but is not rolled back if a later eraser fails.
#[async_trait]
pub trait UserDataEraser: Send + Sync + 'static {
    async fn erase(&self, user_id: Uuid, conn: &mut PgConnection) -> Result<(), BoxError>;
}

/// An eraser running one SQL statement with the user id as `$1`.
///
/// ```
/// let eraser = fw_auth::erase_sql("DELETE FROM notes WHERE owner_id = $1");
/// ```
pub fn erase_sql(query: &'static str) -> Arc<dyn UserDataEraser> {
    Arc::new(SqlEraser::new(query))
}

/// See [`erase_sql`].
pub struct SqlEraser {
    query: &'static str,
}

impl SqlEraser {
    pub fn new(query: &'static str) -> Self {
        Self { query }
    }
}

#[async_trait]
impl UserDataEraser for SqlEraser {
    async fn erase(&self, user_id: Uuid, conn: &mut PgConnection) -> Result<(), BoxError> {
        sqlx::query(self.query).bind(user_id).execute(conn).await?;
        Ok(())
    }
}
