use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::AppError;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Product {
    pub id: Uuid,
    pub name: String,
    pub price_cents: i32,
}

pub async fn list_active(pool: &PgPool) -> Result<Vec<Product>, AppError> {
    let products = sqlx::query_as::<_, Product>(
        "SELECT id, name, price_cents FROM products WHERE is_active = true ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    Ok(products)
}

