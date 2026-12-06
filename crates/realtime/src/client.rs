//! Client for the Centrifugo HTTP server API, with a timeout and its own
//! circuit breaker.
//!
//! Centrifugo answers most errors with HTTP 200 and an `error` object; the
//! client turns both kinds into [`CentrifugoError`].

use std::sync::Arc;
use std::time::Instant;

use fw_kernel::Secret;
use fw_kernel::breaker::{Admission, Breaker, Transition};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::RealtimeConfig;

/// Disconnect code for logout: clients reconnect; the logged-out device then
/// fails to get a token and stops.
pub const DISCONNECT_RECONNECT: u32 = 3011;
/// Disconnect code for ban: clients do not reconnect.
pub const DISCONNECT_TERMINAL: u32 = 3503;

#[derive(Debug, thiserror::Error)]
pub enum CentrifugoError {
    #[error("Centrifugo circuit breaker open")]
    Open,
    #[error("request to Centrifugo failed")]
    Transport(#[source] reqwest::Error),
    #[error("Centrifugo answered HTTP {0}")]
    Status(StatusCode),
    #[error("Centrifugo error {code}: {message}")]
    Api {
        code: i64,
        message: String,
        temporary: bool,
    },
}

impl CentrifugoError {
    /// True when retrying the same request later may succeed.
    pub fn is_temporary(&self) -> bool {
        match self {
            CentrifugoError::Open | CentrifugoError::Transport(_) => true,
            CentrifugoError::Status(s) => {
                s.is_server_error()
                    || *s == StatusCode::TOO_MANY_REQUESTS
                    || *s == StatusCode::REQUEST_TIMEOUT
            }
            // 100 internal, 111 too many requests.
            CentrifugoError::Api {
                code, temporary, ..
            } => *temporary || matches!(code, 100 | 111),
        }
    }

    /// True when Centrifugo itself is unreachable or failing; counts for the
    /// breaker. Request errors (unknown channel, bad request) do not.
    fn is_infrastructure(&self) -> bool {
        match self {
            CentrifugoError::Transport(_) => true,
            CentrifugoError::Status(s) => s.is_server_error(),
            CentrifugoError::Api { code, .. } => *code == 100,
            CentrifugoError::Open => false,
        }
    }
}

#[derive(Clone)]
pub struct CentrifugoClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    base_url: String,
    api_key: Secret,
    breaker: Breaker,
    started: Instant,
}

#[derive(Serialize)]
struct PublishRequest<'a> {
    channel: &'a str,
    data: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    idempotency_key: Option<&'a str>,
}

#[derive(Serialize)]
struct BroadcastRequest<'a> {
    channels: &'a [String],
    data: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    idempotency_key: Option<&'a str>,
}

#[derive(Serialize)]
struct DisconnectRequest<'a> {
    user: &'a str,
    disconnect: Disconnect<'a>,
}

#[derive(Serialize)]
struct Disconnect<'a> {
    code: u32,
    reason: &'a str,
}

#[derive(Serialize)]
struct UnsubscribeRequest<'a> {
    user: &'a str,
    channel: &'a str,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    temporary: bool,
}

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    error: Option<ApiErrorBody>,
    #[serde(default)]
    result: Value,
}

impl From<ApiErrorBody> for CentrifugoError {
    fn from(e: ApiErrorBody) -> Self {
        CentrifugoError::Api {
            code: e.code,
            message: e.message,
            temporary: e.temporary,
        }
    }
}

impl CentrifugoClient {
    pub fn new(config: &RealtimeConfig) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(config.api_timeout)
            .build()?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                base_url: config.api_url.clone(),
                api_key: config.api_key.clone(),
                breaker: Breaker::new(
                    config.breaker_failures,
                    config.breaker_cooldown.as_millis() as u64,
                ),
                started: Instant::now(),
            }),
        })
    }

    pub async fn publish(
        &self,
        channel: &str,
        data: &Value,
        idempotency_key: Option<&str>,
    ) -> Result<(), CentrifugoError> {
        let body = PublishRequest {
            channel,
            data,
            idempotency_key,
        };
        self.call("publish", &body).await.map(|_| ())
    }

    /// Publishes to several channels at once. The outer `Err` means nothing
    /// is known to be sent; otherwise one result per channel, in order.
    pub async fn broadcast(
        &self,
        channels: &[String],
        data: &Value,
        idempotency_key: Option<&str>,
    ) -> Result<Vec<Result<(), CentrifugoError>>, CentrifugoError> {
        let body = BroadcastRequest {
            channels,
            data,
            idempotency_key,
        };
        let result = self.call("broadcast", &body).await?;
        let responses: Vec<Response> =
            serde_json::from_value(result["responses"].clone()).unwrap_or_default();
        Ok(responses
            .into_iter()
            .map(|r| match r.error {
                Some(e) => Err(e.into()),
                None => Ok(()),
            })
            .collect())
    }

    /// Closes every connection of `user_id`.
    pub async fn disconnect(
        &self,
        user_id: &str,
        code: u32,
        reason: &str,
    ) -> Result<(), CentrifugoError> {
        let body = DisconnectRequest {
            user: user_id,
            disconnect: Disconnect { code, reason },
        };
        self.call("disconnect", &body).await.map(|_| ())
    }

    pub async fn unsubscribe(&self, user_id: &str, channel: &str) -> Result<(), CentrifugoError> {
        let body = UnsubscribeRequest {
            user: user_id,
            channel,
        };
        self.call("unsubscribe", &body).await.map(|_| ())
    }

    /// Cheap call to check that Centrifugo is reachable and the key valid.
    pub async fn info(&self) -> Result<(), CentrifugoError> {
        self.call("info", &serde_json::json!({})).await.map(|_| ())
    }

    async fn call<T: Serialize>(&self, method: &str, body: &T) -> Result<Value, CentrifugoError> {
        let inner = &self.inner;
        let admission = inner.breaker.admit(self.now_ms());
        if admission == Admission::Rejected {
            return Err(CentrifugoError::Open);
        }
        let result = self.send(method, body).await;
        let transition = match &result {
            Err(e) if e.is_infrastructure() => inner.breaker.on_failure(admission, self.now_ms()),
            _ => inner.breaker.on_success(admission),
        };
        match transition {
            Some(Transition::Opened) | Some(Transition::Reopened) => tracing::warn!(
                error = result.as_ref().err().map(tracing::field::display),
                "Centrifugo circuit breaker open, realtime calls fail fast until a probe succeeds"
            ),
            Some(Transition::Closed) => tracing::info!("Centrifugo circuit breaker closed"),
            None => {}
        }
        result
    }

    async fn send<T: Serialize>(&self, method: &str, body: &T) -> Result<Value, CentrifugoError> {
        let inner = &self.inner;
        let response = inner
            .http
            .post(format!("{}/api/{method}", inner.base_url))
            .header("X-API-Key", inner.api_key.expose())
            .json(body)
            .send()
            .await
            .map_err(CentrifugoError::Transport)?;
        let status = response.status();
        if !status.is_success() {
            return Err(CentrifugoError::Status(status));
        }
        let parsed: Response = response.json().await.map_err(CentrifugoError::Transport)?;
        match parsed.error {
            Some(e) => Err(e.into()),
            None => Ok(parsed.result),
        }
    }

    fn now_ms(&self) -> u64 {
        self.inner.started.elapsed().as_millis() as u64 + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(code: i64, temporary: bool) -> CentrifugoError {
        CentrifugoError::Api {
            code,
            message: String::new(),
            temporary,
        }
    }

    #[test]
    fn temporary_errors_are_retried_request_errors_are_not() {
        assert!(api(100, false).is_temporary());
        assert!(api(111, false).is_temporary());
        assert!(api(108, true).is_temporary());
        assert!(!api(102, false).is_temporary(), "unknown channel");
        assert!(!api(107, false).is_temporary(), "bad request");
        assert!(CentrifugoError::Status(StatusCode::BAD_GATEWAY).is_temporary());
        assert!(!CentrifugoError::Status(StatusCode::UNAUTHORIZED).is_temporary());
        assert!(CentrifugoError::Open.is_temporary());
    }

    #[test]
    fn only_infrastructure_errors_count_for_the_breaker() {
        assert!(api(100, true).is_infrastructure());
        assert!(!api(102, false).is_infrastructure());
        assert!(CentrifugoError::Status(StatusCode::SERVICE_UNAVAILABLE).is_infrastructure());
        assert!(!CentrifugoError::Status(StatusCode::UNAUTHORIZED).is_infrastructure());
    }

    #[test]
    fn parses_error_envelope() {
        let r: Response =
            serde_json::from_str(r#"{"error":{"code":102,"message":"unknown channel"}}"#).unwrap();
        let e: CentrifugoError = r.error.unwrap().into();
        assert!(matches!(e, CentrifugoError::Api { code: 102, .. }));
        let ok: Response = serde_json::from_str(r#"{"result":{}}"#).unwrap();
        assert!(ok.error.is_none());
    }
}
