//! Firebase Cloud Messaging HTTP v1 client, behind the [`PushProvider`]
//! trait so that another provider (APNs directly) can be added later.
//!
//! Errors are classified from FCM's documented error codes
//! (`google.firebase.fcm.v1.FcmError`) so the job knows whether to drop the
//! token, retry, or give up.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use fw_kernel::breaker::{Admission, Breaker, Transition};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::PushConfig;
use crate::message::PushMessage;
use crate::oauth::{TokenError, TokenSource};

/// One message to one device, as the provider sends it.
#[derive(Debug, Clone)]
pub struct Outgoing<'a> {
    /// Also the collapse key: duplicates of a message replace each other.
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub message: &'a PushMessage,
    /// The provider drops the message if the device stays offline longer.
    pub ttl: Duration,
}

/// What to do after a failed send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The token is dead (app uninstalled, token rotated): delete it.
    InvalidToken,
    /// Temporary: retry later.
    Retry,
    /// The message itself was refused: a programming error, do not retry.
    BadMessage,
    /// This device cannot get messages from this sender (wrong project, bad
    /// APNs key in Firebase): skip it this time, keep the token.
    DeviceRejected,
    /// Credentials or project settings are wrong: retrying does not help
    /// until the configuration is fixed.
    Configuration,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct SendError {
    pub kind: FailureKind,
    pub message: String,
    /// Wait at least this long before retrying (FCM `Retry-After`, quota).
    pub retry_after: Option<Duration>,
    /// FCM itself is unreachable or failing; counts for the breaker. A dead
    /// token, a quota or an expired access token are answers, not outages.
    pub outage: bool,
    /// FCM error code (`UNREGISTERED`, `QUOTA_EXCEEDED`...), empty if none.
    pub code: String,
}

impl SendError {
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            retry_after: None,
            outage: false,
            code: String::new(),
        }
    }

    fn outage(message: impl Into<String>) -> Self {
        Self {
            outage: true,
            ..Self::new(FailureKind::Retry, message)
        }
    }
}

#[async_trait]
pub trait PushProvider: Send + Sync + 'static {
    async fn send(&self, token: &str, outgoing: &Outgoing<'_>) -> Result<(), SendError>;
}

/// Minimum wait after `QUOTA_EXCEEDED`, as FCM asks.
const QUOTA_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct FcmClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    send_url: String,
    tokens: TokenSource,
    breaker: Breaker,
    started: Instant,
}

impl FcmClient {
    pub fn new(config: &PushConfig) -> Result<Self, SetupError> {
        let http = reqwest::Client::builder().timeout(config.timeout).build()?;
        let tokens = TokenSource::new(&config.credentials, &config.token_url, http.clone())?;
        Ok(Self {
            inner: Arc::new(Inner {
                send_url: format!(
                    "{}/v1/projects/{}/messages:send",
                    config.fcm_endpoint, config.credentials.project_id
                ),
                http,
                tokens,
                breaker: Breaker::new(
                    config.breaker_failures,
                    config.breaker_cooldown.as_millis() as u64,
                ),
                started: Instant::now(),
            }),
        })
    }

    fn now_ms(&self) -> u64 {
        self.inner.started.elapsed().as_millis() as u64
    }

    async fn attempt(&self, token: &str, outgoing: &Outgoing<'_>) -> Result<(), SendError> {
        let access = self.inner.tokens.token().await.map_err(token_error)?;
        let response = self
            .inner
            .http
            .post(&self.inner.send_url)
            .bearer_auth(access)
            .json(&request_body(token, outgoing))
            .send()
            .await
            .map_err(|e| SendError::outage(format!("request to FCM failed: {e}")))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = response.text().await.unwrap_or_default();
        let mut error = classify(status, &body);
        if status == StatusCode::UNAUTHORIZED {
            self.inner.tokens.invalidate().await;
        }
        error.retry_after = match error.kind {
            FailureKind::Retry if error.code == "QUOTA_EXCEEDED" => {
                Some(retry_after.unwrap_or(QUOTA_BACKOFF).max(QUOTA_BACKOFF))
            }
            FailureKind::Retry => retry_after,
            _ => None,
        };
        Err(error)
    }
}

#[async_trait]
impl PushProvider for FcmClient {
    async fn send(&self, token: &str, outgoing: &Outgoing<'_>) -> Result<(), SendError> {
        let admission = self.inner.breaker.admit(self.now_ms());
        if admission == Admission::Rejected {
            return Err(SendError::new(
                FailureKind::Retry,
                "FCM circuit breaker open",
            ));
        }
        let result = self.attempt(token, outgoing).await;
        // Only FCM being unreachable or failing opens the breaker; a dead
        // token or a quota is an answer, not an outage.
        let transition = if matches!(&result, Err(e) if e.outage) {
            self.inner.breaker.on_failure(admission, self.now_ms())
        } else {
            self.inner.breaker.on_success(admission)
        };
        match transition {
            Some(Transition::Opened) | Some(Transition::Reopened) => tracing::warn!(
                "FCM circuit breaker open, pushes are retried until a probe succeeds"
            ),
            Some(Transition::Closed) => tracing::info!("FCM circuit breaker closed"),
            None => {}
        }
        result
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("cannot build the FCM HTTP client")]
    Client(#[from] reqwest::Error),
    #[error("cannot load the service account key")]
    Key(#[from] TokenError),
}

fn token_error(e: TokenError) -> SendError {
    let message = format!("cannot get an FCM access token: {e}");
    match &e {
        _ if e.is_configuration() => SendError::new(FailureKind::Configuration, message),
        TokenError::Transport(_) | TokenError::Rejected { .. } => SendError::outage(message),
        TokenError::Sign(_) => SendError::new(FailureKind::Configuration, message),
    }
}

/// The FCM v1 request for one device.
pub(crate) fn request_body(token: &str, outgoing: &Outgoing<'_>) -> Value {
    let msg = outgoing.message;
    let mut data: serde_json::Map<String, Value> = msg
        .data_entries()
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    data.insert("id".into(), outgoing.id.to_string().into());
    data.insert("event".into(), msg.category().into());
    data.insert(
        "ts".into(),
        outgoing
            .created_at
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            .into(),
    );
    let ttl = outgoing.ttl.as_secs();
    let expiration = outgoing.created_at.timestamp() + ttl as i64;
    let id = outgoing.id.to_string();
    json!({
        "message": {
            "token": token,
            "notification": { "title": msg.title(), "body": msg.body() },
            "data": data,
            "android": { "ttl": format!("{ttl}s"), "collapse_key": id },
            "apns": { "headers": { "apns-collapse-id": id, "apns-expiration": expiration.to_string() } },
        }
    })
}

#[derive(Deserialize, Default)]
struct ErrorBody {
    #[serde(default)]
    error: GoogleError,
}

#[derive(Deserialize, Default)]
struct GoogleError {
    #[serde(default)]
    message: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    details: Vec<Value>,
}

/// Turns an FCM error answer into a [`SendError`].
pub(crate) fn classify(status: StatusCode, body: &str) -> SendError {
    let parsed: ErrorBody = serde_json::from_str(body).unwrap_or_default();
    let e = parsed.error;
    let fcm_code = e
        .details
        .iter()
        .find_map(|d| d["errorCode"].as_str())
        .unwrap_or(e.status.as_str())
        .to_string();
    let token_field = e.details.iter().any(|d| {
        d["fieldViolations"]
            .as_array()
            .is_some_and(|v| v.iter().any(|f| f["field"] == "message.token"))
    });
    let kind = match fcm_code.as_str() {
        "UNREGISTERED" => FailureKind::InvalidToken,
        "INVALID_ARGUMENT" if token_field || e.message.contains("registration token") => {
            FailureKind::InvalidToken
        }
        "INVALID_ARGUMENT" => FailureKind::BadMessage,
        "SENDER_ID_MISMATCH" | "THIRD_PARTY_AUTH_ERROR" | "THIRD_PARTY_PERMISSION_DENIED" => {
            FailureKind::DeviceRejected
        }
        "PERMISSION_DENIED" => FailureKind::Configuration,
        "NOT_FOUND" if status == StatusCode::NOT_FOUND => FailureKind::InvalidToken,
        _ if status.is_server_error()
            || status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::UNAUTHORIZED =>
        {
            FailureKind::Retry
        }
        _ => FailureKind::BadMessage,
    };
    let mut message = e.message;
    message.truncate(message.floor_char_boundary(200));
    let label = if fcm_code.is_empty() {
        format!("HTTP {}", status.as_u16())
    } else {
        fcm_code.clone()
    };
    SendError {
        outage: status.is_server_error(),
        code: fcm_code,
        ..SendError::new(kind, format!("FCM {label}: {message}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ServiceAccount, tests::account_json};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fcm_error(code: u16, status: &str, fcm: &str, extra: Value) -> String {
        let mut details = vec![
            json!({"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": fcm}),
        ];
        if !extra.is_null() {
            details.push(extra);
        }
        json!({"error": {"code": code, "message": "m", "status": status, "details": details}})
            .to_string()
    }

    #[test]
    fn classifies_fcm_errors() {
        let k = |s: u16, body: String| classify(StatusCode::from_u16(s).unwrap(), &body).kind;
        assert_eq!(
            k(
                404,
                fcm_error(404, "NOT_FOUND", "UNREGISTERED", Value::Null)
            ),
            FailureKind::InvalidToken
        );
        let token_violation = json!({"@type": "type.googleapis.com/google.rpc.BadRequest",
            "fieldViolations": [{"field": "message.token", "description": "bad"}]});
        assert_eq!(
            k(
                400,
                fcm_error(400, "INVALID_ARGUMENT", "INVALID_ARGUMENT", token_violation)
            ),
            FailureKind::InvalidToken
        );
        let data_violation = json!({"@type": "type.googleapis.com/google.rpc.BadRequest",
            "fieldViolations": [{"field": "message.data[0].key", "description": "bad"}]});
        assert_eq!(
            k(
                400,
                fcm_error(400, "INVALID_ARGUMENT", "INVALID_ARGUMENT", data_violation)
            ),
            FailureKind::BadMessage
        );
        assert_eq!(
            k(
                503,
                fcm_error(503, "UNAVAILABLE", "UNAVAILABLE", Value::Null)
            ),
            FailureKind::Retry
        );
        assert_eq!(
            k(500, fcm_error(500, "INTERNAL", "INTERNAL", Value::Null)),
            FailureKind::Retry
        );
        assert_eq!(
            k(
                429,
                fcm_error(429, "RESOURCE_EXHAUSTED", "QUOTA_EXCEEDED", Value::Null)
            ),
            FailureKind::Retry
        );
        assert_eq!(
            k(
                403,
                fcm_error(403, "PERMISSION_DENIED", "SENDER_ID_MISMATCH", Value::Null)
            ),
            FailureKind::DeviceRejected
        );
        assert_eq!(
            k(
                401,
                fcm_error(
                    401,
                    "UNAUTHENTICATED",
                    "THIRD_PARTY_AUTH_ERROR",
                    Value::Null
                )
            ),
            FailureKind::DeviceRejected
        );
        assert_eq!(k(403, json!({"error": {"code": 403, "status": "PERMISSION_DENIED", "message": "api disabled"}}).to_string()), FailureKind::Configuration);
        assert_eq!(
            k(
                401,
                json!({"error": {"code": 401, "status": "UNAUTHENTICATED", "message": "x"}})
                    .to_string()
            ),
            FailureKind::Retry
        );
        assert_eq!(
            k(502, "<html>bad gateway</html>".into()),
            FailureKind::Retry
        );
    }

    #[test]
    fn request_carries_notification_data_ttl_and_collapse_ids() {
        let msg = PushMessage::new("notes.edited", "T", "B")
            .unwrap()
            .data("note_id", "7")
            .unwrap();
        let id = Uuid::now_v7();
        let created_at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let out = Outgoing {
            id,
            created_at,
            message: &msg,
            ttl: Duration::from_secs(3600),
        };
        let body = request_body("tok", &out);
        let m = &body["message"];
        assert_eq!(m["token"], "tok");
        assert_eq!(m["notification"], json!({"title": "T", "body": "B"}));
        assert_eq!(m["data"]["note_id"], "7");
        assert_eq!(m["data"]["event"], "notes.edited");
        assert_eq!(m["data"]["id"], id.to_string());
        assert_eq!(m["android"]["ttl"], "3600s");
        assert_eq!(m["android"]["collapse_key"], id.to_string());
        assert_eq!(m["apns"]["headers"]["apns-collapse-id"], id.to_string());
        assert_eq!(m["apns"]["headers"]["apns-expiration"], "1800003600");
    }

    async fn client(server: &MockServer) -> FcmClient {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"access_token": "ya29.x", "expires_in": 3600})),
            )
            .mount(server)
            .await;
        let url = format!("{}/token", server.uri());
        let config = PushConfig {
            credentials: ServiceAccount::from_json(&account_json(&url)).unwrap(),
            fcm_endpoint: server.uri(),
            token_url: url,
            timeout: Duration::from_secs(5),
            breaker_failures: 2,
            breaker_cooldown: Duration::from_secs(60),
            ttl: Duration::from_secs(60),
            max_devices_per_user: 20,
            device_stale_after: Duration::from_secs(86_400),
        };
        FcmClient::new(&config).unwrap()
    }

    #[tokio::test]
    async fn sends_with_the_access_token_and_opens_the_breaker_on_outages() {
        let server = MockServer::start().await;
        let fcm = client(&server).await;
        Mock::given(method("POST"))
            .and(path("/v1/projects/demo-project/messages:send"))
            .and(header("authorization", "Bearer ya29.x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"name": "projects/demo-project/messages/1"})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/projects/demo-project/messages:send"))
            .respond_with(
                ResponseTemplate::new(503)
                    .insert_header("retry-after", "7")
                    .set_body_string(fcm_error(503, "UNAVAILABLE", "UNAVAILABLE", Value::Null)),
            )
            .mount(&server)
            .await;
        let msg = PushMessage::new("a.b", "t", "b").unwrap();
        let out = Outgoing {
            id: Uuid::now_v7(),
            created_at: Utc::now(),
            message: &msg,
            ttl: Duration::from_secs(60),
        };

        fcm.send("tok", &out).await.unwrap();
        let e = fcm.send("tok", &out).await.unwrap_err();
        assert_eq!(
            (e.kind, e.retry_after),
            (FailureKind::Retry, Some(Duration::from_secs(7)))
        );
        fcm.send("tok", &out).await.unwrap_err();
        // Two outages in a row: the breaker answers without calling FCM.
        let before = server.received_requests().await.unwrap().len();
        let e = fcm.send("tok", &out).await.unwrap_err();
        assert!(e.message.contains("breaker"), "{e}");
        assert_eq!(server.received_requests().await.unwrap().len(), before);
    }

    #[tokio::test]
    async fn quota_waits_at_least_a_minute() {
        let server = MockServer::start().await;
        let fcm = client(&server).await;
        Mock::given(method("POST"))
            .and(path("/v1/projects/demo-project/messages:send"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "5")
                    .set_body_string(fcm_error(
                        429,
                        "RESOURCE_EXHAUSTED",
                        "QUOTA_EXCEEDED",
                        Value::Null,
                    )),
            )
            .mount(&server)
            .await;
        let msg = PushMessage::new("a.b", "t", "b").unwrap();
        let out = Outgoing {
            id: Uuid::now_v7(),
            created_at: Utc::now(),
            message: &msg,
            ttl: Duration::from_secs(60),
        };
        let e = fcm.send("tok", &out).await.unwrap_err();
        assert_eq!(
            (e.kind, e.retry_after),
            (FailureKind::Retry, Some(QUOTA_BACKOFF))
        );
    }
}
