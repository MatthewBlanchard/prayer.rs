use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use prayer_actions::{Action, RunId, ACTION_SCHEMA_VERSION};
use prayer_sdk::{ActionRunHandle, PrayerSdk, RunStatus, SdkError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::contracts::*;

const API_VERSION: &str = "1.0";
const MAX_ACTIONS: usize = 256;

#[derive(Clone)]
struct V1State {
    sdk: Arc<PrayerSdk>,
    world_history: Arc<Mutex<VecDeque<(u64, Arc<prayer_state::WorldState>)>>>,
    world_domains: Arc<Mutex<WorldDomainCache>>,
}

const WORLD_HISTORY_LIMIT: usize = 32;
const JS_SAFE_INT_MASK: u64 = (1_u64 << 53) - 1;

#[derive(Default)]
struct WorldDomainCache {
    observed_world_version: Option<u64>,
    state: Option<Arc<prayer_state::WorldState>>,
    map: Option<Arc<prayer_state::RuntimeGalaxyMapSnapshotDto>>,
    resources: Option<Arc<prayer_state::RuntimeGalaxyResourcesDto>>,
    wildlife: Option<Arc<prayer_state::RuntimeGalaxyWildlifeDto>>,
    catalog: Option<Arc<prayer_state::RuntimeGalaxyCatalogDto>>,
    updated_at_utc: chrono::DateTime<chrono::Utc>,
    versions: WorldDomainVersions,
}

#[derive(Clone, Copy, Default)]
struct WorldDomainVersions {
    map: u64,
    resources: u64,
    wildlife: u64,
    markets: u64,
    storage: u64,
    facilities: u64,
    observations: u64,
    communications: u64,
    factions: u64,
}

#[derive(Debug, Default, Deserialize)]
struct V1StateQuery {
    fleet_version: Option<u64>,
    world_version: Option<u64>,
    map_version: Option<u64>,
    resources_version: Option<u64>,
    wildlife_version: Option<u64>,
    markets_version: Option<u64>,
    storage_version: Option<u64>,
    facilities_version: Option<u64>,
    observations_version: Option<u64>,
    communications_version: Option<u64>,
    factions_version: Option<u64>,
    catalog_version: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1StateVersions {
    fleet: u64,
    world: u64,
    map: u64,
    resources: u64,
    wildlife: u64,
    markets: u64,
    storage: u64,
    facilities: u64,
    observations: u64,
    communications: u64,
    factions: u64,
    catalog: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1WorldState {
    #[serde(skip_serializing_if = "Option::is_none")]
    map: Option<Arc<prayer_state::RuntimeGalaxyMapSnapshotDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<Arc<prayer_state::RuntimeGalaxyResourcesDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wildlife: Option<Arc<prayer_state::RuntimeGalaxyWildlifeDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_markets: Option<HashMap<String, prayer_state::StationMarketData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_market_delta: Option<V1StationMarketDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    storage_by_player: Option<HashMap<String, HashMap<String, HashMap<String, i64>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_storage_by_faction_poi: Option<HashMap<String, HashMap<String, HashMap<String, i64>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facilities_by_poi: Option<HashMap<String, prayer_state::PoiFacilitiesSnapshot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    owned_facilities_by_player: Option<HashMap<String, prayer_state::CanonicalFacilityResponse>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    owned_facilities_by_faction: Option<HashMap<String, prayer_state::CanonicalFacilityResponse>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_passengers: Option<HashMap<String, prayer_state::PassengerState>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    salvage_by_poi: Option<HashMap<String, prayer_state::SalvageData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_sightings: Option<HashMap<String, prayer_state::AgentSightingData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_messages_by_session: Option<HashMap<String, Vec<prayer_state::ChatMessageData>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_by_session: Option<HashMap<String, prayer_state::FactionSnapshotData>>,
    updated_at_utc: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1StationMarketDelta {
    base_version: u64,
    upsert: HashMap<String, prayer_state::StationMarketData>,
    remove: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1StateResponse {
    versions: V1StateVersions,
    fleet: Option<prayer_state::FleetSnapshot>,
    world: Option<V1WorldState>,
    catalog: Option<Arc<prayer_state::RuntimeGalaxyCatalogDto>>,
}

fn station_market_delta(
    base_version: u64,
    previous: &HashMap<String, prayer_state::StationMarketData>,
    current: &HashMap<String, prayer_state::StationMarketData>,
) -> V1StationMarketDelta {
    let upsert = current.iter()
        .filter(|(id, market)| previous.get(*id) != Some(*market))
        .map(|(id, market)| (id.clone(), market.clone()))
        .collect();
    let mut remove: Vec<_> = previous.keys().filter(|id| !current.contains_key(*id)).cloned().collect();
    remove.sort();
    V1StationMarketDelta { base_version, upsert, remove }
}

fn fleet_version(fleet: &prayer_state::FleetSnapshot) -> u64 {
    fleet_version_for(fleet.bots.iter().map(|(id, bot)| {
        (id.as_str(), bot.version.wrapping_mul(2) + u64::from(bot.connection == prayer_state::BotConnectionState::Connected))
    }))
}

fn fleet_version_for<'a>(bots: impl IntoIterator<Item = (&'a str, u64)>) -> u64 {
    let mut bots: Vec<_> = bots.into_iter().collect();
    bots.sort_unstable_by(|l, r| l.0.cmp(r.0));
    let mut hash = 0xcbf29ce484222325_u64;
    for (id, version) in bots {
        for byte in (id.len() as u64).to_le_bytes().into_iter().chain(id.bytes()).chain(version.to_le_bytes()) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    hash & JS_SAFE_INT_MASK
}

#[derive(Debug)]
pub enum V1Error {
    Sdk(SdkError),
    Validation(String),
    MarketRateLimited(Option<u64>),
    Fresh(prayer_sdk::FreshError),
    Internal(String),
    Unauthorized,
}

impl From<SdkError> for V1Error {
    fn from(value: SdkError) -> Self { Self::Sdk(value) }
}

impl IntoResponse for V1Error {
    fn into_response(self) -> Response {
        let request_id = Uuid::new_v4().to_string();
        let (status, code, message, retryable, details) = match self {
            Self::Validation(m) => (StatusCode::UNPROCESSABLE_ENTITY, "validation", m, false, None),
            Self::Fresh(error) => {
                use prayer_sdk::FreshError::*;
                let (s, c) = match error {
                    Conflict => (StatusCode::CONFLICT, "lane_busy"),
                    Throttled => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
                    Timeout => (StatusCode::GATEWAY_TIMEOUT, "refresh_timeout"),
                    Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "refresh_unavailable"),
                };
                (s, c, error.to_string(), true, None)
            }
            Self::MarketRateLimited(ms) => (
                StatusCode::TOO_MANY_REQUESTS, "rate_limited", "market read rate limited".into(),
                true, ms.map(|ms| json!({"retryAfterMs": ms})),
            ),
            Self::Internal(m) => (StatusCode::INTERNAL_SERVER_ERROR, "internal", m, false, None),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized", "valid bearer authentication is required".into(), false, None),
            Self::Sdk(error) => map_sdk_error(error),
        };
        let body = V1ErrorEnvelope {
            error: V1ErrorDetail {
                disposition: match code {
                    "lane_busy" => prayer_sdk::Disposition::WaitForOwner,
                    _ if retryable => prayer_sdk::Disposition::RetrySameKey,
                    _ => prayer_sdk::Disposition::Stop,
                },
                code: code.into(),
                message,
                retryable,
                details,
            },
            request_id: request_id.clone(),
        };
        let mut response = (status, Json(body)).into_response();
        response.headers_mut().insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_str(&request_id).expect("UUID is a valid header value"),
        );
        response
    }
}

fn map_sdk_error(error: SdkError) -> (StatusCode, &'static str, String, bool, Option<Value>) {
    let msg = error.to_string();
    match error {
        SdkError::BotNotFound { .. } | SdkError::SessionNotFound => (StatusCode::NOT_FOUND, "bot_not_found", msg, false, None),
        SdkError::AmbiguousBot { .. } => (StatusCode::CONFLICT, "ambiguous_bot", msg, false, None),
        SdkError::RunNotFound { .. } => (StatusCode::NOT_FOUND, "run_not_found", msg, false, None),
        SdkError::WaitTimedOut { .. } => (StatusCode::REQUEST_TIMEOUT, "wait_timed_out", msg, true, None),
        SdkError::LaneBusy { owner, run_id, generation } => {
            let kind = match owner {
                prayer_sdk::LaneOwner::Manual => "action_run",
                prayer_sdk::LaneOwner::Controller { .. } => "controller",
            };
            (StatusCode::CONFLICT, "lane_busy", msg, false, Some(json!({"ownerKind": kind, "runId": run_id.0, "generation": generation})))
        }
        SdkError::MarketOwnerUnavailable => (StatusCode::CONFLICT, "market_owner_unavailable", msg, false, None),
        SdkError::InvalidMarketBook => (StatusCode::BAD_GATEWAY, "invalid_market_book", msg, false, None),
        SdkError::ShutdownInProgress => (StatusCode::SERVICE_UNAVAILABLE, "shutdown_in_progress", msg, true, None),
        SdkError::Client(e) => (
            StatusCode::SERVICE_UNAVAILABLE, "upstream_unavailable", msg, e.is_retryable(),
            e.retry_after().map(|d| json!({"retryAfterMs": d.as_millis()})),
        ),
        SdkError::BadRequest(_) | SdkError::Command(_) | SdkError::InvalidSessionId => (StatusCode::BAD_REQUEST, "invalid_request", msg, false, None),
        SdkError::Engine(_) | SdkError::InvalidRuntimeState(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal", msg, false, None),
    }
}

fn auth_from_env() -> AuthState {
    AuthState { token: std::env::var("PRAYER_API_TOKEN").ok().filter(|t| !t.trim().is_empty()) }
}

pub fn build_v1_router(sdk: Arc<PrayerSdk>) -> Router {
    router_with_auth(sdk, auth_from_env())
}

pub fn protect_extension_routes(routes: Router) -> Router {
    extension_routes(routes, auth_from_env())
}

fn extension_routes(routes: Router, auth: AuthState) -> Router {
    routes
        .layer(middleware::from_fn_with_state(auth, authorize))
        .layer(middleware::from_fn(add_request_id))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

fn router_with_auth(sdk: Arc<PrayerSdk>, auth: AuthState) -> Router {
    let state = V1State {
        sdk,
        world_history: Arc::new(Mutex::new(VecDeque::new())),
        world_domains: Arc::new(Mutex::new(WorldDomainCache::default())),
    };
    extension_routes(
        Router::new()
            .route("/api/v1/meta", get(meta))
            .route("/api/v1/state", get(get_state))
            .route("/api/v1/markets/book", post(get_watched_market_book))
            .route("/api/v1/routes/fuel", post(fuel_quotes))
            .route("/api/v1/fleet/fuel", get(fleet_fuel))
            .route("/api/v1/routes", post(select_routes))
            .route("/api/v1/bots", get(list_bots))
            .route("/api/v1/bots/register", post(register_bot))
            .route("/api/v1/bots/:bot_id", get(get_bot))
            .route("/api/v1/bots/:bot_id/fresh-state", get(fresh_state))
            .route("/api/v1/bots/:bot_id/queue", get(get_queue))
            .route("/api/v1/bots/:bot_id/queue/normal", get(get_normal_queue))
            .route("/api/v1/bots/:bot_id/halt", post(halt_bot))
            .route("/api/v1/bots/:bot_id/action-runs", post(start_action_run))
            .route("/api/v1/bots/:bot_id/action-runs/:run_id", get(get_action_run))
            .route("/api/v1/bots/:bot_id/action-runs/:run_id/cancel", post(cancel_action_run))
            .with_state(state),
        auth,
    )
}

#[derive(Clone)]
struct AuthState {
    token: Option<String>,
}

async fn authorize(State(auth): State<AuthState>, request: axum::http::Request<Body>, next: Next) -> Response {
    let Some(token) = auth.token else { return next.run(request).await; };
    let expected = format!("Bearer {token}");
    if request.headers().get("authorization").and_then(|v| v.to_str().ok()) == Some(expected.as_str()) {
        next.run(request).await
    } else {
        V1Error::Unauthorized.into_response()
    }
}

async fn add_request_id(request: axum::http::Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    if !response.headers().contains_key("x-request-id") {
        let id = Uuid::new_v4().to_string();
        response.headers_mut().insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_str(&id).expect("UUID is a valid header value"),
        );
    }
    response
}

async fn meta() -> Json<V1MetaResponse> {
    Json(V1MetaResponse {
        api_version: API_VERSION,
        server_version: env!("CARGO_PKG_VERSION"),
        action_schema_version: ACTION_SCHEMA_VERSION,
        capabilities: vec![
            "action_runs", "durable_run_progress", "section_freshness", "conditional_state",
            "conditional_world_sections", "keyed_market_deltas", "watched_market_book", "cached_routes",
        ],
    })
}

async fn get_state(State(state): State<V1State>, Query(query): Query<V1StateQuery>) -> Result<Response, V1Error> {
    let started = Instant::now();
    let snapshot = state.sdk.host_state().await;
    let snapshot_ms = started.elapsed().as_millis();
    let ws = &snapshot.world.state;
    let catalog_version = ws.catalog.version.clone().unwrap_or_default();
    let fleet_version = fleet_version(&snapshot.fleet);
    let world_version = snapshot.world.version;

    let (dv, market_changed, cached_map, cached_resources, cached_wildlife, cached_catalog, updated_at_utc) = {
        let mut guard = state.world_domains.lock().await;
        let d = &mut *guard;
        let mut market_changed = false;
        if d.observed_world_version != Some(world_version) {
            let prev = d.state.as_deref();
            let diff = |f: fn(&prayer_state::WorldState, &prayer_state::WorldState) -> bool| {
                prev.is_none_or(|p| f(p, ws))
            };
            macro_rules! bump {
                ($field:ident, $changed:expr) => { if $changed { d.versions.$field = world_version; } };
            }
            let galaxy_changed = prev.is_none_or(|p| !Arc::ptr_eq(&p.galaxy, &ws.galaxy));
            if galaxy_changed || d.map.is_none() || d.resources.is_none() {
                let next_map = prayer_sdk::state_mapping::map_shared_galaxy_map(ws.galaxy.as_ref())?;
                let map_changed = d.map.as_deref() != Some(&next_map);
                bump!(map, prev.is_none() || map_changed);
                if map_changed || d.map.is_none() {
                    d.map = Some(Arc::new(next_map));
                }
                let next_resources = prayer_sdk::state_mapping::map_galaxy_resources(ws.galaxy.as_ref(), None, &HashMap::new())?;
                let res_changed = d.resources.as_deref() != Some(&next_resources);
                bump!(resources, prev.is_none() || res_changed);
                if res_changed || d.resources.is_none() {
                    d.resources = Some(Arc::new(next_resources));
                }
            }
            let wildlife_changed = diff(|p, c| p.wildlife_by_poi != c.wildlife_by_poi);
            if wildlife_changed || d.wildlife.is_none() {
                let next_wildlife = prayer_sdk::state_mapping::map_shared_galaxy_wildlife(&ws.wildlife_by_poi);
                let wild_dto_changed = d.wildlife.as_deref() != Some(&next_wildlife);
                bump!(wildlife, prev.is_none() || wild_dto_changed);
                if wild_dto_changed || d.wildlife.is_none() {
                    d.wildlife = Some(Arc::new(next_wildlife));
                }
            }
            if prev.is_none_or(|p| !Arc::ptr_eq(&p.catalog, &ws.catalog)) || d.catalog.is_none() {
                d.catalog = Some(Arc::new(prayer_sdk::state_mapping::map_galaxy_catalog(ws.catalog.as_ref())));
            }
            market_changed = diff(|p, c| p.station_markets != c.station_markets);
            bump!(markets, market_changed);
            bump!(storage, diff(|p, c| p.storage_by_player != c.storage_by_player || p.faction_storage_by_faction_poi != c.faction_storage_by_faction_poi));
            bump!(facilities, diff(|p, c| p.facilities_by_poi != c.facilities_by_poi || p.owned_facilities_by_player != c.owned_facilities_by_player || p.owned_facilities_by_faction != c.owned_facilities_by_faction));
            bump!(observations, diff(|p, c| p.station_passengers != c.station_passengers || p.salvage_by_poi != c.salvage_by_poi || p.agent_sightings != c.agent_sightings));
            bump!(communications, diff(|p, c| p.chat_messages_by_session != c.chat_messages_by_session));
            bump!(factions, diff(|p, c| p.faction_by_session != c.faction_by_session));
            d.observed_world_version = Some(world_version);
            d.state = Some(Arc::clone(ws));
            d.updated_at_utc = chrono::Utc::now();
        }
        (
            d.versions,
            market_changed,
            d.map.clone().expect("map cache populated"),
            d.resources.clone().expect("resources cache populated"),
            d.wildlife.clone().expect("wildlife cache populated"),
            d.catalog.clone().expect("catalog cache populated"),
            d.updated_at_utc,
        )
    };

    if market_changed {
        let mut history = state.world_history.lock().await;
        if history.back().map(|e| e.0) != Some(dv.markets) {
            history.push_back((dv.markets, Arc::clone(ws)));
            while history.len() > WORLD_HISTORY_LIMIT { history.pop_front(); }
        }
    }

    let req_markets = query.markets_version.or(query.world_version);
    let inc = |q: Option<u64>, cur: u64| q.or(query.world_version) != Some(cur);
    let (inc_map, inc_res, inc_wild) = (inc(query.map_version, dv.map), inc(query.resources_version, dv.resources), inc(query.wildlife_version, dv.wildlife));
    let (inc_mkt, inc_sto, inc_fac) = (inc(query.markets_version, dv.markets), inc(query.storage_version, dv.storage), inc(query.facilities_version, dv.facilities));
    let (inc_obs, inc_com, inc_factions) = (inc(query.observations_version, dv.observations), inc(query.communications_version, dv.communications), inc(query.factions_version, dv.factions));
    let include_world = inc_map || inc_res || inc_wild || inc_mkt || inc_sto || inc_fac || inc_obs || inc_com || inc_factions;

    let world = if include_world {
        let (station_markets, station_market_delta) = if inc_mkt {
            let base = {
                let history = state.world_history.lock().await;
                req_markets.and_then(|v| history.iter().find(|e| e.0 == v).map(|e| Arc::clone(&e.1)))
            };
            match base {
                Some(b) => (None, Some(station_market_delta(req_markets.unwrap(), &b.station_markets, &ws.station_markets))),
                None => (Some(ws.station_markets.clone()), None),
            }
        } else {
            (None, None)
        };
        Some(V1WorldState {
            map: inc_map.then_some(cached_map),
            resources: inc_res.then_some(cached_resources),
            wildlife: inc_wild.then_some(cached_wildlife),
            station_markets,
            station_market_delta,
            storage_by_player: inc_sto.then(|| ws.storage_by_player.clone()),
            faction_storage_by_faction_poi: inc_sto.then(|| ws.faction_storage_by_faction_poi.clone()),
            facilities_by_poi: inc_fac.then(|| ws.facilities_by_poi.clone()),
            owned_facilities_by_player: inc_fac.then(|| ws.owned_facilities_by_player.clone()),
            owned_facilities_by_faction: inc_fac.then(|| ws.owned_facilities_by_faction.clone()),
            station_passengers: inc_obs.then(|| ws.station_passengers.clone()),
            salvage_by_poi: inc_obs.then(|| ws.salvage_by_poi.clone()),
            agent_sightings: inc_obs.then(|| ws.agent_sightings.clone()),
            chat_messages_by_session: inc_com.then(|| ws.chat_messages_by_session.clone()),
            faction_by_session: inc_factions.then(|| ws.faction_by_session.clone()),
            updated_at_utc,
        })
    } else {
        None
    };

    let response = V1StateResponse {
        versions: V1StateVersions {
            fleet: fleet_version, world: world_version, map: dv.map, resources: dv.resources,
            wildlife: dv.wildlife, markets: dv.markets, storage: dv.storage, facilities: dv.facilities,
            observations: dv.observations, communications: dv.communications, factions: dv.factions,
            catalog: catalog_version.clone(),
        },
        fleet: (query.fleet_version != Some(fleet_version)).then(|| snapshot.fleet.clone()),
        world,
        catalog: (query.catalog_version.as_deref() != Some(catalog_version.as_str())).then_some(cached_catalog),
    };

    let (world_mode, market_mode, market_upserts, market_removes) = match &response.world {
        None => ("unchanged", "none", 0, 0),
        Some(w) => match (&w.station_markets, &w.station_market_delta) {
            (Some(m), _) => ("included", "full", m.len(), 0),
            (_, Some(d)) => ("included", "delta", d.upsert.len(), d.remove.len()),
            _ => ("included", "none", 0, 0),
        },
    };
    let build_ms = started.elapsed().as_millis().saturating_sub(snapshot_ms);
    let ser = Instant::now();
    let body = serde_json::to_vec(&response)
        .map_err(|e| V1Error::Internal(format!("state serialization failed: {e}")))?;

    tracing::info!(
        payload_bytes = body.len(), total_ms = started.elapsed().as_millis(), snapshot_ms, build_ms,
        serialize_ms = ser.elapsed().as_millis(), fleet_version, world_version,
        fleet_included = response.fleet.is_some(), world_mode, catalog_included = response.catalog.is_some(),
        map_included = response.world.as_ref().is_some_and(|w| w.map.is_some()),
        resources_included = response.world.as_ref().is_some_and(|w| w.resources.is_some()),
        wildlife_included = response.world.as_ref().is_some_and(|w| w.wildlife.is_some()),
        storage_included = response.world.as_ref().is_some_and(|w| w.storage_by_player.is_some()),
        market_mode, market_upserts, market_removes, "v1 state response"
    );
    Ok(([("content-type", "application/json")], body).into_response())
}

async fn get_watched_market_book(
    State(state): State<V1State>,
    body: Result<Json<prayer_sdk::MarketBookRequest>, JsonRejection>,
) -> Result<Json<prayer_sdk::WatchedMarketBook>, V1Error> {
    let Json(request) = body.map_err(|_| V1Error::Validation("invalid market book request".into()))?;
    match state.sdk.get_watched_market_book(&request).await {
        Err(SdkError::Client(e)) if e.server_code() == Some("rate_limited") => Err(V1Error::MarketRateLimited(e.details().retry_after_millis)),
        res => Ok(Json(res?)),
    }
}

async fn fuel_quotes(
    State(state): State<V1State>,
    Json(request): Json<prayer_sdk::fuel_routes::FuelQuoteRequest>,
) -> Result<Json<Vec<Option<prayer_sdk::fuel_routes::FuelQuote>>>, V1Error> {
    if request.lanes.len() > 2048 {
        return Err(V1Error::Validation("at most 2048 lanes per pilot".into()));
    }
    let snapshot = state.sdk.state().await;
    let quotes = tokio::task::spawn_blocking(move || prayer_sdk::fuel_routes::quote(&snapshot, request))
        .await
        .map_err(|e| V1Error::Internal(e.to_string()))?;
    Ok(Json(quotes))
}

async fn fleet_fuel(State(state): State<V1State>) -> Json<Vec<prayer_state::FleetFuelReading>> {
    Json(state.sdk.fleet_fuel().await)
}

async fn select_routes(
    State(state): State<V1State>,
    Json(request): Json<RouteBatchRequest>,
) -> Result<Json<RouteBatchResponse>, V1Error> {
    if request.routes.len() > 100_000 {
        return Err(V1Error::Validation("route query accepts at most 100000 routes".into()));
    }
    let routes = state.sdk.routes(&request.routes, prayer_sdk::RouteOptions { safe: request.safe }).await;
    Ok(Json(RouteBatchResponse { routes }))
}

async fn list_bots(State(state): State<V1State>) -> Result<Json<Vec<V1BotSummary>>, V1Error> {
    Ok(Json(state.sdk.host_bot_summaries().await.into_iter().map(bot_summary_from_host).collect()))
}

async fn register_bot(
    State(state): State<V1State>,
    Json(req): Json<RegisterBotRequest>,
) -> Result<Json<RegisterBotResponse>, V1Error> {
    let (user, empire, code) = (req.username.trim().to_string(), req.empire.trim().to_string(), req.registration_code.trim().to_string());
    if user.is_empty() || empire.is_empty() {
        return Err(SdkError::BadRequest("username and empire are required".into()).into());
    }
    if code.is_empty() {
        return Err(SdkError::BadRequest("registration code is required".into()).into());
    }
    let (bot, reg) = state.sdk.register_bot(user, empire, code).await?;
    Ok(Json(RegisterBotResponse {
        bot: bot_summary_from_host(bot.host_summary().await?),
        player_id: reg.player_id,
        password: reg.password,
    }))
}

async fn get_bot(State(state): State<V1State>, Path(bot_id): Path<String>) -> Result<Json<V1BotSummary>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    Ok(Json(bot_summary_from_host(bot.host_summary().await?)))
}

async fn fresh_state(State(state): State<V1State>, Path(id): Path<String>, method: Method) -> Response {
    let mut response = if method != Method::GET {
        StatusCode::METHOD_NOT_ALLOWED.into_response()
    } else {
        match state.sdk.bot(id.clone()).await {
            Ok(bot) if bot.id() == id => match bot.fresh_state().await {
                Ok(read) => Json(read).into_response(),
                Err(error) => V1Error::Fresh(error).into_response(),
            },
            _ => V1Error::Sdk(SdkError::BotNotFound { selector: id }).into_response(),
        }
    };
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert("retry-after", HeaderValue::from_static("10"));
    }
    response.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

fn bot_summary_from_host(s: prayer_sdk::HostBotSummary) -> V1BotSummary {
    V1BotSummary { bot_id: s.id.to_string(), name: s.username, connection: s.connection.into(), state_version: s.version, observed_at: s.observed_at }
}

async fn get_queue(State(state): State<V1State>, Path(bot_id): Path<String>) -> Result<Json<V1QueueResponse>, V1Error> {
    Ok(Json(V1QueueResponse { scheduler: state.sdk.bot(bot_id).await?.queue().await? }))
}

async fn get_normal_queue(State(state): State<V1State>, Path(bot_id): Path<String>) -> Result<Json<prayer_sdk::QueueLaneSnapshot>, V1Error> {
    Ok(Json(state.sdk.bot(bot_id).await?.normal_queue().await?))
}

async fn halt_bot(State(state): State<V1State>, Path(bot_id): Path<String>, body: Option<Json<V1CancelRequest>>) -> Result<StatusCode, V1Error> {
    state.sdk.bot(bot_id).await?.halt(body.and_then(|Json(b)| b.reason)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn start_action_run(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    body: Result<Json<V1ActionRunRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1ActionRunResponse>), V1Error> {
    let Json(request) = body.map_err(|e| V1Error::Validation(e.body_text()))?;
    if request.actions.is_empty() || request.actions.len() > MAX_ACTIONS {
        return Err(V1Error::Validation(format!("actions must contain 1 to {MAX_ACTIONS} entries")));
    }
    let bot = state.sdk.bot(bot_id).await?;
    let actions = request.actions.into_iter().map(Action::try_from).collect::<Result<Vec<_>, _>>()?;
    let run = bot.start_actions(actions).await?;
    Ok((StatusCode::ACCEPTED, Json(action_run_response(bot.id().to_string(), &run).await?)))
}

async fn get_action_run(State(state): State<V1State>, Path((bot_id, run_id)): Path<(String, String)>) -> Result<Json<V1ActionRunResponse>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    let run = bot.action_run(RunId(run_id)).await?;
    Ok(Json(action_run_response(bot.id().to_string(), &run).await?))
}

async fn cancel_action_run(
    State(state): State<V1State>,
    Path((bot_id, run_id)): Path<(String, String)>,
    body: Option<Json<V1CancelRequest>>,
) -> Result<Json<V1ActionRunResponse>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    let run = bot.action_run(RunId(run_id)).await?;
    let reason = body.and_then(|Json(b)| b.reason).unwrap_or_else(|| "cancelled by HTTP client".into());
    let _ = run.cancel(reason).await?;
    Ok(Json(action_run_response(bot.id().to_string(), &run).await?))
}

async fn action_run_response(bot_id: String, run: &ActionRunHandle) -> Result<V1ActionRunResponse, V1Error> {
    let status = run.status().await?;
    let progress = run.progress(&status).await?;
    let id = |run_version| V1RunIdentity {
        progress: Some(progress.clone()), run_id: run.id().0.clone(), bot_id: bot_id.clone(), run_version,
    };
    use prayer_sdk::ActionRunOutcome::*;
    Ok(match status {
        RunStatus::Running => V1ActionRunResponse::Running { run: id(1) },
        RunStatus::Terminal(outcome) => match outcome {
            Queued { .. } | Succeeded => V1ActionRunResponse::Succeeded { run: id(2), outcome },
            Failed { .. } => V1ActionRunResponse::Failed { run: id(2), outcome },
            Cancelled { .. } => V1ActionRunResponse::Cancelled { run: id(2), outcome },
            Halted { .. } => V1ActionRunResponse::Halted { run: id(2), outcome },
        },
    })
}

impl TryFrom<V1ActionRequest> for Action {
    type Error = V1Error;
    fn try_from(value: V1ActionRequest) -> Result<Self, Self::Error> {
        match value.0 {
            Action::Wait { ticks: 0 } => Err(V1Error::Validation("wait ticks must be greater than zero".into())),
            action => Ok(action),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request;
    use spacemolt_lib_rs::SpacemoltClient;
    use tower::ServiceExt;

    async fn test_sdk() -> Arc<PrayerSdk> {
        let root = std::env::temp_dir().join(format!("prayer-api-v1-{}", Uuid::new_v4()));
        let mut runtime = prayer_sdk::RuntimeServiceOptions::default();
        runtime.knowledge_state_path = root.join("knowledge.json");
        runtime.session_state_path = root.join("sessions.json");
        runtime.local_auth_bypass = true;
        let opts = prayer_sdk::with_runtime_options(
            prayer_sdk::options_from_client(Arc::new(SpacemoltClient::default()), "https://game.spacemolt.com"),
            runtime,
        );
        let sdk = Arc::new(prayer_sdk::sdk_from_options(opts));
        sdk.inject_test_bot("bot-1", "Miner").await.expect("bot");
        sdk
    }

    async fn json(resp: Response) -> Value {
        serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.expect("body")).expect("JSON")
    }

    async fn req(app: &Router, method: &str, uri: &str, body: Option<String>) -> Response {
        let mut b = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(s) => { b = b.header("content-type", "application/json"); Body::from(s) }
            None => Body::empty(),
        };
        app.clone().oneshot(b.body(body).unwrap()).await.unwrap()
    }

    #[tokio::test]
    async fn fresh_state_requires_an_exact_id_and_never_returns_cached_fallbacks() {
        let app = build_v1_router(test_sdk().await);
        for (method, id, status) in [("GET", "Miner", 404), ("GET", "missing", 404), ("HEAD", "bot-1", 405), ("GET", "bot-1", 409)] {
            let resp = req(&app, method, &format!("/api/v1/bots/{id}/fresh-state"), None).await;
            assert_eq!(resp.status().as_u16(), status);
            assert_eq!(resp.headers()["cache-control"], "no-store");
        }
    }

    #[tokio::test]
    async fn market_book_requires_exact_request_and_existing_owner() {
        let app = build_v1_router(test_sdk().await);
        let mut body = json!({"poiId":"p","baseId":"b","itemId":"sample","eligibleBotIds":["reader"]});
        for (status, code) in [(StatusCode::CONFLICT, "market_owner_unavailable"), (StatusCode::UNPROCESSABLE_ENTITY, "validation")] {
            let resp = req(&app, "POST", "/api/v1/markets/book", Some(body.to_string())).await;
            assert_eq!(resp.status(), status);
            assert_eq!(json(resp).await["error"]["code"], code);
            body["since"] = json!(10);
        }
        let resp = V1Error::MarketRateLimited(Some(125)).into_response();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(json(resp).await["error"]["details"]["retryAfterMs"], 125);
    }

    #[tokio::test]
    async fn metadata_and_structured_not_found_are_stable() {
        let app = build_v1_router(test_sdk().await);
        let meta = req(&app, "GET", "/api/v1/meta", None).await;
        assert_eq!(meta.status(), StatusCode::OK);
        assert!(meta.headers().contains_key("x-request-id"));
        assert_eq!(json(meta).await["apiVersion"], "1.0");

        let missing = req(&app, "GET", "/api/v1/bots/missing", None).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert!(missing.headers().contains_key("x-request-id"));
        assert_eq!(json(missing).await["error"]["code"], "bot_not_found");
    }

    #[tokio::test]
    async fn fuel_reads_preserve_unavailable_quotes_and_never_create_pilots() {
        let app = build_v1_router(test_sdk().await);
        let resp = req(&app, "POST", "/api/v1/routes/fuel", Some(r#"{"pilot":"missing","lanes":[{"from":"a","to":"b"},{"from":"b","to":"c"}]}"#.into())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(json(resp).await, json!([null, null]));
        let resp = req(&app, "GET", "/api/v1/fleet/fuel", None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(json(resp).await.as_array().unwrap().iter().all(|r| r["botId"] != "missing"));
    }

    #[tokio::test]
    async fn bulk_routes_return_one_result_per_query() {
        let app = build_v1_router(test_sdk().await);
        let resp = req(&app, "POST", "/api/v1/routes", Some(r#"{"routes":[{"from":"missing-a","to":"missing-b"}],"safe":true}"#.into())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(json(resp).await, json!({"routes": [null]}));
    }

    #[tokio::test]
    async fn aggregate_state_is_conditionally_versioned_and_replaces_split_routes() {
        let app = build_v1_router(test_sdk().await);
        let initial = req(&app, "GET", "/api/v1/state", None).await;
        assert_eq!(initial.status(), StatusCode::OK);
        let init = json(initial).await;
        assert!(init["fleet"].is_object() && init["world"].is_object() && init["world"]["stationMarkets"].is_object() && init["catalog"].is_object());

        let v = &init["versions"];
        let unchanged = json(req(&app, "GET", &format!(
            "/api/v1/state?fleet_version={}&world_version={}&catalog_version={}",
            v["fleet"].as_u64().unwrap(), v["world"].as_u64().unwrap(), v["catalog"].as_str().unwrap()
        ), None).await).await;
        assert!(unchanged["fleet"].is_null() && unchanged["world"].is_null() && unchanged["catalog"].is_null());

        let map_only = json(req(&app, "GET", &format!(
            "/api/v1/state?fleet_version={}&map_version=999&resources_version={}&wildlife_version={}&markets_version={}&storage_version={}&catalog_version={}",
            v["fleet"].as_u64().unwrap(), v["resources"].as_u64().unwrap(), v["wildlife"].as_u64().unwrap(),
            v["markets"].as_u64().unwrap(), v["storage"].as_u64().unwrap(), v["catalog"].as_str().unwrap()
        ), None).await).await;
        assert!(map_only["world"]["map"].is_object());
        for omitted in ["resources", "exploration", "wildlife", "stationMarkets", "storageByPlayer"] {
            assert!(map_only["world"].get(omitted).is_none());
        }
        assert_eq!(req(&app, "GET", "/api/v1/galaxy/map", None).await.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn station_market_delta_upserts_changes_and_removes_missing_stations() {
        let m = |t| prayer_state::StationMarketData { observed_at_unix: Some(t), ..Default::default() };
        let prev = HashMap::from([("stable".into(), m(1)), ("changed".into(), m(1)), ("removed".into(), m(1))]);
        let curr = HashMap::from([("stable".into(), m(1)), ("changed".into(), m(2)), ("added".into(), m(2))]);
        let delta = station_market_delta(7, &prev, &curr);
        assert_eq!(delta.base_version, 7);
        assert_eq!(delta.upsert.len(), 2);
        assert!(delta.upsert.contains_key("changed") && delta.upsert.contains_key("added") && !delta.upsert.contains_key("stable"));
        assert_eq!(delta.remove, vec!["removed"]);
    }

    #[test]
    fn fleet_version_distinguishes_empty_fleet_from_version_zero_bot() {
        assert_ne!(fleet_version_for(std::iter::empty()), fleet_version_for([("bot-1", 0)]));
    }

    #[test]
    fn fleet_version_tracks_membership_and_bot_revisions_independent_of_order() {
        let both = fleet_version_for([("bot-a", 7), ("bot-b", 2)]);
        assert_eq!(both, fleet_version_for([("bot-b", 2), ("bot-a", 7)]));
        assert_ne!(both, fleet_version_for([("bot-a", 7)]));
        assert_ne!(both, fleet_version_for([("bot-a", 8), ("bot-b", 2)]));
    }

    #[test]
    fn one_station_delta_is_materially_smaller_than_full_market_state() {
        let prev: HashMap<_, _> = (0..100).map(|i| (format!("station-{i}"), prayer_state::StationMarketData { observed_at_unix: Some(1), ..Default::default() })).collect();
        let mut curr = prev.clone();
        curr.get_mut("station-42").unwrap().observed_at_unix = Some(2);
        let (delta_bytes, full_bytes) = (serde_json::to_vec(&station_market_delta(1, &prev, &curr)).unwrap().len(), serde_json::to_vec(&curr).unwrap().len());
        assert!(delta_bytes * 4 < full_bytes, "delta={delta_bytes} full={full_bytes}");
    }

    #[tokio::test]
    async fn invalid_action_json_uses_the_structured_error_contract() {
        let app = build_v1_router(test_sdk().await);
        let resp = req(&app, "POST", "/api/v1/bots/bot-1/action-runs", Some(r#"{"actions":[{"type":"teleport"}]}"#.into())).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json(resp).await["error"]["code"], "validation");
    }

    #[test]
    fn v1_accepts_the_complete_canonical_action_contract() {
        let attack: V1ActionRequest = serde_json::from_value(json!({"type": "attack", "request": {"target_id": "pirate-1"}})).unwrap();
        assert_eq!(Action::try_from(attack).unwrap(), Action::Attack { target_id: "pirate-1".into() });
        let transfer: V1ActionRequest = serde_json::from_value(json!({"type": "transfer", "request": {"subject": {"kind": "all_cargo"}, "from": {"kind": "cargo"}, "to": {"kind": "storage"}}})).unwrap();
        assert!(matches!(Action::try_from(transfer), Ok(Action::Transfer(_))));
    }

    #[tokio::test]
    async fn shipments_and_facility_jobs_submit_via_start_action_run() {
        let app = router_with_auth(test_sdk().await, AuthState { token: None });
        let mut payload = json!({"type": "deliver_shipment", "request": {"shipment_id": "order", "package_id": "parcel", "carrier": "faction"}});
        assert_eq!(req(&app, "POST", "/api/v1/bots/bot-1/action-runs", Some(json!({"actions": [payload]}).to_string())).await.status(), StatusCode::UNPROCESSABLE_ENTITY);
        payload["request"].as_object_mut().unwrap().remove("carrier");
        let first = req(&app, "POST", "/api/v1/bots/bot-1/action-runs", Some(json!({"actions": [payload]}).to_string())).await;
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        assert!(json(first).await["runId"].as_str().is_some());
    }

    #[test]
    fn v1_handlers_do_not_reach_runtime_service_or_spacemolt() {
        let production = include_str!("v1.rs").split("#[cfg(test)]").next().unwrap();
        assert!(!production.contains("RuntimeService") && !production.contains("spacemolt_client") && !production.contains(".service()"));
    }

    #[tokio::test]
    async fn api_owner_gates_requests_until_initialized() {
        use crate::owner::ApiOwner;
        let sdk = test_sdk().await;
        let core = router_with_auth(sdk.clone(), AuthState { token: None });
        let owner = ApiOwner::with_core(sdk, core, "initial".into());
        let app = owner.router();
        let meta = || Request::get("/api/v1/meta").body(Body::empty()).unwrap();
        assert_eq!(app.clone().oneshot(meta()).await.unwrap().status(), 503);
        owner.initialize(async { Ok(()) }).await.unwrap();
        assert_eq!(app.clone().oneshot(meta()).await.unwrap().status(), 200);
    }

    #[tokio::test]
    async fn extension_routes_require_the_same_token() {
        let routes = extension_routes(
            Router::new().route("/api/v1/example", get(|| async { "ok" })),
            AuthState { token: Some("example".into()) },
        );
        for (header, status) in [("Bearer invalid", StatusCode::UNAUTHORIZED), ("Bearer example", StatusCode::OK)] {
            let r = Request::builder().uri("/api/v1/example").header("authorization", header).body(Body::empty()).unwrap();
            assert_eq!(routes.clone().oneshot(r).await.unwrap().status(), status);
        }
    }

    #[test]
    fn fleet_version_stays_within_js_safe_integer_range() {
        const JS_MAX_SAFE_INT: u64 = (1_u64 << 53) - 1;
        for i in 0_u64..128 {
            let v = fleet_version_for([
                ("pilot-alpha", i.wrapping_mul(97)),
                ("pilot-beta", i.wrapping_mul(31) ^ 0xdead_beef),
            ]);
            assert!(v <= JS_MAX_SAFE_INT, "fleet_version {v} exceeds JS MAX_SAFE_INTEGER");
        }
    }

    #[tokio::test]
    async fn bots_and_bot_endpoints_use_fast_summaries() {
        let app = build_v1_router(test_sdk().await);
        let list = req(&app, "GET", "/api/v1/bots", None).await;
        assert_eq!(list.status(), StatusCode::OK);
        let bots = json(list).await;
        assert_eq!(bots.as_array().unwrap().len(), 1);
        assert_eq!(bots[0]["botId"], "bot-1");
        assert_eq!(bots[0]["name"], "Miner");

        let single = req(&app, "GET", "/api/v1/bots/bot-1", None).await;
        assert_eq!(single.status(), StatusCode::OK);
        assert_eq!(json(single).await["botId"], "bot-1");
    }
}
