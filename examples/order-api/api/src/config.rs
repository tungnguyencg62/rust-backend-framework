use crate::error::AppError;
use std::env;
use std::fmt;

pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub jwt_secret: String,
    pub redis_url: String,
    pub centrifugo_api_url: String,
    pub centrifugo_api_key: String,
    pub centrifugo_client_token_secret: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("port", &self.port)
            .field("database_url", &"<redacted>")
            .field("jwt_secret", &"<redacted>")
            .field("redis_url", &"<redacted>")
            .field("centrifugo_api_url", &"<redacted>")
            .field("centrifugo_api_key", &"<redacted>")
            .field("centrifugo_client_token_secret", &"<redacted>")
            .finish()
    }
}

pub fn load() -> Result<Config, AppError> {
    let port = env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(3000);

    let database_url = env::var("DATABASE_URL")
        .map_err(|_| AppError::Config("thiếu biến DATABASE_URL trong môi trường".to_string()))?;

    let jwt_secret = env::var("JWT_SECRET")
        .map_err(|_| AppError::Config("thiếu biến JWT_SECRET trong môi trường".to_string()))?;

    let redis_url = env::var("REDIS_URL")
        .map_err(|_| AppError::Config("thiếu biến REDIS_URL trong môi trường".to_string()))?;
    let centrifugo_api_url = env::var("CENTRIFUGO_API_URL").map_err(|_| {
        AppError::Config("thiếu biến CENTRIFUGO_API_URL trong môi trường".to_string())
    })?;
    let centrifugo_api_key = env::var("CENTRIFUGO_API_KEY").map_err(|_| {
        AppError::Config("thiếu biến CENTRIFUGO_API_KEY trong môi trường".to_string())
    })?;
    let centrifugo_client_token_secret =
        env::var("CENTRIFUGO_CLIENT_TOKEN_SECRET").map_err(|_| {
            AppError::Config(
                "thiếu biến CENTRIFUGO_CLIENT_TOKEN_SECRET trong môi trường".to_string(),
            )
        })?;
    Ok(Config {
        port,
        database_url,
        jwt_secret,
        redis_url,
        centrifugo_api_url,
        centrifugo_api_key,
        centrifugo_client_token_secret,
    })
}
