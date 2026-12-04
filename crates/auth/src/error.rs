//! Authentication errors and their HTTP mapping.

use axum::http::StatusCode;
use fw_kernel::AppError;

use crate::claims::TokenError;
use crate::gotrue::GoTrueError;
use crate::revocation::RevocationError;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("missing Authorization header")]
    MissingToken,
    #[error("Authorization header must be 'Bearer <token>'")]
    MalformedHeader,
    #[error(transparent)]
    Token(#[from] TokenError),
    #[error("session revoked or user banned")]
    Revoked,
    #[error(transparent)]
    Revocation(#[from] RevocationError),
    #[error(transparent)]
    GoTrue(#[from] GoTrueError),
    #[error("authentication is not configured for this route")]
    NotConfigured,
}

/// | Error | Status | `code` |
/// |---|---|---|
/// | missing or malformed header, invalid token | 401 | `unauthorized` |
/// | expired token | 401 | `token_expired` |
/// | revoked session or banned user | 401 | `session_revoked` |
/// | Redis unavailable (fail-closed) | 503 | `service_unavailable` |
/// | GoTrue answered 404 | 404 | `not_found` |
/// | GoTrue unavailable or failed | 503 | `service_unavailable` |
impl From<AuthError> for AppError {
    fn from(err: AuthError) -> Self {
        match err {
            AuthError::MissingToken | AuthError::MalformedHeader => {
                AppError::unauthorized(err.to_string())
            }
            AuthError::Token(TokenError::Expired) => {
                AppError::new(StatusCode::UNAUTHORIZED, "token_expired", "token expired")
            }
            AuthError::Token(e) => AppError::unauthorized("invalid token").with_source(e),
            AuthError::Revoked => AppError::new(
                StatusCode::UNAUTHORIZED,
                "session_revoked",
                "session revoked or user banned",
            ),
            AuthError::Revocation(e) => AppError::service_unavailable(e),
            AuthError::GoTrue(e) if e.status() == Some(StatusCode::NOT_FOUND) => {
                AppError::not_found("user").with_source(e)
            }
            AuthError::GoTrue(e) => AppError::service_unavailable(e),
            AuthError::NotConfigured => AppError::internal(err),
        }
    }
}
