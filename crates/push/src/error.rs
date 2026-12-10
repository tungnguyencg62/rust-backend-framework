use fw_kernel::AppError;

use crate::fcm::SendError;
use crate::message::MessageError;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PushError {
    #[error("invalid push message: {0}")]
    Message(#[from] MessageError),
    #[error("cannot enqueue push job")]
    Enqueue(#[from] fw_jobs::EnqueueError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("push not delivered: {0}")]
    Send(#[from] SendError),
}

/// Invalid messages are programming errors: 500. FCM unavailable: 503.
impl From<PushError> for AppError {
    fn from(err: PushError) -> Self {
        match err {
            PushError::Enqueue(e) => e.into(),
            PushError::Database(e) => e.into(),
            PushError::Send(_) => AppError::service_unavailable(err),
            PushError::Message(_) => AppError::internal(err),
        }
    }
}
