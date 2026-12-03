use axum::{Json, Router, extract::State, routing::post};
use serde::Serialize;

use crate::{
    auth::AuthUser,
    centrifugo,
    error::AppError,
    state::{self, AppState},
};

#[derive(Serialize)]
pub struct RealtimeTokenResponse {
    token: String,
    expires_in: i64,
}
pub fn router() -> Router<AppState> {
    Router::new().route("/v1/realtime/token", post(issue_realtime_token))
}

pub async fn issue_realtime_token(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<RealtimeTokenResponse>, AppError> {
    let token = centrifugo::mint_connection_token(
        &user.claims.sub.to_string(),
        &state.config.centrifugo_client_token_secret,
    )
    .map_err(|e| {
        tracing::error!("failed to mint centrifugo connection token: {e}");
        AppError::Internal(format!("failed to mint centrifugo connection token: {e}"))
    })?;
    Ok(Json(RealtimeTokenResponse {
        token: token,
        expires_in: centrifugo::CONNECTION_TOKEN_TTL_SECS,
    }))
}
