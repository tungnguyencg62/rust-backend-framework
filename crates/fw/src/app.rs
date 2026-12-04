use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Extension;
use fw_auth::{Auth, AuthConfig, RedisRevocationStore};
use fw_kernel::health::{self, HealthCheck, PostgresCheck};
use fw_kernel::migrate::{MigrationError, MigrationSet};
use fw_kernel::redis::{RedisCheck, RedisError};
use fw_kernel::{BoxError, ConfigError, KernelConfig, db, logging, request, server, shutdown};
use fw_rbac::permission::{self, DeclarationError, FRAMEWORK_SOURCE};
use fw_rbac::{Permission, Rbac, RbacConfig, RbacError};
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;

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
    #[error("cannot synchronize permissions")]
    Rbac(#[source] RbacError),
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
        let revocation = Arc::new(RedisRevocationStore::new(redis.clone()));
        let auth = Auth::new(auth_config, revocation).map_err(Error::Auth)?;
        let rbac = Rbac::new(pool.clone(), redis.clone(), rbac_config);
        self.sync_permissions(&rbac).await?;

        let shutdown_token = CancellationToken::new();
        shutdown::spawn_signal_handler(shutdown_token.clone());

        let config = Arc::new(config);
        let ctx = Ctx {
            db: pool.clone(),
            redis: redis.clone(),
            auth: auth.clone(),
            rbac: rbac.clone(),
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

        // Every route can extract AuthUser and Principal, whatever its state type.
        let router = request::wrap(router.layer(Extension(auth)).layer(Extension(rbac)));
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

fn cause_chain(err: &dyn std::error::Error) -> Option<String> {
    let mut parts = Vec::new();
    let mut current = err.source();
    while let Some(e) = current {
        parts.push(e.to_string());
        current = e.source();
    }
    (!parts.is_empty()).then(|| parts.join(": "))
}
