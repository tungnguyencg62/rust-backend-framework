//! Devices follow the sessions that registered them: logout removes the
//! session's devices, ban removes all of the user's, account deletion too.

use async_trait::async_trait;
use fw_auth::{AuthHooks, UserDataEraser};
use fw_kernel::BoxError;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::store;

/// A phone that logged out stops receiving the previous user's
/// notifications, even if the app forgot to unregister.
pub struct RemoveDevicesOnAuthEvents {
    db: PgPool,
}

impl RemoveDevicesOnAuthEvents {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

#[async_trait]
impl AuthHooks for RemoveDevicesOnAuthEvents {
    async fn on_logout(&self, user_id: Uuid, session_id: Uuid) {
        if let Err(e) = store::delete_session(&self.db, session_id).await {
            tracing::warn!(%user_id, error = %e, "cannot remove the push devices of the session");
        }
    }

    async fn on_ban(&self, user_id: Uuid) {
        let result = async {
            let mut conn = self.db.acquire().await?;
            store::delete_user(&mut conn, user_id).await
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(%user_id, error = %e, "cannot remove the push devices of the banned user");
        }
    }
}

/// Account deletion: every device of the user.
pub struct EraseDevices;

#[async_trait]
impl UserDataEraser for EraseDevices {
    async fn erase(&self, user_id: Uuid, conn: &mut PgConnection) -> Result<(), BoxError> {
        store::delete_user(conn, user_id).await?;
        Ok(())
    }
}
