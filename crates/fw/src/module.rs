use std::sync::Arc;

use axum::Router;
use fw_auth::Auth;
use fw_http::RateLimiter;
use fw_kernel::KernelConfig;
use fw_kernel::redis::RedisGuard;
use fw_rbac::{Permission, Rbac};
use redis::aio::ConnectionManager;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use tokio_util::sync::CancellationToken;

/// Services the framework hands to every module.
#[derive(Clone)]
pub struct Ctx {
    pub db: PgPool,
    /// Shared Redis connection; reconnects automatically, cheap to clone.
    pub redis: ConnectionManager,
    /// Timeout and circuit breaker shared with the framework, for Redis calls
    /// that have a fallback (e.g. a cache).
    pub redis_guard: RedisGuard,
    /// Logout, ban and unban. Handlers get the current user with the
    /// [`AuthUser`](fw_auth::AuthUser) extractor instead.
    pub auth: Auth,
    /// Role and permission management. Handlers check permissions with the
    /// [`Principal`](fw_rbac::Principal) extractor instead.
    pub rbac: Rbac,
    /// Redis rate limiter for limits keyed by anything, e.g. the user id.
    /// Per-IP limits on routes use [`RateLimit`](fw_http::RateLimit).
    pub rate_limiter: RateLimiter,
    pub config: Arc<KernelConfig>,
    /// Cancelled when the application starts shutting down. Long-running
    /// tasks started by a module should stop when it fires.
    pub shutdown: CancellationToken,
}

/// A business module registered with [`App`](crate::App).
///
/// Every method except [`name`](Module::name) has a default, so a module only
/// implements what it uses. Methods will be added in later framework versions,
/// always with a default, so existing modules keep compiling.
pub trait Module: Send + Sync + 'static {
    /// Unique, short, lowercase name, e.g. `"notes"`. Used in logs and errors.
    fn name(&self) -> &'static str;

    /// Routes of the module, with the module's own state already attached.
    /// Paths are absolute, e.g. `/v1/notes`.
    fn routes(&self, ctx: &Ctx) -> Router {
        let _ = ctx;
        Router::new()
    }

    /// Migrations of the module, usually
    /// `static MIGRATOR: Migrator = sqlx::migrate!("./migrations");`.
    fn migrations(&self) -> Option<&'static Migrator> {
        None
    }

    /// Permissions the module checks, usually constants in a `perms` module.
    /// Written to `fw.permissions` at startup.
    fn permissions(&self) -> &'static [Permission] {
        &[]
    }

    /// OpenAPI description of the module's routes, merged into `/openapi.json`.
    #[cfg(feature = "openapi")]
    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        None
    }
}
