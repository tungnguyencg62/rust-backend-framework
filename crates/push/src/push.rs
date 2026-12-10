//! [`Push`]: the handle modules use to send. Disabled when
//! `PUSH_FCM_CREDENTIALS_FILE` is not set, in which case every method
//! succeeds without doing anything.

use std::sync::Arc;

use chrono::Utc;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::config::PushConfig;
use crate::error::PushError;
use crate::fcm::{FcmClient, Outgoing, PushProvider, SetupError};
use crate::jobs::SendPush;
use crate::message::PushMessage;
use crate::store;

/// Cheap to clone.
#[derive(Clone, Default)]
pub struct Push {
    inner: Option<Arc<Enabled>>,
}

pub(crate) struct Enabled {
    pub(crate) provider: Arc<dyn PushProvider>,
    pub(crate) config: PushConfig,
    pub(crate) db: PgPool,
}

impl Push {
    pub fn disabled() -> Self {
        Self { inner: None }
    }

    /// `db` is used by [`send_now`](Self::send_now) and the routes; jobs use
    /// the worker's pool.
    pub fn new(config: PushConfig, db: PgPool) -> Result<Self, SetupError> {
        let provider = Arc::new(FcmClient::new(&config)?);
        Ok(Self::with_provider(provider, config, db))
    }

    /// Another provider than FCM, e.g. a fake one in tests.
    pub fn with_provider(provider: Arc<dyn PushProvider>, config: PushConfig, db: PgPool) -> Self {
        Self {
            inner: Some(Arc::new(Enabled {
                provider,
                config,
                db,
            })),
        }
    }

    /// `None` config: disabled.
    pub fn from_config(config: Option<PushConfig>, db: PgPool) -> Result<Self, SetupError> {
        match config {
            Some(config) => Self::new(config, db),
            None => Ok(Self::disabled()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub fn config(&self) -> Option<&PushConfig> {
        self.inner.as_ref().map(|i| &i.config)
    }

    pub(crate) fn enabled(&self) -> Option<&Enabled> {
        self.inner.as_deref()
    }

    /// Sends `message` to every device of `user_id` once the transaction of
    /// `conn` commits (outbox job `fw.push.send`).
    pub async fn send(
        &self,
        conn: &mut PgConnection,
        user_id: Uuid,
        message: PushMessage,
    ) -> Result<(), PushError> {
        self.send_many(conn, &[user_id], message).await
    }

    /// One job per user, all in the transaction of `conn`.
    pub async fn send_many(
        &self,
        conn: &mut PgConnection,
        user_ids: &[Uuid],
        message: PushMessage,
    ) -> Result<(), PushError> {
        if !self.is_enabled() {
            return Ok(());
        }
        for &user_id in user_ids {
            let job = SendPush::first(user_id, message.clone());
            fw_jobs::enqueue(conn, &job).await?;
        }
        Ok(())
    }

    /// Sends at once, without outbox or retry, to every device of the user.
    /// Returns the number of devices FCM accepted the message for; dead
    /// tokens are removed.
    pub async fn send_now(&self, user_id: Uuid, message: &PushMessage) -> Result<usize, PushError> {
        let Some(enabled) = self.enabled() else {
            return Ok(0);
        };
        let tokens = store::tokens(&enabled.db, user_id).await?;
        let outgoing = Outgoing {
            id: Uuid::now_v7(),
            created_at: Utc::now(),
            message,
            ttl: enabled.config.ttl,
        };
        let mut sent = 0;
        let mut dead = Vec::new();
        let mut last_error = None;
        for token in tokens {
            match enabled.provider.send(&token, &outgoing).await {
                Ok(()) => sent += 1,
                Err(e) if e.kind == crate::fcm::FailureKind::InvalidToken => dead.push(token),
                Err(e) => last_error = Some(e),
            }
        }
        if !dead.is_empty() {
            store::delete_dead(&enabled.db, user_id, &dead).await?;
        }
        match last_error {
            Some(e) if sent == 0 => Err(e.into()),
            _ => Ok(sent),
        }
    }
}
