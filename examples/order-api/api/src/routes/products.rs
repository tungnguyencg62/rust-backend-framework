use axum::{Json, Router, extract::State};

use crate::{
    error::AppError,
    repository::product::{Product, list_active},
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/products", axum::routing::get(list_products))
}

async fn list_products(State(state): State<AppState>) -> Result<Json<Vec<Product>>, AppError> {
    let products = list_active(&state.db).await?;
    Ok(Json(products))
}
