use std::time::Duration;

use fw_kernel::{ConfigError, Env};
use serde::Deserialize;

/// Longest `ttl` FCM accepts: 4 weeks.
pub const MAX_TTL_SECS: u64 = 2_419_200;

/// Push is enabled only when `PUSH_FCM_CREDENTIALS_FILE` is set.
///
/// | Variable | Default |
/// |---|---|
/// | `PUSH_FCM_CREDENTIALS_FILE` | unset: push disabled; path of the Firebase service account JSON |
/// | `PUSH_FCM_ENDPOINT` | `https://fcm.googleapis.com` |
/// | `PUSH_FCM_TOKEN_URL` | `token_uri` of the credentials file |
/// | `PUSH_TIMEOUT_SECS` | `10` |
/// | `PUSH_BREAKER_FAILURES` | `5` |
/// | `PUSH_BREAKER_COOLDOWN_SECS` | `10` |
/// | `PUSH_TTL_SECS` | `86400`, at most `2419200` (4 weeks) |
/// | `PUSH_MAX_DEVICES_PER_USER` | `20` |
/// | `PUSH_DEVICE_STALE_DAYS` | `60` |
#[derive(Clone)]
pub struct PushConfig {
    pub credentials: ServiceAccount,
    /// Without trailing slash.
    pub fcm_endpoint: String,
    pub token_url: String,
    pub timeout: Duration,
    pub breaker_failures: u32,
    pub breaker_cooldown: Duration,
    pub ttl: Duration,
    pub max_devices_per_user: u32,
    pub device_stale_after: Duration,
}

impl std::fmt::Debug for PushConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushConfig")
            .field("project_id", &self.credentials.project_id)
            .field("client_email", &self.credentials.client_email)
            .field("fcm_endpoint", &self.fcm_endpoint)
            .field("token_url", &self.token_url)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

/// The fields of a Google service account key file the client uses.
#[derive(Clone, Deserialize)]
pub struct ServiceAccount {
    pub project_id: String,
    pub client_email: String,
    /// PEM, PKCS#8. Never logged.
    pub private_key: String,
    #[serde(default = "default_token_uri")]
    pub token_uri: String,
}

impl std::fmt::Debug for ServiceAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceAccount")
            .field("project_id", &self.project_id)
            .field("client_email", &self.client_email)
            .field("token_uri", &self.token_uri)
            .finish_non_exhaustive()
    }
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".into()
}

impl ServiceAccount {
    /// Parses a service account key file and checks that its private key is
    /// a usable RSA key.
    pub fn from_json(json: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct File {
            #[serde(rename = "type")]
            kind: Option<String>,
            #[serde(flatten)]
            account: ServiceAccount,
        }
        let file: File = serde_json::from_str(json)
            .map_err(|e| format!("not a service account key file: {e}"))?;
        if file.kind.as_deref().is_some_and(|k| k != "service_account") {
            return Err("\"type\" must be \"service_account\"".into());
        }
        let account = file.account;
        if account.project_id.is_empty() || account.client_email.is_empty() {
            return Err("project_id and client_email must not be empty".into());
        }
        jsonwebtoken::EncodingKey::from_rsa_pem(account.private_key.as_bytes())
            .map_err(|e| format!("private_key is not an RSA key: {e}"))?;
        Ok(account)
    }
}

impl PushConfig {
    /// `None` when `PUSH_FCM_CREDENTIALS_FILE` is not set.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        let path = Env::parse(|env| env.optional::<String>("PUSH_FCM_CREDENTIALS_FILE"))?;
        let Some(path) = path else {
            return Ok(None);
        };
        Env::parse(|env| {
            let credentials = match std::fs::read_to_string(&path) {
                Err(e) => {
                    env.invalid(
                        "PUSH_FCM_CREDENTIALS_FILE",
                        format!("cannot read {path}: {e}"),
                    );
                    None
                }
                Ok(json) => match ServiceAccount::from_json(&json) {
                    Ok(account) => Some(account),
                    Err(e) => {
                        env.invalid("PUSH_FCM_CREDENTIALS_FILE", format!("{path}: {e}"));
                        None
                    }
                },
            };
            let endpoint: String = env.or("PUSH_FCM_ENDPOINT", "https://fcm.googleapis.com".into());
            if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
                env.invalid("PUSH_FCM_ENDPOINT", "must start with http:// or https://");
            }
            let token_url: Option<String> = env.optional("PUSH_FCM_TOKEN_URL");
            let timeout = env.secs("PUSH_TIMEOUT_SECS", 10);
            if timeout.is_zero() {
                env.invalid("PUSH_TIMEOUT_SECS", "must be greater than 0");
            }
            let ttl = env.secs("PUSH_TTL_SECS", 86_400);
            if ttl.is_zero() || ttl.as_secs() > MAX_TTL_SECS {
                env.invalid("PUSH_TTL_SECS", format!("must be 1 to {MAX_TTL_SECS}"));
            }
            let max_devices: u32 = env.or("PUSH_MAX_DEVICES_PER_USER", 20);
            if max_devices == 0 {
                env.invalid("PUSH_MAX_DEVICES_PER_USER", "must be at least 1");
            }
            let stale_days: u64 = env.or("PUSH_DEVICE_STALE_DAYS", 60);
            if stale_days == 0 {
                env.invalid("PUSH_DEVICE_STALE_DAYS", "must be at least 1");
            }
            credentials.map(|credentials| PushConfig {
                token_url: token_url.unwrap_or_else(|| credentials.token_uri.clone()),
                credentials,
                fcm_endpoint: endpoint.trim_end_matches('/').to_string(),
                timeout,
                breaker_failures: env.or("PUSH_BREAKER_FAILURES", 5),
                breaker_cooldown: env.secs("PUSH_BREAKER_COOLDOWN_SECS", 10),
                ttl,
                max_devices_per_user: max_devices,
                device_stale_after: Duration::from_secs(stale_days * 86_400),
            })
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// RSA 2048 test key (PKCS#8), generated for the tests only.
    pub(crate) const TEST_KEY: &str = include_str!("../tests/data/test-key.pem");

    pub(crate) fn account_json(token_uri: &str) -> String {
        serde_json::json!({
            "type": "service_account",
            "project_id": "demo-project",
            "private_key_id": "abc",
            "private_key": TEST_KEY,
            "client_email": "fw-test@demo-project.iam.gserviceaccount.com",
            "token_uri": token_uri,
        })
        .to_string()
    }

    #[test]
    fn parses_a_service_account_file() {
        let account =
            ServiceAccount::from_json(&account_json("https://example.com/token")).unwrap();
        assert_eq!(account.project_id, "demo-project");
        assert_eq!(account.token_uri, "https://example.com/token");
    }

    #[test]
    fn rejects_bad_files() {
        assert!(ServiceAccount::from_json("{}").is_err());
        let mut v: serde_json::Value =
            serde_json::from_str(&account_json("https://example.com/token")).unwrap();
        v["type"] = "authorized_user".into();
        assert!(
            ServiceAccount::from_json(&v.to_string())
                .unwrap_err()
                .contains("type")
        );
        v["type"] = "service_account".into();
        v["private_key"] = "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n".into();
        assert!(
            ServiceAccount::from_json(&v.to_string())
                .unwrap_err()
                .contains("RSA")
        );
    }
}
