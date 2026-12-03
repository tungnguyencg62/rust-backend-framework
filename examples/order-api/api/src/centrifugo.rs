use std::time::Duration;

use jsonwebtoken::{EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;

pub const CONNECTION_TOKEN_TTL_SECS: i64 = 60;

pub const DISCONNECT_CODE_LOGGED_OUT: u32 = 4001;
pub const DISCONNECT_CODE_BANNED: u32 = 4000;

#[derive(Serialize)]
struct DisconnectRequest<'a> {
    user: &'a str,
    disconnect: DisconnectInfo<'a>,
}

#[derive(Serialize)]
struct DisconnectInfo<'a> {
    code: u32,
    reason: &'a str,
}

#[derive(Debug, thiserror::Error)]
pub enum CentrifugoError {
    #[error("centrifugo request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("centrifugo returned error {code}: {message}")]
    Api { code: i64, message: String },
}

#[derive(Clone)]
pub struct CentrifugoClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
}

#[derive(Serialize)]
struct PublishRequest<'a> {
    channel: &'a str,
    data: Value,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    code: i64,
    message: String,
}

#[derive(Deserialize)]
struct ApiEnvelope {
    #[serde(default)]
    error: Option<ApiErrorBody>,
}
#[derive(Serialize)]
struct ConnectionClaims<'a> {
    sub: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before unix epoch")
        .as_secs() as i64
}
/// Ký một JWT HS256 riêng cho Centrifugo, dùng secret độc lập với GoTrue.
/// `user_id` lấy từ `AuthUser.claims.sub` đã được GoTrue xác thực trước đó —
/// hàm này không tự xác thực ai, chỉ đóng gói identity đã có sẵn thành
/// token mà Centrifugo hiểu.
pub fn mint_connection_token(
    user_id: &str,
    secret: &str,
) -> Result<String, jsonwebtoken::errors::Error> {
    let now = now_unix();
    let claims = ConnectionClaims {
        sub: user_id,
        aud: "authenticated",
        iat: now,
        exp: now + CONNECTION_TOKEN_TTL_SECS,
    };
    let encoding_key = EncodingKey::from_secret(secret.as_bytes())?;
    encode(&Header::default(), &claims, &encoding_key)
}
impl CentrifugoClient {
    pub fn new(config: &Config) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("failed to build reqwest client"),
            base_url: config.centrifugo_api_url.clone(),
            api_key: config.centrifugo_api_key.clone(),
        }
    }

    pub async fn publish(&self, channel: &str, data: Value) -> Result<(), CentrifugoError> {
        let url = format!("{}/api/publish", self.base_url);

        let resp = self
            .http
            .post(&url)
            .header("X-API-Key", &self.api_key)
            .json(&PublishRequest { channel, data })
            .send()
            .await?
            .error_for_status()?;

        let envelope: ApiEnvelope = resp.json().await?;
        if let Some(error) = envelope.error {
            return Err(CentrifugoError::Api {
                code: error.code,
                message: error.message,
            });
        }

        Ok(())
    }

    pub async fn disconnect_user(
        &self,
        user_id: &str,
        code: u32,
        reason: &str,
    ) -> Result<(), CentrifugoError> {
        let url = format!("{}/api/disconnect", self.base_url);
        let _resp = self
            .http
            .post(&url)
            .header("X-API-Key", &self.api_key)
            .json(&DisconnectRequest {
                user: user_id,
                disconnect: DisconnectInfo { code, reason },
            })
            .send()
            .await?
            .error_for_status()?;
        let envelope: ApiEnvelope = _resp.json().await?;
        if let Some(err) = envelope.error {
            return Err(CentrifugoError::Api {
                code: err.code,
                message: err.message,
            });
        }
        Ok(())
    }
}

