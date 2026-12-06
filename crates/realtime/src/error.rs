use fw_kernel::AppError;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RealtimeError {
    #[error("invalid channel: {0}")]
    InvalidChannel(String),
    #[error("invalid event: {0}")]
    InvalidEvent(String),
    #[error("cannot serialize event data")]
    Payload(#[from] serde_json::Error),
}

/// Invalid channels and events are programming errors: 500, cause logged.
impl From<RealtimeError> for AppError {
    fn from(err: RealtimeError) -> Self {
        AppError::internal(err)
    }
}
