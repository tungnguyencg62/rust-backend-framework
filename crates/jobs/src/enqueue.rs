//! Adding jobs to the queue.
//!
//! ```ignore
//! // Inside the business transaction: the job exists only if it commits.
//! let mut tx = db.begin().await?;
//! repo::insert_user(&mut tx, ...).await?;
//! jobs::enqueue(&mut *tx, &SendWelcomeEmail { user_id }).await?;
//! tx.commit().await?;
//!
//! // With options
//! jobs::enqueue_with(&mut *tx, &job, Enqueue::new()
//!     .delay(Duration::from_secs(3600))
//!     .priority(-10)
//!     .unique_key(format!("reindex:{post_id}"))
//! ).await?;
//!
//! // Without a transaction
//! ctx.jobs.enqueue(&job).await?;
//! ```

use std::time::Duration;

use chrono::{DateTime, Utc};
use fw_kernel::AppError;
use sqlx::{PgConnection, PgPool};

use crate::job::Job;

/// Options of one enqueue. Unset values come from the [`Job`] constants.
#[derive(Debug, Clone, Default)]
pub struct Enqueue {
    run_at: Option<DateTime<Utc>>,
    delay: Option<Duration>,
    priority: Option<i16>,
    max_attempts: Option<u32>,
    unique_key: Option<String>,
}

impl Enqueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Earliest time the job may run. Takes precedence over [`delay`](Self::delay).
    pub fn run_at(mut self, at: DateTime<Utc>) -> Self {
        self.run_at = Some(at);
        self
    }

    /// Run no earlier than `delay` after now (database clock).
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Lower runs first.
    pub fn priority(mut self, priority: i16) -> Self {
        self.priority = Some(priority);
        self
    }

    /// At least 1.
    pub fn max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = Some(max_attempts.max(1));
        self
    }

    /// While a job with the same name and key is `pending` or `running`, no
    /// new job is created and the existing one is returned
    /// (`duplicate: true`). Finished jobs do not block the key.
    pub fn unique_key(mut self, key: impl Into<String>) -> Self {
        self.unique_key = Some(key.into());
        self
    }
}

/// Result of an enqueue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enqueued {
    pub id: i64,
    /// True when an active job with the same unique key already existed.
    pub duplicate: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EnqueueError {
    #[error("cannot serialize job payload")]
    Payload(#[from] serde_json::Error),
    #[error("cannot enqueue job")]
    Database(#[from] sqlx::Error),
}

impl From<EnqueueError> for AppError {
    fn from(err: EnqueueError) -> Self {
        match err {
            EnqueueError::Database(e) => e.into(),
            EnqueueError::Payload(_) => AppError::internal(err),
        }
    }
}

pub async fn enqueue<J: Job>(conn: &mut PgConnection, job: &J) -> Result<Enqueued, EnqueueError> {
    enqueue_with(conn, job, Enqueue::default()).await
}

pub async fn enqueue_with<J: Job>(
    conn: &mut PgConnection,
    job: &J,
    options: Enqueue,
) -> Result<Enqueued, EnqueueError> {
    let payload = serde_json::to_value(job)?;
    insert(
        conn,
        J::NAME,
        payload,
        J::PRIORITY,
        J::MAX_ATTEMPTS,
        options,
    )
    .await
}

/// Untyped insert, shared with the scheduler.
pub(crate) async fn insert(
    conn: &mut PgConnection,
    name: &str,
    payload: serde_json::Value,
    default_priority: i16,
    default_max_attempts: u32,
    options: Enqueue,
) -> Result<Enqueued, EnqueueError> {
    let priority = options.priority.unwrap_or(default_priority);
    let max_attempts = options.max_attempts.unwrap_or(default_max_attempts).max(1) as i32;
    let delay_secs = options.delay.map(|d| d.as_secs_f64());

    // A job holding the key may finish between the failed insert and the
    // lookup; a few retries settle it.
    for _ in 0..3 {
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO fw.jobs (name, payload, priority, max_attempts, run_at, unique_key)
             VALUES ($1, $2, $3, $4,
                     COALESCE($5, now() + make_interval(secs => COALESCE($6, 0))), $7)
             ON CONFLICT (name, unique_key)
                 WHERE unique_key IS NOT NULL AND status IN ('pending', 'running')
                 DO NOTHING
             RETURNING id",
        )
        .bind(name)
        .bind(&payload)
        .bind(priority)
        .bind(max_attempts)
        .bind(options.run_at)
        .bind(delay_secs)
        .bind(&options.unique_key)
        .fetch_optional(&mut *conn)
        .await?;

        if let Some(id) = id {
            return Ok(Enqueued {
                id,
                duplicate: false,
            });
        }

        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM fw.jobs
             WHERE name = $1 AND unique_key = $2 AND status IN ('pending', 'running')",
        )
        .bind(name)
        .bind(&options.unique_key)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(id) = existing {
            return Ok(Enqueued {
                id,
                duplicate: true,
            });
        }
    }
    Err(EnqueueError::Database(sqlx::Error::Protocol(
        "unique job key kept changing state during enqueue".into(),
    )))
}

/// Enqueues through a pool, for code without a transaction. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Jobs {
    db: PgPool,
}

impl Jobs {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }

    pub async fn enqueue<J: Job>(&self, job: &J) -> Result<Enqueued, EnqueueError> {
        self.enqueue_with(job, Enqueue::default()).await
    }

    pub async fn enqueue_with<J: Job>(
        &self,
        job: &J,
        options: Enqueue,
    ) -> Result<Enqueued, EnqueueError> {
        let mut conn = self.db.acquire().await?;
        enqueue_with(&mut conn, job, options).await
    }
}
