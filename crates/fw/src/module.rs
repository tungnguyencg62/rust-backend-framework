use std::sync::Arc;

use axum::Router;
use fw_auth::Auth;
use fw_kernel::KernelConfig;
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
    /// Logout, ban and unban. Handlers get the current user with the
    /// [`AuthUser`](fw_auth::AuthUser) extractor instead.
    pub auth: Auth,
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

    /// OpenAPI description of the module's routes, merged into `/openapi.json`.
    #[cfg(feature = "openapi")]
    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        None
    }
}
