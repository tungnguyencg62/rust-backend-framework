//! Hooks called after authentication events, so other crates (realtime,
//! audit logs...) can react without `fw-auth` depending on them.

use async_trait::async_trait;
use uuid::Uuid;

/// Called after the event has succeeded. Hooks cannot fail the event: an
/// implementation logs its own errors.
#[async_trait]
pub trait AuthHooks: Send + Sync + 'static {
    /// A session ended with `Auth::logout`.
    async fn on_logout(&self, user_id: Uuid, session_id: Uuid) {
        let _ = (user_id, session_id);
    }

    /// A user was banned with `Auth::ban_user`.
    async fn on_ban(&self, user_id: Uuid) {
        let _ = user_id;
    }
}
