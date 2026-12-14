use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use http_body_util::BodyExt;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

const MAX_ADMIN_ORDERS: usize = 1_000;

use sha2::{Digest, Sha256};

#[derive(Clone)]
struct MutationIdempotency {
    directory: std::path::PathBuf,
    admin: Arc<PrayerAdministration>,
    gate: Arc<tokio::sync::Mutex<Option<AdminCheckpoint>>>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct AdminCheckpoint {
    state: serde_json::Value,
    outcomes: HashMap<String, MutationJournal>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct MutationJournal {
    fingerprint: [u8; 32],
    response: Option<CachedMutation>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct CachedMutation {
    status: u16,
    headers: Vec<(String, Vec<u8>)>,
    body: Vec<u8>,
}

impl AdminCheckpoint {
    fn load(
        dir: &std::path::Path,
        admin: &PrayerAdministration,
        apply: bool,
    ) -> std::io::Result<Self> {
        use std::io::Error;
        let mut checkpoint = Self {
            state: admin.admin_snapshot()?,
            outcomes: HashMap::new(),
        };
        std::fs::create_dir_all(dir)?;
        let probe = dir.join(format!("{}.tmp", Uuid::new_v4()));
        std::fs::File::create_new(&probe)?;
        std::fs::remove_file(probe)?;
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|v| v == "tmp") {
                continue;
            }
            let bytes = std::fs::read(&path)?;
            if path == dir.join("admin.json") {
                let (digest, body): ([u8; 32], String) = serde_json::from_slice(&bytes)?;
                if digest != <[u8; 32]>::from(Sha256::digest(body.as_bytes())) {
                    return Err(Error::other("damaged admin checkpoint"));
                }
                checkpoint = serde_json::from_str(&body)?;
                for (key, journal) in &checkpoint.outcomes {
                    if key.len() != 64
                        || journal.response.clone().and_then(cached_response).is_none()
                    {
                        return Err(Error::other("invalid outcome"));
                    }
                }
            } else {
                let _: MutationJournal = serde_json::from_slice(&bytes)?;
            }
        }
        admin.restore_admin(checkpoint.state.clone(), apply)?;
        Ok(checkpoint)
    }

    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        let directory = path.parent().expect("journal parent");
        std::fs::create_dir_all(directory)?;
        let tmp = path.with_extension("tmp");
        let mut file = std::fs::File::create(&tmp)?;
        let body = serde_json::to_string(self)?;
        let digest: [u8; 32] = Sha256::digest(body.as_bytes()).into();
        file.write_all(&serde_json::to_vec(&(digest, body))?)?;
        file.sync_all()?;
        std::fs::rename(tmp, path)?;
        #[cfg(unix)]
        {
            std::fs::File::open(directory)?.sync_all()?;
            std::fs::File::open(
                directory
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new(".")),
            )?
            .sync_all()?;
        }
        Ok(())
    }
}

use crate::contracts::ErrorBody;

use prayer_api_contracts::{
    RuntimeVirtualCraftOrderReserveResponse, RuntimeVirtualCraftOrdersRequest,
    RuntimeVirtualCraftOrdersResponse, RuntimeVirtualMarketOrdersRequest,
    RuntimeVirtualMarketOrdersResponse, RuntimeVirtualOrderReserveRequest,
    RuntimeVirtualOrderReserveResponse,
};
use prayer_sdk::PrayerAdministration;
use prayer_sdk::SdkError as ApiError;

/// Build router.
pub fn build_v1_resource_router(administration: Arc<PrayerAdministration>) -> Router {
    let directory = administration.mutation_directory();
    resource_router(administration, directory)
}

fn resource_router(
    administration: Arc<PrayerAdministration>,
    directory: std::path::PathBuf,
) -> Router {
    let idempotency = MutationIdempotency {
        gate: Arc::new(tokio::sync::Mutex::new(
            AdminCheckpoint::load(&directory, &administration, true).ok(),
        )),
        directory,
        admin: administration.clone(),
    };
    Router::new()
        .route("/health", get(health))
        .route(
            "/api/v1/admin/virtual-orders",
            get(get_virtual_orders).post(put_virtual_orders),
        )
        .route(
            "/api/v1/admin/virtual-orders/reservations",
            post(reserve_virtual_orders),
        )
        .route(
            "/api/v1/admin/virtual-orders/:order_id/fills",
            post(fill_virtual_order),
        )
        .route(
            "/api/v1/admin/virtual-orders/:order_id/reservation",
            axum::routing::delete(release_virtual_order),
        )
        .route(
            "/api/v1/admin/virtual-craft-orders",
            get(get_virtual_craft_orders).post(put_virtual_craft_orders),
        )
        .route(
            "/api/v1/admin/virtual-craft-orders/reservations",
            post(reserve_virtual_craft_orders),
        )
        .route(
            "/api/v1/admin/virtual-craft-orders/:order_id/fills",
            post(fill_virtual_craft_order),
        )
        .route(
            "/api/v1/admin/virtual-craft-orders/:order_id/reservation",
            axum::routing::delete(release_virtual_craft_order),
        )
        .route(
            "/api/v1/admin/market-movements",
            get(list_inventory_movements),
        )
        .route(
            "/api/v1/admin/market-movements/reservations",
            post(reserve_inventory_movement),
        )
        .route(
            "/api/v1/admin/market-movements/:id/health",
            get(inventory_movement_health),
        )
        .route(
            "/api/v1/admin/market-movements/:id/start",
            post(start_inventory_movement),
        )
        .route(
            "/api/v1/admin/market-movements/:id/complete",
            post(complete_inventory_movement),
        )
        .route(
            "/api/v1/admin/market-movements/:id/fail",
            post(fail_inventory_movement),
        )
        .route(
            "/api/v1/admin/market-movements/:id/release",
            post(release_inventory_movement),
        )
        .route(
            "/api/v1/admin/market-movements/:id/reconcile",
            post(reconcile_inventory_movement),
        )
        .with_state(administration)
        .layer(middleware::from_fn_with_state(
            idempotency,
            enforce_mutation_idempotency,
        ))
        .layer(CorsLayer::permissive())
}

async fn enforce_mutation_idempotency(
    State(state): State<MutationIdempotency>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if request.uri().path() == "/health" {
        if request.extensions().get::<crate::owner::Probe>().is_some() {
            let guard = state.gate.lock().await;
            let Some(current) = guard.as_ref() else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            let count = current.outcomes.len();
            if !matches!(tokio::task::spawn_blocking(move||AdminCheckpoint::load(&state.directory,&state.admin,false)).await,Ok(Ok(c)) if c.outcomes.len()==count)
            {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
        }
        return next.run(request).await;
    }
    if !requires_idempotency(request.method(), request.uri().path()) {
        let guard = state.gate.lock().await;
        if guard.is_none() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        return next.run(request).await;
    }
    if request
        .headers()
        .get_all("idempotency-key")
        .iter()
        .nth(1)
        .is_some()
    {
        return mutation_error(
            StatusCode::BAD_REQUEST,
            "invalid_key",
            "Expected one Idempotency-Key",
        );
    }
    let Some(key) = request
        .headers()
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
    else {
        return mutation_error(
            StatusCode::BAD_REQUEST,
            "idempotency_key_required",
            "Idempotency-Key header is required",
        );
    };
    let method = request.method().clone();
    let uri = request.uri().clone();
    let (parts, body) = request.into_parts();
    let body = match body.collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => {
            return mutation_error(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                &format!("failed to read request body: {error}"),
            )
        }
    };
    let fingerprint = Sha256::digest(&body).into();
    let cache_key = format!("{:x}", Sha256::digest(format!("{method} {uri} {key}")));
    let path = state.directory.join(format!("{cache_key}.json"));
    // The task retains exclusive ownership through durable commit even on client disconnect.
    tokio::spawn(async move {
        let unknown = || {
            mutation_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "checkpoint_failed",
                "Admin checkpoint unavailable",
            )
        };
        let mut guard = state.gate.lock().await;
        let Some(checkpoint) = guard.as_mut() else {
            return unknown();
        };
        if let Some(record) = checkpoint.outcomes.get(&cache_key) {
            if record.fingerprint != fingerprint {
                return mutation_error(
                    StatusCode::CONFLICT,
                    "idempotency_conflict",
                    "idempotency key was reused with a different request",
                );
            }
            return record
                .response
                .clone()
                .and_then(cached_response)
                .unwrap_or_else(unknown);
        }
        // Old receipt-only files cannot establish that stock is still reserved.
        if path.try_exists().unwrap_or(true) {
            return mutation_error(
                StatusCode::CONFLICT,
                "unresolved_effect",
                "Legacy receipt lacks an atomic ledger",
            );
        }
        let mut record = MutationJournal {
            fingerprint,
            response: None,
        };
        let request = Request::from_parts(parts, Body::from(body));
        let response = next.run(request).await;
        let (parts, body) = response.into_parts();
        let body = match body.collect().await {
            Ok(body) => body.to_bytes(),
            Err(error) => {
                return mutation_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response_buffer_failed",
                    &error.to_string(),
                )
            }
        };
        record.response = Some(CachedMutation {
            status: parts.status.as_u16(),
            headers: parts
                .headers
                .iter()
                .map(|(key, value)| (key.to_string(), value.as_bytes().to_vec()))
                .collect(),
            body: body.to_vec(),
        });
        let mut updated = checkpoint.clone();
        updated.outcomes.insert(cache_key, record);
        let path = state.directory.join("admin.json");
        let admin = state.admin.clone();
        let saved = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            updated.state = admin.admin_snapshot()?;
            updated.save(&path)?;
            Ok(updated)
        })
        .await;
        match saved {
            Ok(Ok(updated)) => *checkpoint = updated,
            _ => {
                let _ = state.admin.restore_admin(checkpoint.state.clone(), true);
                *guard = None;
                return unknown();
            }
        }
        Response::from_parts(parts, Body::from(body))
    })
    .await
    .unwrap_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())
}

fn requires_idempotency(method: &Method, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) || path.contains("/plans/") {
        return false;
    }
    path.starts_with("/api/v1/admin/") || path.ends_with("/config")
}

fn cached_response(cached: CachedMutation) -> Option<Response> {
    let mut response = Response::new(Body::from(cached.body));
    *response.status_mut() = StatusCode::from_u16(cached.status).ok()?;
    for (key, value) in cached.headers {
        response.headers_mut().append(
            axum::http::HeaderName::from_bytes(key.as_bytes()).ok()?,
            axum::http::HeaderValue::from_bytes(&value).ok()?,
        );
    }
    Some(response)
}

fn mutation_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(serde_json::json!({
            "error": {"code": code, "message": message, "retryable": code=="checkpoint_failed", "disposition":match code {"unresolved_effect"=>"reconcile","checkpoint_failed"=>"retry_same_key",_=>"stop"}},
            "requestId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response()
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "service": "Prayer", "status": "ok", "utc": Utc::now() }))
}

async fn list_inventory_movements(
    State(administration): State<Arc<PrayerAdministration>>,
) -> Json<prayer_api_contracts::RuntimeInventoryMovementsResponse> {
    Json(administration.inventory_movements())
}

async fn inventory_movement_health(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(id): Path<String>,
) -> Result<
    Json<prayer_api_contracts::RuntimeInventoryMovementHealthDto>,
    (StatusCode, Json<ErrorBody>),
> {
    let id = Uuid::parse_str(&id)
        .map_err(|_| map_api_error(ApiError::BadRequest(format!("invalid movement id '{id}'"))))?;
    administration
        .inventory_movement_health(id)
        .map(Json)
        .map_err(map_api_error)
}

async fn reserve_inventory_movement(
    State(administration): State<Arc<PrayerAdministration>>,
    Json(request): Json<prayer_api_contracts::RuntimeInventoryMovementReserveRequest>,
) -> Result<
    Json<prayer_api_contracts::RuntimeInventoryMovementReserveResponse>,
    (StatusCode, Json<ErrorBody>),
> {
    administration
        .reserve_inventory_movement(request)
        .await
        .map(Json)
        .map_err(map_api_error)
}

async fn transition_inventory_movement(
    administration: &PrayerAdministration,
    id: &str,
    status: prayer_api_contracts::RuntimeInventoryMovementStatusDto,
) -> Result<Json<prayer_api_contracts::RuntimeInventoryMovementDto>, (StatusCode, Json<ErrorBody>)>
{
    let movement_id = Uuid::parse_str(id)
        .map_err(|_| map_api_error(ApiError::BadRequest("invalid movement id".to_string())))?;
    administration
        .transition_inventory_movement(movement_id, status)
        .await
        .map(Json)
        .map_err(map_api_error)
}

macro_rules! inventory_movement_transition_handler {
    ($name:ident, $status:ident) => {
        async fn $name(
            State(administration): State<Arc<PrayerAdministration>>,
            Path(id): Path<String>,
        ) -> Result<
            Json<prayer_api_contracts::RuntimeInventoryMovementDto>,
            (StatusCode, Json<ErrorBody>),
        > {
            transition_inventory_movement(
                administration.as_ref(),
                &id,
                prayer_api_contracts::RuntimeInventoryMovementStatusDto::$status,
            )
            .await
        }
    };
}

inventory_movement_transition_handler!(start_inventory_movement, Running);
inventory_movement_transition_handler!(complete_inventory_movement, Completed);
inventory_movement_transition_handler!(fail_inventory_movement, Failed);
inventory_movement_transition_handler!(release_inventory_movement, Released);

async fn reconcile_inventory_movement(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(id): Path<String>,
    Json(body): Json<crate::contracts::MarketMovementTransitionRequest>,
) -> Result<Json<prayer_api_contracts::RuntimeInventoryMovementDto>, (StatusCode, Json<ErrorBody>)>
{
    let movement_id = Uuid::parse_str(&id)
        .map_err(|_| map_api_error(ApiError::BadRequest("invalid movement id".to_string())))?;
    administration
        .reconcile_inventory_movement(movement_id, &body.reason)
        .await
        .map(Json)
        .map_err(map_api_error)
}

async fn get_virtual_orders(
    State(administration): State<Arc<PrayerAdministration>>,
) -> Result<Response, (StatusCode, Json<ErrorBody>)> {
    Ok(Json(RuntimeVirtualMarketOrdersResponse {
        orders: administration
            .virtual_orders()
            .into_iter()
            .take(MAX_ADMIN_ORDERS)
            .collect(),
    })
    .into_response())
}

async fn put_virtual_orders(
    State(administration): State<Arc<PrayerAdministration>>,
    Json(body): Json<RuntimeVirtualMarketOrdersRequest>,
) -> Result<Response, (StatusCode, Json<ErrorBody>)> {
    if body.orders.len() > MAX_ADMIN_ORDERS {
        return Ok(mutation_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "order_limit_exceeded",
            "virtual order collection exceeds the 1000-order limit",
        ));
    }
    Ok(Json(RuntimeVirtualMarketOrdersResponse {
        orders: administration.replace_virtual_orders(body.orders),
    })
    .into_response())
}

async fn reserve_virtual_orders(
    State(administration): State<Arc<PrayerAdministration>>,
    Json(body): Json<RuntimeVirtualOrderReserveRequest>,
) -> Response {
    let (orders, reservation_results) = administration.reserve_virtual_orders_detailed(body.uses);
    if reservation_results
        .iter()
        .any(|result| result.accepted != result.requested)
    {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "one or more virtual market orders could not be reserved",
        );
    }
    Json(RuntimeVirtualOrderReserveResponse {
        orders,
        reservation_results,
    })
    .into_response()
}

async fn fill_virtual_order(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(order_id): Path<String>,
) -> Response {
    let Some(order) = administration
        .virtual_orders()
        .into_iter()
        .find(|order| order.id == order_id)
    else {
        return mutation_error(
            StatusCode::NOT_FOUND,
            "order_not_found",
            "virtual order not found",
        );
    };
    if order.reserved <= 0 {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "virtual order has no active reservation to fill",
        );
    }
    Json(RuntimeVirtualMarketOrdersResponse {
        orders: administration.fill_virtual_order(&order_id),
    })
    .into_response()
}

async fn release_virtual_order(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(order_id): Path<String>,
) -> Response {
    let Some(order) = administration
        .virtual_orders()
        .into_iter()
        .find(|order| order.id == order_id)
    else {
        return mutation_error(
            StatusCode::NOT_FOUND,
            "order_not_found",
            "virtual order not found",
        );
    };
    if order.reserved <= 0 {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "virtual order has no active reservation to release",
        );
    }
    Json(RuntimeVirtualMarketOrdersResponse {
        orders: administration.release_virtual_order(&order_id),
    })
    .into_response()
}

async fn get_virtual_craft_orders(
    State(administration): State<Arc<PrayerAdministration>>,
) -> Result<Response, (StatusCode, Json<ErrorBody>)> {
    Ok(Json(RuntimeVirtualCraftOrdersResponse {
        orders: administration
            .virtual_craft_orders()
            .into_iter()
            .take(MAX_ADMIN_ORDERS)
            .collect(),
    })
    .into_response())
}

async fn put_virtual_craft_orders(
    State(administration): State<Arc<PrayerAdministration>>,
    Json(body): Json<RuntimeVirtualCraftOrdersRequest>,
) -> Result<Response, (StatusCode, Json<ErrorBody>)> {
    if body.orders.len() > MAX_ADMIN_ORDERS {
        return Ok(mutation_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "order_limit_exceeded",
            "virtual craft order collection exceeds the 1000-order limit",
        ));
    }
    Ok(Json(RuntimeVirtualCraftOrdersResponse {
        orders: administration.replace_virtual_craft_orders(body.orders),
    })
    .into_response())
}

async fn reserve_virtual_craft_orders(
    State(administration): State<Arc<PrayerAdministration>>,
    Json(body): Json<RuntimeVirtualOrderReserveRequest>,
) -> Response {
    let (orders, reservation_results) =
        administration.reserve_virtual_craft_orders_detailed(body.uses);
    if reservation_results
        .iter()
        .any(|result| result.accepted != result.requested)
    {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "one or more virtual craft orders could not be reserved",
        );
    }
    Json(RuntimeVirtualCraftOrderReserveResponse {
        orders,
        reservation_results,
    })
    .into_response()
}

async fn fill_virtual_craft_order(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(order_id): Path<String>,
) -> Response {
    let Some(order) = administration
        .virtual_craft_orders()
        .into_iter()
        .find(|order| order.id == order_id)
    else {
        return mutation_error(
            StatusCode::NOT_FOUND,
            "order_not_found",
            "virtual craft order not found",
        );
    };
    if order.reserved <= 0 {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "virtual craft order has no active reservation to fill",
        );
    }
    Json(RuntimeVirtualCraftOrdersResponse {
        orders: administration.fill_virtual_craft_order(&order_id),
    })
    .into_response()
}

async fn release_virtual_craft_order(
    State(administration): State<Arc<PrayerAdministration>>,
    Path(order_id): Path<String>,
) -> Response {
    let Some(order) = administration
        .virtual_craft_orders()
        .into_iter()
        .find(|order| order.id == order_id)
    else {
        return mutation_error(
            StatusCode::NOT_FOUND,
            "order_not_found",
            "virtual craft order not found",
        );
    };
    if order.reserved <= 0 {
        return mutation_error(
            StatusCode::CONFLICT,
            "reservation_conflict",
            "virtual craft order has no active reservation to release",
        );
    }
    Json(RuntimeVirtualCraftOrdersResponse {
        orders: administration.release_virtual_craft_order(&order_id),
    })
    .into_response()
}

fn map_api_error(error: ApiError) -> (StatusCode, Json<ErrorBody>) {
    let status = match &error {
        ApiError::UnresolvedEffect | ApiError::KeyConflict => StatusCode::CONFLICT,
        ApiError::MarketOwnerUnavailable => StatusCode::CONFLICT,
        ApiError::InvalidMarketBook => StatusCode::BAD_GATEWAY,
        ApiError::SessionNotFound | ApiError::BotNotFound { .. } | ApiError::RunNotFound { .. } => {
            StatusCode::NOT_FOUND
        }
        ApiError::AmbiguousBot { .. } | ApiError::LaneBusy { .. } => StatusCode::CONFLICT,
        ApiError::WaitTimedOut { .. } => StatusCode::REQUEST_TIMEOUT,
        ApiError::ShutdownInProgress => StatusCode::SERVICE_UNAVAILABLE,
        ApiError::InvalidSessionId | ApiError::Engine(_) => StatusCode::BAD_REQUEST,
        ApiError::Client(_) | ApiError::InvalidRuntimeState(_) => StatusCode::BAD_GATEWAY,
        ApiError::BadRequest(_) | ApiError::Command(_) => StatusCode::BAD_REQUEST,
    };
    (
        status,
        Json(ErrorBody {
            error: error.to_string(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use serde_json::Value;
    use tower::ServiceExt;

    async fn response_json(response: Response) -> Value {
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("response body")
            .to_bytes();
        serde_json::from_slice(&bytes).expect("response json")
    }

    #[tokio::test]
    async fn cold_inventory_replay_restores_stock_and_exact_transitions() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let cold = || async {
            let sdk = prayer_sdk::sdk_from_options(
                prayer_sdk::options_from_client(
                    Arc::new(spacemolt_lib_rs::SpacemoltClient::default()),
                    "http://example.invalid",
                )
                .with_state_directory(&dir),
            );
            sdk.inject_test_bot("bot-1", "sample").await.unwrap();
            sdk.inject_market_depth();
            resource_router(Arc::new(sdk.administration()), dir.join("admin"))
        };
        let request = |path: &str, key: &str, body: Value| {
            Request::post(format!("/api/v1/admin/market-movements/{path}"))
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let reserve = |n, key| {
            request(
                "reservations",
                key,
                json!({"sessionId":"bot-1","kind":"sample","claims":[{"sourceKind":"market","ownerId":"market","locationId":"station","itemId":"ore","quantity":n}]}),
            )
        };
        let post = |app: Router, req: Request<Body>| async move {
            let r = app.oneshot(req).await.unwrap();
            let status = r.status();
            let body = response_json(r).await;
            assert_eq!(status, 200, "{body}");
            body
        };
        let accepted = post(cold().await, reserve(7, "one")).await;
        assert_eq!(accepted["accepted"], true, "{accepted}");
        let id = accepted["movement"]["movementId"].as_str().unwrap();
        let list = || {
            Request::get("/api/v1/admin/market-movements")
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            post(cold().await, list()).await["movements"][0],
            accepted["movement"]
        );
        assert_eq!(post(cold().await, reserve(7, "one")).await, accepted);
        assert_eq!(
            post(cold().await, reserve(4, "two")).await["accepted"],
            false
        );
        let start = || request(&format!("{id}/start"), "start", json!({}));
        let running = post(cold().await, start()).await;
        assert_eq!(running["status"], "running");
        assert_eq!(post(cold().await, start()).await, running);
        assert_eq!(post(cold().await, list()).await["movements"][0], running);
        post(
            cold().await,
            request(&format!("{id}/complete"), "done", json!({})),
        )
        .await;
        assert_eq!(
            post(cold().await, reserve(4, "three")).await["accepted"],
            true
        );
    }

    #[tokio::test]
    async fn market_movement_list_route_starts_empty() {
        let router = build_v1_resource_router(Arc::new(PrayerAdministration::default()));
        let response = router
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/v1/admin/market-movements")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = response_json(response).await;
        assert_eq!(body["movements"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn retained_mutations_require_idempotency_keys() {
        let response = build_v1_resource_router(Arc::new(PrayerAdministration::default()))
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/admin/virtual-orders")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"orders":[]}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response_json(response).await["error"]["code"],
            "idempotency_key_required"
        );
    }

    #[tokio::test]
    async fn retained_mutations_replay_and_reject_conflicting_key_reuse() {
        let directory = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let router = resource_router(Arc::new(PrayerAdministration::default()), directory.clone());
        let request = |body: &'static str| {
            axum::http::Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/virtual-orders")
                .header("content-type", "application/json")
                .header("idempotency-key", "same-key")
                .body(Body::from(body))
                .expect("request")
        };
        let first = router
            .clone()
            .oneshot(request(r#"{"orders":[]}"#))
            .await
            .expect("first response");
        let replay = resource_router(Arc::new(PrayerAdministration::default()), directory)
            .oneshot(request(r#"{"orders":[]}"#))
            .await
            .expect("replay response");
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(replay.status(), StatusCode::OK);
        assert_eq!(response_json(first).await, response_json(replay).await);

        let conflict = router
            .oneshot(request(r#"{"orders":[],"different":true}"#))
            .await
            .expect("conflict response");
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(
            response_json(conflict).await["error"]["code"],
            "idempotency_conflict"
        );
    }
}
