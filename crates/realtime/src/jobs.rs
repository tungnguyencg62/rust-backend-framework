//! Background jobs of the realtime crate: the publish outbox and
//! disconnections. Always registered, so jobs left in the queue after
//! realtime was turned off still finish.

use std::time::Duration;

use fw_jobs::{Job, JobContext, JobError, JobHandler};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::client::CentrifugoError;
use crate::realtime::Realtime;

/// 1s, 2s, 4s, then 8s.
fn short_backoff(attempt: u32) -> Duration {
    Duration::from_secs(1 << attempt.saturating_sub(1).min(3))
}

/// Upper bound for [`publish_attempts`], whatever the TTL.
const MAX_PUBLISH_ATTEMPTS: u32 = 1_000;

/// Attempts for a publish job, so that the last one starts after `event_ttl`
/// even when the worker's jitter shortens every wait by 20%. Temporary
/// Centrifugo failures then end with the event expiring (dropped after
/// `REALTIME_EVENT_TTL_SECS`), never with the job dead before that.
pub(crate) fn publish_attempts(event_ttl: Duration) -> u32 {
    let mut waited = Duration::ZERO;
    let mut attempt = 1;
    while waited <= event_ttl && attempt < MAX_PUBLISH_ATTEMPTS {
        // Shortest wait after `attempt`: backoff × 0.8.
        waited += short_backoff(attempt) * 4 / 5;
        attempt += 1;
    }
    attempt
}

fn job_error(e: CentrifugoError) -> JobError {
    if e.is_temporary() {
        JobError::retry(e)
    } else {
        JobError::permanent(e)
    }
}

/// Outbox of `Realtime::publish`. The envelope's `ts` is the job's creation
/// time (database clock); `id` is also the Centrifugo idempotency key.
/// `MAX_ATTEMPTS` is a fallback: `Realtime` enqueues with
/// [`publish_attempts`] of the configured event TTL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishJob {
    pub id: Uuid,
    pub channels: Vec<String>,
    pub event: String,
    pub data: serde_json::Value,
}

impl Job for PublishJob {
    const NAME: &'static str = "fw.realtime.publish";
    type State = Realtime;
    const MAX_ATTEMPTS: u32 = 13;
    const TIMEOUT: Duration = Duration::from_secs(30);
    const PRIORITY: i16 = -5;

    fn backoff(attempt: u32) -> Duration {
        short_backoff(attempt)
    }

    async fn run(self, realtime: &Realtime, ctx: &JobContext) -> Result<(), JobError> {
        let (Some(client), Some(config)) = (realtime.client(), realtime.config()) else {
            tracing::debug!(event = %self.event, "realtime disabled, event dropped");
            return Ok(());
        };
        if ctx.age() > config.event_ttl {
            tracing::warn!(event = %self.event, channels = ?self.channels,
                age_secs = ctx.age().as_secs(), "realtime event expired before delivery, dropped");
            return Ok(());
        }

        let envelope = serde_json::json!({
            "id": self.id,
            "event": self.event,
            "ts": ctx.created_at(),
            "data": self.data,
        });
        let key = self.id.to_string();

        if let [channel] = self.channels.as_slice() {
            return client
                .publish(channel, &envelope, Some(&key))
                .await
                .map_err(job_error);
        }

        let results = client
            .broadcast(&self.channels, &envelope, Some(&key))
            .await
            .map_err(job_error)?;
        let mut retry = None;
        let mut failed = 0;
        for (channel, result) in self.channels.iter().zip(results) {
            if let Err(e) = result {
                if e.is_temporary() {
                    retry = Some(e);
                } else {
                    failed += 1;
                    tracing::warn!(%channel, error = %e, "realtime event rejected for channel");
                }
            }
        }
        match retry {
            // The idempotency key keeps channels that already received it
            // from getting it twice.
            Some(e) => Err(JobError::retry(e)),
            None if failed == self.channels.len() => Err(JobError::permanent(
                "realtime event rejected for every channel",
            )),
            None => Ok(()),
        }
    }
}

/// Closes every Centrifugo connection of a user (logout, ban).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisconnectJob {
    pub user_id: Uuid,
    pub code: u32,
    pub reason: String,
}

impl Job for DisconnectJob {
    const NAME: &'static str = "fw.realtime.disconnect";
    type State = Realtime;
    const MAX_ATTEMPTS: u32 = 10;
    const TIMEOUT: Duration = Duration::from_secs(30);
    const PRIORITY: i16 = -10;

    fn backoff(attempt: u32) -> Duration {
        short_backoff(attempt)
    }

    async fn run(self, realtime: &Realtime, _ctx: &JobContext) -> Result<(), JobError> {
        let Some(client) = realtime.client() else {
            return Ok(());
        };
        client
            .disconnect(&self.user_id.to_string(), self.code, &self.reason)
            .await
            .map_err(job_error)?;
        tracing::info!(user_id = %self.user_id, code = self.code, reason = %self.reason,
            "realtime connections closed");
        Ok(())
    }
}

/// Handlers registered under the framework source.
pub fn handlers(realtime: &Realtime) -> Vec<JobHandler> {
    vec![
        JobHandler::new::<PublishJob>(realtime.clone()),
        JobHandler::new::<DisconnectJob>(realtime.clone()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_short() {
        let secs: Vec<u64> = (1..=6).map(|a| short_backoff(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 8, 8]);
    }

    /// Shortest total wait before the last attempt, with −20% jitter.
    fn shortest_wait(attempts: u32) -> Duration {
        (1..attempts).map(|a| short_backoff(a) * 4 / 5).sum()
    }

    #[test]
    fn publish_attempts_outlive_the_event_ttl() {
        let ttl = Duration::from_secs(60);
        let n = publish_attempts(ttl);
        assert_eq!(n, 13);
        assert_eq!(n, PublishJob::MAX_ATTEMPTS);
        // The last attempt always starts after the TTL, the one before may not.
        assert!(shortest_wait(n) > ttl);
        assert!(shortest_wait(n - 1) <= ttl);

        assert_eq!(publish_attempts(Duration::from_secs(1)), 3);
        let long = Duration::from_secs(300);
        assert!(shortest_wait(publish_attempts(long)) > long);
        assert_eq!(
            publish_attempts(Duration::from_secs(86_400 * 365)),
            MAX_PUBLISH_ATTEMPTS
        );
    }
}
