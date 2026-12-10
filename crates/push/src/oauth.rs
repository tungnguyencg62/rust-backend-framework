//! OAuth2 access tokens for the FCM API, from a service account
//! (JWT bearer grant, RFC 7523): the app signs an assertion with the account's
//! RSA key and exchanges it for an access token valid about one hour.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::config::ServiceAccount;

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const ASSERTION_TTL_SECS: u64 = 3600;
/// A token is renewed when less than this is left.
const REFRESH_MARGIN: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("cannot sign the OAuth assertion")]
    Sign(#[from] jsonwebtoken::errors::Error),
    #[error("request to the OAuth token endpoint failed")]
    Transport(#[source] reqwest::Error),
    #[error("OAuth token endpoint answered {status}: {body}")]
    Rejected {
        status: reqwest::StatusCode,
        body: String,
    },
}

impl TokenError {
    /// The service account itself is refused (deleted, key revoked): retrying
    /// will not help until the configuration changes.
    pub fn is_configuration(&self) -> bool {
        matches!(self, TokenError::Rejected { status, .. } if status.is_client_error())
    }
}

#[derive(Serialize)]
struct Assertion<'a> {
    iss: &'a str,
    scope: &'static str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default = "default_expires_in")]
    expires_in: u64,
}

fn default_expires_in() -> u64 {
    3600
}

struct Cached {
    token: String,
    expires_at: SystemTime,
}

/// Cheap to clone; clones share the cached token.
#[derive(Clone)]
pub struct TokenSource {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    client_email: String,
    token_url: String,
    key: EncodingKey,
    cached: Mutex<Option<Cached>>,
}

impl TokenSource {
    pub fn new(
        account: &ServiceAccount,
        token_url: &str,
        http: reqwest::Client,
    ) -> Result<Self, TokenError> {
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                client_email: account.client_email.clone(),
                token_url: token_url.to_string(),
                key: EncodingKey::from_rsa_pem(account.private_key.as_bytes())?,
                cached: Mutex::new(None),
            }),
        })
    }

    /// A valid access token, from the cache or freshly obtained. Concurrent
    /// callers wait for one request instead of each making their own.
    pub async fn token(&self) -> Result<String, TokenError> {
        let mut cached = self.inner.cached.lock().await;
        if let Some(c) = cached.as_ref()
            && c.expires_at > SystemTime::now() + REFRESH_MARGIN
        {
            return Ok(c.token.clone());
        }
        let fresh = self.fetch().await?;
        let token = fresh.token.clone();
        *cached = Some(fresh);
        Ok(token)
    }

    /// Forgets the cached token, e.g. after FCM answered 401.
    pub async fn invalidate(&self) {
        *self.inner.cached.lock().await = None;
    }

    async fn fetch(&self) -> Result<Cached, TokenError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let claims = Assertion {
            iss: &self.inner.client_email,
            scope: SCOPE,
            aud: &self.inner.token_url,
            iat: now,
            exp: now + ASSERTION_TTL_SECS,
        };
        let assertion =
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.inner.key)?;
        // A JWT contains only URL-safe characters; the grant type is encoded by hand.
        let body = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
        );
        let response = self
            .inner
            .http
            .post(&self.inner.token_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(TokenError::Transport)?;
        let status = response.status();
        if !status.is_success() {
            let mut body = response.text().await.unwrap_or_default();
            body.truncate(body.floor_char_boundary(300));
            return Err(TokenError::Rejected { status, body });
        }
        let parsed: TokenResponse = response.json().await.map_err(TokenError::Transport)?;
        Ok(Cached {
            token: parsed.access_token,
            expires_at: SystemTime::now() + Duration::from_secs(parsed.expires_in),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::account_json;
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn exchanges_a_signed_assertion_and_caches_the_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains(
                "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"access_token": "ya29.test", "expires_in": 3599}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let url = format!("{}/token", server.uri());
        let account = ServiceAccount::from_json(&account_json(&url)).unwrap();
        let source = TokenSource::new(&account, &url, reqwest::Client::new()).unwrap();

        assert_eq!(source.token().await.unwrap(), "ya29.test");
        assert_eq!(source.token().await.unwrap(), "ya29.test"); // cached: one request

        // The assertion is an RS256 JWT for the account, verifiable with its public key.
        let request = &server.received_requests().await.unwrap()[0];
        let body = String::from_utf8_lossy(&request.body).to_string();
        let assertion = body.split("assertion=").nth(1).unwrap();
        let header = jsonwebtoken::decode_header(assertion).unwrap();
        assert_eq!(header.alg, Algorithm::RS256);
        let payload = assertion.split('.').nth(1).unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        assert_eq!(
            claims["iss"],
            "fw-test@demo-project.iam.gserviceaccount.com"
        );
        assert_eq!(claims["scope"], SCOPE);
        assert_eq!(claims["aud"], url);
    }

    #[tokio::test]
    async fn refused_accounts_are_configuration_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(400).set_body_string(r#"{"error":"invalid_grant"}"#),
            )
            .mount(&server)
            .await;
        let url = format!("{}/token", server.uri());
        let account = ServiceAccount::from_json(&account_json(&url)).unwrap();
        let source = TokenSource::new(&account, &url, reqwest::Client::new()).unwrap();
        let err = source.token().await.unwrap_err();
        assert!(err.is_configuration(), "{err}");
    }
}
