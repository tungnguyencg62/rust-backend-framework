use std::time::Duration;

use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use tokio::time::timeout;

use crate::{
    auth::{Claims, verify},
    error::AppError,
    state::AppState,
};

const REVOCATION_CHECK_TIMEOUT: Duration = Duration::from_millis(100);

pub struct AuthUser {
    pub claims: Claims,
    pub token: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header_value = parts
            .headers
            .get(header::AUTHORIZATION)
            .ok_or_else(|| AppError::Unauthorized("thiếu header Authorization".to_string()))?
            .to_str()
            .map_err(|_| AppError::Unauthorized("header Authorization không hợp lệ".to_string()))?;

        let token = header_value.strip_prefix("Bearer ").ok_or_else(|| {
            AppError::Unauthorized("header Authorization phải có dạng 'Bearer <token>'".to_string())
        })?;

        let claims = verify(token, &state.config.jwt_secret)?;

        let revoked = match timeout(
            REVOCATION_CHECK_TIMEOUT,
            state.revocation.is_revoked(claims.session_id, claims.sub),
        )
        .await
        {
            Ok(Ok(revoked)) => revoked,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "kiểm tra thu hồi thất bại — fail-open, coi như chưa thu hồi");
                false
            }
            Err(_) => {
                tracing::warn!(
                    "kiểm tra thu hồi quá thời gian chờ — fail-open, coi như chưa thu hồi"
                );
                false
            }
        };
        if revoked {
            return Err(AppError::Unauthorized(
                "phiên đăng nhập đã bị thu hồi hoặc tài khoản đã bị khóa".to_string(),
            ));
        }
        Ok(AuthUser {
            claims,
            token: token.to_string(),
        })
    }
}
