use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::DefaultBodyLimit;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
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
    world_domains: Arc<Mutex<WorldDomainCache>>,
}

type SharedWorldState = prayer_state::WorldState;

/// Keys changed by each observed domain transition, oldest first. A client at
/// any recorded base version is brought current with the union of keys changed
/// since that base; payloads always come from the current snapshot.
const KEY_HISTORY_LEN: usize = 512;

#[derive(Default)]
struct KeyHistory(VecDeque<(u64, Vec<String>)>);

impl KeyHistory {
    fn record(&mut self, base: u64, keys: Vec<String>) {
        self.0.push_back((base, keys));
        while self.0.len() > KEY_HISTORY_LEN {
            self.0.pop_front();
        }
    }

    fn since(&self, base: Option<u64>) -> Option<BTreeSet<String>> {
        let base = base?;
        let start = self.0.iter().position(|(version, _)| *version == base)?;
        Some(
            self.0
                .iter()
                .skip(start)
                .flat_map(|(_, keys)| keys.iter().cloned())
                .collect(),
        )
    }
}

/// Moves a domain to `next` when it changed, remembering which keys changed.
fn advance(
    history: &mut KeyHistory,
    version: &mut u64,
    next: u64,
    initial: bool,
    changed: bool,
    keys: Vec<String>,
) {
    if initial {
        *version = next;
    } else if changed {
        history.record(*version, keys);
        *version = next;
    }
}

fn changed_keys<T: PartialEq>(old: &HashMap<String, T>, new: &HashMap<String, T>) -> Vec<String> {
    new.iter()
        .filter(|(key, value)| old.get(*key) != Some(*value))
        .map(|(key, _)| key.clone())
        .chain(old.keys().filter(|key| !new.contains_key(*key)).cloned())
        .collect()
}

fn keyed_delta<'a, T: Clone + 'a>(
    base_version: u64,
    keys: &BTreeSet<String>,
    current: impl IntoIterator<Item = (&'a str, &'a T)>,
) -> V1KeyedDelta<T> {
    let upsert = current
        .into_iter()
        .filter(|(key, _)| keys.contains(*key))
        .map(|(key, value)| (key.to_owned(), value.clone()))
        .collect::<HashMap<_, _>>();
    let remove = keys
        .iter()
        .filter(|key| !upsert.contains_key(*key))
        .cloned()
        .collect();
    V1KeyedDelta {
        base_version,
        upsert,
        remove,
    }
}

fn str_keyed<T>(map: &HashMap<String, T>) -> impl Iterator<Item = (&str, &T)> {
    map.iter().map(|(key, value)| (key.as_str(), value))
}

fn fingerprint(value: &impl Serialize) -> Result<u64, V1Error> {
    use std::hash::{Hash, Hasher};
    let bytes = serde_json::to_vec(value).map_err(|error| V1Error::Internal(error.to_string()))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(hasher.finish())
}

fn map_fingerprints(
    map: &prayer_api_contracts::RuntimeGalaxyMapSnapshotDto,
) -> Result<HashMap<String, u64>, V1Error> {
    let mut out = HashMap::with_capacity(map.systems.len() + map.known_pois.len());
    for system in &map.systems {
        out.insert(format!("s:{}", system.id), fingerprint(system)?);
    }
    for poi in &map.known_pois {
        out.insert(format!("p:{}", poi.id), fingerprint(poi)?);
    }
    Ok(out)
}

fn map_delta(
    base_version: u64,
    keys: &BTreeSet<String>,
    map: &prayer_api_contracts::RuntimeGalaxyMapSnapshotDto,
) -> V1MapDelta {
    let systems: Vec<_> = map
        .systems
        .iter()
        .filter(|system| keys.contains(&format!("s:{}", system.id)))
        .cloned()
        .collect();
    let known_pois: Vec<_> = map
        .known_pois
        .iter()
        .filter(|poi| keys.contains(&format!("p:{}", poi.id)))
        .cloned()
        .collect();
    let present: BTreeSet<String> = systems
        .iter()
        .map(|system| format!("s:{}", system.id))
        .chain(known_pois.iter().map(|poi| format!("p:{}", poi.id)))
        .collect();
    let mut remove_systems = Vec::new();
    let mut remove_known_pois = Vec::new();
    for key in keys.difference(&present) {
        if let Some(id) = key.strip_prefix("s:") {
            remove_systems.push(id.to_owned());
        } else if let Some(id) = key.strip_prefix("p:") {
            remove_known_pois.push(id.to_owned());
        }
    }
    V1MapDelta {
        base_version,
        systems,
        known_pois,
        remove_systems,
        remove_known_pois,
    }
}

/// Fleet revisions start at a random JS-safe value so a restarted process never
/// answers a pre-restart version, and stay below 2^53 so JavaScript clients can
/// echo them back exactly.
const FLEET_VERSION_START_MASK: u64 = (1_u64 << 52) - 1;

fn fleet_fingerprints(fleet: &prayer_state::FleetSnapshot) -> HashMap<String, (u64, bool)> {
    fleet
        .bots
        .iter()
        .map(|(id, bot)| {
            (
                id.as_str().to_owned(),
                (
                    bot.version,
                    bot.connection == prayer_state::BotConnectionState::Connected,
                ),
            )
        })
        .collect()
}

#[derive(Default)]
struct DomainHistories {
    fleet: KeyHistory,
    map: KeyHistory,
    markets: KeyHistory,
    facilities: KeyHistory,
    communications: KeyHistory,
    factions: KeyHistory,
}

#[derive(Default)]
struct WorldDomainCache {
    observed_world_version: Option<u64>,
    state: Option<Arc<SharedWorldState>>,
    map: Option<Arc<prayer_api_contracts::RuntimeGalaxyMapSnapshotDto>>,
    map_fingerprints: HashMap<String, u64>,
    resources: Option<Arc<prayer_api_contracts::RuntimeGalaxyResourcesDto>>,
    resources_json: Vec<u8>,
    wildlife: Option<Arc<prayer_api_contracts::RuntimeGalaxyWildlifeDto>>,
    wildlife_json: Vec<u8>,
    versions: WorldDomainVersions,
    fleet_version: u64,
    fleet_fingerprints: Option<HashMap<String, (u64, bool)>>,
    histories: DomainHistories,
}

impl WorldDomainCache {
    fn observe_fleet(&mut self, fleet: &prayer_state::FleetSnapshot) -> u64 {
        let current = fleet_fingerprints(fleet);
        match &self.fleet_fingerprints {
            None => self.fleet_version = Uuid::new_v4().as_u128() as u64 & FLEET_VERSION_START_MASK,
            Some(previous) => {
                let keys = changed_keys(previous, &current);
                if keys.is_empty() {
                    return self.fleet_version;
                }
                self.histories.fleet.record(self.fleet_version, keys);
                self.fleet_version += 1;
            }
        }
        self.fleet_fingerprints = Some(current);
        self.fleet_version
    }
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
    /// Opt in to keyed deltas for fleet, map, facilities, chat, and factions.
    #[serde(default)]
    keyed_deltas: bool,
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
    map: Option<Arc<prayer_api_contracts::RuntimeGalaxyMapSnapshotDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    map_delta: Option<V1MapDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<Arc<prayer_api_contracts::RuntimeGalaxyResourcesDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wildlife: Option<Arc<prayer_api_contracts::RuntimeGalaxyWildlifeDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_markets: Option<HashMap<String, prayer_state::StationMarketData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_market_delta: Option<V1KeyedDelta<prayer_state::StationMarketData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    storage_by_player: Option<HashMap<String, HashMap<String, HashMap<String, i64>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_storage_by_faction_poi: Option<HashMap<String, HashMap<String, HashMap<String, i64>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facilities_by_poi: Option<HashMap<String, prayer_state::PoiFacilitiesSnapshot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facilities_by_poi_delta: Option<V1KeyedDelta<prayer_state::PoiFacilitiesSnapshot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    owned_facilities_by_player:
        Option<HashMap<String, prayer_api_contracts::CanonicalFacilityResponse>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    owned_facilities_by_faction:
        Option<HashMap<String, prayer_api_contracts::CanonicalFacilityResponse>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station_passengers: Option<HashMap<String, prayer_state::PassengerState>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    salvage_by_poi: Option<HashMap<String, prayer_state::SalvageData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_sightings: Option<HashMap<String, prayer_state::AgentSightingData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_messages_by_session: Option<HashMap<String, Vec<prayer_state::ChatMessageData>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_messages_by_session_delta: Option<V1KeyedDelta<Vec<prayer_state::ChatMessageData>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_by_session: Option<HashMap<String, prayer_state::FactionSnapshotData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_by_session_delta: Option<V1KeyedDelta<prayer_state::FactionSnapshotData>>,
    updated_at_utc: chrono::DateTime<chrono::Utc>,
}

/// Keyed changes since `base_version`: replace `upsert` entries, delete `remove` keys.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1KeyedDelta<T> {
    base_version: u64,
    upsert: HashMap<String, T>,
    remove: Vec<String>,
}

/// Map changes since `base_version`, keyed by system and known-POI id.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1MapDelta {
    base_version: u64,
    systems: Vec<prayer_api_contracts::RuntimeGalaxySystemInfoDto>,
    known_pois: Vec<prayer_api_contracts::RuntimeGalaxyKnownPoiInfoDto>,
    remove_systems: Vec<String>,
    remove_known_pois: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct V1StateResponse {
    versions: V1StateVersions,
    fleet: Option<prayer_state::FleetSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fleet_delta: Option<V1KeyedDelta<prayer_state::FleetEntry>>,
    world: Option<V1WorldState>,
    catalog: Option<prayer_api_contracts::RuntimeGalaxyCatalogDto>,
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
    fn from(value: SdkError) -> Self {
        Self::Sdk(value)
    }
}

impl IntoResponse for V1Error {
    fn into_response(self) -> Response {
        let request_id = Uuid::new_v4().to_string();
        let (status, code, message, retryable, details) = match self {
            Self::Validation(message) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation",
                message,
                false,
                None,
            ),
            Self::Fresh(error) => {
                use prayer_sdk::FreshError::*;
                let (status, code) = match error {
                    Conflict => (StatusCode::CONFLICT, "lane_busy"),
                    Throttled => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
                    Timeout => (StatusCode::GATEWAY_TIMEOUT, "refresh_timeout"),
                    Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "refresh_unavailable"),
                };
                (status, code, error.to_string(), true, None)
            }
            Self::MarketRateLimited(delay) => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "market read rate limited".into(),
                true,
                delay.map(|ms| json!({"retryAfterMs":ms})),
            ),
            Self::Internal(message) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                message,
                false,
                None,
            ),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "valid bearer authentication is required".into(),
                false,
                None,
            ),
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
    let message = error.to_string();
    match error {
        SdkError::BotNotFound { .. } => {
            (StatusCode::NOT_FOUND, "bot_not_found", message, false, None)
        }
        SdkError::AmbiguousBot { .. } => {
            (StatusCode::CONFLICT, "ambiguous_bot", message, false, None)
        }
        SdkError::RunNotFound { .. } => {
            (StatusCode::NOT_FOUND, "run_not_found", message, false, None)
        }
        SdkError::WaitTimedOut { .. } => (
            StatusCode::REQUEST_TIMEOUT,
            "wait_timed_out",
            message,
            true,
            None,
        ),
        SdkError::LaneBusy {
            owner,
            run_id,
            generation,
        } => (
            StatusCode::CONFLICT,
            "lane_busy",
            message,
            false,
            Some(json!({
                "ownerKind": queue_owner_kind(&owner), "runId": run_id.0, "generation": generation
            })),
        ),
        SdkError::MarketOwnerUnavailable => (
            StatusCode::CONFLICT,
            "market_owner_unavailable",
            message,
            false,
            None,
        ),
        SdkError::InvalidMarketBook => (
            StatusCode::BAD_GATEWAY,
            "invalid_market_book",
            message,
            false,
            None,
        ),
        SdkError::ShutdownInProgress => (
            StatusCode::SERVICE_UNAVAILABLE,
            "shutdown_in_progress",
            message,
            true,
            None,
        ),
        SdkError::Client(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "upstream_unavailable",
            message,
            error.is_retryable(),
            error
                .retry_after()
                .map(|delay| json!({ "retryAfterMs": delay.as_millis() })),
        ),
        SdkError::BadRequest(_) | SdkError::Command(_) | SdkError::InvalidSessionId => (
            StatusCode::BAD_REQUEST,
            "invalid_request",
            message,
            false,
            None,
        ),
        SdkError::SessionNotFound => (StatusCode::NOT_FOUND, "bot_not_found", message, false, None),
        SdkError::Engine(_) | SdkError::InvalidRuntimeState(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            message,
            false,
            None,
        ),
    }
}

fn queue_owner_kind(owner: &prayer_sdk::LaneOwner) -> &'static str {
    match owner {
        prayer_sdk::LaneOwner::Manual => "action_run",
        prayer_sdk::LaneOwner::Controller { .. } => "controller",
    }
}

pub fn build_v1_router(sdk: Arc<PrayerSdk>) -> Router {
    let auth = AuthState {
        token: std::env::var("PRAYER_API_TOKEN")
            .ok()
            .filter(|token| !token.trim().is_empty()),
    };
    router_with_auth(sdk, auth)
}

fn router_with_auth(sdk: Arc<PrayerSdk>, auth: AuthState) -> Router {
    let state = V1State {
        sdk,
        world_domains: Arc::new(Mutex::new(WorldDomainCache::default())),
    };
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
        .route(
            "/api/v1/bots/:bot_id/action-runs/:run_id",
            get(get_action_run),
        )
        .route(
            "/api/v1/bots/:bot_id/action-runs/:run_id/cancel",
            post(cancel_action_run),
        )
        .layer(middleware::from_fn_with_state(auth, authorize))
        .layer(middleware::from_fn(add_request_id))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(state)
}

#[derive(Clone)]
struct AuthState {
    token: Option<String>,
}

async fn authorize(
    State(auth): State<AuthState>,
    request: axum::http::Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = auth.token else {
        return next.run(request).await;
    };
    let expected = format!("Bearer {token}");
    if request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some(expected.as_str())
    {
        next.run(request).await
    } else {
        V1Error::Unauthorized.into_response()
    }
}

async fn add_request_id(request: axum::http::Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    if !response.headers().contains_key("x-request-id") {
        let request_id = Uuid::new_v4().to_string();
        response.headers_mut().insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_str(&request_id).expect("UUID is a valid header value"),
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
            "action_runs",
            "durable_run_progress",
            "section_freshness",
            "conditional_state",
            "conditional_world_sections",
            "keyed_market_deltas",
            "watched_market_book",
            "cached_routes",
        ],
    })
}

async fn get_state(
    State(state): State<V1State>,
    Query(query): Query<V1StateQuery>,
) -> Result<Response, V1Error> {
    let started = Instant::now();
    let snapshot_started = Instant::now();
    let snapshot = state.sdk.host_state().await;
    let snapshot_ms = snapshot_started.elapsed().as_millis();
    let catalog_version = snapshot
        .world
        .state
        .catalog
        .version
        .clone()
        .unwrap_or_default();
    let world_version = snapshot.world.version;
    let keyed = query.keyed_deltas;
    let world_state = &snapshot.world.state;

    let mut domains = state.world_domains.lock().await;
    let fleet_version = domains.observe_fleet(&snapshot.fleet);
    if domains.observed_world_version != Some(world_version) {
        let previous = domains.state.clone();
        let initial = previous.is_none();
        let galaxy_changed = previous
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(&old.galaxy, &world_state.galaxy));
        if galaxy_changed {
            let map = prayer_sdk::state_mapping::map_shared_galaxy_map(&world_state.galaxy)?;
            let fingerprints = map_fingerprints(&map)?;
            let keys = changed_keys(&domains.map_fingerprints, &fingerprints);
            let changed = !keys.is_empty();
            let cache = &mut *domains;
            advance(
                &mut cache.histories.map,
                &mut cache.versions.map,
                world_version,
                initial,
                changed,
                keys,
            );
            cache.map_fingerprints = fingerprints;
            cache.map = Some(Arc::new(map));

            let resources = prayer_sdk::state_mapping::map_galaxy_resources(
                &world_state.galaxy,
                None,
                &HashMap::new(),
            )?;
            let resources_json = serde_json::to_vec(&resources)
                .map_err(|error| V1Error::Internal(error.to_string()))?;
            if initial || cache.resources_json != resources_json {
                cache.versions.resources = world_version;
                cache.resources_json = resources_json;
                cache.resources = Some(Arc::new(resources));
            }
        }
        let wildlife_changed = previous
            .as_ref()
            .is_none_or(|old| old.wildlife_by_poi != world_state.wildlife_by_poi);
        if wildlife_changed {
            let wildlife =
                prayer_sdk::state_mapping::map_shared_galaxy_wildlife(&world_state.wildlife_by_poi);
            let wildlife_json = serde_json::to_vec(&wildlife)
                .map_err(|error| V1Error::Internal(error.to_string()))?;
            if initial || domains.wildlife_json != wildlife_json {
                domains.versions.wildlife = world_version;
                domains.wildlife_json = wildlife_json;
                domains.wildlife = Some(Arc::new(wildlife));
            }
        }
        let cache = &mut *domains;
        let versions = &mut cache.versions;
        let histories = &mut cache.histories;
        if let Some(old) = previous.as_ref() {
            let keys = changed_keys(&old.station_markets, &world_state.station_markets);
            let changed = !keys.is_empty();
            advance(
                &mut histories.markets,
                &mut versions.markets,
                world_version,
                false,
                changed,
                keys,
            );
            let keys = changed_keys(&old.facilities_by_poi, &world_state.facilities_by_poi);
            let changed = !keys.is_empty()
                || old.owned_facilities_by_player != world_state.owned_facilities_by_player
                || old.owned_facilities_by_faction != world_state.owned_facilities_by_faction;
            advance(
                &mut histories.facilities,
                &mut versions.facilities,
                world_version,
                false,
                changed,
                keys,
            );
            let keys = changed_keys(
                &old.chat_messages_by_session,
                &world_state.chat_messages_by_session,
            );
            let changed = !keys.is_empty();
            advance(
                &mut histories.communications,
                &mut versions.communications,
                world_version,
                false,
                changed,
                keys,
            );
            let keys = changed_keys(&old.faction_by_session, &world_state.faction_by_session);
            let changed = !keys.is_empty();
            advance(
                &mut histories.factions,
                &mut versions.factions,
                world_version,
                false,
                changed,
                keys,
            );
            if old.storage_by_player != world_state.storage_by_player
                || old.faction_storage_by_faction_poi != world_state.faction_storage_by_faction_poi
            {
                versions.storage = world_version;
            }
            if old.station_passengers != world_state.station_passengers
                || old.salvage_by_poi != world_state.salvage_by_poi
                || old.agent_sightings != world_state.agent_sightings
            {
                versions.observations = world_version;
            }
        } else {
            versions.markets = world_version;
            versions.facilities = world_version;
            versions.communications = world_version;
            versions.factions = world_version;
            versions.storage = world_version;
            versions.observations = world_version;
        }
        cache.observed_world_version = Some(world_version);
        cache.state = Some(Arc::clone(world_state));
    }
    let domain_versions = domains.versions;

    let requested_map = query.map_version.or(query.world_version);
    let requested_resources = query.resources_version.or(query.world_version);
    let requested_wildlife = query.wildlife_version.or(query.world_version);
    let requested_markets = query.markets_version.or(query.world_version);
    let requested_storage = query.storage_version.or(query.world_version);
    let requested_facilities = query.facilities_version.or(query.world_version);
    let requested_observations = query.observations_version.or(query.world_version);
    let requested_communications = query.communications_version.or(query.world_version);
    let requested_factions = query.factions_version.or(query.world_version);
    let include_map = requested_map != Some(domain_versions.map);
    let include_resources = requested_resources != Some(domain_versions.resources);
    let include_wildlife = requested_wildlife != Some(domain_versions.wildlife);
    let include_markets = requested_markets != Some(domain_versions.markets);
    let include_storage = requested_storage != Some(domain_versions.storage);
    let include_facilities = requested_facilities != Some(domain_versions.facilities);
    let include_observations = requested_observations != Some(domain_versions.observations);
    let include_communications = requested_communications != Some(domain_versions.communications);
    let include_factions = requested_factions != Some(domain_versions.factions);
    let include_world = include_map
        || include_resources
        || include_wildlife
        || include_markets
        || include_storage
        || include_facilities
        || include_observations
        || include_communications
        || include_factions;

    let histories = &domains.histories;
    let since = |wanted: bool, history: &KeyHistory, base: Option<u64>| {
        (wanted && keyed).then(|| history.since(base)).flatten()
    };
    let fleet_changed = query.fleet_version != Some(fleet_version);
    let fleet_keys = since(fleet_changed, &histories.fleet, query.fleet_version);
    let map_keys = since(include_map, &histories.map, requested_map);
    // Market deltas predate keyed_deltas and stay available to every client.
    let market_keys = include_markets
        .then(|| histories.markets.since(requested_markets))
        .flatten();
    let facility_keys = since(
        include_facilities,
        &histories.facilities,
        requested_facilities,
    );
    let chat_keys = since(
        include_communications,
        &histories.communications,
        requested_communications,
    );
    let faction_keys = since(include_factions, &histories.factions, requested_factions);
    let map = domains.map.clone();
    let resources = domains.resources.clone();
    let wildlife = domains.wildlife.clone();
    drop(domains);

    let (fleet, fleet_delta) = match (fleet_changed, fleet_keys) {
        (false, _) => (None, None),
        (true, Some(keys)) => (
            None,
            Some(keyed_delta(
                query.fleet_version.expect("delta has a base"),
                &keys,
                snapshot
                    .fleet
                    .bots
                    .iter()
                    .map(|(id, bot)| (id.as_str(), bot)),
            )),
        ),
        (true, None) => (Some(snapshot.fleet.clone()), None),
    };
    let world = if include_world {
        let (map, map_delta) = match (include_map, map_keys) {
            (false, _) => (None, None),
            (true, Some(keys)) => (
                None,
                Some(map_delta(
                    requested_map.expect("delta has a base"),
                    &keys,
                    map.as_deref().expect("observed map"),
                )),
            ),
            (true, None) => (map, None),
        };
        let (station_markets, station_market_delta) = match (include_markets, market_keys) {
            (false, _) => (None, None),
            (true, Some(keys)) => (
                None,
                Some(keyed_delta(
                    requested_markets.expect("delta has a base"),
                    &keys,
                    str_keyed(&world_state.station_markets),
                )),
            ),
            (true, None) => (Some(world_state.station_markets.clone()), None),
        };
        let (facilities_by_poi, facilities_by_poi_delta) = match (include_facilities, facility_keys)
        {
            (false, _) => (None, None),
            (true, Some(keys)) => (
                None,
                Some(keyed_delta(
                    requested_facilities.expect("delta has a base"),
                    &keys,
                    str_keyed(&world_state.facilities_by_poi),
                )),
            ),
            (true, None) => (Some(world_state.facilities_by_poi.clone()), None),
        };
        let (chat_messages_by_session, chat_messages_by_session_delta) =
            match (include_communications, chat_keys) {
                (false, _) => (None, None),
                (true, Some(keys)) => (
                    None,
                    Some(keyed_delta(
                        requested_communications.expect("delta has a base"),
                        &keys,
                        str_keyed(&world_state.chat_messages_by_session),
                    )),
                ),
                (true, None) => (Some(world_state.chat_messages_by_session.clone()), None),
            };
        let (faction_by_session, faction_by_session_delta) = match (include_factions, faction_keys)
        {
            (false, _) => (None, None),
            (true, Some(keys)) => (
                None,
                Some(keyed_delta(
                    requested_factions.expect("delta has a base"),
                    &keys,
                    str_keyed(&world_state.faction_by_session),
                )),
            ),
            (true, None) => (Some(world_state.faction_by_session.clone()), None),
        };
        Some(V1WorldState {
            map,
            map_delta,
            resources: resources.filter(|_| include_resources),
            wildlife: wildlife.filter(|_| include_wildlife),
            station_markets,
            station_market_delta,
            storage_by_player: include_storage.then(|| world_state.storage_by_player.clone()),
            faction_storage_by_faction_poi: include_storage
                .then(|| world_state.faction_storage_by_faction_poi.clone()),
            facilities_by_poi,
            facilities_by_poi_delta,
            owned_facilities_by_player: include_facilities
                .then(|| world_state.owned_facilities_by_player.clone()),
            owned_facilities_by_faction: include_facilities
                .then(|| world_state.owned_facilities_by_faction.clone()),
            station_passengers: include_observations
                .then(|| world_state.station_passengers.clone()),
            salvage_by_poi: include_observations.then(|| world_state.salvage_by_poi.clone()),
            agent_sightings: include_observations.then(|| world_state.agent_sightings.clone()),
            chat_messages_by_session,
            chat_messages_by_session_delta,
            faction_by_session,
            faction_by_session_delta,
            updated_at_utc: chrono::Utc::now(),
        })
    } else {
        None
    };
    let catalog = if query.catalog_version.as_deref() == Some(catalog_version.as_str()) {
        None
    } else {
        Some(prayer_sdk::state_mapping::map_galaxy_catalog(
            snapshot.world.state.catalog.as_ref(),
        ))
    };

    let response = V1StateResponse {
        versions: V1StateVersions {
            fleet: fleet_version,
            world: world_version,
            map: domain_versions.map,
            resources: domain_versions.resources,
            wildlife: domain_versions.wildlife,
            markets: domain_versions.markets,
            storage: domain_versions.storage,
            facilities: domain_versions.facilities,
            observations: domain_versions.observations,
            communications: domain_versions.communications,
            factions: domain_versions.factions,
            catalog: catalog_version,
        },
        fleet,
        fleet_delta,
        world,
        catalog,
    };

    let fleet_included = response.fleet.is_some();
    let catalog_included = response.catalog.is_some();
    let map_included = response
        .world
        .as_ref()
        .is_some_and(|world| world.map.is_some());
    let resources_included = response
        .world
        .as_ref()
        .is_some_and(|world| world.resources.is_some());
    let wildlife_included = response
        .world
        .as_ref()
        .is_some_and(|world| world.wildlife.is_some());
    let storage_included = response
        .world
        .as_ref()
        .is_some_and(|world| world.storage_by_player.is_some());
    let (world_mode, market_mode, market_upserts, market_removes) = match &response.world {
        None => ("unchanged", "none", 0, 0),
        Some(world) => match (&world.station_markets, &world.station_market_delta) {
            (Some(markets), _) => ("included", "full", markets.len(), 0),
            (_, Some(delta)) => ("included", "delta", delta.upsert.len(), delta.remove.len()),
            _ => ("included", "none", 0, 0),
        },
    };
    let build_ms = started.elapsed().as_millis().saturating_sub(snapshot_ms);
    let serialize_started = Instant::now();
    let body = serde_json::to_vec(&response)
        .map_err(|error| V1Error::Internal(format!("state serialization failed: {error}")))?;
    let serialize_ms = serialize_started.elapsed().as_millis();

    tracing::info!(
        payload_bytes = body.len(),
        total_ms = started.elapsed().as_millis(),
        snapshot_ms,
        build_ms,
        serialize_ms,
        fleet_version,
        world_version,
        fleet_included,
        world_mode,
        catalog_included,
        map_included,
        resources_included,
        wildlife_included,
        storage_included,
        market_mode,
        market_upserts,
        market_removes,
        "v1 state response"
    );

    Ok(([("content-type", "application/json")], body).into_response())
}

async fn get_watched_market_book(
    State(state): State<V1State>,
    body: Result<Json<prayer_sdk::MarketBookRequest>, JsonRejection>,
) -> Result<Json<prayer_sdk::WatchedMarketBook>, V1Error> {
    let Json(request) =
        body.map_err(|_| V1Error::Validation("invalid market book request".into()))?;
    match state.sdk.get_watched_market_book(&request).await {
        Err(SdkError::Client(error)) if error.server_code() == Some("rate_limited") => Err(
            V1Error::MarketRateLimited(error.details().retry_after_millis),
        ),
        result => Ok(Json(result?)),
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
    let quotes =
        tokio::task::spawn_blocking(move || prayer_sdk::fuel_routes::quote(&snapshot, request))
            .await
            .map_err(|e| V1Error::Internal(e.to_string()))?;
    Ok(Json(quotes))
}

async fn fleet_fuel(
    State(state): State<V1State>,
) -> Json<Vec<prayer_api_contracts::FleetFuelReading>> {
    Json(state.sdk.fleet_fuel().await)
}

async fn select_routes(
    State(state): State<V1State>,
    Json(request): Json<RouteBatchRequest>,
) -> Result<Json<RouteBatchResponse>, V1Error> {
    if request.routes.len() > 100_000 {
        return Err(V1Error::Validation(
            "route query accepts at most 100000 routes".into(),
        ));
    }
    let routes = state
        .sdk
        .routes(
            &request.routes,
            prayer_sdk::RouteOptions { safe: request.safe },
        )
        .await;
    Ok(Json(RouteBatchResponse { routes }))
}

async fn list_bots(State(state): State<V1State>) -> Result<Json<Vec<V1BotSummary>>, V1Error> {
    let out = state
        .sdk
        .host_bot_snapshots()
        .await
        .into_iter()
        .map(|snapshot| bot_summary(snapshot.id.to_string(), snapshot))
        .collect();
    Ok(Json(out))
}

async fn register_bot(
    State(state): State<V1State>,
    Json(request): Json<RegisterBotRequest>,
) -> Result<Json<RegisterBotResponse>, V1Error> {
    let username = request.username.trim().to_string();
    let empire = request.empire.trim().to_string();
    if username.is_empty() || empire.is_empty() {
        return Err(V1Error::from(SdkError::BadRequest(
            "username and empire are required".to_string(),
        )));
    }
    let registration_code = request.registration_code.trim().to_string();
    if registration_code.is_empty() {
        return Err(V1Error::from(SdkError::BadRequest(
            "registration code is required".to_string(),
        )));
    }
    let (bot, registration) = state
        .sdk
        .register_bot(username, empire, registration_code)
        .await?;
    let snapshot = bot.host_state().await?;
    Ok(Json(RegisterBotResponse {
        bot: bot_summary(bot.id().to_string(), snapshot),
        player_id: registration.player_id,
        password: registration.password,
    }))
}

async fn get_bot(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
) -> Result<Json<V1BotSummary>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    Ok(Json(bot_summary(
        bot.id().to_string(),
        bot.host_state().await?,
    )))
}

async fn fresh_state(
    State(state): State<V1State>,
    Path(id): Path<String>,
    method: axum::http::Method,
) -> Response {
    let mut response = if method != axum::http::Method::GET {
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
        response
            .headers_mut()
            .insert("retry-after", HeaderValue::from_static("10"));
    }
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

fn bot_summary(bot_id: String, snapshot: prayer_state::FleetEntry) -> V1BotSummary {
    V1BotSummary {
        bot_id,
        name: snapshot.username.clone(),
        connection: snapshot.connection.into(),
        state_version: snapshot.version,
        observed_at: snapshot.observed_at,
    }
}

async fn get_queue(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
) -> Result<Json<crate::contracts::V1QueueResponse>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    let queue = bot.queue().await?;
    Ok(Json(crate::contracts::V1QueueResponse { scheduler: queue }))
}

async fn get_normal_queue(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
) -> Result<Json<prayer_sdk::QueueLaneSnapshot>, V1Error> {
    Ok(Json(state.sdk.bot(bot_id).await?.normal_queue().await?))
}

async fn halt_bot(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    body: Option<Json<V1CancelRequest>>,
) -> Result<StatusCode, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    bot.halt(body.and_then(|Json(body)| body.reason)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn start_action_run(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    body: Result<Json<V1ActionRunRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1ActionRunResponse>), V1Error> {
    let Json(request) = body.map_err(|error| V1Error::Validation(error.body_text()))?;
    if request.actions.is_empty() || request.actions.len() > MAX_ACTIONS {
        return Err(V1Error::Validation(format!(
            "actions must contain 1 to {MAX_ACTIONS} entries"
        )));
    }
    let bot = state.sdk.bot(bot_id).await?;
    let actions = request
        .actions
        .into_iter()
        .map(Action::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    let run = bot.start_actions(actions).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(action_run_response(bot.id().to_string(), &run).await?),
    ))
}

async fn get_action_run(
    State(state): State<V1State>,
    Path((bot_id, run_id)): Path<(String, String)>,
) -> Result<Json<V1ActionRunResponse>, V1Error> {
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
    let _ = run
        .cancel(
            body.and_then(|Json(body)| body.reason)
                .unwrap_or_else(|| "cancelled by HTTP client".into()),
        )
        .await?;
    Ok(Json(action_run_response(bot.id().to_string(), &run).await?))
}

async fn action_run_response(
    bot_id: String,
    run: &ActionRunHandle,
) -> Result<V1ActionRunResponse, V1Error> {
    let status = run.status().await?;
    let progress = run.progress(&status).await?;
    let identity = |run_version| V1RunIdentity {
        progress: Some(progress.clone()),
        run_id: run.id().0.clone(),
        bot_id: bot_id.clone(),
        run_version,
    };
    Ok(match status {
        RunStatus::Running => V1ActionRunResponse::Running { run: identity(1) },
        RunStatus::Terminal(outcome) => match outcome {
            prayer_sdk::ActionRunOutcome::Queued { .. }
            | prayer_sdk::ActionRunOutcome::Succeeded => V1ActionRunResponse::Succeeded {
                run: identity(2),
                outcome,
            },
            prayer_sdk::ActionRunOutcome::Failed { .. } => V1ActionRunResponse::Failed {
                run: identity(2),
                outcome,
            },
            prayer_sdk::ActionRunOutcome::Cancelled { .. } => V1ActionRunResponse::Cancelled {
                run: identity(2),
                outcome,
            },
            prayer_sdk::ActionRunOutcome::Halted { .. } => V1ActionRunResponse::Halted {
                run: identity(2),
                outcome,
            },
        },
    })
}

impl TryFrom<V1ActionRequest> for Action {
    type Error = V1Error;
    fn try_from(value: V1ActionRequest) -> Result<Self, Self::Error> {
        Ok(match value.0 {
            Action::Wait { ticks: 0 } => {
                return Err(V1Error::Validation(
                    "wait ticks must be greater than zero".into(),
                ))
            }
            action => action,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use axum::body::to_bytes;
    use spacemolt_lib_rs::SpacemoltClient;
    use tower::ServiceExt;

    async fn test_sdk() -> Arc<PrayerSdk> {
        let options = prayer_sdk::options_from_client(
            Arc::new(SpacemoltClient::default()),
            "https://game.spacemolt.com",
        );
        let root = std::env::temp_dir().join(format!("prayer-api-v1-{}", Uuid::new_v4()));
        let mut runtime = prayer_sdk::RuntimeServiceOptions::default();
        runtime.knowledge_state_path = root.join("knowledge.json");
        runtime.session_state_path = root.join("sessions.json");
        runtime.local_auth_bypass = true;
        let options = prayer_sdk::with_runtime_options(options, runtime);
        let sdk = Arc::new(prayer_sdk::sdk_from_options(options));
        sdk.inject_test_bot("bot-1", "Miner").await.expect("bot");
        sdk
    }

    #[tokio::test]
    async fn fresh_state_requires_an_exact_id_and_never_returns_cached_fallbacks() {
        let app = build_v1_router(test_sdk().await);
        for (method, id, status) in [
            ("GET", "Miner", 404),
            ("GET", "missing", 404),
            ("HEAD", "bot-1", 405),
            ("GET", "bot-1", 409),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(format!("/api/v1/bots/{id}/fresh-state"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
    }

    async fn json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        serde_json::from_slice(&bytes).expect("JSON")
    }

    #[tokio::test]
    async fn market_book_requires_exact_request_and_existing_owner() {
        let app = build_v1_router(test_sdk().await);
        let mut body =
            json!({"poiId":"p","baseId":"b","itemId":"sample","eligibleBotIds":["reader"]});
        for (status, code) in [
            (StatusCode::CONFLICT, "market_owner_unavailable"),
            (StatusCode::UNPROCESSABLE_ENTITY, "validation"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/api/v1/markets/book")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
            assert_eq!(json(response).await["error"]["code"], code);
            body["since"] = json!(10);
        }
        let response = V1Error::MarketRateLimited(Some(125)).into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            json(response).await["error"]["details"]["retryAfterMs"],
            125
        );
    }

    #[tokio::test]
    async fn metadata_and_structured_not_found_are_stable() {
        let app = build_v1_router(test_sdk().await);
        let meta = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/meta")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta.status(), StatusCode::OK);
        assert!(meta.headers().contains_key("x-request-id"));
        assert_eq!(json(meta).await["apiVersion"], "1.0");

        let missing = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/bots/missing")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert!(missing.headers().contains_key("x-request-id"));
        assert_eq!(json(missing).await["error"]["code"], "bot_not_found");
    }

    #[tokio::test]
    async fn fuel_reads_preserve_unavailable_quotes_and_never_create_pilots() {
        let app = build_v1_router(test_sdk().await);
        let response = app.clone().oneshot(
            Request::post("/api/v1/routes/fuel")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"pilot":"missing","lanes":[{"from":"a","to":"b"},{"from":"b","to":"c"}]}"#))
                .unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json(response).await, json!([null, null]));
        let response = app.oneshot(
            Request::get("/api/v1/fleet/fuel").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(json(response).await.as_array().unwrap().iter().all(|r| r["botId"] != "missing"));
    }

    #[tokio::test]
    async fn bulk_routes_return_one_result_per_query() {
        let response = build_v1_router(test_sdk().await)
            .oneshot(
                Request::post("/api/v1/routes")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"routes":[{"from":"missing-a","to":"missing-b"}],"safe":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json(response).await, json!({ "routes": [null] }));
    }

    #[tokio::test]
    async fn aggregate_state_is_conditionally_versioned_and_replaces_split_routes() {
        let app = build_v1_router(test_sdk().await);
        let initial = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(initial.status(), StatusCode::OK);
        let initial = json(initial).await;
        assert!(initial["fleet"].is_object());
        assert!(initial["world"].is_object());
        assert!(initial["world"]["stationMarkets"].is_object());
        assert!(initial["catalog"].is_object());

        let uri = format!(
            "/api/v1/state?fleet_version={}&world_version={}&catalog_version={}",
            initial["versions"]["fleet"].as_u64().unwrap(),
            initial["versions"]["world"].as_u64().unwrap(),
            initial["versions"]["catalog"].as_str().unwrap(),
        );
        let unchanged = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let unchanged = json(unchanged).await;
        assert!(unchanged["fleet"].is_null());
        assert!(unchanged["world"].is_null());
        assert!(unchanged["catalog"].is_null());

        let uri = format!(
            "/api/v1/state?fleet_version={}&map_version=999&resources_version={}&wildlife_version={}&markets_version={}&storage_version={}&catalog_version={}",
            initial["versions"]["fleet"].as_u64().unwrap(),
            initial["versions"]["resources"].as_u64().unwrap(),
            initial["versions"]["wildlife"].as_u64().unwrap(),
            initial["versions"]["markets"].as_u64().unwrap(),
            initial["versions"]["storage"].as_u64().unwrap(),
            initial["versions"]["catalog"].as_str().unwrap(),
        );
        let map_only = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let map_only = json(map_only).await;
        assert!(map_only["world"]["map"].is_object());
        assert!(map_only["world"].get("resources").is_none());
        assert!(map_only["world"].get("exploration").is_none());
        assert!(map_only["world"].get("wildlife").is_none());
        assert!(map_only["world"].get("stationMarkets").is_none());
        assert!(map_only["world"].get("storageByPlayer").is_none());

        let removed = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/galaxy/map")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(removed.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn keyed_delta_upserts_changes_and_removes_missing_stations() {
        let unchanged = prayer_state::StationMarketData {
            observed_at_unix: Some(1),
            ..Default::default()
        };
        let changed = prayer_state::StationMarketData {
            observed_at_unix: Some(2),
            ..Default::default()
        };
        let previous = HashMap::from([
            ("stable".to_string(), unchanged.clone()),
            ("changed".to_string(), unchanged.clone()),
            ("removed".to_string(), unchanged.clone()),
        ]);
        let current = HashMap::from([
            ("stable".to_string(), unchanged),
            ("changed".to_string(), changed.clone()),
            ("added".to_string(), changed),
        ]);

        let keys = changed_keys(&previous, &current).into_iter().collect();
        let delta = keyed_delta(7, &keys, str_keyed(&current));
        assert_eq!(delta.base_version, 7);
        assert_eq!(delta.upsert.len(), 2);
        assert!(delta.upsert.contains_key("changed"));
        assert!(delta.upsert.contains_key("added"));
        assert!(!delta.upsert.contains_key("stable"));
        assert_eq!(delta.remove, vec!["removed"]);
    }

    #[test]
    fn key_history_unions_every_change_since_an_older_base() {
        let mut history = KeyHistory::default();
        history.record(10, vec!["a".into()]);
        history.record(11, vec!["b".into()]);
        history.record(12, vec!["a".into(), "c".into()]);

        let keys = |base| {
            history
                .since(Some(base))
                .map(|keys| keys.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(keys(10), Some(vec!["a".into(), "b".into(), "c".into()]));
        assert_eq!(keys(12), Some(vec!["a".into(), "c".into()]));
        assert_eq!(keys(9), None, "unknown bases fall back to a full snapshot");
        assert_eq!(history.since(None), None);
    }

    #[test]
    fn fleet_versions_are_exact_in_javascript_and_only_move_on_change() {
        let mut cache = WorldDomainCache::default();
        let fleet = prayer_state::FleetSnapshot::default();
        let first = cache.observe_fleet(&fleet);
        assert!(
            first < (1_u64 << 53),
            "fleet version {first} must survive JSON.parse"
        );
        assert_eq!(cache.observe_fleet(&fleet), first);
    }

    #[test]
    fn one_station_delta_is_materially_smaller_than_full_market_state() {
        let previous = (0..100)
            .map(|index| {
                (
                    format!("station-{index}"),
                    prayer_state::StationMarketData {
                        observed_at_unix: Some(1),
                        ..Default::default()
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let mut current = previous.clone();
        current.get_mut("station-42").unwrap().observed_at_unix = Some(2);
        let keys = changed_keys(&previous, &current).into_iter().collect();
        let delta = keyed_delta(1, &keys, str_keyed(&current));
        let delta_bytes = serde_json::to_vec(&delta).unwrap().len();
        let full_bytes = serde_json::to_vec(&current).unwrap().len();
        assert!(
            delta_bytes * 4 < full_bytes,
            "delta={delta_bytes} full={full_bytes}"
        );
    }

    #[tokio::test]
    async fn invalid_action_json_uses_the_structured_error_contract() {
        let app = build_v1_router(test_sdk().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/bots/bot-1/action-runs")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"actions":[{"type":"teleport"}]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json(response).await["error"]["code"], "validation");
    }

    #[test]
    fn v1_accepts_the_complete_canonical_action_contract() {
        let attack: V1ActionRequest = serde_json::from_value(json!({
            "type": "attack", "request": { "target_id": "pirate-1" }
        }))
        .expect("canonical attack");
        assert_eq!(
            Action::try_from(attack).expect("action"),
            Action::Attack {
                target_id: "pirate-1".into()
            }
        );

        let transfer: V1ActionRequest = serde_json::from_value(json!({
            "type": "transfer",
            "request": { "subject": { "kind": "all_cargo" }, "from": { "kind": "cargo" }, "to": { "kind": "storage" } }
        })).expect("canonical transfer");
        assert!(matches!(
            Action::try_from(transfer),
            Ok(Action::Transfer(_))
        ));
    }

    #[tokio::test]
    async fn shipments_and_facility_jobs_submit_via_start_action_run() {
        let sdk = test_sdk().await;
        let app = router_with_auth(sdk, AuthState { token: None });
        let submit = |actions: Value| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/bots/bot-1/action-runs")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "actions": actions }).to_string()))
                    .unwrap(),
            )
        };
        let mut invalid = json!({"type":"deliver_shipment","request":{
            "shipment_id":"order","package_id":"parcel","carrier":"faction"
        }});
        assert_eq!(
            submit(json!([invalid])).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        invalid["request"].as_object_mut().unwrap().remove("carrier");
        let first = submit(json!([invalid])).await.unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        assert!(json(first).await["runId"].as_str().is_some());
    }

    #[test]
    fn v1_handlers_do_not_reach_runtime_service_or_spacemolt() {
        let source = include_str!("v1.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        assert!(!production.contains("RuntimeService"));
        assert!(!production.contains("spacemolt_client"));
        assert!(!production.contains(".service()"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn revision_swap_preserves_inflight_requests_and_rolls_back() {
        use crate::owner::{ApiOwner, HANDLER_SCHEMA};
        use std::time::Duration;
        let sdk = test_sdk().await;
        let core = router_with_auth(sdk.clone(), AuthState { token: None }).route(
            "/health",
            get(|| async { Json(json!({"service":"Prayer","status":"ok"})) }),
        );
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let core = core.layer(middleware::from_fn({
            let entered = entered.clone();
            let release = release.clone();
            move |req: axum::extract::Request, next: Next| {
                let entered = entered.clone();
                let release = release.clone();
                async move {
                    if req.headers().contains_key("x-delay") {
                        entered.notify_one();
                        release.notified().await;
                    }
                    next.run(req).await
                }
            }
        }));
        let owner = ApiOwner::with_core(sdk, core, "initial".into());
        let app = owner.router();
        let meta = || Request::get("/api/v1/meta").header("prefer", "return=minimal");
        assert_eq!(
            app.clone()
                .oneshot(meta().body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            503
        );
        owner.initialize(async { Ok(()) }).await.unwrap();
        let old = owner.revision();
        let budget = Duration::from_secs(2);
        assert!(owner
            .replace(&old, "bad".into(), HANDLER_SCHEMA, budget, |_| async {
                Err("failed")
            })
            .await
            .is_err());
        assert!(owner
            .replace(&old, "future".into(), 99, budget, |_| async {
                Ok(Router::new())
            })
            .await
            .is_err());
        assert!(owner
            .replace(&old, "stuck".into(), 1, Duration::from_millis(5), |_| {
                std::future::pending()
            })
            .await
            .is_err());
        assert_eq!(owner.revision(), old);
        let old_request = tokio::spawn(
            app.clone()
                .oneshot(meta().header("x-delay", "one").body(Body::empty()).unwrap()),
        );
        tokio::time::timeout(budget, entered.notified())
            .await
            .unwrap();
        let (a, b) = tokio::join!(owner.profile(&old, true), owner.profile(&old, true));
        assert_ne!(a.is_ok(), b.is_ok());
        let new = app
            .clone()
            .oneshot(meta().body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(new.status(), 204);
        assert_eq!(new.headers()["x-prayer-generation"], "2");
        release.notify_one();
        let prior = old_request.await.unwrap().unwrap();
        assert_eq!(prior.status(), 200);
        assert_eq!(prior.headers()["x-prayer-generation"], "1");
        let rollback = owner.profile(&owner.revision(), false).await.unwrap();
        assert_eq!(
            app.clone()
                .oneshot(meta().body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(rollback.generation, 3);
        assert_eq!(rollback.owner, old.owner);
    }
}

pub fn protect_extension_routes(routes: Router) -> Router {
    let auth = AuthState {
        token: std::env::var("PRAYER_API_TOKEN")
            .ok()
            .filter(|token| !token.trim().is_empty()),
    };
    extension_routes(routes, auth)
}

fn extension_routes(routes: Router, auth: AuthState) -> Router {
    routes
        .layer(middleware::from_fn_with_state(auth, authorize))
        .layer(middleware::from_fn(add_request_id))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

#[tokio::test]
async fn extension_routes_require_the_same_token() {
    use tower::ServiceExt;
    let routes = extension_routes(
        Router::new().route("/api/v1/example", get(|| async { "ok" })),
        AuthState {
            token: Some("example".into()),
        },
    );
    for (header, status) in [
        ("Bearer invalid", StatusCode::UNAUTHORIZED),
        ("Bearer example", StatusCode::OK),
    ] {
        let request = axum::http::Request::builder()
            .uri("/api/v1/example")
            .header("authorization", header)
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            routes.clone().oneshot(request).await.unwrap().status(),
            status
        );
    }
}
