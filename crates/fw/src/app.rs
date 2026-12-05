use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Extension;
use fw_auth::{Auth, AuthConfig, GoTrueClient, GoTrueError, RedisRevocationStore};
use fw_http::{CorsOrigins, HttpConfig, RateLimiter};
use fw_kernel::health::{self, HealthCheck, PostgresCheck};
use fw_kernel::migrate::{MigrationError, MigrationSet};
use fw_kernel::redis::{RedisCheck, RedisError, RedisGuard};
use fw_kernel::{BoxError, ConfigError, KernelConfig, db, logging, request, server, shutdown};
use fw_rbac::permission::{self, DeclarationError, FRAMEWORK_SOURCE};
use fw_rbac::{ADMIN_ROLE, Permission, Rbac, RbacConfig, RbacError};
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::cli::{self, Command};
use crate::{Ctx, Module};

/// Fatal startup or runtime error of the application.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("module name '{0}' is registered more than once")]
    DuplicateModule(&'static str),
    #[error("module name '{0}' is reserved for the framework")]
    ReservedModuleName(&'static str),
    #[error(transparent)]
    Permissions(#[from] DeclarationError),
    #[error("cannot connect to the database")]
    Database(#[source] sqlx::Error),
    #[error("database migration failed")]
    Migration(#[from] MigrationError),
    #[error("cannot connect to Redis")]
    Redis(#[source] RedisError),
    #[error("cannot initialize authentication")]
    Auth(#[source] BoxError),
    #[error("RBAC operation failed")]
    Rbac(#[source] RbacError),
    #[error("GoTrue request failed")]
    GoTrue(#[source] GoTrueError),
    #[error("{0}")]
    Command(String),
    #[error("http server failed")]
    Server(#[source] std::io::Error),
}

/// Entry point. See [`App::builder`].
pub struct App;

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder {
            name: "app",
            version: "0.0.0",
            modules: Vec::new(),
        }
    }
}

pub struct AppBuilder {
    name: &'static str,
    version: &'static str,
    modules: Vec<Box<dyn Module>>,
}

impl AppBuilder {
    /// Application name, shown in logs, `--help` and the OpenAPI document.
    /// Usually `env!("CARGO_PKG_NAME")`.
    pub fn name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    /// Usually `env!("CARGO_PKG_VERSION")`.
    pub fn version(mut self, version: &'static str) -> Self {
        self.version = version;
        self
    }

    pub fn module(mut self, module: impl Module) -> Self {
        self.modules.push(Box::new(module));
        self
    }

    /// Parses the command line, loads configuration and runs the command.
    /// Errors are logged; the returned code is meant to be returned from `main`.
    pub async fn run(self) -> ExitCode {
        let cli = cli::parse(self.name, self.version);

        match dotenvy::dotenv() {
            Ok(_) => {}
            Err(e) if e.not_found() => {}
            Err(e) => {
                eprintln!("failed to read .env: {e}");
                return ExitCode::FAILURE;
            }
        }

        let config = match KernelConfig::from_env() {
            Ok(config) => config,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        };

        if let Err(e) = logging::init(config.log_format) {
            eprintln!("failed to initialize logging: {e}");
            return ExitCode::FAILURE;
        }

        let result = match cli.command.unwrap_or(Command::Serve) {
            Command::Serve => self.serve(config).await,
            Command::Migrate => self.migrate(config).await,
            Command::CreateAdmin { email, password } => {
                self.create_admin(config, &email, password).await
            }
            Command::GrantRole { user_id, role } => {
                self.change_role(config, user_id, &role, true).await
            }
            Command::RevokeRole { user_id, role } => {
                self.change_role(config, user_id, &role, false).await
            }
        };

        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let causes = cause_chain(&e);
                tracing::error!(error = %e, causes = causes.as_deref(), "fatal error");
                ExitCode::FAILURE
            }
        }
    }

    async fn serve(self, config: KernelConfig) -> Result<(), Error> {
        self.check_modules()?;
        // Read every config before connecting anywhere, so all mistakes show up at once.
        let auth_config = AuthConfig::from_env()?;
        let rbac_config = RbacConfig::from_env()?;
        let http_config = HttpConfig::from_env()?;
        #[cfg(feature = "openapi")]
        let docs_enabled =
            fw_kernel::Env::parse(|env| env.or("DOCS_ENABLED", !config.env.is_production()))?;

        tracing::info!(
            app = self.name,
            version = self.version,
            env = ?config.env,
            modules = ?self.modules.iter().map(|m| m.name()).collect::<Vec<_>>(),
            "starting"
        );

        let pool = db::connect(&config.db).await.map_err(Error::Database)?;
        if config.db.migrate_on_start {
            self.run_migrations(&pool).await?;
        } else {
            tracing::info!("DB_MIGRATE_ON_START=false, skipping migrations");
        }

        let redis = fw_kernel::redis::connect(&config.redis)
            .await
            .map_err(Error::Redis)?;
        // One breaker for every Redis call that has a fallback.
        let redis_guard = RedisGuard::new(redis.clone(), &config.redis);
        let revocation = Arc::new(RedisRevocationStore::new(redis_guard.clone()));
        let auth = Auth::new(auth_config, revocation).map_err(Error::Auth)?;
        let rbac = Rbac::new(pool.clone(), redis_guard.clone(), rbac_config);
        self.sync_permissions(&rbac).await?;
        let rate_limiter = RateLimiter::new(redis_guard.clone());
        log_http_config(&http_config);

        let shutdown_token = CancellationToken::new();
        shutdown::spawn_signal_handler(shutdown_token.clone());

        let config = Arc::new(config);
        let ctx = Ctx {
            db: pool.clone(),
            redis: redis.clone(),
            redis_guard: redis_guard.clone(),
            auth: auth.clone(),
            rbac: rbac.clone(),
            rate_limiter: rate_limiter.clone(),
            config: config.clone(),
            shutdown: shutdown_token.clone(),
        };

        let checks: Vec<Arc<dyn HealthCheck>> = vec![
            Arc::new(PostgresCheck(pool.clone())),
            Arc::new(RedisCheck(redis)),
        ];
        let mut router = health::router(checks)
            .merge(fw_auth::routes::router())
            .merge(fw_rbac::routes::router());
        for module in &self.modules {
            router = router.merge(module.routes(&ctx));
        }

        #[cfg(feature = "openapi")]
        if docs_enabled {
            let doc = crate::docs::build(self.name, self.version, &self.modules);
            router = router.merge(crate::docs::router(doc));
            tracing::info!("API docs at /docs, document at /openapi.json");
        }

        // Layers wrap the 404/405 fallbacks too, so those answers get CORS headers.
        let router = request::fallbacks(router);
        // Every route can extract AuthUser and Principal, whatever its state type.
        let router = router.layer(Extension(auth)).layer(Extension(rbac));
        let router = fw_http::layers::apply(router, &http_config, Some(&rate_limiter));
        let router = request::context(router);
        let addr = SocketAddr::new(config.host, config.port);
        server::serve(router, addr, shutdown_token, config.shutdown_timeout)
            .await
            .map_err(Error::Server)?;

        pool.close().await;
        tracing::info!("shutdown complete");
        Ok(())
    }

    async fn migrate(self, config: KernelConfig) -> Result<(), Error> {
        self.check_modules()?;
        let pool = db::connect(&config.db).await.map_err(Error::Database)?;
        self.run_migrations(&pool).await?;
        pool.close().await;
        Ok(())
    }

    /// Connections needed by the admin commands. Runs migrations first (unless
    /// `DB_MIGRATE_ON_START=false`) so the commands work on a fresh database.
    async fn admin_services(&self, config: &KernelConfig) -> Result<AdminServices, Error> {
        self.check_modules()?;
        let auth_config = AuthConfig::from_env()?;
        let rbac_config = RbacConfig::from_env()?;
        let pool = db::connect(&config.db).await.map_err(Error::Database)?;
        if config.db.migrate_on_start {
            self.run_migrations(&pool).await?;
        }
        let redis = fw_kernel::redis::connect(&config.redis)
            .await
            .map_err(Error::Redis)?;
        let gotrue = GoTrueClient::new(&auth_config).map_err(Error::GoTrue)?;
        let rbac = Rbac::new(
            pool.clone(),
            RedisGuard::new(redis, &config.redis),
            rbac_config,
        );
        Ok(AdminServices { pool, gotrue, rbac })
    }

    async fn create_admin(
        self,
        config: KernelConfig,
        email: &str,
        password: Option<String>,
    ) -> Result<(), Error> {
        let password = match password {
            Some(p) => p,
            None => read_password()?,
        };
        let services = self.admin_services(&config).await?;

        let user = services
            .gotrue
            .create_user(email, &password)
            .await
            .map_err(Error::GoTrue)?;
        if let Err(e) = services.rbac.assign_role(user.id, ADMIN_ROLE).await {
            return Err(Error::Command(format!(
                "user {} was created but assigning the admin role failed ({e}); \
                 retry with: grant-role --user-id {} --role {ADMIN_ROLE}",
                user.id, user.id
            )));
        }
        services.pool.close().await;
        println!("admin created: user_id={} email={email}", user.id);
        Ok(())
    }

    async fn change_role(
        self,
        config: KernelConfig,
        user_id: Uuid,
        role: &str,
        grant: bool,
    ) -> Result<(), Error> {
        let services = self.admin_services(&config).await?;
        if grant {
            // fw.user_roles has no foreign key to GoTrue, so check here.
            let user = services
                .gotrue
                .get_user(user_id)
                .await
                .map_err(Error::GoTrue)?;
            if user.is_none() {
                return Err(Error::Command(format!(
                    "user {user_id} not found in GoTrue"
                )));
            }
            services
                .rbac
                .assign_role(user_id, role)
                .await
                .map_err(Error::Rbac)?;
            println!("role '{role}' granted to {user_id}");
        } else {
            services
                .rbac
                .remove_role(user_id, role)
                .await
                .map_err(Error::Rbac)?;
            println!("role '{role}' revoked from {user_id}");
        }
        services.pool.close().await;
        Ok(())
    }

    async fn run_migrations(&self, pool: &PgPool) -> Result<(), Error> {
        let mut set = MigrationSet::new();
        set.add(FRAMEWORK_SOURCE, &fw_rbac::MIGRATOR)?;
        for module in &self.modules {
            if let Some(migrator) = module.migrations() {
                set.add(module.name(), migrator)?;
            }
        }
        let known = set.len();
        set.run(pool).await?;
        tracing::info!(known, "database migrations up to date");
        Ok(())
    }

    fn check_modules(&self) -> Result<(), Error> {
        let mut seen = HashSet::new();
        for module in &self.modules {
            if module.name() == FRAMEWORK_SOURCE {
                return Err(Error::ReservedModuleName(module.name()));
            }
            if !seen.insert(module.name()) {
                return Err(Error::DuplicateModule(module.name()));
            }
        }
        permission::check_declarations(&self.permission_declarations())?;
        Ok(())
    }

    /// Framework permissions first, then every module's, as (source, permission).
    fn permission_declarations(&self) -> Vec<(&'static str, Permission)> {
        let framework = fw_rbac::perms::ALL.iter().map(|p| (FRAMEWORK_SOURCE, *p));
        let modules = self
            .modules
            .iter()
            .flat_map(|m| m.permissions().iter().map(move |p| (m.name(), *p)));
        framework.chain(modules).collect()
    }

    async fn sync_permissions(&self, rbac: &Rbac) -> Result<(), Error> {
        let declarations = self.permission_declarations();
        let report = rbac
            .sync_permissions(&declarations)
            .await
            .map_err(Error::Rbac)?;
        tracing::info!(
            declared = declarations.len(),
            new = ?report.inserted,
            "permissions synchronized"
        );
        if !report.stale.is_empty() {
            tracing::warn!(
                stale = ?report.stale,
                "permissions in the database are no longer declared by any module; \
                 delete them from fw.permissions once no running version uses them"
            );
        }
        Ok(())
    }
}

fn log_http_config(config: &HttpConfig) {
    let cors = match &config.cors.allowed_origins {
        CorsOrigins::None => "off (same-origin only)".to_string(),
        CorsOrigins::Any => "any origin".to_string(),
        CorsOrigins::List(list) => list.join(", "),
    };
    tracing::info!(
        cors,
        rate_limit_per_minute = config.rate_limit_per_minute,
        rate_limit_burst = config.rate_limit_burst,
        trusted_proxy_hops = config.trusted_proxy_hops,
        request_timeout_secs = config.request_timeout.as_secs(),
        body_limit_bytes = config.body_limit,
        "http settings"
    );
}

struct AdminServices {
    pool: PgPool,
    gotrue: GoTrueClient,
    rbac: Rbac,
}

/// Reads one line from stdin. The input is not hidden on a terminal.
fn read_password() -> Result<String, Error> {
    use std::io::{BufRead, IsTerminal, Write};

    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprint!("Password (input is visible): ");
        let _ = std::io::stderr().flush();
    }
    let mut line = String::new();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::Command(format!("cannot read password from stdin: {e}")))?;
    let password = line.trim_end_matches(['\n', '\r']).to_string();
    if password.is_empty() {
        return Err(Error::Command("password is empty".into()));
    }
    Ok(password)
}

fn cause_chain(err: &dyn std::error::Error) -> Option<String> {
    let mut parts = Vec::new();
    let mut current = err.source();
    while let Some(e) = current {
        parts.push(e.to_string());
        current = e.source();
    }
    (!parts.is_empty()).then(|| parts.join(": "))
}
