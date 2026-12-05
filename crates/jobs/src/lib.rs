//! Background jobs stored in PostgreSQL.
//!
//! See `docs/design.md`, section 8.

pub mod builtin;
pub mod config;
pub mod enqueue;
pub mod handler;
pub mod job;
pub mod schedule;
pub mod store;
pub mod worker;

pub use config::JobsConfig;
pub use enqueue::{Enqueue, EnqueueError, Enqueued, Jobs, enqueue, enqueue_with};
pub use handler::{JobHandler, Registry, RegistryError};
pub use job::{Job, JobContext, JobError, default_backoff};
pub use schedule::{Schedule, ScheduleError, Scheduler, Schedules};
pub use store::JobStatus;
pub use worker::Worker;

/// Migrations of `fw.jobs` and `fw.cron_state`.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
