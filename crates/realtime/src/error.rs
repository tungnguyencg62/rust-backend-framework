use fw_kernel::AppError;

use crate::client::CentrifugoError;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RealtimeError {
    #[error("invalid channel: {0}")]
    InvalidChannel(String),
    #[error("invalid event: {0}")]
    InvalidEvent(String),
    #[error("cannot serialize event data")]
    Payload(#[from] serde_json::Error),
    #[error("cannot enqueue realtime job")]
    Enqueue(#[from] fw_jobs::EnqueueError),
    #[error(transparent)]
    Centrifugo(#[from] CentrifugoError),
}

/// Invalid channels and events are programming errors: 500. Centrifugo
/// unavailable: 503.
impl From<RealtimeError> for AppError {
    fn from(err: RealtimeError) -> Self {
        match err {
            RealtimeError::Enqueue(e) => e.into(),
            RealtimeError::Centrifugo(_) => AppError::service_unavailable(err),
            _ => AppError::internal(err),
        }
    }
}
