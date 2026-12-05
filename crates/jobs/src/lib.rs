//! Background jobs stored in PostgreSQL.
//!
//! See `docs/design.md`, section 8.

pub mod config;

pub use config::JobsConfig;

/// Migrations of `fw.jobs` and `fw.cron_state`.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
