use axum::{
    Router,
    extract::State,
    routing::{get, post},
};
use reqwest::StatusCode;

use crate::{auth::AuthUser, centrifugo, error::AppError, state::AppState};

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/auth/logout", post(logout))
}

async fn logout(
    State(state): State<AppState>,
    AuthUser { claims, token }: AuthUser,
) -> Result<StatusCode, AppError> {
    state
        .revocation
        .revoke_session(claims.session_id, claims.remaining_ttl_secs())
        .await?;

    if let Err(e) = state
        .centrifugo
        .disconnect_user(
            &claims.sub.to_string(),
            centrifugo::DISCONNECT_CODE_LOGGED_OUT,
            "logged out",
        )
        .await
    {
        tracing::warn!("failed to disconnect centrifugo session on logout: {e}");
    }
    let client = reqwest::Client::new();

    let resp = client
        .post("http://127.0.0.1:9999/logout?scope=local")
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("gọi GoTrue /logout thất bại: {e}")))?;

    if !resp.status().is_success() {
        tracing::warn!(
            status = %resp.status(),
            "GoTrue /logout trả lỗi, nhưng Redis đã ghi denylist nên request đã an toàn"
        );
    }
    Ok(StatusCode::NO_CONTENT)
}
