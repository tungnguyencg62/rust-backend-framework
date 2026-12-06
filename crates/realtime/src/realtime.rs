//! [`Realtime`]: the handle modules use to publish. Disabled when
//! `CENTRIFUGO_API_URL` is not set, in which case every method succeeds
//! without doing anything.

use std::sync::Arc;

use chrono::Utc;
use fw_jobs::{Enqueue, enqueue, enqueue_with};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::channel::{Channel, Event};
use crate::client::CentrifugoClient;
use crate::config::RealtimeConfig;
use crate::error::RealtimeError;
use crate::jobs::{DisconnectJob, PublishJob, publish_attempts};
use crate::token::TokenSigner;

/// Cheap to clone.
#[derive(Clone, Default)]
pub struct Realtime {
    inner: Option<Arc<Enabled>>,
}

struct Enabled {
    client: CentrifugoClient,
    signer: TokenSigner,
    config: RealtimeConfig,
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("cannot build the Centrifugo HTTP client")]
    Client(#[from] reqwest::Error),
    #[error("cannot build the token signer")]
    Signer(#[from] jsonwebtoken::errors::Error),
}

impl Realtime {
    pub fn disabled() -> Self {
        Self { inner: None }
    }

    pub fn new(config: RealtimeConfig) -> Result<Self, SetupError> {
        Ok(Self {
            inner: Some(Arc::new(Enabled {
                client: CentrifugoClient::new(&config)?,
                signer: TokenSigner::new(&config)?,
                config,
            })),
        })
    }

    /// `None`: disabled.
    pub fn from_config(config: Option<RealtimeConfig>) -> Result<Self, SetupError> {
        match config {
            Some(config) => Self::new(config),
            None => Ok(Self::disabled()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub fn client(&self) -> Option<&CentrifugoClient> {
        self.inner.as_ref().map(|i| &i.client)
    }

    pub fn signer(&self) -> Option<&TokenSigner> {
        self.inner.as_ref().map(|i| &i.signer)
    }

    pub fn config(&self) -> Option<&RealtimeConfig> {
        self.inner.as_ref().map(|i| &i.config)
    }

    /// Publishes `event` to `channel` after the transaction of `conn` commits
    /// (outbox job `fw.realtime.publish`).
    pub async fn publish(
        &self,
        conn: &mut PgConnection,
        channel: &Channel,
        event: Event,
    ) -> Result<(), RealtimeError> {
        self.publish_many(conn, std::slice::from_ref(channel), event)
            .await
    }

    /// One event to several channels, in one job (Centrifugo `broadcast`).
    pub async fn publish_many(
        &self,
        conn: &mut PgConnection,
        channels: &[Channel],
        event: Event,
    ) -> Result<(), RealtimeError> {
        let Some(enabled) = &self.inner else {
            return Ok(());
        };
        if channels.is_empty() {
            return Ok(());
        }
        let job = PublishJob {
            id: Uuid::now_v7(),
            channels: channels.iter().map(|c| c.to_string()).collect(),
            event: event.name().to_string(),
            data: event.data().clone(),
        };
        let options = Enqueue::new().max_attempts(publish_attempts(enabled.config.event_ttl));
        enqueue_with(conn, &job, options).await?;
        Ok(())
    }

    /// Publishes to the personal channel `user:#<user_id>`, to which every
    /// connection of the user is subscribed.
    pub async fn notify_user(
        &self,
        conn: &mut PgConnection,
        user_id: Uuid,
        event: Event,
    ) -> Result<(), RealtimeError> {
        self.publish(conn, &Channel::user(user_id), event).await
    }

    /// Publishes at once, without outbox or retry: for transient data such as
    /// "typing...". Fails fast while the Centrifugo breaker is open.
    pub async fn publish_now(&self, channel: &Channel, event: Event) -> Result<(), RealtimeError> {
        let Some(enabled) = &self.inner else {
            return Ok(());
        };
        let id = Uuid::now_v7();
        let envelope = event.into_envelope(id, Utc::now());
        let data = serde_json::to_value(&envelope)?;
        let key = id.to_string();
        enabled
            .client
            .publish(channel.as_str(), &data, Some(&key))
            .await?;
        Ok(())
    }

    /// Removes the user's subscription to `channel` at once, e.g. after
    /// removing them from a chat room. Without it, the subscription ends when
    /// its token expires and the policy denies the refresh.
    pub async fn unsubscribe(&self, user_id: Uuid, channel: &Channel) -> Result<(), RealtimeError> {
        let Some(enabled) = &self.inner else {
            return Ok(());
        };
        enabled
            .client
            .unsubscribe(&user_id.to_string(), channel.as_str())
            .await?;
        Ok(())
    }

    /// Enqueues the disconnection of every connection of `user_id`.
    pub async fn disconnect_user(
        &self,
        conn: &mut PgConnection,
        user_id: Uuid,
        code: u32,
        reason: &str,
    ) -> Result<(), RealtimeError> {
        if !self.is_enabled() {
            return Ok(());
        }
        let job = DisconnectJob {
            user_id,
            code,
            reason: reason.to_string(),
        };
        enqueue(conn, &job).await?;
        Ok(())
    }
}
