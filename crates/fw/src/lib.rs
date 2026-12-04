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

mod app;
mod cli;
mod module;

pub use app::{App, AppBuilder, Error};
pub use module::{Ctx, Module};

/// The core crate, re-exported.
pub use fw_kernel as kernel;
pub use fw_kernel::error::AppResult;
pub use fw_kernel::{AppError, FieldError};

/// Re-exported so that modules use the same versions as the framework.
pub use axum;
pub use sqlx;

/// Items most modules need.
pub mod prelude {
    pub use crate::{App, AppError, AppResult, Ctx, FieldError, Module};
    pub use sqlx::migrate::Migrator;
}
