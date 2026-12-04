use std::fmt;
use std::sync::Arc;

use uuid::Uuid;

use crate::claims::Claims;

/// An authenticated user: the token was valid and not revoked.
///
/// Used as an extractor in handlers (see [`crate::extractor`]).
#[derive(Clone)]
pub struct AuthUser {
    claims: Claims,
    token: Arc<str>,
}

impl AuthUser {
    pub(crate) fn new(claims: Claims, token: &str) -> Self {
        Self {
            claims,
            token: token.into(),
        }
    }

    pub fn id(&self) -> Uuid {
        self.claims.sub
    }

    pub fn session_id(&self) -> Uuid {
        self.claims.session_id
    }

    pub fn email(&self) -> Option<&str> {
        self.claims.email.as_deref()
    }

    pub fn claims(&self) -> &Claims {
        &self.claims
    }

    /// The raw access token, needed to call GoTrue on the user's behalf.
    pub fn access_token(&self) -> &str {
        &self.token
    }
}

impl fmt::Debug for AuthUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthUser")
            .field("id", &self.claims.sub)
            .field("session_id", &self.claims.session_id)
            .field("token", &"<redacted>")
            .finish()
    }
}
