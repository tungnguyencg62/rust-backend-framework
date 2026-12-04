//! [`AuthUser`] as an Axum extractor.
//!
//! ```ignore
//! // Route requires a signed-in user: 401 otherwise.
//! async fn me(user: AuthUser) -> String { user.id().to_string() }
//!
//! // Route works for everyone; a present but invalid token is still 401.
//! async fn feed(user: Option<AuthUser>) -> String { /* ... */ }
//! ```
//!
//! The extractor works with any router state. It finds [`Auth`] in the request
//! extensions, which the `fw` crate inserts for every route with
//! `Extension(auth)`. The authenticated user is cached in the extensions, so
//! several extractors in one request verify the token only once.

use axum::extract::{FromRequestParts, OptionalFromRequestParts};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use fw_kernel::AppError;

use crate::error::AuthError;
use crate::service::Auth;
use crate::user::AuthUser;

impl<S: Send + Sync> FromRequestParts<S> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        match extract(parts).await? {
            Some(user) => Ok(user),
            None => Err(AuthError::MissingToken.into()),
        }
    }
}

impl<S: Send + Sync> OptionalFromRequestParts<S> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        Ok(extract(parts).await?)
    }
}

/// `None` when there is no `Authorization` header at all.
async fn extract(parts: &mut Parts) -> Result<Option<AuthUser>, AuthError> {
    if let Some(user) = parts.extensions.get::<AuthUser>() {
        return Ok(Some(user.clone()));
    }

    let Some(header) = parts.headers.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let token = bearer_token(header.to_str().map_err(|_| AuthError::MalformedHeader)?)?;

    let auth = parts
        .extensions
        .get::<Auth>()
        .cloned()
        .ok_or(AuthError::NotConfigured)?;
    let user = auth.authenticate(token).await?;

    parts.extensions.insert(user.clone());
    Ok(Some(user))
}

/// Accepts `Bearer <token>`; the scheme is case-insensitive (RFC 7235).
fn bearer_token(value: &str) -> Result<&str, AuthError> {
    let (scheme, token) = value.split_once(' ').ok_or(AuthError::MalformedHeader)?;
    let token = token.trim();
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(AuthError::MalformedHeader);
    }
    Ok(token)
}
