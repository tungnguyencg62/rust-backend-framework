//! Per-request middleware: request id, access log, panic handling and JSON
//! fallbacks for unknown routes.
//!
//! The request id is taken from the incoming `x-request-id` header when it is
//! well-formed, otherwise a UUID v7 is generated. It is returned in the
//! response header, attached to every log line of the request (through a
//! `tracing` span) and included in error bodies.

use std::any::Any;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use tower_http::catch_panic::CatchPanicLayer;
use tracing::Instrument;
use uuid::Uuid;

use crate::error::AppError;

pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

const MAX_REQUEST_ID_LEN: usize = 128;

/// Paths probed frequently by orchestrators; their access log is at `debug`.
const QUIET_PATHS: &[&str] = &["/health", "/ready"];

tokio::task_local! {
    static CURRENT: RequestId;
}

/// Id of the current request. Can be used as an extractor.
#[derive(Debug, Clone)]
pub struct RequestId(Arc<str>);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RequestId {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<RequestId>()
            .cloned()
            .unwrap_or_else(|| RequestId("unknown".into())))
    }
}

/// Request id of the request being handled on this task, if any.
///
/// Not available inside tasks spawned with `tokio::spawn`.
pub fn current_request_id() -> Option<String> {
    CURRENT.try_with(|id| id.0.to_string()).ok()
}

/// JSON answers for unknown routes (404) and wrong methods (405).
///
/// Call it once every route has been merged and **before** adding layers, so
/// the layers (CORS, rate limit...) also apply to these answers.
pub fn fallbacks(router: Router) -> Router {
    router
        .fallback(route_not_found)
        .method_not_allowed_fallback(method_not_allowed)
}

/// Panic handling and the request context (request id, span, access log).
///
/// Must be the outermost layers, added last.
pub fn context(router: Router) -> Router {
    router
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(middleware::from_fn(request_context))
}

/// [`fallbacks`] then [`context`], for routers without other layers.
pub fn wrap(router: Router) -> Router {
    context(fallbacks(router))
}

async fn request_context(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|v| is_valid_request_id(v))
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::now_v7().to_string());
    let request_id = RequestId(id.into());
    req.extensions_mut().insert(request_id.clone());

    let method = req.method().clone();
    // Only the path is logged; query strings may carry tokens.
    let path = req.uri().path().to_owned();
    let quiet = QUIET_PATHS.contains(&path.as_str());
    let span = tracing::info_span!(
        "request",
        request_id = %request_id.as_str(),
        method = %method,
        path = %path,
    );

    let started = Instant::now();
    let mut response = CURRENT
        .scope(request_id.clone(), next.run(req))
        .instrument(span.clone())
        .await;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = response.status().as_u16();

    span.in_scope(|| {
        if quiet {
            tracing::debug!(status, latency_ms, "request completed");
        } else {
            tracing::info!(status, latency_ms, "request completed");
        }
    });

    if let Ok(value) = HeaderValue::from_str(request_id.as_str()) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
    response
}

/// Accepts ids made of ASCII letters, digits and `-_.:`, to keep log lines safe.
fn is_valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_REQUEST_ID_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

async fn route_not_found() -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "not_found", "route not found")
}

async fn method_not_allowed() -> AppError {
    AppError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed",
    )
}

fn panic_response(payload: Box<dyn Any + Send + 'static>) -> Response {
    let detail = if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else {
        "unknown panic payload".to_string()
    };
    AppError::internal(format!("handler panicked: {detail}")).into_response()
}
