use axum::extract::{Path, Query};
use axum::routing::patch;
use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{Merchant, RequireRole};
use crate::{
    auth::AuthUser,
    error::AppError,
    order_status::OrderStatus,
    repository::{
        self,
        order::{self, NewOrderItem},
    },
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/orders", post(create_order).get(list_orders))
        .route("/v1/orders/{order_id}", get(get_order))
        .route("/v1/orders/{order_id}/status", patch(update_order_status))
        .route("/v1/orders/{order_id}/cancel", post(cancel_order))
}

#[derive(Deserialize)]
struct CreateOrderItemRequest {
    product_id: Uuid,
    quantity: i32,
}

#[derive(Deserialize)]
struct CreateOrderRequest {
    items: Vec<CreateOrderItemRequest>,
}

#[derive(Serialize)]
struct OrderItemResponse {
    product_id: Uuid,
    product_name: String,
    unit_price_cents: i32,
    quantity: i32,
}

#[derive(Serialize)]
struct OrderResponse {
    id: Uuid,
    status: OrderStatus,
    total_cents: i32,
    items: Vec<OrderItemResponse>,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    created_at: DateTime<Utc>,
    id: Uuid,
}

fn encode_cursor(created_at: DateTime<Utc>, id: Uuid) -> String {
    let json = serde_json::to_vec(&Cursor { created_at, id }).unwrap();
    URL_SAFE_NO_PAD.encode(json)
}

fn decode_cursor(raw: &str) -> Result<Cursor, AppError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| AppError::BadRequest("cursor không hợp lệ".to_string()))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| AppError::BadRequest("cursor không hợp lệ".to_string()))
}

#[derive(Deserialize)]
struct ListOrdersQuery {
    cursor: Option<String>,
    limit: Option<i64>,
}

#[derive(Serialize)]
struct OrderSummaryResponse {
    id: Uuid,
    status: OrderStatus,
    total_cents: i32,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct ListOrdersResponse {
    items: Vec<OrderSummaryResponse>,
    next_cursor: Option<String>,
}

fn build_order_response(
    order: repository::order::Order,
    items: Vec<repository::order::OrderItem>,
) -> OrderResponse {
    OrderResponse {
        id: order.id,
        status: order.status,
        total_cents: order.total_cents,
        items: items
            .into_iter()
            .map(|item| OrderItemResponse {
                product_id: item.product_id,
                product_name: item.product_name,
                unit_price_cents: item.unit_price_cents,
                quantity: item.quantity,
            })
            .collect(),
        created_at: order.created_at,
    }
}
#[derive(Deserialize)]
struct UpdateOrderStatusRequest {
    status: OrderStatus,
}

async fn update_order_status(
    State(state): State<AppState>,
    RequireRole { user, .. }: RequireRole<Merchant>,
    Path(order_id): Path<Uuid>,
    Json(body): Json<UpdateOrderStatusRequest>,
) -> Result<Json<OrderResponse>, AppError> {
    repository::profile::ensure_exists(&state.db, user.claims.sub).await?;

    let order =
        repository::order::update_status(&state.db, order_id, body.status, user.claims.sub).await?;
    let (_, items) = repository::order::find_by_id(&state.db, order_id)
        .await?
        .ok_or_else(|| AppError::Internal("order vừa cập nhật lại không tìm thấy".to_string()))?;

    Ok(Json(build_order_response(order, items)))
}

async fn create_order(
    State(state): State<AppState>,
    AuthUser { claims, .. }: AuthUser,
    headers: HeaderMap,
    Json(body): Json<CreateOrderRequest>,
) -> Result<(StatusCode, Json<OrderResponse>), AppError> {
    let idempotency_key = headers
        .get("Idempotency-Key")
        .ok_or_else(|| AppError::BadRequest("thiếu header Idempotency-Key".to_string()))?
        .to_str()
        .map_err(|_| AppError::BadRequest("header Idempotency-Key không hợp lệ".to_string()))?;

    repository::profile::ensure_exists(&state.db, claims.sub).await?;

    let items: Vec<NewOrderItem> = body
        .items
        .into_iter()
        .map(|i| NewOrderItem {
            product_id: i.product_id,
            quantity: i.quantity,
        })
        .collect();

    let (new_order, new_items, created) =
        order::create_or_get_by_idempotency_key(&state.db, claims.sub, idempotency_key, &items)
            .await?;

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let response = build_order_response(new_order, new_items);
    Ok((status, Json(response)))
}

async fn get_order(
    State(state): State<AppState>,
    AuthUser { claims, .. }: AuthUser,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderResponse>, AppError> {
    let (order, items) = repository::order::find_by_id(&state.db, order_id)
        .await?
        .filter(|(order, _)| order.customer_id == claims.sub)
        .ok_or_else(|| AppError::NotFound("đơn hàng không tồn tại".to_string()))?;
    Ok(Json(build_order_response(order, items)))
}

async fn list_orders(
    State(state): State<AppState>,
    AuthUser { claims, .. }: AuthUser,
    Query(query): Query<ListOrdersQuery>,
) -> Result<Json<ListOrdersResponse>, AppError> {
    let limit = query.limit.unwrap_or(20).clamp(1, 100);

    let cursor: Option<Cursor> = query.cursor.as_deref().map(decode_cursor).transpose()?;
    let before = cursor.map(|c| (c.created_at, c.id));

    let mut orders =
        repository::order::list_for_customer(&state.db, claims.sub, before, limit + 1).await?;

    let next_cursor = if orders.len() as i64 > limit {
        orders.truncate(limit as usize);
        orders.last().map(|o| encode_cursor(o.created_at, o.id))
    } else {
        None
    };

    let items = orders
        .into_iter()
        .map(|o| OrderSummaryResponse {
            id: o.id,
            status: o.status,
            total_cents: o.total_cents,
            created_at: o.created_at,
        })
        .collect();

    Ok(Json(ListOrdersResponse { items, next_cursor }))
}

async fn cancel_order(
    State(state): State<AppState>,
    AuthUser { claims, .. }: AuthUser,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderResponse>, AppError> {
    let order = repository::order::cancel_by_customer(&state.db, order_id, claims.sub).await?;
    let (_, items) = repository::order::find_by_id(&state.db, order_id)
        .await?
        .ok_or_else(|| AppError::Internal("order vừa hủy lại không tìm thấy".to_string()))?;

    Ok(Json(build_order_response(order, items)))
}
