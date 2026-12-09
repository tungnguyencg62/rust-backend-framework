//! Client for the GoTrue HTTP API.
//!
//! One instance is shared by the application; it reuses one connection pool.
//! Admin calls authenticate with a short-lived `service_role` token signed
//! with `JWT_SECRET`.

use std::sync::Arc;

use jsonwebtoken::{EncodingKey, Header};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::claims::now_unix;
use crate::config::AuthConfig;

/// Ban duration GoTrue treats as permanent in practice (100 years).
pub const PERMANENT_BAN: &str = "876000h";

const SERVICE_TOKEN_TTL_SECS: i64 = 60;
const MAX_ERROR_BODY: usize = 300;

#[derive(Debug, thiserror::Error)]
pub enum GoTrueError {
    #[error("request to GoTrue failed")]
    Request(#[from] reqwest::Error),
    #[error("GoTrue returned {status}: {body}")]
    Status { status: StatusCode, body: String },
    #[error("cannot sign GoTrue service token")]
    Token(#[from] jsonwebtoken::errors::Error),
}

impl GoTrueError {
    /// HTTP status returned by GoTrue, if the request reached it.
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            GoTrueError::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct GoTrueClient {
    http: reqwest::Client,
    base_url: String,
    service_key: Arc<EncodingKey>,
}

#[derive(Serialize)]
struct ServiceClaims {
    role: &'static str,
    iat: i64,
    exp: i64,
}

#[derive(Serialize)]
struct BanRequest<'a> {
    ban_duration: &'a str,
}

#[derive(Serialize)]
struct DeleteUserRequest {
    should_soft_delete: bool,
}

#[derive(Serialize)]
struct CreateUserRequest<'a> {
    email: &'a str,
    password: &'a str,
    email_confirm: bool,
}

/// The fields of a GoTrue user the framework uses.
#[derive(Debug, Clone, Deserialize)]
pub struct GoTrueUser {
    pub id: Uuid,
    #[serde(default)]
    pub email: Option<String>,
}

impl GoTrueClient {
    pub fn new(config: &AuthConfig) -> Result<Self, GoTrueError> {
        let http = reqwest::Client::builder()
            .timeout(config.gotrue_timeout)
            .build()?;
        let service_key = EncodingKey::from_secret(config.jwt_secret.expose().as_bytes())?;
        Ok(Self {
            http,
            base_url: config.gotrue_url.clone(),
            service_key: Arc::new(service_key),
        })
    }

    /// Ends the GoTrue session of `access_token`, invalidating its refresh
    /// token. Other sessions of the same user are not affected.
    pub async fn logout(&self, access_token: &str) -> Result<(), GoTrueError> {
        let response = self
            .http
            .post(format!("{}/logout?scope=local", self.base_url))
            .bearer_auth(access_token)
            .send()
            .await?;
        check(response).await
    }

    /// Bans the user for `duration` (Go duration syntax, e.g. `"24h"` or
    /// [`PERMANENT_BAN`]). A banned user can neither sign in nor refresh.
    pub async fn ban_user(&self, user_id: Uuid, duration: &str) -> Result<(), GoTrueError> {
        self.set_ban(user_id, duration).await
    }

    pub async fn unban_user(&self, user_id: Uuid) -> Result<(), GoTrueError> {
        self.set_ban(user_id, "none").await
    }

    /// Creates a user with a confirmed email. GoTrue answers 422 when the
    /// email is already registered or the password is too weak.
    pub async fn create_user(
        &self,
        email: &str,
        password: &str,
    ) -> Result<GoTrueUser, GoTrueError> {
        let response = self
            .http
            .post(format!("{}/admin/users", self.base_url))
            .bearer_auth(self.service_token()?)
            .json(&CreateUserRequest {
                email,
                password,
                email_confirm: true,
            })
            .send()
            .await?;
        Ok(ensure_success(response).await?.json().await?)
    }

    /// `None` if GoTrue has no user with this id.
    pub async fn get_user(&self, user_id: Uuid) -> Result<Option<GoTrueUser>, GoTrueError> {
        let response = self
            .http
            .get(format!("{}/admin/users/{user_id}", self.base_url))
            .bearer_auth(self.service_token()?)
            .send()
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(ensure_success(response).await?.json().await?))
    }

    /// Deletes the user for good: identities, sessions and refresh tokens go
    /// with it. Returns `false` if GoTrue had no such user (already deleted).
    pub async fn delete_user(&self, user_id: Uuid) -> Result<bool, GoTrueError> {
        let response = self
            .http
            .delete(format!("{}/admin/users/{user_id}", self.base_url))
            .bearer_auth(self.service_token()?)
            .json(&DeleteUserRequest {
                should_soft_delete: false,
            })
            .send()
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        check(response).await?;
        Ok(true)
    }

    async fn set_ban(&self, user_id: Uuid, duration: &str) -> Result<(), GoTrueError> {
        let response = self
            .http
            .put(format!("{}/admin/users/{user_id}", self.base_url))
            .bearer_auth(self.service_token()?)
            .json(&BanRequest {
                ban_duration: duration,
            })
            .send()
            .await?;
        check(response).await
    }

    fn service_token(&self) -> Result<String, GoTrueError> {
        let now = now_unix();
        let claims = ServiceClaims {
            role: "service_role",
            iat: now,
            exp: now + SERVICE_TOKEN_TTL_SECS,
        };
        Ok(jsonwebtoken::encode(
            &Header::default(),
            &claims,
            &self.service_key,
        )?)
    }
}

async fn check(response: reqwest::Response) -> Result<(), GoTrueError> {
    ensure_success(response).await.map(|_| ())
}

async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response, GoTrueError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let mut body = response.text().await.unwrap_or_default();
    if body.len() > MAX_ERROR_BODY {
        let cut = body.floor_char_boundary(MAX_ERROR_BODY);
        body.truncate(cut);
    }
    Err(GoTrueError::Status { status, body })
}
