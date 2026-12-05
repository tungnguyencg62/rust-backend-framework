//! Jobs and schedules of the framework itself.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::JobsConfig;
use crate::handler::JobHandler;
use crate::job::{Job, JobContext, JobError};
use crate::schedule::Schedule;
use crate::store;

/// Deletes `done` and `cancelled` jobs older than `JOBS_RETENTION_DAYS`.
/// Runs every hour, so each run deletes a small amount.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct CleanupJobs;

impl Job for CleanupJobs {
    const NAME: &'static str = "fw.jobs.cleanup";
    /// Retention.
    type State = Duration;
    const MAX_ATTEMPTS: u32 = 3;
    const TIMEOUT: Duration = Duration::from_secs(600);
    /// After application jobs.
    const PRIORITY: i16 = 100;

    async fn run(self, retention: &Duration, ctx: &JobContext) -> Result<(), JobError> {
        let deleted = store::delete_finished(ctx.db(), *retention).await?;
        if deleted > 0 {
            tracing::info!(
                deleted,
                retention_days = retention.as_secs() / 86_400,
                "old finished jobs deleted"
            );
        }
        Ok(())
    }
}

/// Handlers registered under the source `fw`.
pub fn handlers(config: &JobsConfig) -> Vec<JobHandler> {
    vec![JobHandler::new::<CleanupJobs>(config.retention)]
}

pub fn schedules() -> Vec<Schedule> {
    vec![Schedule::every(
        "fw.jobs.cleanup",
        Duration::from_secs(3600),
        CleanupJobs,
    )]
}
