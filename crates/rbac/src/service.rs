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

use std::sync::Arc;
use std::time::Duration;

use redis::aio::ConnectionManager;
use sqlx::PgPool;
use uuid::Uuid;

use crate::config::RbacConfig;
use crate::error::RbacError;
use crate::permission::Permission;
use crate::store::{self, PermissionInfo, Role, SyncReport, UserAccess};

const EPOCH_KEY: &str = "fw:rbac:epoch";
const ACCESS_KEY_PREFIX: &str = "fw:rbac:access:";

/// Returns `{epoch, cached value or nil}` in one round trip.
const LOAD_SCRIPT: &str = r"
local epoch = redis.call('GET', KEYS[1]) or '0'
return {epoch, redis.call('GET', ARGV[1] .. epoch .. ':' .. ARGV[2])}
";

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct Rbac {
    inner: Arc<Inner>,
}

struct Inner {
    db: PgPool,
    redis: ConnectionManager,
    config: RbacConfig,
    load_script: redis::Script,
}

impl Rbac {
    pub fn new(db: PgPool, redis: ConnectionManager, config: RbacConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                redis,
                config,
                load_script: redis::Script::new(LOAD_SCRIPT),
            }),
        }
    }

    /// Effective roles and permissions of `user_id`, including `member`.
    ///
    /// Redis errors or timeouts never deny access: the database is read
    /// instead.
    pub async fn access(&self, user_id: Uuid) -> Result<UserAccess, RbacError> {
        if self.inner.config.cache_ttl.is_zero() {
            return store::load_user_access(&self.inner.db, user_id).await;
        }

        let cached = self.with_timeout(self.cache_get(user_id)).await;
        let epoch = match cached {
            Ok((_, Some(json))) => match serde_json::from_str(&json) {
                Ok(access) => return Ok(access),
                Err(e) => {
                    tracing::warn!(error = %e, "ignoring unreadable rbac cache entry");
                    None
                }
            },
            Ok((epoch, None)) => Some(epoch),
            Err(e) => {
                tracing::warn!(error = %e, "rbac cache unavailable, reading database");
                None
            }
        };

        let access = store::load_user_access(&self.inner.db, user_id).await?;
        if let Some(epoch) = epoch
            && let Err(e) = self
                .with_timeout(self.cache_put(epoch, user_id, &access))
                .await
        {
            tracing::warn!(error = %e, "cannot write rbac cache");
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

    /// Makes every cached entry unreachable. A failure is logged; cached
    /// entries then expire after `RBAC_CACHE_TTL_SECS`.
    async fn invalidate(&self) {
        if self.inner.config.cache_ttl.is_zero() {
            return;
        }
        let mut conn = self.inner.redis.clone();
        let result = self
            .with_timeout(async move {
                let _: i64 = redis::cmd("INCR")
                    .arg(EPOCH_KEY)
                    .query_async(&mut conn)
                    .await?;
                Ok(())
            })
            .await;
        if let Err(e) = result {
            tracing::warn!(
                error = %e,
                ttl_secs = self.inner.config.cache_ttl.as_secs(),
                "cannot invalidate rbac cache, changes apply when cached entries expire"
            );
        }
    }

    async fn cache_get(&self, user_id: Uuid) -> Result<(i64, Option<String>), redis::RedisError> {
        self.inner
            .load_script
            .key(EPOCH_KEY)
            .arg(ACCESS_KEY_PREFIX)
            .arg(user_id.to_string())
            .invoke_async(&mut self.inner.redis.clone())
            .await
    }

    async fn cache_put(
        &self,
        epoch: i64,
        user_id: Uuid,
        access: &UserAccess,
    ) -> Result<(), redis::RedisError> {
        let value = serde_json::to_string(access).unwrap_or_default();
        let ttl = self.inner.config.cache_ttl.as_secs().max(1);
        let _: () = redis::cmd("SET")
            .arg(format!("{ACCESS_KEY_PREFIX}{epoch}:{user_id}"))
            .arg(value)
            .arg("EX")
            .arg(ttl)
            .query_async(&mut self.inner.redis.clone())
            .await?;
        Ok(())
    }

    async fn with_timeout<T>(
        &self,
        future: impl Future<Output = Result<T, redis::RedisError>>,
    ) -> Result<T, CacheError> {
        let limit: Duration = self.inner.config.cache_timeout;
        match tokio::time::timeout(limit, future).await {
            Ok(result) => result.map_err(CacheError::Redis),
            Err(_) => Err(CacheError::Timeout),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum CacheError {
    #[error(transparent)]
    Redis(redis::RedisError),
    #[error("timed out")]
    Timeout,
}
