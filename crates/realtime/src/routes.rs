//! Routes, mounted only when realtime is enabled:
//!
//! - `POST /v1/realtime/token`: connection token (signed in)
//! - `POST /v1/realtime/subscribe-token` `{ "channel": "posts:123" }`:
//!   subscription token, if the namespace's policy allows it

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::routing::post;
use fw_auth::AuthUser;
use fw_http::Json;
use fw_kernel::AppError;
use fw_kernel::error::AppResult;
use fw_rbac::Principal;
use serde::Deserialize;

use crate::channel::{Channel, USER_NAMESPACE};
use crate::namespace::Namespaces;
use crate::realtime::Realtime;
use crate::token::{SignedToken, TokenSigner};

#[derive(Clone)]
struct RoutesState {
    signer: TokenSigner,
    namespaces: Arc<Namespaces>,
}

/// `None` when realtime is disabled.
pub fn router(realtime: &Realtime, namespaces: Arc<Namespaces>) -> Option<Router> {
    let signer = realtime.signer()?.clone();
    Some(
        Router::new()
            .route("/v1/realtime/token", post(connection_token))
            .route("/v1/realtime/subscribe-token", post(subscription_token))
            .with_state(RoutesState { signer, namespaces }),
    )
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SubscribeTokenRequest {
    /// `<namespace>:<id>`, e.g. `posts:123`.
    pub channel: String,
}

fn signing_error(e: jsonwebtoken::errors::Error) -> AppError {
    AppError::internal(e)
}

/// Token to connect to Centrifugo. The connection is subscribed to the
/// personal channel `user:#<user_id>` at once.
#[cfg_attr(feature = "openapi", utoipa::path(
    post, path = "/v1/realtime/token", tag = "realtime",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = SignedToken),
        (status = 401, body = fw_kernel::ErrorBody),
    )
))]
async fn connection_token(
    State(state): State<RoutesState>,
    user: AuthUser,
) -> AppResult<Json<SignedToken>> {
    Ok(Json(
        state.signer.connection(user.id()).map_err(signing_error)?,
    ))
}

/// Token to subscribe to one channel. Asked again by the client SDK before
/// it expires, so the policy is checked again on every refresh.
#[cfg_attr(feature = "openapi", utoipa::path(
    post, path = "/v1/realtime/subscribe-token", tag = "realtime",
    security(("bearer_auth" = [])),
    request_body = SubscribeTokenRequest,
    responses(
        (status = 200, body = SignedToken),
        (status = 400, description = "invalid channel name", body = fw_kernel::ErrorBody),
        (status = 401, body = fw_kernel::ErrorBody),
        (status = 403, description = "not allowed", body = fw_kernel::ErrorBody),
    )
))]
async fn subscription_token(
    State(state): State<RoutesState>,
    principal: Principal,
    Json(body): Json<SubscribeTokenRequest>,
) -> AppResult<Json<SignedToken>> {
    let channel =
        Channel::parse(&body.channel).map_err(|e| AppError::bad_request(e.to_string()))?;

    let allowed = if channel.namespace() == USER_NAMESPACE {
        channel.user_id() == Some(principal.user_id())
    } else {
        match state.namespaces.policy(channel.namespace()) {
            Some(policy) => policy
                .check(principal.clone(), channel.clone())
                .await?
                .is_allowed(),
            None => false,
        }
    };
    if !allowed {
        // Same answer for "no such namespace" and "denied": nothing leaks.
        return Err(AppError::forbidden(
            "not allowed to subscribe to this channel",
        ));
    }
    let token = state
        .signer
        .subscription(principal.user_id(), &channel)
        .map_err(signing_error)?;
    Ok(Json(token))
}

#[cfg(feature = "openapi")]
#[derive(utoipa::OpenApi)]
#[openapi(
    paths(connection_token, subscription_token),
    components(schemas(SignedToken, SubscribeTokenRequest))
)]
struct ApiDoc;

/// OpenAPI description of the realtime routes.
#[cfg(feature = "openapi")]
pub fn openapi() -> utoipa::openapi::OpenApi {
    <ApiDoc as utoipa::OpenApi>::openapi()
}
