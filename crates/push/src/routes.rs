//! Routes, mounted only when push is enabled:
//!
//! - `PUT /v1/push/devices/{token}` `{platform, locale?, app_version?}`:
//!   register or refresh this device (call at every app start and when the
//!   SDK rotates the token)
//! - `DELETE /v1/push/devices/{token}`: stop sending to this device
//! - `GET /v1/push/devices`: the caller's devices

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, put};
use fw_auth::AuthUser;
use fw_http::{Json, Path};
use fw_kernel::error::AppResult;
use fw_kernel::{AppError, FieldError};
use serde::{Deserialize, Serialize};

use crate::push::Push;
use crate::store::{self, Device, Platform, Registration};

/// Longest token accepted (FCM tokens are about 160 characters).
const MAX_TOKEN_LEN: usize = 4096;

#[derive(Clone)]
struct RouteState {
    push: Push,
}

/// `None` when push is disabled.
pub fn router(push: &Push) -> Option<Router> {
    push.is_enabled().then(|| {
        Router::new()
            .route("/v1/push/devices", get(list_devices))
            .route(
                "/v1/push/devices/{token}",
                put(register_device).delete(unregister_device),
            )
            .with_state(RouteState { push: push.clone() })
    })
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisterDeviceRequest {
    pub platform: Platform,
    /// BCP 47 tag, e.g. `vi-VN`. Stored for future localized messages.
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DevicesResponse {
    pub items: Vec<Device>,
}

fn validate(token: &str, body: &RegisterDeviceRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let mut add = |field: &str, message: &str| {
        errors.push(FieldError {
            field: field.into(),
            code: "invalid".into(),
            message: message.into(),
        })
    };
    if token.is_empty()
        || token.len() > MAX_TOKEN_LEN
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        add("token", "must be 1 to 4096 printable ASCII characters");
    }
    if body
        .locale
        .as_ref()
        .is_some_and(|l| l.is_empty() || l.len() > 35)
    {
        add("locale", "must be 1 to 35 characters");
    }
    if body
        .app_version
        .as_ref()
        .is_some_and(|v| v.is_empty() || v.len() > 64)
    {
        add("app_version", "must be 1 to 64 characters");
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::validation(errors))
    }
}

/// Registers the device for the caller's session, or refreshes it. A token
/// registered by another user moves to the caller. Idempotent.
#[cfg_attr(feature = "openapi", utoipa::path(
    put, path = "/v1/push/devices/{token}", tag = "push",
    security(("bearer_auth" = [])),
    params(("token" = String, Path, description = "FCM registration token")),
    request_body = RegisterDeviceRequest,
    responses(
        (status = 204, description = "registered"),
        (status = 400, body = fw_kernel::ErrorBody),
        (status = 401, body = fw_kernel::ErrorBody),
        (status = 422, body = fw_kernel::ErrorBody),
    )
))]
async fn register_device(
    State(s): State<RouteState>,
    user: AuthUser,
    Path(token): Path<String>,
    Json(body): Json<RegisterDeviceRequest>,
) -> AppResult<StatusCode> {
    validate(&token, &body)?;
    let Some(enabled) = s.push.enabled() else {
        return Err(AppError::not_found("route"));
    };
    let registration = Registration {
        token: &token,
        user_id: user.id(),
        session_id: user.session_id(),
        platform: body.platform,
        locale: body.locale.as_deref(),
        app_version: body.app_version.as_deref(),
    };
    store::register(
        &enabled.db,
        &registration,
        enabled.config.max_devices_per_user,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops sending to the device. 204 also when the token is unknown or
/// belongs to someone else, so nothing is revealed.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete, path = "/v1/push/devices/{token}", tag = "push",
    security(("bearer_auth" = [])),
    params(("token" = String, Path, description = "FCM registration token")),
    responses(
        (status = 204, description = "unregistered"),
        (status = 401, body = fw_kernel::ErrorBody),
    )
))]
async fn unregister_device(
    State(s): State<RouteState>,
    user: AuthUser,
    Path(token): Path<String>,
) -> AppResult<StatusCode> {
    if let Some(enabled) = s.push.enabled() {
        store::unregister(&enabled.db, user.id(), &token).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The caller's devices, most recently seen first.
#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/push/devices", tag = "push",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = DevicesResponse),
        (status = 401, body = fw_kernel::ErrorBody),
    )
))]
async fn list_devices(
    State(s): State<RouteState>,
    user: AuthUser,
) -> AppResult<Json<DevicesResponse>> {
    let items = match s.push.enabled() {
        Some(enabled) => store::list(&enabled.db, user.id()).await?,
        None => Vec::new(),
    };
    Ok(Json(DevicesResponse { items }))
}

#[cfg(feature = "openapi")]
#[derive(utoipa::OpenApi)]
#[openapi(
    paths(register_device, unregister_device, list_devices),
    components(schemas(RegisterDeviceRequest, DevicesResponse, Device, Platform))
)]
struct ApiDoc;

/// OpenAPI description of the push routes.
#[cfg(feature = "openapi")]
pub fn openapi() -> utoipa::openapi::OpenApi {
    <ApiDoc as utoipa::OpenApi>::openapi()
}
