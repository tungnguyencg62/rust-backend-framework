use axum::{Json, Router, extract::State, routing::get};
use chrono::{DateTime, Utc};
use serde::Serialize;

use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, repository::profile, state::AppState};

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/me", get(me))
}

#[derive(Serialize)]
struct MeResponse {
    id: Uuid,
    email: Option<String>,
    role: String,
    profile_created_at: DateTime<Utc>,
}

async fn me(
    State(state): State<AppState>,
    AuthUser { claims, .. }: AuthUser,
) -> Result<Json<MeResponse>, AppError> {
    let profile = profile::ensure_exists(&state.db, claims.sub).await?;
    Ok(Json(MeResponse {
        id: claims.sub,
        email: claims.email,
        role: claims.role,
        profile_created_at: profile.created_at,
    }))
}
