use std::sync::Arc;

use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use prayer_sdk::PrayerAdministration;
use tower_http::cors::CorsLayer;

/// Build router.
pub fn build_v1_resource_router(_administration: Arc<PrayerAdministration>) -> Router {
    Router::new()
        .route("/health", get(health))
        .layer(CorsLayer::permissive())
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "service": "Prayer", "status": "ok", "utc": Utc::now() }))
}
