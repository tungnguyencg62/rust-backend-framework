//! The worker: claims ready jobs, runs them with bounded concurrency and
//! records the outcome.
//!
//! ```text
//! loop:
//!   every 15 s: reap jobs whose lease expired (their worker died)
//!   claim as many jobs as there are free slots, spawn one task per job
//!   claimed a full batch and slots remain → claim again at once
//!   no slot free → wait until a job finishes
//!   otherwise     → wait JOBS_POLL_INTERVAL_MS
//! on shutdown:
//!   stop claiming, wait for running jobs up to the grace period,
//!   cancel the rest and give them back (pending, attempt not counted)
//! ```
//!
//! Each job runs in its own task under `tokio::time::timeout(Job::TIMEOUT)`;
//! a panic is caught and counts as a retryable failure.

use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::PgPool;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::{AbortHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use uuid::Uuid;

use crate::config::JobsConfig;
use crate::handler::{JobHandler, Registry};
use crate::job::{JobContext, JobError};
use crate::store::{self, ClaimedJob, FailOutcome, Retry};

const QUEUE: &str = "default";
const REAP_INTERVAL: Duration = Duration::from_secs(15);
const MAX_ERROR_BACKOFF: Duration = Duration::from_secs(10);

pub struct Worker {
    db: PgPool,
    registry: Arc<Registry>,
    config: JobsConfig,
    id: String,
}

impl Worker {
    pub fn new(db: PgPool, registry: Arc<Registry>, config: JobsConfig) -> Self {
        let id = format!("{}-{}", std::process::id(), Uuid::now_v7());
        Self {
            db,
            registry,
            config,
            id,
        }
    }

    /// Stored in `fw.jobs.locked_by` for the jobs this worker holds.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Runs until `shutdown` is cancelled, then waits up to `grace` for the
    /// running jobs.
    pub async fn run(self, shutdown: CancellationToken, grace: Duration) {
        let names = self.registry.names();
        if names.is_empty() {
            shutdown.cancelled().await;
            return;
        }
        let leases: Vec<Duration> = names
            .iter()
            .filter_map(|n| self.registry.get(n).map(JobHandler::lease))
            .collect();
        tracing::info!(
            worker = %self.id,
            concurrency = self.config.concurrency,
            jobs = ?names,
            "job worker started"
        );

        let slots = Arc::new(Semaphore::new(self.config.concurrency));
        let finished = Arc::new(Notify::new());
        let mut tasks = JoinSet::new();
        let mut next_reap = Instant::now();
        let mut errors: u32 = 0;

        while !shutdown.is_cancelled() {
            while let Some(result) = tasks.try_join_next() {
                if let Err(e) = result
                    && e.is_panic()
                {
                    tracing::error!("job supervisor task panicked");
                }
            }

            if Instant::now() >= next_reap {
                self.reap().await;
                next_reap = Instant::now() + REAP_INTERVAL;
            }

            let free = slots.available_permits();
            let mut full_batch = false;
            if free > 0 {
                match store::claim(&self.db, QUEUE, &names, &leases, free as i64, &self.id).await {
                    Ok(claimed) => {
                        errors = 0;
                        full_batch = claimed.len() == free;
                        for job in claimed {
                            let Some(handler) = self.registry.get(&job.name).cloned() else {
                                continue;
                            };
                            let Ok(permit) = slots.clone().try_acquire_owned() else {
                                continue;
                            };
                            tasks.spawn(supervise(
                                self.db.clone(),
                                self.id.clone(),
                                handler,
                                job,
                                permit,
                                finished.clone(),
                            ));
                        }
                    }
                    Err(e) => {
                        errors = errors.saturating_add(1);
                        let delay = error_backoff(self.config.poll_interval, errors);
                        tracing::warn!(error = %e, retry_in_ms = delay.as_millis() as u64,
                            "cannot claim jobs");
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {}
                            () = shutdown.cancelled() => {}
                        }
                        continue;
                    }
                }
            }

            if full_batch && slots.available_permits() > 0 {
                continue;
            }
            let until_reap = next_reap.saturating_duration_since(Instant::now());
            if slots.available_permits() == 0 {
                tokio::select! {
                    () = finished.notified() => {}
                    () = tokio::time::sleep(until_reap) => {}
                    () = shutdown.cancelled() => {}
                }
            } else {
                tokio::select! {
                    () = tokio::time::sleep(self.config.poll_interval.min(until_reap)) => {}
                    () = shutdown.cancelled() => {}
                }
            }
        }

        self.drain(tasks, grace).await;
    }

    async fn reap(&self) {
        match store::reap_expired(&self.db).await {
            Ok(reaped) => {
                for job in reaped {
                    tracing::warn!(job_id = job.id, name = %job.name, status = %job.status,
                        "job lease expired, its worker stopped or stalled");
                }
            }
            Err(e) => tracing::warn!(error = %e, "cannot reap expired jobs"),
        }
    }

    async fn drain(&self, mut tasks: JoinSet<()>, grace: Duration) {
        let running = tasks.len();
        if running > 0 {
            tracing::info!(
                running,
                grace_secs = grace.as_secs(),
                "waiting for running jobs"
            );
            let all_done = async { while tasks.join_next().await.is_some() {} };
            if tokio::time::timeout(grace, all_done).await.is_err() {
                tracing::warn!(
                    unfinished = tasks.len(),
                    "grace period over, cancelling unfinished jobs"
                );
                tasks.shutdown().await;
            }
        }
        match store::release(&self.db, &self.id).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(released = n, "unfinished jobs returned to the queue"),
            Err(e) => tracing::warn!(error = %e,
                "cannot release unfinished jobs; they run again when their lease expires"),
        }
        tracing::info!(worker = %self.id, "job worker stopped");
    }
}

fn error_backoff(base: Duration, errors: u32) -> Duration {
    let factor = 1u32 << errors.saturating_sub(1).min(5);
    (base * factor).min(MAX_ERROR_BACKOFF)
}

/// Aborts the job task when the supervisor is dropped (shutdown).
struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn supervise(
    db: PgPool,
    worker: String,
    handler: JobHandler,
    job: ClaimedJob,
    permit: OwnedSemaphorePermit,
    finished: Arc<Notify>,
) {
    let span =
        tracing::info_span!("job", job_id = job.id, name = %job.name, attempt = job.attempts);
    async move {
        let ctx = JobContext {
            id: job.id,
            attempt: job.attempts.max(1) as u32,
            max_attempts: job.max_attempts.max(1) as u32,
            created_at: job.created_at,
            claimed_at: job.claimed_at,
            db: db.clone(),
        };
        let started = Instant::now();
        let run = tokio::spawn(
            handler
                .call(job.payload, ctx)
                .instrument(tracing::Span::current()),
        );
        let _abort = AbortOnDrop(run.abort_handle());

        let result = match tokio::time::timeout(handler.timeout(), run).await {
            Ok(Ok(result)) => result,
            Ok(Err(e)) if e.is_panic() => Err(JobError::retry(format!(
                "job panicked: {}",
                panic_message(e.into_panic())
            ))),
            Ok(Err(_)) => Err(JobError::retry("job task was cancelled")),
            Err(_) => Err(JobError::retry(format!(
                "timed out after {}s",
                handler.timeout().as_secs()
            ))),
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        record(
            &db,
            &worker,
            &handler,
            &job.name,
            job.id,
            job.attempts,
            result,
            elapsed_ms,
        )
        .await;
        drop(permit);
        finished.notify_one();
    }
    .instrument(span)
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn record(
    db: &PgPool,
    worker: &str,
    handler: &JobHandler,
    name: &str,
    id: i64,
    attempt: i32,
    result: Result<(), JobError>,
    elapsed_ms: u64,
) {
    match result {
        Ok(()) => match store::mark_done(db, id, worker, attempt).await {
            Ok(true) => tracing::debug!(elapsed_ms, "job done"),
            Ok(false) => {
                tracing::warn!(elapsed_ms, "job finished after its lease was taken over")
            }
            Err(e) => tracing::error!(error = %e, "job done but its status could not be saved"),
        },
        Err(err) => {
            let retry = match &err {
                JobError::Permanent(_) => Retry::Never,
                JobError::RetryAfter(delay, _) => Retry::After(*delay),
                JobError::Retry(_) => Retry::Backoff(handler.backoff(attempt.max(1) as u32)),
            };
            let error = err.describe();
            match store::mark_failed(db, id, worker, attempt, &error, retry).await {
                Ok(FailOutcome::Retrying { at }) => {
                    tracing::warn!(elapsed_ms, error, retry_at = %at, "job failed, will retry");
                }
                Ok(FailOutcome::Dead) => {
                    tracing::error!(elapsed_ms, error, job = name, "job failed and is now dead");
                }
                Ok(FailOutcome::Stale) => {
                    tracing::warn!(error, "job failed after its lease was taken over");
                }
                Err(e) => tracing::error!(error = %e, job_error = error,
                    "job failed and its status could not be saved"),
            }
        }
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_error_backoff_grows_to_ten_seconds() {
        let base = Duration::from_millis(500);
        let ms: Vec<u128> = (1..=7)
            .map(|n| error_backoff(base, n).as_millis())
            .collect();
        assert_eq!(ms, [500, 1000, 2000, 4000, 8000, 10000, 10000]);
    }
}
