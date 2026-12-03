use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{error::AppError, order_status::OrderStatus};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Order {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub status: OrderStatus,
    pub total_cents: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OrderItem {
    pub id: Uuid,
    pub order_id: Uuid,
    pub product_id: Uuid,
    pub product_name: String,
    pub unit_price_cents: i32,
    pub quantity: i32,
}

pub struct NewOrderItem {
    pub product_id: Uuid,
    pub quantity: i32,
}

pub async fn create(
    pool: &PgPool,
    customer_id: Uuid,
    items: &[NewOrderItem],
) -> Result<(Order, Vec<OrderItem>), AppError> {
    let mut tx = pool.begin().await?;

    let result = create_within_tx(&mut tx, customer_id, items).await?;

    tx.commit().await?;

    Ok(result)
}

async fn create_within_tx(
    tx: &mut Transaction<'_, Postgres>,
    customer_id: Uuid,
    items: &[NewOrderItem],
) -> Result<(Order, Vec<OrderItem>), AppError> {
    if items.is_empty() {
        return Err(AppError::BadRequest(
            "đơn hàng phải có ít nhất một món".to_string(),
        ));
    }

    let mut staged = Vec::with_capacity(items.len());
    let mut total_cents: i64 = 0;

    for item in items {
        if item.quantity <= 0 {
            return Err(AppError::BadRequest(format!(
                "số lượng phải lớn hơn 0 (sản phẩm {})",
                item.product_id
            )));
        }

        let row: Option<(String, i32)> = sqlx::query_as(
            "SELECT name, price_cents FROM products WHERE id = $1 AND is_active = true FOR UPDATE",
        )
        .bind(item.product_id)
        .fetch_optional(&mut **tx)
        .await?;

        let (name, price_cents) = row.ok_or_else(|| {
            AppError::NotFound(format!(
                "sản phẩm {} không tồn tại hoặc đã ngừng bán",
                item.product_id
            ))
        })?;

        total_cents += price_cents as i64 * item.quantity as i64;
        staged.push((item.product_id, name, price_cents, item.quantity));
    }

    let total_cents = i32::try_from(total_cents).map_err(|_| {
        AppError::BadRequest("tổng tiền đơn hàng vượt quá giới hạn cho phép".to_string())
    })?;

    let order: Order = sqlx::query_as(
        "INSERT INTO orders (customer_id, total_cents) VALUES ($1, $2) 
        RETURNING id, customer_id, status, total_cents, created_at, updated_at",
    )
    .bind(customer_id)
    .bind(total_cents)
    .fetch_one(&mut **tx)
    .await?;

    let mut order_items = Vec::with_capacity(staged.len());

    for (product_id, name, price_cents, quantity) in staged {
        let inserted = sqlx::query_as(
            "INSERT INTO order_items (order_id, product_id, product_name, unit_price_cents, quantity)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, order_id, product_id, product_name, unit_price_cents, quantity",
        )
        .bind(order.id)
        .bind(product_id)
        .bind(name)
        .bind(price_cents)
        .bind(quantity)
        .fetch_one(&mut **tx)
        .await?;

        order_items.push(inserted);
    }

    sqlx::query(
        "INSERT INTO order_events (order_id, from_status, to_status) 
    VALUES ($1, NULL, 'pending')",
    )
    .bind(order.id)
    .execute(&mut **tx)
    .await?;

    insert_outbox_event(
        tx,
        "order",
        order.id,
        "order.created",
        serde_json::json!({
            "order_id": order.id,
            "customer_id": order.customer_id,
            "status": order.status,
            "total_cents": order.total_cents,
        }),
    )
    .await?;

    Ok((order, order_items))
}

async fn find_order_id_by_key(pool: &PgPool, key: &str) -> Result<Option<Uuid>, AppError> {
    let order_id = sqlx::query_scalar("SELECT order_id FROM idempotency_keys WHERE key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(order_id)
}

pub async fn create_or_get_by_idempotency_key(
    pool: &PgPool,
    customer_id: Uuid,
    idempotency_key: &str,
    items: &[NewOrderItem],
) -> Result<(Order, Vec<OrderItem>, bool), AppError> {
    if let Some(order_id) = find_order_id_by_key(pool, idempotency_key).await? {
        let (order, order_items) = find_by_id(pool, order_id).await?.ok_or_else(|| {
            AppError::Internal("order tham chiếu bởi idempotency key không tồn tại".to_string())
        })?;
        return Ok((order, order_items, false));
    }

    let mut tx = pool.begin().await?;

    let (order, order_items) = create_within_tx(&mut tx, customer_id, items).await?;

    let claimed: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO idempotency_keys (key, order_id) VALUES ($1, $2)
         ON CONFLICT (key) DO NOTHING RETURNING order_id",
    )
    .bind(idempotency_key)
    .bind(order.id)
    .fetch_optional(&mut *tx)
    .await?;

    if claimed.is_none() {
        drop(tx);

        let winning_order_id = find_order_id_by_key(pool, idempotency_key)
            .await?
            .ok_or_else(|| {
                AppError::Internal("idempotency key biến mất ngay sau khi xung đột".to_string())
            })?;
        let (winning_order, winning_items) =
            find_by_id(pool, winning_order_id).await?.ok_or_else(|| {
                AppError::Internal("order của người thắng cuộc đua không tồn tại".to_string())
            })?;
        return Ok((winning_order, winning_items, false));
    }
    tx.commit().await?;

    Ok((order, order_items, true))
}

pub async fn find_by_id(
    pool: &PgPool,
    orider_id: Uuid,
) -> Result<Option<(Order, Vec<OrderItem>)>, AppError> {
    let order: Option<Order> = sqlx::query_as(
        "SELECT id, customer_id, status, total_cents, created_at, updated_at
    FROM orders WHERE id = $1",
    )
    .bind(orider_id)
    .fetch_optional(pool)
    .await?;

    let Some(order) = order else {
        return Ok(None);
    };
    let items = sqlx::query_as(
        "SELECT id, order_id, product_id, product_name, unit_price_cents, quantity
         FROM order_items WHERE order_id = $1 ORDER BY id",
    )
    .bind(orider_id)
    .fetch_all(pool)
    .await?;
    Ok(Some((order, items)))
}

pub async fn list_for_customer(
    pool: &PgPool,
    customer_id: Uuid,
    before: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<Order>, AppError> {
    let orders: Vec<Order> = match before {
        Some((created_at, id)) => {
            sqlx::query_as(
                "SELECT id, customer_id, status, total_cents, created_at, updated_at
            FROM orders 
            WHERE customer_id = $1 AND (created_at, id) < ($2, $3)
            ORDER BY created_at DESC, id DESC
            LIMIT $4",
            )
            .bind(customer_id)
            .bind(created_at)
            .bind(id)
            .bind(limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT id, customer_id, status, total_cents, created_at, updated_at
            FROM orders
            WHERE customer_id = $1
            ORDER BY created_at DESC, id DESC
            LIMIT $2",
            )
            .bind(customer_id)
            .bind(limit)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(orders)
}

pub async fn update_status(
    pool: &PgPool,
    order_id: Uuid,
    to_status: OrderStatus,
    actor_id: Uuid,
) -> Result<Order, AppError> {
    let mut tx = pool.begin().await?;
    let current = lock_order(&mut tx, order_id).await?;
    let updated = apply_transition(&mut tx, &current, to_status, actor_id).await?;
    tx.commit().await?;
    Ok(updated)
}

pub async fn cancel_by_customer(
    pool: &PgPool,
    order_id: Uuid,
    customer_id: Uuid,
) -> Result<Order, AppError> {
    let mut tx = pool.begin().await?;
    let current = lock_order(&mut tx, order_id).await?;

    if current.customer_id != customer_id {
        return Err(AppError::NotFound("đơn hàng không tồn tại".to_string()));
    }

    let updated = apply_transition(&mut tx, &current, OrderStatus::Cancelled, customer_id).await?;
    tx.commit().await?;
    Ok(updated)
}

async fn lock_order(tx: &mut Transaction<'_, Postgres>, order_id: Uuid) -> Result<Order, AppError> {
    let current: Option<Order> = sqlx::query_as(
        "SELECT id, customer_id, status, total_cents, created_at, updated_at
         FROM orders WHERE id = $1 FOR UPDATE",
    )
    .bind(order_id)
    .fetch_optional(&mut **tx)
    .await?;

    current.ok_or_else(|| AppError::NotFound("đơn hàng không tồn tại".to_string()))
}

async fn apply_transition(
    tx: &mut Transaction<'_, Postgres>,
    current: &Order,
    to_status: OrderStatus,
    actor_id: Uuid,
) -> Result<Order, AppError> {
    current.status.ensure_can_transition_to(to_status)?;

    let updated: Order = sqlx::query_as(
        "UPDATE orders SET status = $1, updated_at = now() WHERE id = $2
         RETURNING id, customer_id, status, total_cents, created_at, updated_at",
    )
    .bind(to_status)
    .bind(current.id)
    .fetch_one(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO order_events (order_id, from_status, to_status, actor_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(current.id)
    .bind(current.status)
    .bind(to_status)
    .bind(actor_id)
    .execute(&mut **tx)
    .await?;

    insert_outbox_event(
        tx,
        "order",
        current.id,
        "order.status_changed",
        serde_json::json!({
            "order_id": current.id,
            "customer_id": current.customer_id,
            "from_status": current.status,
            "to_status": to_status,
        }),
    )
    .await?;

    Ok(updated)
}

async fn insert_outbox_event(
    tx: &mut Transaction<'_, Postgres>,
    aggregate_type: &str,
    aggregate_id: Uuid,
    event_type: &str,
    payload: serde_json::Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO outbox (aggregate_type, aggregate_id, event_type, payload) 
    VALUES ($1, $2, $3, $4)",
    )
    .bind(aggregate_type)
    .bind(aggregate_id)
    .bind(event_type)
    .bind(payload)
    .execute(&mut **tx)
    .await?;

    Ok(())
}
