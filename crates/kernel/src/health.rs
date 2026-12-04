//! Liveness (`/health`) and readiness (`/ready`) endpoints.
//!
//! - `/health` answers 200 as long as the process can serve HTTP.
//! - `/ready` runs every registered [`HealthCheck`] and answers 503 if any fails.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sqlx::PgPool;

use crate::error::BoxError;

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// A dependency that must be reachable for the application to be ready.
#[async_trait]
pub trait HealthCheck: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    async fn check(&self) -> Result<(), BoxError>;
}

pub struct PostgresCheck(pub PgPool);

#[async_trait]
impl HealthCheck for PostgresCheck {
    fn name(&self) -> &'static str {
        "database"
    }

    async fn check(&self) -> Result<(), BoxError> {
        crate::db::ping(&self.0).await?;
        Ok(())
    }
}

type Checks = Arc<Vec<Arc<dyn HealthCheck>>>;

pub fn router(checks: Vec<Arc<dyn HealthCheck>>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .with_state(Arc::new(checks))
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

#[derive(Serialize)]
struct ReadyResponse {
    status: &'static str,
    checks: BTreeMap<&'static str, &'static str>,
}

async fn ready(State(checks): State<Checks>) -> (StatusCode, Json<ReadyResponse>) {
    let mut results = BTreeMap::new();
    let mut all_ok = true;

    for check in checks.iter() {
        let outcome = match tokio::time::timeout(CHECK_TIMEOUT, check.check()).await {
            Ok(Ok(())) => "ok",
            Ok(Err(e)) => {
                tracing::warn!(check = check.name(), error = %e, "readiness check failed");
                "failed"
            }
            Err(_) => {
                tracing::warn!(check = check.name(), "readiness check timed out");
                "timeout"
            }
        };
        all_ok &= outcome == "ok";
        results.insert(check.name(), outcome);
    }

    let (status, label) = if all_ok {
        (StatusCode::OK, "ready")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "not_ready")
    };
    (
        status,
        Json(ReadyResponse {
            status: label,
            checks: results,
        }),
    )
}
