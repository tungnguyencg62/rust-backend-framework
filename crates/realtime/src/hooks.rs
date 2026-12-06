//! Closes realtime connections on logout and ban.

use async_trait::async_trait;
use fw_auth::AuthHooks;
use sqlx::PgPool;
use uuid::Uuid;

use crate::client::{DISCONNECT_RECONNECT, DISCONNECT_TERMINAL};
use crate::realtime::Realtime;

/// - Logout: every connection of the user is closed with a code that lets
///   clients reconnect. Other devices reconnect at once; the logged-out one
///   cannot get a new token and stops.
/// - Ban: connections are closed with a code that forbids reconnecting.
///
/// The disconnection goes through a job, so logout and ban succeed even when
/// Centrifugo is down.
pub struct DisconnectOnAuthEvents {
    realtime: Realtime,
    db: PgPool,
}

impl DisconnectOnAuthEvents {
    pub fn new(realtime: Realtime, db: PgPool) -> Self {
        Self { realtime, db }
    }

    async fn disconnect(&self, user_id: Uuid, code: u32, reason: &str) {
        let result = async {
            let mut conn = self.db.acquire().await?;
            self.realtime
                .disconnect_user(&mut conn, user_id, code, reason)
                .await
                .map_err(|e| Box::new(e) as fw_kernel::BoxError)
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(%user_id, error = %e, "cannot enqueue realtime disconnection");
        }
    }
}

#[async_trait]
impl AuthHooks for DisconnectOnAuthEvents {
    async fn on_logout(&self, user_id: Uuid, _session_id: Uuid) {
        self.disconnect(user_id, DISCONNECT_RECONNECT, "session ended")
            .await;
    }

    async fn on_ban(&self, user_id: Uuid) {
        self.disconnect(user_id, DISCONNECT_TERMINAL, "banned")
            .await;
    }
}
