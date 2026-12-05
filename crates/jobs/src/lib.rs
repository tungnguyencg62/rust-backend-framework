//! Background jobs stored in PostgreSQL.
//!
//! See `docs/design.md`, section 8.

pub mod config;
pub mod job;

pub use config::JobsConfig;
pub use job::{Job, JobContext, JobError, default_backoff};

/// Migrations of `fw.jobs` and `fw.cron_state`.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
