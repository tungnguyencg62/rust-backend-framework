//! Core building blocks of the framework.
//!
//! This crate has no knowledge of modules, authentication or jobs. It provides
//! the pieces the `fw` crate assembles into an application:
//!
//! - [`config`]: reading and validating environment variables
//! - [`error`]: [`AppError`] and the JSON error format
//! - [`logging`]: `tracing` subscriber setup
//! - [`request`]: request id, access log and panic handling middleware
//! - [`db`]: PostgreSQL pool
//! - [`migrate`]: combining migrations from several sources
//! - [`health`]: `/health` and `/ready` endpoints
//! - [`server`]: HTTP server with graceful shutdown
//! - [`shutdown`]: OS signal handling

pub mod config;
pub mod db;
pub mod error;
pub mod health;
pub mod logging;
pub mod migrate;
pub mod request;
pub mod server;
pub mod shutdown;

pub use config::{AppEnv, ConfigError, Env, KernelConfig, Secret};
pub use error::{AppError, BoxError, ErrorBody, ErrorDetail, FieldError};
