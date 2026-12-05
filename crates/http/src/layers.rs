//! Middleware applied to the whole router by the `fw` crate.

use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use fw_kernel::AppError;

use crate::config::HttpConfig;

/// Adds, from innermost to outermost: body size limit, request timeout.
pub fn apply(router: Router, config: &HttpConfig) -> Router {
    let mut router = router.layer(DefaultBodyLimit::max(config.body_limit));
    if !config.request_timeout.is_zero() {
        router = router.layer(middleware::from_fn_with_state(
            config.request_timeout,
            timeout,
        ));
    }
    router
}

/// Cancels the handler after `limit`. Dropping the handler future also
/// drops any open database transaction, which rolls it back.
async fn timeout(State(limit): State<Duration>, req: Request, next: Next) -> Response {
    match tokio::time::timeout(limit, next.run(req)).await {
        Ok(response) => response,
        Err(_) => AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "request_timeout",
            "request took too long",
        )
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::{get, post};

    use super::*;
    use crate::extract::Json;
    use crate::extract::tests::{code, send};

    fn app(timeout_ms: u64) -> Router {
        let router = Router::new()
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    "done"
                }),
            )
            .route(
                "/echo",
                post(|Json(v): Json<serde_json::Value>| async move { Json(v) }),
            );
        apply(
            router,
            &HttpConfig {
                body_limit: 16,
                request_timeout: Duration::from_millis(timeout_ms),
            },
        )
    }

    #[tokio::test]
    async fn slow_request_times_out() {
        let req = || Request::get("/slow").body(Body::empty()).unwrap();
        let (status, json) = send(app(50), req()).await;
        assert_eq!(
            (status, code(&json)),
            (StatusCode::SERVICE_UNAVAILABLE, "request_timeout")
        );
        assert_eq!(send(app(0), req()).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn large_body_is_rejected() {
        let req = Request::post("/echo")
            .header("content-type", "application/json")
            .body(Body::from(format!("\"{}\"", "x".repeat(100))))
            .unwrap();
        let (status, json) = send(app(1000), req).await;
        assert_eq!(
            (status, code(&json)),
            (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large")
        );
    }
}
