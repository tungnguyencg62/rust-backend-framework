use std::time::{SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, errors::ErrorKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::AppError;

/// Phải khớp chính xác GOTRUE_JWT_EXP trong docker-compose.yml.
/// Đây là khoảng hở tối đa denylist cần che — không hơn, không kém.
pub const MAX_TOKEN_LIFETIME_SECS: i64 = 300;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Claims {
    pub sub: Uuid,
    pub session_id: Uuid,
    pub aud: String,
    pub role: String,
    pub email: Option<String>,
    #[serde(default)]
    pub app_metadata: serde_json::Value,
    pub exp: i64,
    pub iat: i64,
}

impl Claims {
    pub fn custom_role(&self) -> Option<&str> {
        self.app_metadata.get("role").and_then(|v| v.as_str())
    }

    pub fn remaining_ttl_secs(&self) -> i64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        (self.exp - now).max(1)
    }
}

pub fn verify(token: &str, secret: &str) -> Result<Claims, AppError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_audience(&["authenticated"]);

    let key = DecodingKey::from_secret(secret.as_bytes())
        .map_err(|e| AppError::Internal(format!("cấu hình JWT secret không hợp lệ: {e}")))?;

    let data = decode::<Claims>(token, &key, &validation)
        .map_err(|e| AppError::Unauthorized(describe_error(&e)))?;

    Ok(data.claims)
}

fn describe_error(e: &jsonwebtoken::errors::Error) -> String {
    match e.kind() {
        ErrorKind::ExpiredSignature => "token đã hết hạn".to_string(),
        ErrorKind::InvalidSignature => "chữ ký token không hợp lệ".to_string(),
        ErrorKind::InvalidAudience => "token không đúng đối tượng sử dụng".to_string(),
        _ => "token không hợp lệ".to_string(),
    }
}
