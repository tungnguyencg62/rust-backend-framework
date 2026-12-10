//! Background jobs of the push crate: the send outbox and the daily cleanup.
//! Always registered, so jobs left in the queue after push was turned off
//! still finish.

use std::time::Duration;

use chrono::{DateTime, Utc};
use fw_jobs::{Enqueue, Job, JobContext, JobError, JobHandler, Schedule, default_backoff};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::fcm::{FailureKind, Outgoing, SendError};
use crate::message::PushMessage;
use crate::push::Push;
use crate::store;

/// Outbox of [`Push::send`]: one message to every device of one user.
///
/// When some devices fail temporarily, the job finishes and enqueues a
/// continuation for those devices only, so devices that already got the
/// message do not get it again. Each continuation keeps the message id (the
/// collapse key) and the original creation time (for the TTL).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendPush {
    pub id: Uuid,
    pub user_id: Uuid,
    pub message: PushMessage,
    /// `None`: every device of the user, read when the job runs.
    #[serde(default)]
    pub tokens: Option<Vec<String>>,
    /// Creation time of the first job; `None` for the first job itself.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// Number of continuations before this one.
    #[serde(default)]
    pub round: u32,
}

impl SendPush {
    pub(crate) fn first(user_id: Uuid, message: PushMessage) -> Self {
        Self {
            id: Uuid::now_v7(),
            user_id,
            message,
            tokens: None,
            created_at: None,
            round: 0,
        }
    }
}

/// Shortened token for logs: tokens are credentials of a device.
fn short(token: &str) -> &str {
    &token[..token.floor_char_boundary(12)]
}

#[derive(Default)]
struct Outcome {
    sent: usize,
    dead: Vec<String>,
    retry: Vec<String>,
    retry_after: Option<Duration>,
    last_retry_error: Option<SendError>,
}

impl Job for SendPush {
    const NAME: &'static str = "fw.push.send";
    type State = Push;
    /// The TTL check normally ends retries first.
    const MAX_ATTEMPTS: u32 = 40;
    const TIMEOUT: Duration = Duration::from_secs(300);
    const PRIORITY: i16 = -5;

    async fn run(self, push: &Push, ctx: &JobContext) -> Result<(), JobError> {
        let Some(enabled) = push.enabled() else {
            tracing::debug!(
                category = self.message.category(),
                "push disabled, message dropped"
            );
            return Ok(());
        };
        let created_at = self.created_at.unwrap_or_else(|| ctx.created_at());
        // Age on the database clock: this job's age plus how long before it
        // the first job was created.
        let age = ctx.age() + (ctx.created_at() - created_at).to_std().unwrap_or_default();
        if age > enabled.config.ttl {
            tracing::warn!(user_id = %self.user_id, category = self.message.category(),
                age_secs = age.as_secs(), "push expired before delivery, dropped");
            return Ok(());
        }

        let tokens = match &self.tokens {
            Some(tokens) => tokens.clone(),
            None => store::tokens(ctx.db(), self.user_id).await?,
        };
        if tokens.is_empty() {
            tracing::debug!(user_id = %self.user_id, "no push device for the user");
            return Ok(());
        }

        let ttl = enabled
            .config
            .ttl
            .saturating_sub(age)
            .max(Duration::from_secs(1));
        let outgoing = Outgoing {
            id: self.id,
            created_at,
            message: &self.message,
            ttl,
        };
        let mut out = Outcome::default();
        for token in tokens {
            match enabled.provider.send(&token, &outgoing).await {
                Ok(()) => out.sent += 1,
                Err(e) => match e.kind {
                    FailureKind::InvalidToken => out.dead.push(token),
                    FailureKind::BadMessage => {
                        // Same message for every device: no point going on.
                        return Err(JobError::permanent(format!(
                            "FCM refused the message ({}): {e}",
                            self.message.category()
                        )));
                    }
                    FailureKind::DeviceRejected => {
                        tracing::error!(user_id = %self.user_id, token = short(&token), error = %e,
                            "device cannot receive pushes from this Firebase project; skipped");
                    }
                    FailureKind::Configuration | FailureKind::Retry => {
                        if e.kind == FailureKind::Configuration {
                            tracing::error!(error = %e, "push configuration error; check PUSH_FCM_CREDENTIALS_FILE and the Firebase project");
                        }
                        out.retry_after = out.retry_after.max(e.retry_after);
                        out.retry.push(token);
                        out.last_retry_error = Some(e);
                    }
                },
            }
        }

        if !out.dead.is_empty() {
            let deleted = store::delete_dead(ctx.db(), self.user_id, &out.dead).await?;
            tracing::info!(user_id = %self.user_id, deleted, "dead push tokens removed");
        }
        let Some(error) = out.last_retry_error.take() else {
            tracing::debug!(user_id = %self.user_id, sent = out.sent, "push sent");
            return Ok(());
        };

        let round = self.round + 1;
        let delay = out
            .retry_after
            .unwrap_or_default()
            .max(default_backoff(round));
        if out.sent == 0 && out.dead.is_empty() && self.tokens.is_none() {
            // Nothing delivered and nothing changed: plain retry of this job.
            return Err(JobError::retry_after(delay, error));
        }
        let remaining = out.retry.len();
        let next = SendPush {
            tokens: Some(out.retry),
            created_at: Some(created_at),
            round,
            ..self
        };
        ctx.jobs()
            .enqueue_with(&next, Enqueue::new().delay(delay))
            .await
            .map_err(JobError::retry)?;
        tracing::info!(user_id = %next.user_id, sent = out.sent, remaining, retry_in_secs = delay.as_secs(),
            error = %error, "push partly delivered; remaining devices retried later");
        Ok(())
    }
}

/// Daily: removes devices not registered again for
/// `PUSH_DEVICE_STALE_DAYS`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct CleanupDevices;

impl Job for CleanupDevices {
    const NAME: &'static str = "fw.push.cleanup";
    type State = Push;
    const MAX_ATTEMPTS: u32 = 3;
    const PRIORITY: i16 = 100;

    async fn run(self, push: &Push, ctx: &JobContext) -> Result<(), JobError> {
        let Some(config) = push.config() else {
            return Ok(());
        };
        let deleted = store::delete_stale(ctx.db(), config.device_stale_after).await?;
        if deleted > 0 {
            tracing::info!(
                deleted,
                stale_days = config.device_stale_after.as_secs() / 86_400,
                "stale push devices removed"
            );
        }
        Ok(())
    }
}

/// Handlers registered under the framework source.
pub fn handlers(push: &Push) -> Vec<JobHandler> {
    vec![
        JobHandler::new::<SendPush>(push.clone()),
        JobHandler::new::<CleanupDevices>(push.clone()),
    ]
}

/// 04:00 UTC every day.
pub fn schedules() -> Vec<Schedule> {
    vec![Schedule::cron(
        "fw.push.cleanup",
        "0 4 * * *",
        CleanupDevices,
    )]
}
