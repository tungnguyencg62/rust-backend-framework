//! Fake Firebase Cloud Messaging for the end-to-end tests
//! (`scripts/e2e.sh` starts it). Serves the OAuth token endpoint and the
//! FCM v1 send endpoint, and keeps what it received.
//!
//! Behaviour by token prefix:
//! - `unregistered-`: 404 `UNREGISTERED` (dead token)
//! - `unavailable-once-`: 503 `UNAVAILABLE` the first time, then accepted
//! - anything else: accepted
//!
//! `GET /received` returns every accepted message as
//! `[{"token", "message"}]`.
//!
//! Usage: `fake-fcm [ADDR]` (default `127.0.0.1:9988`).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

const ACCESS_TOKEN: &str = "fake-fcm-access-token";

#[derive(Default)]
struct Fake {
    received: Vec<Value>,
    failed_once: HashSet<String>,
}

type Shared = Arc<Mutex<Fake>>;

#[tokio::main]
async fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9988".into());
    let state: Shared = Arc::default();
    let app = Router::new()
        .route("/token", post(token))
        .route("/v1/projects/{project}/messages:send", post(send))
        .route("/received", get(received))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    eprintln!("fake FCM listening on {addr}");
    axum::serve(listener, app).await.expect("serve");
}

async fn token(body: String) -> Response {
    if !body.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer")
        || !body.contains("assertion=")
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_request"})),
        )
            .into_response();
    }
    Json(json!({"access_token": ACCESS_TOKEN, "expires_in": 3600, "token_type": "Bearer"}))
        .into_response()
}

fn fcm_error(status: StatusCode, google_status: &str, code: &str) -> Response {
    let body = json!({"error": {
        "code": status.as_u16(),
        "message": format!("fake {code}"),
        "status": google_status,
        "details": [{"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code}],
    }});
    (status, Json(body)).into_response()
}

async fn send(
    State(state): State<Shared>,
    Path(project): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let authorized = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {ACCESS_TOKEN}"));
    if !authorized {
        return fcm_error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "UNAUTHENTICATED",
        );
    }
    let token = body["message"]["token"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if token.starts_with("unregistered-") {
        return fcm_error(StatusCode::NOT_FOUND, "NOT_FOUND", "UNREGISTERED");
    }
    let mut fake = state.lock().unwrap();
    if token.starts_with("unavailable-once-") && fake.failed_once.insert(token.clone()) {
        return fcm_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "UNAVAILABLE",
            "UNAVAILABLE",
        );
    }
    let n = fake.received.len() + 1;
    fake.received
        .push(json!({"token": token, "message": body["message"]}));
    Json(json!({"name": format!("projects/{project}/messages/{n}")})).into_response()
}

async fn received(State(state): State<Shared>) -> impl IntoResponse {
    Json(Value::Array(state.lock().unwrap().received.clone()))
}
