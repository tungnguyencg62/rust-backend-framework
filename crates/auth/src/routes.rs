//! Routes provided by the framework:
//!
//! - `GET /v1/auth/me`: who the token belongs to
//! - `POST /v1/auth/logout`: end the current session
//!
//! Sign-up, sign-in and refresh are done against GoTrue directly.

use axum::extract::Extension;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use fw_kernel::error::AppResult;
use serde::Serialize;
use uuid::Uuid;

use crate::service::Auth;
use crate::user::AuthUser;

pub fn router() -> Router {
    Router::new()
        .route("/v1/auth/me", get(me))
        .route("/v1/auth/logout", post(logout))
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MeResponse {
    pub id: Uuid,
    pub session_id: Uuid,
    pub email: Option<String>,
    /// GoTrue role (normally `authenticated`), not an RBAC role.
    pub role: String,
    pub is_anonymous: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub app_metadata: serde_json::Value,
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/v1/auth/me",
    tag = "auth",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = MeResponse),
        (status = 401, body = fw_kernel::ErrorBody),
    )
))]
async fn me(user: AuthUser) -> Json<MeResponse> {
    let claims = user.claims();
    Json(MeResponse {
        id: claims.sub,
        session_id: claims.session_id,
        email: claims.email.clone(),
        role: claims.role.clone(),
        is_anonymous: claims.is_anonymous,
        app_metadata: claims.app_metadata.clone(),
    })
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/v1/auth/logout",
    tag = "auth",
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "session ended"),
        (status = 401, body = fw_kernel::ErrorBody),
        (status = 503, body = fw_kernel::ErrorBody),
    )
))]
async fn logout(Extension(auth): Extension<Auth>, user: AuthUser) -> AppResult<StatusCode> {
    auth.logout(&user).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(feature = "openapi")]
#[derive(utoipa::OpenApi)]
#[openapi(paths(me, logout), components(schemas(MeResponse)))]
struct ApiDoc;

/// OpenAPI description of the auth routes.
#[cfg(feature = "openapi")]
pub fn openapi() -> utoipa::openapi::OpenApi {
    <ApiDoc as utoipa::OpenApi>::openapi()
}
