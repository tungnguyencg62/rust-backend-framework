//! Every SQL statement on `fw.push_devices`.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Android => "android",
            Platform::Ios => "ios",
        }
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Device {
    pub token: String,
    /// `android` or `ios`.
    pub platform: String,
    pub locale: Option<String>,
    pub app_version: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

/// What a device registration writes.
#[derive(Debug, Clone)]
pub struct Registration<'a> {
    pub token: &'a str,
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub platform: Platform,
    pub locale: Option<&'a str>,
    pub app_version: Option<&'a str>,
}

/// Creates or updates the device. A token registered by another user moves
/// to this one (shared phone, account switch). Then keeps at most
/// `max_devices` per user, dropping the least recently seen.
pub async fn register(
    db: &PgPool,
    r: &Registration<'_>,
    max_devices: u32,
) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO fw.push_devices (token, user_id, session_id, platform, locale, app_version)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (token) DO UPDATE SET
             user_id = EXCLUDED.user_id,
             session_id = EXCLUDED.session_id,
             platform = EXCLUDED.platform,
             locale = EXCLUDED.locale,
             app_version = EXCLUDED.app_version,
             last_seen_at = now()",
    )
    .bind(r.token)
    .bind(r.user_id)
    .bind(r.session_id)
    .bind(r.platform.as_str())
    .bind(r.locale)
    .bind(r.app_version)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM fw.push_devices WHERE token IN (
             SELECT token FROM fw.push_devices WHERE user_id = $1
             ORDER BY last_seen_at DESC, created_at DESC OFFSET $2)",
    )
    .bind(r.user_id)
    .bind(i64::from(max_devices))
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Removes the token if it belongs to `user_id`. True if a row was deleted.
pub async fn unregister(db: &PgPool, user_id: Uuid, token: &str) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM fw.push_devices WHERE token = $1 AND user_id = $2")
        .bind(token)
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn list(db: &PgPool, user_id: Uuid) -> Result<Vec<Device>, sqlx::Error> {
    sqlx::query_as(
        "SELECT token, platform, locale, app_version, created_at, last_seen_at
         FROM fw.push_devices WHERE user_id = $1 ORDER BY last_seen_at DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await
}

/// Tokens of the user's devices, most recently seen first.
pub async fn tokens(db: &PgPool, user_id: Uuid) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT token FROM fw.push_devices WHERE user_id = $1 ORDER BY last_seen_at DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await
}

/// Deletes tokens FCM reported dead, if they still belong to `user_id` (the
/// token may have moved to another user since the job started).
pub async fn delete_dead(
    db: &PgPool,
    user_id: Uuid,
    tokens: &[String],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM fw.push_devices WHERE user_id = $1 AND token = ANY($2)")
        .bind(user_id)
        .bind(tokens)
        .execute(db)
        .await?;
    Ok(result.rows_affected())
}

/// Logout: the devices registered by that session.
pub async fn delete_session(db: &PgPool, session_id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM fw.push_devices WHERE session_id = $1")
        .bind(session_id)
        .execute(db)
        .await?;
    Ok(result.rows_affected())
}

/// Ban: every device of the user.
pub async fn delete_user(conn: &mut PgConnection, user_id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM fw.push_devices WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

/// Devices not registered again for `stale_after` (database clock).
pub async fn delete_stale(db: &PgPool, stale_after: Duration) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM fw.push_devices WHERE last_seen_at < now() - make_interval(secs => $1)",
    )
    .bind(stale_after.as_secs_f64())
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}
