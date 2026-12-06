//! SQL of the worker and of the admin commands. All times come from the
//! database clock (`now()`).
//!
//! Every update of a `running` job checks `locked_by` and `attempts`, so a
//! stalled worker whose lease was taken over cannot overwrite the outcome of
//! a later run.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;

/// Longest `last_error` stored.
const MAX_ERROR_LEN: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Pending,
    Running,
    Done,
    Dead,
    Cancelled,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Pending => "pending",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Dead => "dead",
            JobStatus::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(JobStatus::Pending),
            "running" => Ok(JobStatus::Running),
            "done" => Ok(JobStatus::Done),
            "dead" => Ok(JobStatus::Dead),
            "cancelled" => Ok(JobStatus::Cancelled),
            other => Err(format!(
                "unknown status '{other}' (pending, running, done, dead, cancelled)"
            )),
        }
    }
}

/// A job claimed by a worker.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedJob {
    pub id: i64,
    pub name: String,
    pub payload: serde_json::Value,
    /// Attempt number of this run, from 1.
    pub attempts: i32,
    pub max_attempts: i32,
    /// When the job was enqueued (database clock).
    pub created_at: DateTime<Utc>,
    /// When this run was claimed (database clock).
    pub claimed_at: DateTime<Utc>,
}

/// Claims up to `limit` ready jobs whose name is in `names`, in priority
/// order. `leases[i]` is the lease of `names[i]`.
pub async fn claim(
    db: &PgPool,
    queue: &str,
    names: &[&str],
    leases: &[Duration],
    limit: i64,
    worker: &str,
) -> Result<Vec<ClaimedJob>, sqlx::Error> {
    let lease_secs: Vec<f64> = leases.iter().map(Duration::as_secs_f64).collect();
    sqlx::query_as(
        "WITH picked AS (
             SELECT id FROM fw.jobs
             WHERE status = 'pending' AND queue = $1 AND run_at <= now() AND name = ANY($2)
             ORDER BY priority, run_at, id
             LIMIT $4
             FOR UPDATE SKIP LOCKED
         )
         UPDATE fw.jobs j
         SET status = 'running',
             attempts = j.attempts + 1,
             started_at = now(),
             locked_by = $5,
             locked_until = now() + make_interval(secs => l.lease)
         FROM picked, unnest($2::text[], $3::float8[]) AS l(name, lease)
         WHERE j.id = picked.id AND l.name = j.name
         RETURNING j.id, j.name, j.payload, j.attempts, j.max_attempts,
                   j.created_at, now() AS claimed_at",
    )
    .bind(queue)
    .bind(names)
    .bind(&lease_secs)
    .bind(limit)
    .bind(worker)
    .fetch_all(db)
    .await
}

/// `false` if the job was no longer held by this run (lease taken over).
pub async fn mark_done(
    db: &PgPool,
    id: i64,
    worker: &str,
    attempt: i32,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE fw.jobs
         SET status = 'done', finished_at = now(), locked_until = NULL, locked_by = NULL
         WHERE id = $1 AND status = 'running' AND locked_by = $2 AND attempts = $3",
    )
    .bind(id)
    .bind(worker)
    .bind(attempt)
    .execute(db)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// What happened to a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailOutcome {
    Retrying {
        at: DateTime<Utc>,
    },
    Dead,
    /// The job was no longer held by this run; nothing changed.
    Stale,
}

/// How to retry a failed run.
#[derive(Debug, Clone, Copy)]
pub enum Retry {
    /// Delay with ±20% jitter.
    Backoff(Duration),
    /// Exact delay.
    After(Duration),
    /// Move to `dead`.
    Never,
}

/// Records a failure. Becomes `dead` when `retry` is [`Retry::Never`] or the
/// attempts are used up.
pub async fn mark_failed(
    db: &PgPool,
    id: i64,
    worker: &str,
    attempt: i32,
    error: &str,
    retry: Retry,
) -> Result<FailOutcome, sqlx::Error> {
    let (delay, jitter) = match retry {
        Retry::Backoff(d) => (Some(d.as_secs_f64()), true),
        Retry::After(d) => (Some(d.as_secs_f64()), false),
        Retry::Never => (None, false),
    };
    let row: Option<(String, DateTime<Utc>)> = sqlx::query_as(
        "WITH decision AS (
             SELECT id, ($4::float8 IS NULL OR attempts >= max_attempts) AS give_up
             FROM fw.jobs
             WHERE id = $1 AND status = 'running' AND locked_by = $2 AND attempts = $3
         )
         UPDATE fw.jobs j
         SET status = CASE WHEN d.give_up THEN 'dead' ELSE 'pending' END,
             run_at = CASE WHEN d.give_up THEN j.run_at
                      ELSE now() + make_interval(secs => $4
                           * CASE WHEN $6 THEN 0.8 + random() * 0.4 ELSE 1 END) END,
             finished_at = CASE WHEN d.give_up THEN now() END,
             last_error = $5,
             locked_until = NULL,
             locked_by = NULL
         FROM decision d
         WHERE j.id = d.id
         RETURNING j.status, j.run_at",
    )
    .bind(id)
    .bind(worker)
    .bind(attempt)
    .bind(delay)
    .bind(truncate(error))
    .bind(jitter)
    .fetch_optional(db)
    .await?;

    Ok(match row {
        None => FailOutcome::Stale,
        Some((status, _)) if status == "dead" => FailOutcome::Dead,
        Some((_, at)) => FailOutcome::Retrying { at },
    })
}

/// A running job whose lease expired, returned by [`reap_expired`].
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReapedJob {
    pub id: i64,
    pub name: String,
    pub status: String,
}

/// Running jobs past their lease belong to a worker that died or stalled:
/// back to `pending`, or `dead` when no attempt is left.
pub async fn reap_expired(db: &PgPool) -> Result<Vec<ReapedJob>, sqlx::Error> {
    sqlx::query_as(
        "UPDATE fw.jobs
         SET status = CASE WHEN attempts >= max_attempts THEN 'dead' ELSE 'pending' END,
             finished_at = CASE WHEN attempts >= max_attempts THEN now() END,
             run_at = now(),
             last_error = 'lease expired: the worker stopped or stalled',
             locked_until = NULL,
             locked_by = NULL
         WHERE status = 'running' AND locked_until < now()
         RETURNING id, name, status",
    )
    .fetch_all(db)
    .await
}

/// Returns the jobs still held by `worker` to `pending` without counting the
/// attempt. Used at shutdown.
pub async fn release(db: &PgPool, worker: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE fw.jobs
         SET status = 'pending', attempts = GREATEST(attempts - 1, 0), run_at = now(),
             locked_until = NULL, locked_by = NULL
         WHERE status = 'running' AND locked_by = $1",
    )
    .bind(worker)
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

/// Deletes `done` and `cancelled` jobs finished more than `older_than` ago,
/// in batches so the table is never locked for long.
pub async fn delete_finished(db: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    delete_in_batches(db, &["done", "cancelled"], older_than).await
}

/// Deletes `dead` jobs finished more than `older_than` ago.
pub async fn purge_dead(db: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    delete_in_batches(db, &["dead"], older_than).await
}

async fn delete_in_batches(
    db: &PgPool,
    statuses: &[&str],
    older_than: Duration,
) -> Result<u64, sqlx::Error> {
    const BATCH: i64 = 5000;
    let mut total = 0;
    loop {
        let deleted = sqlx::query(
            "DELETE FROM fw.jobs WHERE id IN (
                 SELECT id FROM fw.jobs
                 WHERE status = ANY($1) AND finished_at < now() - make_interval(secs => $2)
                 LIMIT $3
             )",
        )
        .bind(statuses)
        .bind(older_than.as_secs_f64())
        .bind(BATCH)
        .execute(db)
        .await?
        .rows_affected();
        total += deleted;
        if deleted < BATCH as u64 {
            return Ok(total);
        }
    }
}

/// A row of `fw.jobs`, for the admin commands.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct JobRow {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub priority: i16,
    pub attempts: i32,
    pub max_attempts: i32,
    pub run_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub locked_by: Option<String>,
    pub last_error: Option<String>,
    pub unique_key: Option<String>,
    pub payload: serde_json::Value,
}

const JOB_COLUMNS: &str = "id, name, status, priority, attempts, max_attempts, run_at, \
     created_at, started_at, finished_at, locked_by, last_error, unique_key, payload";

/// Newest first.
pub async fn list(
    db: &PgPool,
    status: Option<JobStatus>,
    name: Option<&str>,
    limit: i64,
) -> Result<Vec<JobRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {JOB_COLUMNS} FROM fw.jobs
         WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR name = $2)
         ORDER BY id DESC LIMIT $3"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(status.map(JobStatus::as_str))
        .bind(name)
        .bind(limit)
        .fetch_all(db)
        .await
}

pub async fn get(db: &PgPool, id: i64) -> Result<Option<JobRow>, sqlx::Error> {
    let sql = format!("SELECT {JOB_COLUMNS} FROM fw.jobs WHERE id = $1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(db)
        .await
}

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("job {0} not found")]
    NotFound(i64),
    #[error("job {id} is {status}; expected {expected}")]
    WrongStatus {
        id: i64,
        status: String,
        expected: &'static str,
    },
    #[error("job {0} cannot be retried: an active job with the same name and unique key exists")]
    DuplicateActive(i64),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// `dead` or `cancelled` → `pending` with attempts reset. `last_error` is
/// kept for reference until the next run.
pub async fn retry(db: &PgPool, id: i64) -> Result<(), AdminError> {
    let result = sqlx::query(
        "UPDATE fw.jobs
         SET status = 'pending', attempts = 0, run_at = now(), finished_at = NULL
         WHERE id = $1 AND status IN ('dead', 'cancelled')",
    )
    .bind(id)
    .execute(db)
    .await;
    match result {
        Ok(r) if r.rows_affected() == 1 => Ok(()),
        Ok(_) => Err(status_error(db, id, "dead or cancelled").await),
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {
            Err(AdminError::DuplicateActive(id))
        }
        Err(e) => Err(e.into()),
    }
}

/// `pending` → `cancelled`. Running jobs cannot be cancelled.
pub async fn cancel(db: &PgPool, id: i64) -> Result<(), AdminError> {
    let result = sqlx::query(
        "UPDATE fw.jobs SET status = 'cancelled', finished_at = now()
         WHERE id = $1 AND status = 'pending'",
    )
    .bind(id)
    .execute(db)
    .await?;
    if result.rows_affected() == 1 {
        Ok(())
    } else {
        Err(status_error(db, id, "pending").await)
    }
}

async fn status_error(db: &PgPool, id: i64, expected: &'static str) -> AdminError {
    match sqlx::query_scalar::<_, String>("SELECT status FROM fw.jobs WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
    {
        Ok(Some(status)) => AdminError::WrongStatus {
            id,
            status,
            expected,
        },
        Ok(None) => AdminError::NotFound(id),
        Err(e) => AdminError::Database(e),
    }
}

fn truncate(error: &str) -> &str {
    if error.len() <= MAX_ERROR_LEN {
        error
    } else {
        &error[..error.floor_char_boundary(MAX_ERROR_LEN)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trip() {
        for s in ["pending", "running", "done", "dead", "cancelled"] {
            assert_eq!(s.parse::<JobStatus>().unwrap().as_str(), s);
        }
        assert!("failed".parse::<JobStatus>().is_err());
    }

    #[test]
    fn errors_are_truncated_on_char_boundary() {
        let long = "é".repeat(MAX_ERROR_LEN);
        let cut = truncate(&long);
        assert!(cut.len() <= MAX_ERROR_LEN);
        assert!(cut.chars().all(|c| c == 'é'));
        assert_eq!(truncate("short"), "short");
    }
}
