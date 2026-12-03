use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Router,
    extract::{Path, State},
    routing::post,
};
use jsonwebtoken::{EncodingKey, Header, encode};
use reqwest::StatusCode;
use uuid::Uuid;

use crate::{
    auth::{Admin, MAX_TOKEN_LIFETIME_SECS, RequireRole},
    centrifugo,
    error::AppError,
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/admin/users/{user_id}/ban", post(ban_user))
}

async fn ban_user(
    State(state): State<AppState>,
    RequireRole { .. }: RequireRole<Admin>,
    Path(user_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state
        .revocation
        .revoke_user(user_id, MAX_TOKEN_LIFETIME_SECS)
        .await?;
    if let Err(e) = state
        .centrifugo
        .disconnect_user(
            &user_id.to_string(),
            centrifugo::DISCONNECT_CODE_BANNED,
            "banned",
        )
        .await
    {
        tracing::warn!("failed to disconnect centrifugo session for banned user {user_id}: {e}");
    }
    let service_token = mint_service_role_token(&state.config.jwt_secret)?;

    let client = reqwest::Client::new();
    let resp = client
        .put(format!("http://127.0.0.1:9999/admin/users/{user_id}"))
        .header("Authorization", format!("Bearer {service_token}"))
        .json(&serde_json::json!({ "ban_duration": "876000h" }))
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("gọi GoTrue admin API thất bại: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Internal(format!(
            "GoTrue admin API trả lỗi: {}",
            resp.status()
        )));
    }

    Ok(StatusCode::NO_CONTENT)
}

fn mint_service_role_token(secret: &str) -> Result<String, AppError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let claims = serde_json::json!({
        "role":"service_role",
        "iss":"order-app",
        "iat":now,
        "exp":now + 60,
    });

    let encoding_key = EncodingKey::from_secret(secret.as_bytes())
        .map_err(|e| AppError::Internal(format!("tạo encoding key thất bại: {e}")))?;

    encode(&Header::default(), &claims, &encoding_key)
        .map_err(|e| AppError::Internal(format!("ký service-role token thất bại: {e}")))
}
