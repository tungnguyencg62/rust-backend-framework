//! Connection and subscription tokens for Centrifugo (HS256).
//!
//! Both carry `aud = "centrifugo"` and `iss` = the application name, which
//! the generated Centrifugo configuration requires.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{EncodingKey, Header};
use serde::Serialize;
use uuid::Uuid;

use crate::channel::Channel;
use crate::config::{RealtimeConfig, TOKEN_AUDIENCE};

#[derive(Serialize)]
struct ConnectionClaims<'a> {
    sub: String,
    aud: &'static str,
    iss: &'a str,
    iat: u64,
    exp: u64,
    /// Server-side subscriptions: the personal channel.
    channels: [String; 1],
}

#[derive(Serialize)]
struct SubscriptionClaims<'a> {
    sub: String,
    channel: &'a str,
    aud: &'static str,
    iss: &'a str,
    iat: u64,
    exp: u64,
}

/// A signed token and its lifetime in seconds.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignedToken {
    pub token: String,
    pub expires_in: u64,
}

#[derive(Clone)]
pub struct TokenSigner {
    key: Arc<EncodingKey>,
    issuer: Arc<str>,
    connection_ttl: Duration,
    subscription_ttl: Duration,
}

impl TokenSigner {
    pub fn new(config: &RealtimeConfig) -> Result<Self, jsonwebtoken::errors::Error> {
        Ok(Self {
            key: Arc::new(EncodingKey::from_secret(
                config.token_secret.expose().as_bytes(),
            )?),
            issuer: config.issuer.as_str().into(),
            connection_ttl: config.connection_ttl,
            subscription_ttl: config.subscription_ttl,
        })
    }

    /// The user is subscribed to `user:#<user_id>` as soon as it connects.
    pub fn connection(&self, user_id: Uuid) -> Result<SignedToken, jsonwebtoken::errors::Error> {
        let (iat, exp, ttl) = times(self.connection_ttl);
        let claims = ConnectionClaims {
            sub: user_id.to_string(),
            aud: TOKEN_AUDIENCE,
            iss: &self.issuer,
            iat,
            exp,
            channels: [Channel::user(user_id).to_string()],
        };
        self.sign(&claims, ttl)
    }

    pub fn subscription(
        &self,
        user_id: Uuid,
        channel: &Channel,
    ) -> Result<SignedToken, jsonwebtoken::errors::Error> {
        let (iat, exp, ttl) = times(self.subscription_ttl);
        let claims = SubscriptionClaims {
            sub: user_id.to_string(),
            channel: channel.as_str(),
            aud: TOKEN_AUDIENCE,
            iss: &self.issuer,
            iat,
            exp,
        };
        self.sign(&claims, ttl)
    }

    fn sign<C: Serialize>(
        &self,
        claims: &C,
        ttl: u64,
    ) -> Result<SignedToken, jsonwebtoken::errors::Error> {
        Ok(SignedToken {
            token: jsonwebtoken::encode(&Header::default(), claims, &self.key)?,
            expires_in: ttl,
        })
    }
}

fn times(ttl: Duration) -> (u64, u64, u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let ttl = ttl.as_secs().max(1);
    (now, now + ttl, ttl)
}

#[cfg(test)]
mod tests {
    use fw_kernel::Secret;
    use jsonwebtoken::{Algorithm, DecodingKey, Validation};

    use super::*;

    fn config() -> RealtimeConfig {
        RealtimeConfig {
            api_url: "http://centrifugo:8000".into(),
            api_key: Secret::new("key"),
            token_secret: Secret::new("0123456789abcdef0123456789abcdef"),
            api_timeout: Duration::from_secs(3),
            breaker_failures: 5,
            breaker_cooldown: Duration::from_secs(5),
            connection_ttl: Duration::from_secs(300),
            subscription_ttl: Duration::from_secs(120),
            event_ttl: Duration::from_secs(60),
            issuer: "myapp".into(),
        }
    }

    fn decode(token: &str) -> serde_json::Value {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&["centrifugo"]);
        validation.set_issuer(&["myapp"]);
        let key = DecodingKey::from_secret(b"0123456789abcdef0123456789abcdef").unwrap();
        jsonwebtoken::decode::<serde_json::Value>(token, &key, &validation)
            .unwrap()
            .claims
    }

    #[test]
    fn connection_token_subscribes_to_the_personal_channel() {
        let user = Uuid::now_v7();
        let signed = TokenSigner::new(&config())
            .unwrap()
            .connection(user)
            .unwrap();
        assert_eq!(signed.expires_in, 300);
        let claims = decode(&signed.token);
        assert_eq!(claims["sub"], user.to_string());
        assert_eq!(claims["channels"][0], format!("user:#{user}"));
        assert_eq!(
            claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap(),
            300
        );
    }

    #[test]
    fn subscription_token_names_the_channel() {
        let user = Uuid::now_v7();
        let channel = Channel::new("posts", "42").unwrap();
        let signed = TokenSigner::new(&config())
            .unwrap()
            .subscription(user, &channel)
            .unwrap();
        assert_eq!(signed.expires_in, 120);
        let claims = decode(&signed.token);
        assert_eq!(claims["channel"], "posts:42");
        assert_eq!(claims["sub"], user.to_string());
    }
}
