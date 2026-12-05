//! Recurring jobs.
//!
//! ```ignore
//! fn schedules(&self) -> Vec<Schedule> {
//!     vec![
//!         Schedule::cron("users.cleanup", "0 3 * * *", CleanupJob),         // 03:00 UTC daily
//!         Schedule::every("users.sync", Duration::from_secs(30), SyncJob),
//!         Schedule::cron("reports.daily", "0 1 * * *", ReportJob).allow_overlap().catch_up(),
//!     ]
//! }
//! ```
//!
//! - Standard 5-field cron (`minute hour day month weekday`), **UTC only**.
//!   `every` ticks are multiples of the interval since the Unix epoch, so all
//!   instances agree on them.
//! - **One job per tick** across instances: the instance that advances
//!   `fw.cron_state.last_tick` (only if it is older than the tick) enqueues the
//!   job, in the same transaction.
//! - **Previous run still active**: the tick is skipped (the job carries the
//!   unique key `schedule:<name>`), unless [`Schedule::allow_overlap`].
//! - **Ticks missed while every instance was down**: skipped, unless
//!   [`Schedule::catch_up`], which runs the latest missed tick once at
//!   startup. A schedule seen for the first time never catches up.
//! - The current time is read from PostgreSQL, so skewed host clocks do not
//!   shift the schedule.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;

use crate::enqueue::{self, Enqueue};
use crate::handler::{FRAMEWORK_PREFIX, FRAMEWORK_SOURCE, Registry, validate_name};
use crate::job::Job;

/// Longest sleep between two clock reads, to follow clock changes.
const MAX_SLEEP: Duration = Duration::from_secs(60);
const MIN_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
enum When {
    Cron(String),
    Every(Duration),
}

/// A recurring job, declared by a module in `Module::schedules`.
#[derive(Debug, Clone)]
pub struct Schedule {
    name: &'static str,
    when: When,
    job_name: &'static str,
    payload: Result<serde_json::Value, String>,
    priority: i16,
    max_attempts: u32,
    allow_overlap: bool,
    catch_up: bool,
}

impl Schedule {
    /// `pattern` is checked at startup; an invalid one stops the application.
    pub fn cron<J: Job>(name: &'static str, pattern: &str, job: J) -> Self {
        Self::new(name, When::Cron(pattern.to_string()), job)
    }

    /// At least one second.
    pub fn every<J: Job>(name: &'static str, interval: Duration, job: J) -> Self {
        Self::new(name, When::Every(interval), job)
    }

    fn new<J: Job>(name: &'static str, when: When, job: J) -> Self {
        Self {
            name,
            when,
            job_name: J::NAME,
            payload: serde_json::to_value(&job).map_err(|e| e.to_string()),
            priority: J::PRIORITY,
            max_attempts: J::MAX_ATTEMPTS,
            allow_overlap: false,
            catch_up: false,
        }
    }

    /// Enqueue on every tick even if the previous run is still pending or
    /// running.
    pub fn allow_overlap(mut self) -> Self {
        self.allow_overlap = true;
        self
    }

    /// At startup, run once for the latest tick missed while the
    /// application was down.
    pub fn catch_up(mut self) -> Self {
        self.catch_up = true;
        self
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ScheduleError {
    #[error("schedule name '{name}' of '{source_name}' is invalid: {reason}")]
    InvalidName {
        source_name: String,
        name: String,
        reason: &'static str,
    },
    #[error("schedule name '{name}' of '{source_name}' uses the reserved prefix 'fw.'")]
    ReservedPrefix { source_name: String, name: String },
    #[error("schedule '{0}' is declared more than once")]
    Duplicate(String),
    #[error("schedule '{name}': invalid cron pattern '{pattern}': {reason}")]
    InvalidCron {
        name: String,
        pattern: String,
        reason: String,
    },
    #[error("schedule '{0}': interval must be at least one second")]
    InvalidInterval(String),
    #[error("schedule '{schedule}' uses job '{job}', which no module registers")]
    UnknownJob { schedule: String, job: String },
    #[error("schedule '{name}': cannot serialize job payload: {reason}")]
    Payload { name: String, reason: String },
}

#[derive(Debug, Clone)]
enum Timing {
    Cron(Box<Cron>),
    Every(i64),
}

impl Timing {
    /// First tick strictly after `t`.
    fn next_after(&self, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Timing::Cron(cron) => cron.find_next_occurrence(&t, false).ok(),
            Timing::Every(ms) => {
                let next = (t.timestamp_millis().div_euclid(*ms) + 1) * ms;
                DateTime::from_timestamp_millis(next)
            }
        }
    }

    /// Latest tick at or before `t`.
    fn latest_until(&self, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Timing::Cron(cron) => cron.find_previous_occurrence(&t, true).ok(),
            Timing::Every(ms) => {
                DateTime::from_timestamp_millis(t.timestamp_millis().div_euclid(*ms) * ms)
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    schedule: Schedule,
    payload: serde_json::Value,
    timing: Timing,
}

fn parse_cron(pattern: &str) -> Result<Cron, String> {
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .build()
        .parse(pattern)
        .map_err(|e| e.to_string())
}

/// Validated schedules of the application.
#[derive(Debug, Clone, Default)]
pub struct Schedules {
    entries: Vec<Entry>,
}

impl Schedules {
    /// `schedules` are `(source, schedule)` pairs; every job they use must be
    /// in `registry`.
    pub fn new<'a>(
        schedules: impl IntoIterator<Item = (&'a str, Schedule)>,
        registry: &Registry,
    ) -> Result<Self, ScheduleError> {
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        for (source, schedule) in schedules {
            let name = schedule.name;
            if let Err(reason) = validate_name(name) {
                return Err(ScheduleError::InvalidName {
                    source_name: source.to_string(),
                    name: name.to_string(),
                    reason,
                });
            }
            if source != FRAMEWORK_SOURCE && name.starts_with(FRAMEWORK_PREFIX) {
                return Err(ScheduleError::ReservedPrefix {
                    source_name: source.to_string(),
                    name: name.to_string(),
                });
            }
            if !seen.insert(name) {
                return Err(ScheduleError::Duplicate(name.to_string()));
            }
            if !registry.contains(schedule.job_name) {
                return Err(ScheduleError::UnknownJob {
                    schedule: name.to_string(),
                    job: schedule.job_name.to_string(),
                });
            }
            let payload = schedule
                .payload
                .clone()
                .map_err(|reason| ScheduleError::Payload {
                    name: name.to_string(),
                    reason,
                })?;
            let timing = match &schedule.when {
                When::Cron(pattern) => {
                    Timing::Cron(Box::new(parse_cron(pattern).map_err(|reason| {
                        ScheduleError::InvalidCron {
                            name: name.to_string(),
                            pattern: pattern.clone(),
                            reason,
                        }
                    })?))
                }
                When::Every(interval) if *interval >= MIN_INTERVAL => {
                    Timing::Every(interval.as_millis() as i64)
                }
                When::Every(_) => return Err(ScheduleError::InvalidInterval(name.to_string())),
            };
            entries.push(Entry {
                schedule,
                payload,
                timing,
            });
        }
        Ok(Self { entries })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Enqueues the jobs of [`Schedules`] on time. Runs in every process that
/// runs a worker; `fw.cron_state` makes sure each tick fires once.
pub struct Scheduler {
    db: PgPool,
    schedules: Schedules,
}

impl Scheduler {
    pub fn new(db: PgPool, schedules: Schedules) -> Self {
        Self { db, schedules }
    }

    pub async fn run(self, shutdown: CancellationToken) {
        if self.schedules.is_empty() {
            return;
        }
        let now = match self.wait_for_db_now(&shutdown).await {
            Some(now) => now,
            None => return,
        };

        let mut next: Vec<Option<DateTime<Utc>>> = Vec::with_capacity(self.schedules.len());
        for entry in &self.schedules.entries {
            if entry.schedule.catch_up
                && let Some(latest) = entry.timing.latest_until(now)
            {
                self.catch_up(entry, latest).await;
            }
            let tick = entry.timing.next_after(now);
            tracing::info!(schedule = entry.schedule.name, job = entry.schedule.job_name,
                next = ?tick, "schedule active");
            next.push(tick);
        }

        loop {
            let now = match db_now(&self.db).await {
                Ok(now) => now,
                Err(e) => {
                    tracing::warn!(error = %e, "scheduler cannot read the database clock");
                    if sleep_or_shutdown(Duration::from_secs(5), &shutdown).await {
                        return;
                    }
                    continue;
                }
            };

            for (entry, tick) in self.schedules.entries.iter().zip(next.iter_mut()) {
                if let Some(due) = *tick
                    && due <= now
                {
                    self.fire(entry, due).await;
                    // Ticks missed meanwhile are skipped.
                    *tick = entry.timing.next_after(now);
                }
            }

            let sleep = next
                .iter()
                .flatten()
                .map(|t| (*t - now).to_std().unwrap_or(Duration::ZERO))
                .min()
                .unwrap_or(MAX_SLEEP)
                .min(MAX_SLEEP);
            if sleep_or_shutdown(sleep, &shutdown).await {
                return;
            }
        }
    }

    async fn wait_for_db_now(&self, shutdown: &CancellationToken) -> Option<DateTime<Utc>> {
        loop {
            match db_now(&self.db).await {
                Ok(now) => return Some(now),
                Err(e) => {
                    tracing::warn!(error = %e, "scheduler cannot read the database clock");
                    if sleep_or_shutdown(Duration::from_secs(5), shutdown).await {
                        return None;
                    }
                }
            }
        }
    }

    /// Runs `latest` once if a tick after the stored one was missed.
    async fn catch_up(&self, entry: &Entry, latest: DateTime<Utc>) {
        let name = entry.schedule.name;
        let stored: Result<Option<DateTime<Utc>>, sqlx::Error> =
            sqlx::query_scalar("SELECT last_tick FROM fw.cron_state WHERE name = $1")
                .bind(name)
                .fetch_optional(&self.db)
                .await;
        match stored {
            Ok(Some(last)) if last < latest => {
                tracing::info!(schedule = name, missed = %latest, "catching up a missed tick");
                self.fire(entry, latest).await;
            }
            Ok(Some(_)) => {}
            Ok(None) => {
                // First time this schedule is seen: remember the tick, run nothing.
                let result = sqlx::query(
                    "INSERT INTO fw.cron_state (name, last_tick) VALUES ($1, $2)
                     ON CONFLICT (name) DO NOTHING",
                )
                .bind(name)
                .bind(latest)
                .execute(&self.db)
                .await;
                if let Err(e) = result {
                    tracing::warn!(schedule = name, error = %e, "cannot record schedule state");
                }
            }
            Err(e) => tracing::warn!(schedule = name, error = %e, "cannot read schedule state"),
        }
    }

    async fn fire(&self, entry: &Entry, tick: DateTime<Utc>) {
        let name = entry.schedule.name;
        match self.try_fire(entry, tick).await {
            Ok(Fired::Enqueued(id)) => {
                tracing::debug!(schedule = name, %tick, job_id = id, "scheduled job enqueued")
            }
            Ok(Fired::StillActive(id)) => tracing::info!(schedule = name, %tick, job_id = id,
                "previous run still active, tick skipped"),
            Ok(Fired::OtherInstance) => {}
            Err(e) => tracing::warn!(schedule = name, %tick, error = %e,
                "cannot enqueue scheduled job"),
        }
    }

    async fn try_fire(&self, entry: &Entry, tick: DateTime<Utc>) -> Result<Fired, FireError> {
        let schedule = &entry.schedule;
        let mut tx = self.db.begin().await?;
        let claimed: Option<String> = sqlx::query_scalar(
            "INSERT INTO fw.cron_state (name, last_tick) VALUES ($1, $2)
             ON CONFLICT (name) DO UPDATE SET last_tick = EXCLUDED.last_tick
                 WHERE fw.cron_state.last_tick < EXCLUDED.last_tick
             RETURNING name",
        )
        .bind(schedule.name)
        .bind(tick)
        .fetch_optional(&mut *tx)
        .await?;
        if claimed.is_none() {
            tx.commit().await?;
            return Ok(Fired::OtherInstance);
        }

        let mut options = Enqueue::new();
        if !schedule.allow_overlap {
            options = options.unique_key(format!("schedule:{}", schedule.name));
        }
        let enqueued = enqueue::insert(
            &mut tx,
            schedule.job_name,
            entry.payload.clone(),
            schedule.priority,
            schedule.max_attempts,
            options,
        )
        .await?;
        tx.commit().await?;
        Ok(if enqueued.duplicate {
            Fired::StillActive(enqueued.id)
        } else {
            Fired::Enqueued(enqueued.id)
        })
    }
}

enum Fired {
    Enqueued(i64),
    StillActive(i64),
    OtherInstance,
}

#[derive(Debug, thiserror::Error)]
enum FireError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Enqueue(#[from] enqueue::EnqueueError),
}

async fn db_now(db: &PgPool) -> Result<DateTime<Utc>, sqlx::Error> {
    sqlx::query_scalar("SELECT now()").fetch_one(db).await
}

/// `true` if shutdown was requested.
async fn sleep_or_shutdown(duration: Duration, shutdown: &CancellationToken) -> bool {
    // Wake a little after the tick so the database clock has reached it.
    let duration = duration + Duration::from_millis(20);
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        () = shutdown.cancelled() => true,
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::handler::JobHandler;
    use crate::job::{JobContext, JobError};

    #[derive(Serialize, Deserialize)]
    struct Tick;

    impl Job for Tick {
        const NAME: &'static str = "test.tick";
        type State = ();

        async fn run(self, _: &(), _: &JobContext) -> Result<(), JobError> {
            Ok(())
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn registry() -> Registry {
        Registry::new([("test", JobHandler::new::<Tick>(()))]).unwrap()
    }

    #[test]
    fn cron_ticks_in_utc() {
        let timing = Timing::Cron(Box::new(parse_cron("0 3 * * *").unwrap()));
        assert_eq!(
            timing.next_after(at("2027-01-01T02:59:59Z")),
            Some(at("2027-01-01T03:00:00Z"))
        );
        assert_eq!(
            timing.next_after(at("2027-01-01T03:00:00Z")),
            Some(at("2027-01-02T03:00:00Z"))
        );
        assert_eq!(
            timing.latest_until(at("2027-01-01T03:00:00Z")),
            Some(at("2027-01-01T03:00:00Z"))
        );
        assert_eq!(
            timing.latest_until(at("2027-01-01T02:00:00Z")),
            Some(at("2026-12-31T03:00:00Z"))
        );
    }

    #[test]
    fn every_ticks_are_aligned_to_the_epoch() {
        let timing = Timing::Every(30_000);
        assert_eq!(
            timing.next_after(at("2027-01-01T00:00:10Z")),
            Some(at("2027-01-01T00:00:30Z"))
        );
        assert_eq!(
            timing.latest_until(at("2027-01-01T00:00:59Z")),
            Some(at("2027-01-01T00:00:30Z"))
        );
    }

    #[test]
    fn only_five_field_patterns() {
        assert!(parse_cron("*/5 * * * *").is_ok());
        assert!(parse_cron("0 0 3 * * *").is_err(), "seconds field");
        assert!(parse_cron("0 3 * *").is_err());
        assert!(parse_cron("61 * * * *").is_err());
    }

    #[test]
    fn schedules_are_validated() {
        let reg = registry();
        let ok = Schedule::every("test.every", Duration::from_secs(5), Tick);
        assert!(Schedules::new([("test", ok.clone())], &reg).is_ok());
        assert_eq!(
            Schedules::new([("test", ok.clone()), ("test", ok)], &reg).unwrap_err(),
            ScheduleError::Duplicate("test.every".into())
        );
        let bad = Schedule::cron("test.bad", "not a cron", Tick);
        assert!(matches!(
            Schedules::new([("test", bad)], &reg),
            Err(ScheduleError::InvalidCron { .. })
        ));
        let fast = Schedule::every("test.fast", Duration::from_millis(100), Tick);
        assert!(matches!(
            Schedules::new([("test", fast)], &reg),
            Err(ScheduleError::InvalidInterval(_))
        ));
        let unknown = Schedule::every("test.x", Duration::from_secs(5), Tick);
        assert!(matches!(
            Schedules::new([("test", unknown)], &Registry::default()),
            Err(ScheduleError::UnknownJob { .. })
        ));
    }
}
