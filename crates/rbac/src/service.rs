//! [`Rbac`]: loads a user's access with a Redis cache, and applies admin
//! changes followed by cache invalidation.
//!
//! # Cache invalidation
//!
//! Cache keys contain an epoch: `fw:rbac:access:<epoch>:<user_id>`. Every
//! change (role permissions, role assignments, deleted role, permission sync)
//! increments `fw:rbac:epoch` **after** the database commit, so all cached
//! entries become unreachable at once.
//!
//! A reader takes the epoch before reading the database. If a change commits
//! in between, the reader stores its (possibly old) result under the old
//! epoch, which nobody reads any more. Changes therefore take effect on the
//! next request, without races.
//!
//! Reading the epoch and the entry are two plain `GET`s (no script), so the
//! two keys may live on different Redis Cluster slots.
//!
//! If the epoch cannot be incremented (Redis down), this instance remembers
//! it, bypasses the cache and retries the increment on later requests. Other
//! instances may serve their cached entries until `RBAC_CACHE_TTL_SECS` at
//! worst.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fw_kernel::redis::{GuardError, RedisGuard};
use sqlx::PgPool;
use uuid::Uuid;

use crate::config::RbacConfig;
use crate::error::RbacError;
use crate::permission::Permission;
use crate::store::{self, PermissionInfo, Role, SyncReport, UserAccess};

const EPOCH_KEY: &str = "fw:rbac:epoch";
const ACCESS_KEY_PREFIX: &str = "fw:rbac:access:";

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct Rbac {
    inner: Arc<Inner>,
}

struct Inner {
    db: PgPool,
    redis: RedisGuard,
    config: RbacConfig,
    /// An epoch increment failed: the cache may be stale until it succeeds.
    invalidation_pending: AtomicBool,
}

impl Rbac {
    pub fn new(db: PgPool, redis: RedisGuard, config: RbacConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                redis,
                config,
                invalidation_pending: AtomicBool::new(false),
            }),
        }
    }

    /// Effective roles and permissions of `user_id`, including `member`.
    ///
    /// Redis errors, timeouts or an open breaker never deny access: the
    /// database is read instead.
    pub async fn access(&self, user_id: Uuid) -> Result<UserAccess, RbacError> {
        if self.inner.config.cache_ttl.is_zero() || !self.retry_pending_invalidation().await {
            return store::load_user_access(&self.inner.db, user_id).await;
        }

        let epoch = match self.cache_get(user_id).await {
            Ok((_, Some(json))) => match serde_json::from_str(&json) {
                Ok(access) => return Ok(access),
                Err(e) => {
                    tracing::warn!(error = %e, "ignoring unreadable rbac cache entry");
                    None
                }
            },
            Ok((epoch, None)) => Some(epoch),
            Err(e) => {
                log_cache_error(&e, "rbac cache unavailable, reading database");
                None
            }
        };

        let access = store::load_user_access(&self.inner.db, user_id).await?;
        if let Some(epoch) = epoch
            && let Err(e) = self.cache_put(epoch, user_id, &access).await
        {
            log_cache_error(&e, "cannot write rbac cache");
        }
        Ok(access)
    }

    pub async fn list_permissions(&self) -> Result<Vec<PermissionInfo>, RbacError> {
        store::list_permissions(&self.inner.db).await
    }

    pub async fn list_roles(&self) -> Result<Vec<Role>, RbacError> {
        store::list_roles(&self.inner.db).await
    }

    pub async fn role(&self, name: &str) -> Result<Role, RbacError> {
        store::get_role(&self.inner.db, name).await
    }

    pub async fn create_role(&self, name: &str, description: &str) -> Result<Role, RbacError> {
        store::create_role(&self.inner.db, name, description).await?;
        tracing::info!(role = name, "role created");
        self.role(name).await
    }

    pub async fn delete_role(&self, name: &str) -> Result<(), RbacError> {
        store::delete_role(&self.inner.db, name).await?;
        tracing::info!(role = name, "role deleted");
        self.invalidate().await;
        Ok(())
    }

    /// Replaces the permissions of `name`.
    pub async fn set_role_permissions(
        &self,
        name: &str,
        codes: &[String],
    ) -> Result<Role, RbacError> {
        store::set_role_permissions(&self.inner.db, name, codes).await?;
        tracing::info!(role = name, permissions = ?codes, "role permissions replaced");
        self.invalidate().await;
        self.role(name).await
    }

    /// Roles explicitly assigned to `user_id` (`member` is implicit).
    pub async fn user_roles(&self, user_id: Uuid) -> Result<Vec<String>, RbacError> {
        store::user_roles(&self.inner.db, user_id).await
    }

    /// Does not check that the user exists in GoTrue; callers do.
    pub async fn assign_role(&self, user_id: Uuid, role: &str) -> Result<(), RbacError> {
        store::assign_role(&self.inner.db, user_id, role).await?;
        tracing::info!(%user_id, role, "role assigned");
        self.invalidate().await;
        Ok(())
    }

    pub async fn remove_role(&self, user_id: Uuid, role: &str) -> Result<(), RbacError> {
        store::remove_role(&self.inner.db, user_id, role).await?;
        tracing::info!(%user_id, role, "role removed");
        self.invalidate().await;
        Ok(())
    }

    /// Writes declared permissions to the database. See
    /// [`store::sync_permissions`].
    pub async fn sync_permissions(
        &self,
        declarations: &[(&str, Permission)],
    ) -> Result<SyncReport, RbacError> {
        let report = store::sync_permissions(&self.inner.db, declarations).await?;
        if !report.inserted.is_empty() {
            self.invalidate().await;
        }
        Ok(report)
    }

    /// Makes every cached access entry unreachable, after changes made
    /// outside this type (e.g. [`store::delete_user_roles`]).
    pub async fn invalidate_cache(&self) {
        self.invalidate().await;
    }

    /// Makes every cached entry unreachable. On failure the increment is
    /// retried by later [`access`](Self::access) calls, which bypass the cache
    /// meanwhile.
    async fn invalidate(&self) {
        if self.inner.config.cache_ttl.is_zero() {
            return;
        }
        if let Err(e) = self.incr_epoch().await {
            self.inner
                .invalidation_pending
                .store(true, Ordering::Release);
            tracing::warn!(
                error = %e,
                "cannot invalidate rbac cache; this instance bypasses the cache until it can"
            );
        }
    }

    /// True if the cache may be used: no increment is pending, or the retry
    /// just succeeded.
    async fn retry_pending_invalidation(&self) -> bool {
        if !self.inner.invalidation_pending.load(Ordering::Acquire) {
            return true;
        }
        match self.incr_epoch().await {
            Ok(()) => {
                self.inner
                    .invalidation_pending
                    .store(false, Ordering::Release);
                tracing::info!("pending rbac cache invalidation done");
                true
            }
            Err(_) => false,
        }
    }

    async fn incr_epoch(&self) -> Result<(), GuardError> {
        self.inner
            .redis
            .run(|mut conn| async move {
                redis::cmd("INCR")
                    .arg(EPOCH_KEY)
                    .query_async::<i64>(&mut conn)
                    .await
            })
            .await
            .map(|_| ())
    }

    async fn cache_get(&self, user_id: Uuid) -> Result<(i64, Option<String>), GuardError> {
        self.inner
            .redis
            .run(|mut conn| async move {
                let epoch: Option<i64> = redis::cmd("GET")
                    .arg(EPOCH_KEY)
                    .query_async(&mut conn)
                    .await?;
                let epoch = epoch.unwrap_or(0);
                let value: Option<String> = redis::cmd("GET")
                    .arg(format!("{ACCESS_KEY_PREFIX}{epoch}:{user_id}"))
                    .query_async(&mut conn)
                    .await?;
                Ok((epoch, value))
            })
            .await
    }

    async fn cache_put(
        &self,
        epoch: i64,
        user_id: Uuid,
        access: &UserAccess,
    ) -> Result<(), GuardError> {
        let value = serde_json::to_string(access).unwrap_or_default();
        let ttl = self.inner.config.cache_ttl.as_secs().max(1);
        self.inner
            .redis
            .run(|mut conn| async move {
                redis::cmd("SET")
                    .arg(format!("{ACCESS_KEY_PREFIX}{epoch}:{user_id}"))
                    .arg(value)
                    .arg("EX")
                    .arg(ttl)
                    .query_async::<()>(&mut conn)
                    .await
            })
            .await
    }
}

/// An open breaker is expected while Redis is down: `debug`, not one warning
/// per request.
fn log_cache_error(e: &GuardError, message: &str) {
    match e {
        GuardError::Open => tracing::debug!(error = %e, "{message}"),
        _ => tracing::warn!(error = %e, "{message}"),
    }
}
