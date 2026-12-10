use std::sync::Arc;

use axum::Router;
use fw_auth::{Auth, UserDataEraser};
use fw_http::RateLimiter;
use fw_jobs::{JobHandler, Jobs, Schedule};
use fw_kernel::KernelConfig;
use fw_kernel::redis::RedisGuard;
use fw_push::Push;
use fw_rbac::{Permission, Rbac};
use fw_realtime::{ChannelPolicy, Namespace, Realtime};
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
    /// Enqueues jobs without a transaction. Inside a transaction use
    /// `fw::jobs::enqueue(&mut tx, &job)`.
    pub jobs: Jobs,
    /// Publishes realtime events. Does nothing when realtime is disabled.
    pub realtime: Realtime,
    /// Sends push notifications. Does nothing when push is disabled.
    pub push: Push,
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

    /// Job types the module runs in the background, with their state.
    ///
    /// `ctx` here uses the worker's own pool (`JOBS_DB_MAX_CONNECTIONS`).
    /// Called only in processes that run jobs (`serve`, `worker`).
    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
        let _ = ctx;
        Vec::new()
    }

    /// Recurring jobs. Their job types must be returned by
    /// [`jobs`](Module::jobs) of some module.
    fn schedules(&self) -> Vec<Schedule> {
        Vec::new()
    }

    /// Centrifugo namespaces of the module. Static (no `Ctx`), so
    /// `app realtime config` can generate Centrifugo's configuration without
    /// connecting anywhere.
    fn namespaces(&self) -> Vec<Namespace> {
        Vec::new()
    }

    /// Who may subscribe to channels of the module's namespaces. A namespace
    /// without a policy cannot be subscribed to by clients.
    fn channel_policies(&self, ctx: &Ctx) -> Vec<ChannelPolicy> {
        let _ = ctx;
        Vec::new()
    }

    /// How to delete what the module stores about a user when their account
    /// is deleted (`DELETE /v1/auth/me`), e.g.
    /// `vec![erase_sql("DELETE FROM notes WHERE owner_id = $1")]`.
    ///
    /// Every eraser of every module runs in one transaction of the job
    /// `fw.users.delete`, retried until it succeeds, so erasers must be
    /// idempotent. `ctx` uses the worker's pool; called only in processes that
    /// run jobs.
    fn user_data_erasers(&self, ctx: &Ctx) -> Vec<Arc<dyn UserDataEraser>> {
        let _ = ctx;
        Vec::new()
    }

    /// OpenAPI description of the module's routes, merged into `/openapi.json`.
    #[cfg(feature = "openapi")]
    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        None
    }
}
