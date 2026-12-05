//! Middleware applied to the whole router by the `fw` crate.

use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use fw_kernel::AppError;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::client_ip::TrustedProxies;
use crate::config::{CorsConfig, CorsOrigins, HttpConfig};
use crate::rate_limit::{self, Quota, RateLimiter};

/// Adds, from innermost to outermost: body size limit, request timeout,
/// global rate limit, the `RateLimiter` and `TrustedProxies` extensions, CORS.
///
/// CORS is outermost so that every answer, errors and 429 included, carries
/// the CORS headers; otherwise browsers hide the error body from the frontend.
/// Without a `limiter` no rate limit applies (used in tests).
pub fn apply(router: Router, config: &HttpConfig, limiter: Option<&RateLimiter>) -> Router {
    let mut router = router.layer(DefaultBodyLimit::max(config.body_limit));
    if !config.request_timeout.is_zero() {
        router = router.layer(middleware::from_fn_with_state(
            config.request_timeout,
            timeout,
        ));
    }
    if let Some(limiter) = limiter {
        if config.rate_limit_per_minute > 0 {
            let mut quota = Quota::per_minute(config.rate_limit_per_minute);
            if config.rate_limit_burst > 0 {
                quota = quota.burst(config.rate_limit_burst);
            }
            router = router.layer(middleware::from_fn_with_state(
                (limiter.clone(), quota),
                rate_limit::global,
            ));
        }
        router = router.layer(Extension(limiter.clone()));
    }
    router = router.layer(Extension(TrustedProxies(config.trusted_proxy_hops)));
    if let Some(cors) = cors_layer(&config.cors) {
        router = router.layer(cors);
    }
    router
}

/// `None` when no origin is allowed: no CORS headers are sent.
///
/// Credentials (cookies) are not allowed: the API uses bearer tokens.
pub fn cors_layer(config: &CorsConfig) -> Option<CorsLayer> {
    let origins = match &config.allowed_origins {
        CorsOrigins::None => return None,
        CorsOrigins::Any => AllowOrigin::any(),
        CorsOrigins::List(list) => AllowOrigin::list(
            list.iter()
                .filter_map(|origin| HeaderValue::from_str(origin).ok()),
        ),
    };
    Some(
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                HeaderName::from_static("x-request-id"),
                HeaderName::from_static("idempotency-key"),
            ])
            .expose_headers([HeaderName::from_static("x-request-id"), header::RETRY_AFTER])
            .max_age(config.max_age),
    )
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
                cors: CorsConfig {
                    allowed_origins: CorsOrigins::List(vec!["http://localhost:5173".into()]),
                    max_age: Duration::from_secs(600),
                },
                rate_limit_per_minute: 0,
                rate_limit_burst: 0,
                trusted_proxy_hops: 0,
            },
            None,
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
    async fn cors_headers_for_allowed_origin_only() {
        let preflight = |origin: &str| {
            Request::options("/echo")
                .header("origin", origin)
                .header("access-control-request-method", "POST")
                .body(Body::empty())
                .unwrap()
        };
        let res = tower::ServiceExt::oneshot(app(1000), preflight("http://localhost:5173"))
            .await
            .unwrap();
        assert_eq!(
            res.headers()["access-control-allow-origin"],
            "http://localhost:5173"
        );
        let res = tower::ServiceExt::oneshot(app(1000), preflight("https://evil.example"))
            .await
            .unwrap();
        assert!(!res.headers().contains_key("access-control-allow-origin"));

        // Error answers carry CORS headers too.
        let req = Request::post("/echo")
            .header("origin", "http://localhost:5173")
            .body(Body::from("{}"))
            .unwrap();
        let res = tower::ServiceExt::oneshot(app(1000), req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(res.headers().contains_key("access-control-allow-origin"));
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
