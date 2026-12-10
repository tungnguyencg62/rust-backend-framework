//! Entry point for applications built on the framework.
//!
//! An application registers its modules and hands control to [`App`]:
//!
//! ```no_run
//! use fw::prelude::*;
//!
//! struct HelloModule;
//!
//! impl Module for HelloModule {
//!     fn name(&self) -> &'static str {
//!         "hello"
//!     }
//! }
//!
//! #[tokio::main]
//! async fn main() -> std::process::ExitCode {
//!     App::builder()
//!         .name(env!("CARGO_PKG_NAME"))
//!         .version(env!("CARGO_PKG_VERSION"))
//!         .module(HelloModule)
//!         .run()
//!         .await
//! }
//! ```
//!
//! Feature `openapi` adds [`Module::openapi`], `/openapi.json` and a
//! Swagger UI at `/docs`.

mod account;
mod app;
mod cli;
#[cfg(feature = "openapi")]
mod docs;
mod jobs_cli;
mod module;

pub use app::{App, AppBuilder, Error};
pub use module::{Ctx, Module};

/// Framework crates, re-exported.
pub use fw_auth as auth;
pub use fw_http as http;
pub use fw_jobs as jobs;
pub use fw_kernel as kernel;
pub use fw_push as push;
pub use fw_rbac as rbac;
pub use fw_realtime as realtime;
pub use fw_storage as storage;

pub use fw_auth::{AuthUser, SqlEraser, UserDataEraser, erase_sql};
pub use fw_kernel::error::AppResult;
pub use fw_kernel::{AppError, FieldError};
pub use fw_rbac::{Permission, Principal};

/// Re-exported so that modules use the same versions as the framework.
pub use axum;
pub use redis;
pub use sqlx;
#[cfg(feature = "openapi")]
pub use utoipa;

/// Items most modules need.
pub mod prelude {
    pub use crate::{
        App, AppError, AppResult, AuthUser, Ctx, FieldError, Module, Permission, Principal,
        UserDataEraser, erase_sql,
    };
    pub use fw_http::{
        CursorPage, CursorParams, Json, OffsetPage, OffsetParams, Path, Query, Quota, RateLimit,
        ValidatedJson, ValidatedQuery,
    };
    pub use fw_jobs::{Enqueue, Job, JobContext, JobError, JobHandler, Schedule};
    pub use fw_push::PushMessage;
    pub use fw_realtime::{Channel, ChannelPolicy, Decision, Event, Namespace};
    pub use sqlx::migrate::Migrator;
}
