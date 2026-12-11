use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use fw_auth::{Auth, AuthConfig, GoTrueClient, GoTrueError, RedisRevocationStore};
use fw_http::{CorsOrigins, HttpConfig, RateLimiter};
use fw_jobs::{
    Jobs, JobsConfig, Registry, RegistryError, ScheduleError, Scheduler, Schedules, Worker,
};
use fw_kernel::health::{self, HealthCheck, PostgresCheck};
use fw_kernel::migrate::{MigrationError, MigrationSet};
use fw_kernel::redis::{RedisCheck, RedisError, RedisGuard};
use fw_kernel::{
    BoxError, ConfigError, DbConfig, KernelConfig, db, logging, request, server, shutdown,
};
use fw_rbac::permission::{self, DeclarationError, FRAMEWORK_SOURCE};
use fw_rbac::{ADMIN_ROLE, Permission, Rbac, RbacConfig, RbacError};
use fw_realtime::{
    DisconnectOnAuthEvents, NamespaceError, Namespaces, Realtime, RealtimeConfig, SetupError,
};
use redis::aio::ConnectionManager;
use sqlx::PgPool;
use tokio::task::JoinHandle;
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
    #[error(transparent)]
    Jobs(#[from] RegistryError),
    #[error(transparent)]
    Schedules(#[from] ScheduleError),
    #[error(transparent)]
    Namespaces(#[from] NamespaceError),
    #[error("cannot initialize realtime")]
    Realtime(#[source] SetupError),
    #[error("cannot initialize push notifications")]
    Push(#[source] fw_push::SetupError),
    #[error("GoTrue request failed")]
    GoTrue(#[source] GoTrueError),
    #[error("{0}")]
    Command(String),
    #[error(transparent)]
    JobsAdmin(#[from] fw_jobs::store::AdminError),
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

        // Offline commands: no database, Redis or logging needed.
        if let Some(Command::Healthcheck { path, timeout }) = &cli.command {
            return match healthcheck(path, Duration::from_secs(*timeout)).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("unhealthy: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        if let Some(Command::Realtime { command }) = &cli.command {
            return match self.realtime_command(command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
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

        let command = cli.command.unwrap_or(Command::Serve { no_jobs: false });
        let result = match command {
            Command::Serve { no_jobs } => self.serve(config, !no_jobs).await,
            Command::Worker => self.worker(config).await,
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
            Command::Jobs { command } => self.jobs_command(config, command).await,
            Command::Realtime { .. } | Command::Healthcheck { .. } => {
                unreachable!("handled before loading the configuration")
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

    /// HTTP server, plus the job worker and scheduler when `with_jobs`.
    async fn serve(self, config: KernelConfig, with_jobs: bool) -> Result<(), Error> {
        self.check_modules()?;
        // Read every config before connecting anywhere, so all mistakes show up at once.
        let auth_config = AuthConfig::from_env()?;
        let rbac_config = RbacConfig::from_env()?;
        let http_config = HttpConfig::from_env()?;
        let realtime_config = RealtimeConfig::from_env(self.name, &auth_config.jwt_secret)?;
        let push_config = fw_push::PushConfig::from_env()?;
        let jobs_config = if with_jobs {
            Some(JobsConfig::from_env()?)
        } else {
            None
        };
        #[cfg(feature = "openapi")]
        let docs_enabled =
            fw_kernel::Env::parse(|env| env.or("DOCS_ENABLED", !config.env.is_production()))?;

        let mode = if with_jobs { "api+jobs" } else { "api" };
        let services = self
            .start(
                config,
                mode,
                auth_config,
                rbac_config,
                realtime_config,
                push_config,
            )
            .await?;
        self.sync_permissions(&services.ctx.rbac).await?;
        let namespaces = Arc::new(self.namespaces(&services.ctx)?);
        log_http_config(&http_config);

        let background = match jobs_config {
            Some(jobs_config) => Some(self.start_background(&services, jobs_config).await?),
            None => {
                tracing::info!("--no-jobs: job worker and scheduler not started");
                None
            }
        };

        let ctx = &services.ctx;
        let checks: Vec<Arc<dyn HealthCheck>> = vec![
            Arc::new(PostgresCheck(ctx.db.clone())),
            Arc::new(RedisCheck(services.redis.clone())),
        ];
        let mut router = health::router(checks)
            .merge(fw_auth::routes::router())
            .merge(crate::account::router(ctx.db.clone(), ctx.auth.clone()))
            .merge(fw_rbac::routes::router());
        for module in &self.modules {
            router = router.merge(module.routes(ctx));
        }
        if let Some(push_routes) = fw_push::routes::router(&ctx.push) {
            router = router.merge(push_routes);
        }
        if let Some(realtime_routes) =
            fw_realtime::routes::router(&ctx.realtime, namespaces.clone())
        {
            router = router.merge(realtime_routes);
            let without_policy = namespaces.without_policy();
            if !without_policy.is_empty() {
                tracing::info!(namespaces = ?without_policy,
                    "namespaces without a policy: clients cannot subscribe, server can publish");
            }
        }

        #[cfg(feature = "openapi")]
        if docs_enabled {
            let doc = crate::docs::build(
                self.name,
                self.version,
                &self.modules,
                ctx.realtime.is_enabled(),
                ctx.push.is_enabled(),
            );
            router = router.merge(crate::docs::router(doc));
            tracing::info!("API docs at /docs, document at /openapi.json");
        }

        // Layers wrap the 404/405 fallbacks too, so those answers get CORS headers.
        let router = request::fallbacks(router);
        // Every route can extract AuthUser and Principal, whatever its state type.
        let router = router
            .layer(Extension(ctx.auth.clone()))
            .layer(Extension(ctx.rbac.clone()));
        let router = fw_http::layers::apply(router, &http_config, Some(&ctx.rate_limiter));
        let router = request::context(router);
        let addr = SocketAddr::new(ctx.config.host, ctx.config.port);
        let served = server::serve(
            router,
            addr,
            ctx.shutdown.clone(),
            ctx.config.shutdown_timeout,
        )
        .await;
        // The server stops on a signal or on an error; stop the jobs either way.
        ctx.shutdown.cancel();
        if let Some(background) = background {
            background.stop().await;
        }
        services.ctx.db.close().await;
        served.map_err(Error::Server)?;
        tracing::info!("shutdown complete");
        Ok(())
    }

    /// Job worker and scheduler, without HTTP.
    async fn worker(self, config: KernelConfig) -> Result<(), Error> {
        self.check_modules()?;
        let auth_config = AuthConfig::from_env()?;
        let rbac_config = RbacConfig::from_env()?;
        let jobs_config = JobsConfig::from_env()?;
        let realtime_config = RealtimeConfig::from_env(self.name, &auth_config.jwt_secret)?;
        let push_config = fw_push::PushConfig::from_env()?;
        let services = self
            .start(
                config,
                "jobs",
                auth_config,
                rbac_config,
                realtime_config,
                push_config,
            )
            .await?;
        let background = self.start_background(&services, jobs_config).await?;
        services.ctx.shutdown.cancelled().await;
        background.stop().await;
        services.ctx.db.close().await;
        tracing::info!("shutdown complete");
        Ok(())
    }

    /// Connections and services shared by `serve` and `worker`.
    async fn start(
        &self,
        config: KernelConfig,
        mode: &'static str,
        auth_config: AuthConfig,
        rbac_config: RbacConfig,
        realtime_config: Option<RealtimeConfig>,
        push_config: Option<fw_push::PushConfig>,
    ) -> Result<Services, Error> {
        tracing::info!(
            app = self.name,
            version = self.version,
            env = ?config.env,
            mode,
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
        let realtime = Realtime::from_config(realtime_config).map_err(Error::Realtime)?;
        log_realtime(&realtime);
        let revocation = Arc::new(RedisRevocationStore::new(redis_guard.clone()));
        let push = fw_push::Push::from_config(push_config, pool.clone()).map_err(Error::Push)?;
        log_push(&push);
        // Devices are removed on logout and ban even while push is disabled:
        // they may have been registered when it was enabled.
        let mut hooks: Vec<Arc<dyn fw_auth::AuthHooks>> = vec![Arc::new(
            fw_push::RemoveDevicesOnAuthEvents::new(pool.clone()),
        )];
        if realtime.is_enabled() {
            hooks.push(Arc::new(DisconnectOnAuthEvents::new(
                realtime.clone(),
                pool.clone(),
            )));
        }
        let auth = Auth::new(auth_config, revocation)
            .map_err(Error::Auth)?
            .with_hooks(hooks);
        let rbac = Rbac::new(pool.clone(), redis_guard.clone(), rbac_config);
        let rate_limiter = RateLimiter::new(redis_guard.clone());

        let shutdown_token = CancellationToken::new();
        shutdown::spawn_signal_handler(shutdown_token.clone());

        let ctx = Ctx {
            db: pool.clone(),
            redis: redis.clone(),
            redis_guard,
            auth,
            rbac,
            rate_limiter,
            jobs: Jobs::new(pool),
            realtime,
            push,
            config: Arc::new(config),
            shutdown: shutdown_token,
        };
        Ok(Services { ctx, redis })
    }

    /// Starts the worker and the scheduler on their own pool.
    async fn start_background(
        &self,
        services: &Services,
        jobs_config: JobsConfig,
    ) -> Result<Background, Error> {
        let ctx = &services.ctx;
        let pool = db::connect(&DbConfig {
            max_connections: jobs_config.db_max_connections,
            ..ctx.config.db.clone()
        })
        .await
        .map_err(Error::Database)?;

        // Job states built from this context use the jobs pool, so heavy jobs
        // never take connections from HTTP requests.
        let jobs_ctx = Ctx {
            db: pool.clone(),
            jobs: Jobs::new(pool.clone()),
            ..ctx.clone()
        };
        let framework_erasers: Vec<(&'static str, Arc<dyn fw_auth::UserDataEraser>)> =
            vec![(FRAMEWORK_SOURCE, Arc::new(fw_push::EraseDevices))];
        let erasers = framework_erasers
            .into_iter()
            .chain(self.modules.iter().flat_map(|m| {
                m.user_data_erasers(&jobs_ctx)
                    .into_iter()
                    .map(move |e| (m.name(), e))
            }))
            .collect();
        let deleter = crate::account::Deleter {
            db: pool.clone(),
            gotrue: ctx.auth.gotrue().clone(),
            rbac: ctx.rbac.clone(),
            realtime: ctx.realtime.clone(),
            erasers: Arc::new(erasers),
        };
        let handlers = fw_jobs::builtin::handlers(&jobs_config)
            .into_iter()
            .chain(fw_realtime::jobs::handlers(&ctx.realtime))
            .chain(fw_push::jobs::handlers(&ctx.push))
            .chain([crate::account::handler(deleter)])
            .map(|h| (FRAMEWORK_SOURCE, h))
            .chain(
                self.modules
                    .iter()
                    .flat_map(|m| m.jobs(&jobs_ctx).into_iter().map(move |h| (m.name(), h))),
            );
        let registry = Registry::new(handlers)?;
        let schedules = fw_jobs::builtin::schedules()
            .into_iter()
            .chain(fw_push::jobs::schedules())
            .map(|s| (FRAMEWORK_SOURCE, s))
            .chain(
                self.modules
                    .iter()
                    .flat_map(|m| m.schedules().into_iter().map(move |s| (m.name(), s))),
            );
        let schedules = Schedules::new(schedules, &registry)?;

        let worker = Worker::new(pool.clone(), Arc::new(registry), jobs_config);
        let grace = ctx.config.shutdown_timeout;
        let worker_task = tokio::spawn(worker.run(ctx.shutdown.clone(), grace));
        let scheduler = Scheduler::new(pool.clone(), schedules);
        let scheduler_task = tokio::spawn(scheduler.run(ctx.shutdown.clone()));
        Ok(Background {
            pool,
            tasks: vec![worker_task, scheduler_task],
        })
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

    /// Prints the Centrifugo configuration generated from the modules.
    fn realtime_command(&self, command: &crate::cli::RealtimeCommand) -> Result<(), Error> {
        use crate::cli::{ConfigFormat, RealtimeCommand};
        use fw_realtime::centrifugo_config::{self, ConfigInput};

        let RealtimeCommand::Config {
            format,
            include_secrets,
        } = command;
        self.check_modules()?;
        let namespaces = Namespaces::new(self.namespace_declarations(), [])?;
        let http_config = HttpConfig::from_env()?;
        let allowed_origins = match http_config.cors.allowed_origins {
            CorsOrigins::None => None,
            CorsOrigins::Any => Some(vec!["*".to_string()]),
            CorsOrigins::List(list) => Some(list),
        };
        let secrets = if *include_secrets {
            Some(fw_kernel::Env::parse(|env| {
                let secret: fw_kernel::Secret = env.required("CENTRIFUGO_TOKEN_SECRET");
                let key: fw_kernel::Secret = env.required("CENTRIFUGO_API_KEY");
                (secret, key)
            })?)
        } else {
            None
        };
        let input = ConfigInput {
            issuer: self.name,
            allowed_origins,
            secrets: secrets
                .as_ref()
                .map(|(secret, key)| (secret.expose(), key.expose())),
        };
        match format {
            ConfigFormat::Env => print!("{}", centrifugo_config::to_env(&namespaces, &input)),
            ConfigFormat::Json => {
                let json = centrifugo_config::to_json(&namespaces, &input);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                );
            }
        }
        Ok(())
    }

    /// Needs the database only.
    async fn jobs_command(
        self,
        config: KernelConfig,
        command: crate::cli::JobsCommand,
    ) -> Result<(), Error> {
        self.check_modules()?;
        let pool = db::connect(&DbConfig {
            max_connections: 2,
            ..config.db.clone()
        })
        .await
        .map_err(Error::Database)?;
        if config.db.migrate_on_start {
            self.run_migrations(&pool).await?;
        }
        let result = crate::jobs_cli::run(&pool, command).await;
        pool.close().await;
        Ok(result?)
    }

    async fn run_migrations(&self, pool: &PgPool) -> Result<(), Error> {
        let mut set = MigrationSet::new();
        set.add(FRAMEWORK_SOURCE, &fw_rbac::MIGRATOR)?;
        set.add(FRAMEWORK_SOURCE, &fw_jobs::MIGRATOR)?;
        set.add(FRAMEWORK_SOURCE, &fw_push::MIGRATOR)?;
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
        Namespaces::new(self.namespace_declarations(), [])?;
        Ok(())
    }

    fn namespace_declarations(&self) -> Vec<(&'static str, fw_realtime::Namespace)> {
        self.modules
            .iter()
            .flat_map(|m| m.namespaces().into_iter().map(move |n| (m.name(), n)))
            .collect()
    }

    /// Namespaces with their policies, built from `ctx`.
    fn namespaces(&self, ctx: &Ctx) -> Result<Namespaces, Error> {
        let policies = self.modules.iter().flat_map(|m| {
            m.channel_policies(ctx)
                .into_iter()
                .map(move |p| (m.name(), p))
        });
        Ok(Namespaces::new(self.namespace_declarations(), policies)?)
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

fn log_realtime(realtime: &Realtime) {
    let Some(client) = realtime.client().cloned() else {
        tracing::info!("realtime disabled (CENTRIFUGO_API_URL not set)");
        return;
    };
    if let Some(config) = realtime.config() {
        tracing::info!(api_url = %config.api_url, "realtime enabled");
    }
    // Not part of /ready: realtime down must not take the API out of rotation.
    tokio::spawn(async move {
        if let Err(e) = client.info().await {
            tracing::warn!(error = %e, "Centrifugo is not reachable; realtime events will be retried");
        }
    });
}

/// GET `path` on this app (127.0.0.1, `PORT`), expecting 200. Plain
/// HTTP/1.1 over TCP: no HTTP client needed for one request.
async fn healthcheck(path: &str, timeout: Duration) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let port: u16 = match std::env::var("PORT") {
        Ok(p) if !p.is_empty() => p.parse().map_err(|_| format!("invalid PORT {p:?}"))?,
        _ => 3000,
    };
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let exchange = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut head = vec![0u8; 64];
        let n = stream.read(&mut head).await?;
        head.truncate(n);
        Ok::<_, std::io::Error>(head)
    };
    let head = tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| {
            format!(
                "no answer from 127.0.0.1:{port} within {}s",
                timeout.as_secs()
            )
        })?
        .map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let status_line = String::from_utf8_lossy(&head);
    let status = status_line.split_whitespace().nth(1).unwrap_or("?");
    if status == "200" {
        Ok(())
    } else {
        Err(format!("{path} answered {status}"))
    }
}

fn log_push(push: &fw_push::Push) {
    match push.config() {
        Some(config) => tracing::info!(
            project_id = %config.credentials.project_id,
            fcm_endpoint = %config.fcm_endpoint,
            "push notifications enabled"
        ),
        None => tracing::info!("push notifications disabled (PUSH_FCM_CREDENTIALS_FILE not set)"),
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

struct Services {
    ctx: Ctx,
    redis: ConnectionManager,
}

/// Worker and scheduler tasks, and their pool.
struct Background {
    pool: PgPool,
    tasks: Vec<JoinHandle<()>>,
}

impl Background {
    /// Waits for the tasks after the shutdown token was cancelled. The worker
    /// itself bounds the wait by the grace period.
    async fn stop(self) {
        for task in self.tasks {
            if let Err(e) = task.await {
                tracing::error!(error = %e, "background task failed");
            }
        }
        self.pool.close().await;
    }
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
