//! Access-token claims issued by GoTrue and their verification.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::AuthConfig;

/// Claims of a GoTrue user access token. Unknown claims are ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// User id.
    pub sub: Uuid,
    /// GoTrue session id. Logout revokes this id.
    pub session_id: Uuid,
    /// GoTrue role, normally `authenticated`. This is not an RBAC role.
    pub role: String,
    #[serde(default)]
    pub email: Option<String>,
    /// Set by GoTrue admins only; users cannot change it.
    #[serde(default)]
    pub app_metadata: serde_json::Value,
    /// Editable by the user. Never use it for authorization.
    #[serde(default)]
    pub user_metadata: serde_json::Value,
    #[serde(default)]
    pub is_anonymous: bool,
    pub exp: i64,
    pub iat: i64,
}

impl Claims {
    /// Time until the token expires, zero if already expired.
    pub fn remaining(&self) -> Duration {
        let remaining = self.exp - now_unix();
        Duration::from_secs(remaining.max(0) as u64)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("token expired")]
    Expired,
    #[error("token lifetime {lifetime}s exceeds the allowed maximum {max}s")]
    LifetimeTooLong { lifetime: i64, max: i64 },
    #[error("invalid token")]
    Invalid(#[source] jsonwebtoken::errors::Error),
}

/// Verifies HS256 tokens signed with the shared `JWT_SECRET`.
pub struct JwtVerifier {
    key: DecodingKey,
    validation: Validation,
    max_lifetime_secs: i64,
}

impl JwtVerifier {
    pub fn new(config: &AuthConfig) -> Result<Self, jsonwebtoken::errors::Error> {
        let key = DecodingKey::from_secret(config.jwt_secret.expose().as_bytes())?;

        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&[&config.jwt_audience]);
        validation.set_required_spec_claims(&["exp", "aud", "sub"]);
        validation.leeway = config.jwt_leeway.as_secs();

        Ok(Self {
            key,
            validation,
            max_lifetime_secs: config.jwt_max_lifetime.as_secs() as i64,
        })
    }

    /// Checks signature, algorithm, audience, expiry and lifetime.
    pub fn verify(&self, token: &str) -> Result<Claims, TokenError> {
        let claims = jsonwebtoken::decode::<Claims>(token, &self.key, &self.validation)
            .map_err(|e| match e.kind() {
                ErrorKind::ExpiredSignature => TokenError::Expired,
                _ => TokenError::Invalid(e),
            })?
            .claims;

        // Revocation entries live for the maximum lifetime only. A longer-lived
        // token could outlast its revocation, so it is refused.
        let lifetime = claims.exp - claims.iat;
        if lifetime > self.max_lifetime_secs {
            return Err(TokenError::LifetimeTooLong {
                lifetime,
                max: self.max_lifetime_secs,
            });
        }
        Ok(claims)
    }
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
