//! Account deletion: `DELETE /v1/auth/me` and the job `fw.users.delete`.
//!
//! App stores require apps that create accounts to let users delete them.
//! GoTrue has no self-service deletion, so the framework provides it:
//!
//! 1. The route schedules the job (once per user), then revokes every token
//!    of the user. Revoking comes second so that a failure to schedule never
//!    locks the user out with nothing pending.
//! 2. The job deletes the GoTrue user, then, in one transaction, runs every
//!    [`UserDataEraser`], removes the user's roles and schedules the realtime
//!    disconnection. Each step is idempotent; the job is retried with backoff.
//!
//! See `docs/design.md`, section 5.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::delete;
use fw_auth::{Auth, GoTrueClient, UserDataEraser};
use fw_jobs::{Enqueue, Job, JobContext, JobError, JobHandler};
use fw_kernel::AppError;
use fw_kernel::error::AppResult;
use fw_rbac::{Principal, Rbac};
use fw_realtime::Realtime;
use fw_realtime::client::DISCONNECT_TERMINAL;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
struct RouteState {
    db: PgPool,
    auth: Auth,
}

/// `DELETE /v1/auth/me`.
pub(crate) fn router(db: PgPool, auth: Auth) -> Router {
    Router::new()
        .route("/v1/auth/me", delete(delete_me))
        .with_state(RouteState { db, auth })
}

/// Deletes the caller's account and data. The deletion finishes in the
/// background, usually within seconds; the caller's tokens stop working at
/// once. The last admin cannot delete their account.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/v1/auth/me",
    tag = "auth",
    security(("bearer_auth" = [])),
    responses(
        (status = 202, description = "deletion scheduled; sign the user out"),
        (status = 401, body = fw_kernel::ErrorBody),
        (status = 409, description = "last admin (`rbac.last_admin`)", body = fw_kernel::ErrorBody),
    )
))]
async fn delete_me(State(s): State<RouteState>, principal: Principal) -> AppResult<StatusCode> {
    let user_id = principal.user_id();
    let mut tx = s.db.begin().await?;
    if principal.is_superuser() && fw_rbac::store::is_last_superuser(&mut tx, user_id).await? {
        return Err(AppError::conflict(
            "rbac.last_admin",
            "the last admin cannot delete their account; give another user the admin role first",
        ));
    }
    let job = DeleteUser { user_id };
    let options = Enqueue::new().unique_key(format!("{}:{user_id}", DeleteUser::NAME));
    fw_jobs::enqueue_with(&mut tx, &job, options).await?;
    tx.commit().await?;

    if let Err(e) = s.auth.revoke_user(user_id).await {
        // Deletion is scheduled; tokens expire on their own within minutes.
        tracing::warn!(%user_id, error = %e, "account deletion scheduled but tokens not revoked");
    }
    tracing::info!(%user_id, "account deletion scheduled");
    Ok(StatusCode::ACCEPTED)
}

#[cfg(feature = "openapi")]
#[derive(utoipa::OpenApi)]
#[openapi(paths(delete_me))]
struct ApiDoc;

#[cfg(feature = "openapi")]
pub(crate) fn openapi() -> utoipa::openapi::OpenApi {
    <ApiDoc as utoipa::OpenApi>::openapi()
}

/// Job `fw.users.delete`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct DeleteUser {
    user_id: Uuid,
}

/// State of [`DeleteUser`], built from the worker's context.
#[derive(Clone)]
pub(crate) struct Deleter {
    pub(crate) db: PgPool,
    pub(crate) gotrue: GoTrueClient,
    pub(crate) rbac: Rbac,
    pub(crate) realtime: Realtime,
    pub(crate) erasers: Arc<Vec<(&'static str, Arc<dyn UserDataEraser>)>>,
}

impl Job for DeleteUser {
    const NAME: &'static str = "fw.users.delete";
    type State = Deleter;
    const PRIORITY: i16 = -5;

    async fn run(self, d: &Deleter, _ctx: &JobContext) -> Result<(), JobError> {
        let user_id = self.user_id;
        // The account first: it disappears at once, as the user expects.
        let existed = d.gotrue.delete_user(user_id).await?;

        let mut tx = d.db.begin().await?;
        for (source, eraser) in d.erasers.iter() {
            eraser.erase(user_id, &mut tx).await.map_err(|e| {
                JobError::retry(format!("user data eraser of '{source}' failed: {e}"))
            })?;
        }
        let roles = fw_rbac::store::delete_user_roles(&mut tx, user_id).await?;
        d.realtime
            .disconnect_user(&mut tx, user_id, DISCONNECT_TERMINAL, "account deleted")
            .await?;
        tx.commit().await?;
        if roles > 0 {
            d.rbac.invalidate_cache().await;
        }

        tracing::info!(%user_id, gotrue_user_existed = existed, erasers = d.erasers.len(),
            "user account and data deleted");
        Ok(())
    }
}

pub(crate) fn handler(deleter: Deleter) -> JobHandler {
    JobHandler::new::<DeleteUser>(deleter)
}
