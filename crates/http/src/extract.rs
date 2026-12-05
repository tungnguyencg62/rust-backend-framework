//! `Json`, `Path` and `Query` with errors in the framework's JSON format.
//!
//! Axum's extractors answer bad input with a plain-text body. These wrappers
//! behave the same but reject with [`AppError`]:
//!
//! | Problem | Status | `code` |
//! |---|---|---|
//! | missing `Content-Type: application/json` | 415 | `unsupported_media_type` |
//! | body larger than the limit | 413 | `payload_too_large` |
//! | invalid JSON, wrong field types, missing fields | 400 | `bad_request` |
//! | path parameter not parsable (e.g. not a UUID) | 400 | `bad_request` |
//! | query string not parsable | 400 | `bad_request` |
//!
//! Use them instead of Axum's: `use fw::http::{Json, Path, Query};`.
//! [`Json`] is also a response type. `Option<Json<T>>` is `None` when the
//! request has no `Content-Type` header (optional body).

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, OptionalFromRequest, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use fw_kernel::AppError;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// JSON request body, or JSON response.
#[derive(Debug, Clone, Copy, Default)]
pub struct Json<T>(pub T);

impl<T, S> FromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match <axum::Json<T> as FromRequest<S>>::from_request(req, state).await {
            Ok(axum::Json(value)) => Ok(Json(value)),
            Err(rejection) => Err(json_rejection(rejection)),
        }
    }
}

impl<T, S> OptionalFromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Option<Self>, Self::Rejection> {
        if !req.headers().contains_key(header::CONTENT_TYPE) {
            return Ok(None);
        }
        <Self as FromRequest<S>>::from_request(req, state)
            .await
            .map(Some)
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

pub(crate) fn json_rejection(rejection: JsonRejection) -> AppError {
    match rejection.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => AppError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "expected Content-Type: application/json",
        ),
        StatusCode::PAYLOAD_TOO_LARGE => payload_too_large(),
        _ => AppError::bad_request(rejection.body_text()),
    }
}

pub(crate) fn payload_too_large() -> AppError {
    AppError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
        "request body too large",
    )
}

/// Path parameters, e.g. `Path(id): Path<Uuid>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Path<T>(pub T);

impl<T, S> FromRequestParts<S> for Path<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Path(value)| Path(value))
            .map_err(|rejection: PathRejection| AppError::bad_request(rejection.body_text()))
    }
}

/// Query string, e.g. `Query(params): Query<CursorParams>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Query<T>(pub T);

impl<T, S> FromRequestParts<S> for Query<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Query(value)| Query(value))
            .map_err(|rejection: QueryRejection| AppError::bad_request(rejection.body_text()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::{get, post};
    use serde::Deserialize;
    use tower::ServiceExt;

    use super::*;

    /// Sends a request and returns (status, error code or response JSON).
    pub(crate) async fn send(app: Router, req: Request<Body>) -> (StatusCode, serde_json::Value) {
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    pub(crate) fn code(json: &serde_json::Value) -> &str {
        json["error"]["code"].as_str().unwrap_or("")
    }

    #[derive(Deserialize, Serialize)]
    struct Body1 {
        n: i32,
    }

    fn app() -> Router {
        Router::new()
            .route("/json", post(|Json(b): Json<Body1>| async move { Json(b) }))
            .route(
                "/optional",
                post(|b: Option<Json<Body1>>| async move {
                    b.map_or("none".to_string(), |Json(b)| b.n.to_string())
                }),
            )
            .route(
                "/path/{id}",
                get(|Path(id): Path<u32>| async move { id.to_string() }),
            )
            .route(
                "/query",
                get(|Query(b): Query<Body1>| async move { b.n.to_string() }),
            )
    }

    fn json_req(body: &str) -> Request<Body> {
        Request::post("/json")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn json_ok_and_rejections() {
        let (s, j) = send(app(), json_req(r#"{"n":1}"#)).await;
        assert_eq!((s, j["n"].as_i64()), (StatusCode::OK, Some(1)));

        let (s, j) = send(app(), json_req("{")).await;
        assert_eq!((s, code(&j)), (StatusCode::BAD_REQUEST, "bad_request"));

        let (s, j) = send(app(), json_req(r#"{"n":"x"}"#)).await;
        assert_eq!((s, code(&j)), (StatusCode::BAD_REQUEST, "bad_request"));

        let no_type = Request::post("/json").body(Body::from("{}")).unwrap();
        let (s, j) = send(app(), no_type).await;
        assert_eq!(
            (s, code(&j)),
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type")
        );
    }

    #[tokio::test]
    async fn optional_json_body() {
        let res = app()
            .oneshot(Request::post("/optional").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"none");

        let bad = Request::post("/optional")
            .header("content-type", "application/json")
            .body(Body::from("{"))
            .unwrap();
        assert_eq!(send(app(), bad).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn path_and_query_rejections() {
        let req = Request::get("/path/abc").body(Body::empty()).unwrap();
        let (s, j) = send(app(), req).await;
        assert_eq!((s, code(&j)), (StatusCode::BAD_REQUEST, "bad_request"));

        let req = Request::get("/query?n=x").body(Body::empty()).unwrap();
        let (s, j) = send(app(), req).await;
        assert_eq!((s, code(&j)), (StatusCode::BAD_REQUEST, "bad_request"));
    }
}
