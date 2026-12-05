//! HTTP-facing error type and the JSON error format.
//!
//! Every error response has this shape:
//!
//! ```json
//! {
//!   "error": {
//!     "code": "validation_failed",
//!     "message": "invalid input",
//!     "details": [{ "field": "email", "code": "email", "message": "invalid email" }],
//!     "request_id": "0193..."
//!   }
//! }
//! ```
//!
//! `code` is stable and meant for programs. `message` is meant for developers.
//! For 5xx errors the message is always generic; the real cause is only logged.

use std::borrow::Cow;
use std::fmt;
use std::time::Duration;

use axum::Json;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::request;

/// Type-erased error used as the cause of an [`AppError`].
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

pub type AppResult<T> = Result<T, AppError>;

/// Validation problem on one input field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FieldError {
    pub field: String,
    pub code: String,
    pub message: String,
}

/// JSON body of every error response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorBody {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<FieldError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// Error returned by handlers. Converts into a JSON response and logs itself:
/// 4xx at `warn`, 5xx at `error`, including the full chain of causes.
///
/// ```
/// use fw_kernel::AppError;
///
/// let e = AppError::not_found("post");
/// let e = AppError::conflict("posts.slug_taken", "slug already taken");
/// let e = AppError::internal("unexpected state");
/// ```
#[derive(Debug, thiserror::Error)]
pub struct AppError {
    status: StatusCode,
    code: Cow<'static, str>,
    message: String,
    details: Vec<FieldError>,
    headers: Vec<(HeaderName, HeaderValue)>,
    #[source]
    source: Option<BoxError>,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.status.as_u16(),
            self.code,
            self.message
        )
    }
}

impl AppError {
    /// Any status with a custom code. Module codes are prefixed with the
    /// module name, e.g. `orders.invalid_transition`.
    pub fn new(
        status: StatusCode,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            details: Vec::new(),
            headers: Vec::new(),
            source: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    /// `resource` is a noun such as `"post"`; the message becomes `"post not found"`.
    pub fn not_found(resource: impl fmt::Display) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("{resource} not found"),
        )
    }

    pub fn conflict(code: impl Into<Cow<'static, str>>, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn validation(details: Vec<FieldError>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            "invalid input",
        )
        .with_details(details)
    }

    /// 429 with a `Retry-After` header in whole seconds (at least 1).
    pub fn rate_limited(retry_after: Duration) -> Self {
        let secs = retry_after.as_secs_f64().ceil().max(1.0) as u64;
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many requests",
        )
        .with_header(header::RETRY_AFTER, HeaderValue::from(secs))
    }

    /// Unexpected failure. The cause is logged, never sent to the client.
    pub fn internal(source: impl Into<BoxError>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "internal server error",
        )
        .with_source(source)
    }

    /// A dependency (database, Redis, GoTrue, Centrifugo) is unavailable.
    pub fn service_unavailable(source: impl Into<BoxError>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_unavailable",
            "service temporarily unavailable",
        )
        .with_source(source)
    }

    pub fn with_source(mut self, source: impl Into<BoxError>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Adds a response header, e.g. `Retry-After` or `WWW-Authenticate`.
    pub fn with_header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.push((name, value));
        self
    }

    pub fn with_details(mut self, details: Vec<FieldError>) -> Self {
        self.details = details;
        self
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn details(&self) -> &[FieldError] {
        &self.details
    }

    fn public_message(&self) -> String {
        match self.status {
            StatusCode::SERVICE_UNAVAILABLE => "service temporarily unavailable".to_string(),
            s if s.is_server_error() => "internal server error".to_string(),
            _ => self.message.clone(),
        }
    }

    fn log(&self) {
        // Field names avoid `message`, which JSON logs use for the event text.
        let causes = cause_chain(self.source.as_deref());
        let causes = causes.as_deref();
        let status = self.status.as_u16();
        if self.status.is_server_error() {
            tracing::error!(status, code = %self.code, reason = %self.message, causes, "request failed");
        } else {
            tracing::warn!(status, code = %self.code, reason = %self.message, causes, "request rejected");
        }
    }
}

fn cause_chain(source: Option<&(dyn std::error::Error + Send + Sync + 'static)>) -> Option<String> {
    let mut parts = Vec::new();
    let mut current: Option<&(dyn std::error::Error + 'static)> = source.map(|e| e as _);
    while let Some(err) = current {
        parts.push(err.to_string());
        current = err.source();
    }
    (!parts.is_empty()).then(|| parts.join(": "))
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        self.log();
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code.to_string(),
                message: self.public_message(),
                details: self.details,
                request_id: request::current_request_id(),
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        for (name, value) in self.headers {
            response.headers_mut().append(name, value);
        }
        response
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        match err {
            sqlx::Error::PoolTimedOut => Self::service_unavailable(err),
            _ => Self::internal(err),
        }
    }
}
