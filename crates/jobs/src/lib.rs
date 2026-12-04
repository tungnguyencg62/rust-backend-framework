//! Background jobs stored in PostgreSQL.
//!
//! Planned contents (see `docs/design.md`, section 8):
//! - `Job` trait and `JobError` (retryable / permanent)
//! - `enqueue` inside the caller's transaction
//! - worker with `SKIP LOCKED`, leases, retry with backoff, dead jobs
//! - cron schedules
//! - CLI commands for dead jobs
