//! The [`Job`] trait, [`JobError`] and [`JobContext`].

use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use fw_kernel::BoxError;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::PgPool;

/// A unit of background work. The value itself is the payload, stored as
/// JSON in `fw.jobs`.
///
/// ```ignore
/// #[derive(Serialize, Deserialize)]
/// pub struct SendWelcomeEmail { pub user_id: Uuid }
///
/// impl Job for SendWelcomeEmail {
///     const NAME: &'static str = "users.send_welcome_email";
///     type State = UsersState;
///
///     async fn run(self, state: &UsersState, ctx: &JobContext) -> Result<(), JobError> {
///         state.mailer.send_welcome(self.user_id).await?;
///         Ok(())
///     }
/// }
/// ```
///
/// Jobs run **at least once** and may run twice (worker crash, timeout), so
/// `run` must be idempotent.
pub trait Job: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// Unique name, `<module>.<task>`. Stored with every job: renaming it
    /// strands jobs already queued under the old name.
    const NAME: &'static str;

    /// What `run` receives besides the payload, given when the handler is
    /// registered ([`JobHandler::new`](crate::JobHandler::new)). `()` if
    /// nothing is needed.
    type State: Clone + Send + Sync + 'static;

    /// Runs before the job is moved to `dead`, including the first one.
    const MAX_ATTEMPTS: u32 = 10;

    /// A run longer than this is cancelled and counts as a failed attempt.
    const TIMEOUT: Duration = Duration::from_secs(300);

    /// Lower runs first. Can be overridden per enqueue.
    const PRIORITY: i16 = 0;

    /// Delay before the next attempt after attempt number `attempt` (from 1)
    /// failed. The worker adds ±20% jitter.
    fn backoff(attempt: u32) -> Duration {
        default_backoff(attempt)
    }

    fn run(
        self,
        state: &Self::State,
        ctx: &JobContext,
    ) -> impl Future<Output = Result<(), JobError>> + Send;
}

/// `15 s × 2^(attempt − 1)`, at most one hour:
/// 15s, 30s, 1m, 2m, 4m, 8m, 16m, 32m, 1h, 1h...
pub fn default_backoff(attempt: u32) -> Duration {
    const BASE_SECS: u64 = 15;
    const MAX_SECS: u64 = 3600;
    let exponent = attempt.saturating_sub(1).min(20);
    Duration::from_secs((BASE_SECS << exponent).min(MAX_SECS))
}

/// Why a run failed, and what the worker should do about it.
///
/// `?` on any error type gives [`JobError::Retry`].
#[non_exhaustive]
pub enum JobError {
    /// Try again after [`Job::backoff`].
    Retry(BoxError),
    /// Try again after this exact delay, e.g. a `Retry-After` from an API.
    RetryAfter(Duration, BoxError),
    /// Cannot succeed (invalid data): move to `dead` at once.
    Permanent(BoxError),
}

impl JobError {
    pub fn retry(error: impl Into<BoxError>) -> Self {
        JobError::Retry(error.into())
    }

    pub fn retry_after(delay: Duration, error: impl Into<BoxError>) -> Self {
        JobError::RetryAfter(delay, error.into())
    }

    pub fn permanent(error: impl Into<BoxError>) -> Self {
        JobError::Permanent(error.into())
    }

    pub fn is_permanent(&self) -> bool {
        matches!(self, JobError::Permanent(_))
    }

    /// The error and its causes, joined with `: `.
    pub fn describe(&self) -> String {
        let source: &(dyn std::error::Error + 'static) = match self {
            JobError::Retry(e) | JobError::RetryAfter(_, e) | JobError::Permanent(e) => e.as_ref(),
        };
        let mut parts = vec![source.to_string()];
        let mut current = source.source();
        while let Some(e) = current {
            parts.push(e.to_string());
            current = e.source();
        }
        parts.join(": ")
    }
}

impl<E> From<E> for JobError
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(error: E) -> Self {
        JobError::Retry(Box::new(error))
    }
}

impl fmt::Debug for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            JobError::Retry(_) => "Retry",
            JobError::RetryAfter(_, _) => "RetryAfter",
            JobError::Permanent(_) => "Permanent",
        };
        write!(f, "JobError::{kind}({})", self.describe())
    }
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe())
    }
}

/// Information about the current run, passed to [`Job::run`].
#[derive(Debug, Clone)]
pub struct JobContext {
    pub(crate) id: i64,
    pub(crate) attempt: u32,
    pub(crate) max_attempts: u32,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) claimed_at: DateTime<Utc>,
    pub(crate) db: PgPool,
}

impl JobContext {
    pub fn id(&self) -> i64 {
        self.id
    }

    /// Current attempt, from 1.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    pub fn is_last_attempt(&self) -> bool {
        self.attempt >= self.max_attempts
    }

    /// When the job was enqueued, by the database clock.
    pub fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    /// Time between enqueue and the start of this run, both measured by the
    /// database clock, so host clock skew does not affect it.
    pub fn age(&self) -> Duration {
        (self.claimed_at - self.created_at)
            .to_std()
            .unwrap_or(Duration::ZERO)
    }

    /// The worker's pool.
    pub fn db(&self) -> &PgPool {
        &self.db
    }

    /// To enqueue follow-up jobs.
    pub fn jobs(&self) -> crate::Jobs {
        crate::Jobs::new(self.db.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_one_hour() {
        let secs: Vec<u64> = (1..=11).map(|a| default_backoff(a).as_secs()).collect();
        assert_eq!(
            secs,
            [15, 30, 60, 120, 240, 480, 960, 1920, 3600, 3600, 3600]
        );
        assert_eq!(default_backoff(0).as_secs(), 15);
        assert_eq!(default_backoff(u32::MAX).as_secs(), 3600);
    }

    #[test]
    fn question_mark_gives_retry_with_causes() {
        fn fails() -> Result<(), JobError> {
            let io = std::io::Error::other("disk full");
            Err(io)?
        }
        let err = fails().unwrap_err();
        assert!(matches!(err, JobError::Retry(_)));
        assert_eq!(err.describe(), "disk full");
        assert!(JobError::permanent("bad payload").is_permanent());
    }
}
