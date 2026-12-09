//! [`Auth`]: the entry point combining token verification, revocation and
//! GoTrue calls.

use std::sync::Arc;

use fw_kernel::BoxError;
use uuid::Uuid;

use crate::claims::JwtVerifier;
use crate::config::{AuthConfig, FailMode};
use crate::error::AuthError;
use crate::gotrue::GoTrueClient;
use crate::hooks::AuthHooks;
use crate::revocation::RevocationStore;
use crate::user::AuthUser;

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct Auth {
    inner: Arc<Inner>,
}

struct Inner {
    config: AuthConfig,
    verifier: JwtVerifier,
    revocation: Arc<dyn RevocationStore>,
    gotrue: GoTrueClient,
    hooks: Vec<Arc<dyn AuthHooks>>,
}

impl Auth {
    pub fn new(config: AuthConfig, revocation: Arc<dyn RevocationStore>) -> Result<Self, BoxError> {
        let verifier = JwtVerifier::new(&config)?;
        let gotrue = GoTrueClient::new(&config)?;
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                verifier,
                revocation,
                gotrue,
                hooks: Vec::new(),
            }),
        })
    }

    /// Adds hooks called after logout and ban. Call before cloning.
    pub fn with_hooks(mut self, hooks: Vec<Arc<dyn AuthHooks>>) -> Self {
        match Arc::get_mut(&mut self.inner) {
            Some(inner) => inner.hooks.extend(hooks),
            None => tracing::error!("Auth::with_hooks called after Auth was cloned; hooks ignored"),
        }
        self
    }

    pub fn config(&self) -> &AuthConfig {
        &self.inner.config
    }

    pub fn gotrue(&self) -> &GoTrueClient {
        &self.inner.gotrue
    }

    /// Verifies `token` and checks that neither its session nor its user is
    /// revoked.
    ///
    /// If the revocation store fails (timeout `REDIS_GUARD_TIMEOUT_MS`, or the
    /// Redis circuit breaker is open), the result depends on
    /// `AUTH_REVOCATION_FAIL_MODE`.
    pub async fn authenticate(&self, token: &str) -> Result<AuthUser, AuthError> {
        let claims = self.inner.verifier.verify(token)?;
        let outcome = self
            .inner
            .revocation
            .is_revoked(claims.session_id, claims.sub)
            .await;

        match outcome {
            Ok(false) => Ok(AuthUser::new(claims, token)),
            Ok(true) => Err(AuthError::Revoked),
            Err(e) => match self.inner.config.revocation_fail_mode {
                FailMode::Open => {
                    if e.is_breaker_open() {
                        tracing::debug!("redis breaker open, fail-open: request allowed");
                    } else {
                        tracing::warn!(
                            error = %e.0,
                            "revocation check failed, fail-open: request allowed"
                        );
                    }
                    Ok(AuthUser::new(claims, token))
                }
                FailMode::Closed => Err(AuthError::Revocation(e)),
            },
        }
    }

    /// Ends the user's current session: revokes its id, then asks GoTrue to
    /// invalidate the refresh token. Other sessions stay signed in.
    pub async fn logout(&self, user: &AuthUser) -> Result<(), AuthError> {
        self.inner
            .revocation
            .revoke_session(user.session_id(), self.inner.config.revocation_ttl())
            .await?;
        self.inner.gotrue.logout(user.access_token()).await?;
        tracing::info!(user_id = %user.id(), session_id = %user.session_id(), "user logged out");
        for hook in &self.inner.hooks {
            hook.on_logout(user.id(), user.session_id()).await;
        }
        Ok(())
    }

    /// Blocks the user immediately (revocation list), then bans them in GoTrue
    /// so they cannot sign in or refresh. `duration` uses Go syntax, e.g.
    /// `"24h"` or [`PERMANENT_BAN`](crate::gotrue::PERMANENT_BAN).
    pub async fn ban_user(&self, user_id: Uuid, duration: &str) -> Result<(), AuthError> {
        self.inner
            .revocation
            .revoke_user(user_id, self.inner.config.revocation_ttl())
            .await?;
        self.inner.gotrue.ban_user(user_id, duration).await?;
        tracing::info!(%user_id, duration, "user banned");
        for hook in &self.inner.hooks {
            hook.on_ban(user_id).await;
        }
        Ok(())
    }

    /// Rejects every token of the user from now on (revocation list), without
    /// telling GoTrue. Used when an account is being deleted.
    pub async fn revoke_user(&self, user_id: Uuid) -> Result<(), AuthError> {
        self.inner
            .revocation
            .revoke_user(user_id, self.inner.config.revocation_ttl())
            .await?;
        Ok(())
    }

    /// Lifts a ban in GoTrue, then removes the user from the revocation list.
    pub async fn unban_user(&self, user_id: Uuid) -> Result<(), AuthError> {
        self.inner.gotrue.unban_user(user_id).await?;
        self.inner.revocation.clear_user(user_id).await?;
        tracing::info!(%user_id, "user unbanned");
        Ok(())
    }
}
