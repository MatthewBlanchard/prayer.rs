use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Weak};
use std::time::Instant;

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::DefaultBodyLimit;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use prayer_actions::{Action, RunId, ACTION_SCHEMA_VERSION};
use prayer_sdk::{ActionRunHandle, PrayerSdk, RunStatus, ScriptRunHandle, SdkError};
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
    idempotency: IdempotencyStore,
    world_domains: Arc<Mutex<WorldDomainCache>>,
}

type SharedWorldState = prayer_state::WorldState<
    prayer_api_contracts::RuntimeVirtualMarketOrderDto,
    prayer_api_contracts::RuntimeVirtualCraftOrderDto,
>;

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

#[derive(Clone, Serialize, Deserialize)]
struct IdempotencyRecord {
    fingerprint: String,
    run_id: RunId,
}

type IdempotencyKey = (String, String, &'static str);

#[derive(Clone)]
struct IdempotencyStore {
    legacy: Arc<HashMap<IdempotencyKey, IdempotencyRecord>>,
    flights: Arc<Mutex<HashMap<IdempotencyKey, Weak<Mutex<()>>>>>,
    load_failed: bool,
    path: Arc<std::path::PathBuf>,
}

impl IdempotencyStore {
    fn new(path: std::path::PathBuf) -> Self {
        let records = load_idempotency(&path);
        Self {
            load_failed: records.is_err(),
            legacy: Arc::new(records.unwrap_or_default()),
            flights: Arc::new(Mutex::new(HashMap::new())),
            path: Arc::new(path),
        }
    }

    async fn key_guard(&self, key: &IdempotencyKey) -> tokio::sync::OwnedMutexGuard<()> {
        // Serialize migration across aliases and canonical IDs, including competing owners.
        let scope = (String::new(), key.1.clone(), key.2);
        let key = &scope;
        let mut flights = self.flights.lock().await;
        flights.retain(|_, lock| lock.strong_count() > 0);
        let lock = flights.get(key).and_then(Weak::upgrade).unwrap_or_else(|| {
            let lock = Arc::new(Mutex::new(()));
            flights.insert(key.clone(), Arc::downgrade(&lock));
            lock
        });
        drop(flights);
        lock.lock_owned().await
    }

    async fn get(&self, key: &IdempotencyKey) -> Result<Option<IdempotencyRecord>, V1Error> {
        if self.load_failed {
            return Err(V1Error::Internal("Idempotency index unavailable".into()));
        }
        let path = self.entry(key);
        let mut records = load_idempotency(&path).map_err(|e| V1Error::Internal(e.to_string()))?;
        let current = records.remove(key);
        let old = self.legacy.get(key);
        if !records.is_empty()
            || (current.is_none() && path.exists())
            || matches!((&current,old),(Some(a),Some(b)) if a.run_id!=b.run_id || a.fingerprint!=b.fingerprint)
        {
            return Err(V1Error::Internal("conflicting admission evidence".into()));
        }
        Ok(current.or_else(|| old.cloned()))
    }
    fn entry(&self, key: &IdempotencyKey) -> std::path::PathBuf {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(serde_json::to_vec(key).expect("string tuple"));
        self.path
            .with_extension("keys")
            .join(format!("{digest:x}.json"))
    }

    fn alias_path(&self, key: &IdempotencyKey) -> std::path::PathBuf {
        self.path
            .with_extension("aliases")
            .join(self.entry(key).file_name().unwrap())
    }

    // v1 stored a path selector, which may subsequently have changed owners.
    // Only the archived run can establish ownership. Never infer it from today's name.
    async fn resolve(
        &self,
        sdk: &PrayerSdk,
        selector: &str,
        key: &IdempotencyKey,
        reserve: bool,
    ) -> Result<Option<IdempotencyRecord>, V1Error> {
        let mut existing = self.get(key).await?;
        let alias = (selector.trim().to_ascii_lowercase(), key.1.clone(), key.2);
        let path = self.alias_path(&alias);
        let bindings = load_idempotency(&path).map_err(|e| V1Error::Internal(e.to_string()))?;
        if path.exists()
            && (bindings.len() != 1
                || bindings
                    .get(&alias)
                    .is_none_or(|r| r.run_id.0 != key.0 || r.fingerprint != "owner-v1"))
        {
            return Err(V1Error::IdempotencyConflict);
        }
        for (old, record) in self
            .legacy
            .iter()
            .filter(|(k, _)| k.1 == key.1 && k.2 == key.2)
        {
            let mut owner = None;
            for bot in sdk.bots().await? {
                let found = if key.2 == "action" {
                    bot.action_run(record.run_id.clone()).await.map(drop)
                } else {
                    bot.script_run(record.run_id.clone()).await.map(drop)
                };
                match found {
                    Ok(()) if owner.is_none() => owner = Some(bot.id().to_string()),
                    Err(SdkError::RunNotFound { .. }) => continue,
                    _ => return Err(V1Error::IdempotencyConflict),
                }
            }
            let owner = owner.ok_or(V1Error::IdempotencyConflict)?;
            if owner != key.0 {
                if old.0.trim().eq_ignore_ascii_case(&alias.0) || old.0 == key.0 {
                    return Err(V1Error::IdempotencyConflict);
                }
                continue;
            }
            if existing
                .as_ref()
                .is_some_and(|r| r.run_id != record.run_id || r.fingerprint != record.fingerprint)
            {
                return Err(V1Error::IdempotencyConflict);
            }
            existing = Some(record.clone());
        }
        // A script can have a committed checkpoint before the HTTP index has been synced.
        match sdk.bot(key.0.clone()).await {
            Ok(bot) => {
                if let Some((fingerprint, run_id)) =
                    bot.receipt_binding(&key.1, key.2 == "script").await?
                {
                    if existing
                        .as_ref()
                        .is_some_and(|v| v.run_id != run_id || v.fingerprint != fingerprint)
                    {
                        return Err(V1Error::IdempotencyConflict);
                    }
                    existing = Some(IdempotencyRecord {
                        fingerprint,
                        run_id,
                    });
                }
            }
            Err(SdkError::BotNotFound { .. }) if !reserve => {}
            Err(e) => return Err(e.into()),
        }
        if reserve && bindings.is_empty() && selector.trim() != key.0 {
            let binding = IdempotencyRecord {
                fingerprint: "owner-v1".into(),
                run_id: RunId(key.0.clone()),
            };
            tokio::task::spawn_blocking(move || {
                persist_idempotency(&path, &HashMap::from([(alias, binding)]))
            })
            .await
            .map_err(|e| V1Error::Internal(e.to_string()))??;
        }
        if reserve {
            if let Some(record) = &existing {
                self.insert_and_persist(key.clone(), record.clone()).await?;
            }
        }
        Ok(existing)
    }

    fn validate(&self) -> std::io::Result<()> {
        use std::io::Error;
        if self.load_failed {
            return Err(Error::other("invalid legacy index"));
        }
        let current = load_idempotency(&self.path)?;
        if current.len() != self.legacy.len()
            || current.iter().any(|(k, r)| {
                self.legacy
                    .get(k)
                    .is_none_or(|v| v.run_id != r.run_id || v.fingerprint != r.fingerprint)
            })
        {
            return Err(Error::other("legacy index changed"));
        }
        for ext in ["keys", "aliases"] {
            let dir = self.path.with_extension(ext);
            std::fs::create_dir_all(&dir)?;
            let probe = dir.join(format!("{}.tmp", Uuid::new_v4()));
            std::fs::File::create_new(&probe)?;
            std::fs::remove_file(probe)?;
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension().is_some_and(|v| v == "tmp") {
                    continue;
                }
                let entries = load_idempotency(&path)?;
                if entries.len() != 1 {
                    return Err(Error::other("invalid key journal"));
                }
                for (k, v) in entries {
                    let valid = if ext == "keys" {
                        self.entry(&k) == path
                            && self.legacy.get(&k).is_none_or(|r| {
                                r.run_id == v.run_id && r.fingerprint == v.fingerprint
                            })
                    } else {
                        self.alias_path(&k) == path && v.fingerprint == "owner-v1"
                    };
                    if !valid || k.0.trim().is_empty() || v.fingerprint.is_empty() {
                        return Err(Error::other("misplaced key"));
                    }
                }
            }
        }
        Ok(())
    }

    async fn insert_and_persist(
        &self,
        key: IdempotencyKey,
        record: IdempotencyRecord,
    ) -> Result<(), V1Error> {
        self.write_mapping(key, record, false).await
    }

    async fn write_mapping(
        &self,
        key: IdempotencyKey,
        record: IdempotencyRecord,
        _reservation: bool,
    ) -> Result<(), V1Error> {
        if let Some(old) = self.get(&key).await? {
            if old.run_id != record.run_id || old.fingerprint != record.fingerprint {
                return Err(V1Error::IdempotencyConflict);
            }
            return Ok(());
        }
        let path = self.entry(&key);
        tokio::task::spawn_blocking(move || {
            persist_idempotency(&path, &HashMap::from([(key, record)]))
        })
        .await
        .map_err(|e| V1Error::Internal(e.to_string()))?
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedIdempotencyRecord {
    bot_id: String,
    key: String,
    kind: String,
    fingerprint: String,
    run_id: RunId,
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
    IdempotencyConflict,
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
            Self::IdempotencyConflict => (
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "idempotency key was reused with a different request".into(),
                false,
                None,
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
                    "unresolved_effect" => prayer_sdk::Disposition::Reconcile,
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
        SdkError::UnresolvedEffect => (
            StatusCode::CONFLICT,
            "unresolved_effect",
            message,
            false,
            None,
        ),
        SdkError::KeyConflict => (
            StatusCode::CONFLICT,
            "idempotency_conflict",
            message,
            false,
            None,
        ),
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
        prayer_sdk::LaneOwner::PrayerLang => "prayer_lang",
        prayer_sdk::LaneOwner::Manual => "action_run",
        prayer_sdk::LaneOwner::Controller { .. } => "controller",
    }
}

pub fn build_v1_router(sdk: Arc<PrayerSdk>) -> Router {
    let idempotency_path = std::env::var("PRAYER_V1_IDEMPOTENCY_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::data_local_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join("Prayer")
                .join("api-v1-idempotency.json")
        });
    let auth = AuthState {
        token: std::env::var("PRAYER_API_TOKEN")
            .ok()
            .filter(|token| !token.trim().is_empty()),
    };
    router_with_store(sdk, IdempotencyStore::new(idempotency_path), auth)
}

fn router_with_store(
    sdk: Arc<PrayerSdk>,
    idempotency: IdempotencyStore,
    auth: AuthState,
) -> Router {
    let state = V1State {
        sdk,
        idempotency,
        world_domains: Arc::new(Mutex::new(WorldDomainCache::default())),
    };
    // The other v1 routes allow tokenless loopback access. Receipts require a token.
    let script_receipt = if auth.token.is_some() {
        get(script_run_receipt).fallback(check_script_receipt)
    } else {
        axum::routing::any(|| async { V1Error::Unauthorized.into_response() })
    };
    let receipt = if auth.token.is_some() {
        get(action_run_receipt).fallback(check_action_receipt)
    } else {
        axum::routing::any(|| async { V1Error::Unauthorized.into_response() })
    };
    Router::new()
        .route("/api/v1/bots/:bot_id/script-run-receipt",script_receipt)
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
        .route(
            "/api/v1/bots/:bot_id/queue/override",
            get(get_override_queue),
        )
        .route("/api/v1/bots/:bot_id/halt", post(halt_bot))
        .route("/api/v1/bots/:bot_id/action-run-receipt", receipt)
        .route("/api/v1/bots/:bot_id/action-runs", post(start_action_run))
        .route(
            "/api/v1/bots/:bot_id/action-overrides",
            post(execute_action_override),
        )
        .route(
            "/api/v1/bots/:bot_id/script-overrides",
            post(execute_script_override),
        )
        .route(
            "/api/v1/bots/:bot_id/action-runs/:run_id",
            get(get_action_run),
        )
        .route(
            "/api/v1/bots/:bot_id/action-runs/:run_id/cancel",
            post(cancel_action_run),
        )
        .route("/api/v1/bots/:bot_id/script-runs", post(start_script_run))
        .route(
            "/api/v1/bots/:bot_id/script-runs/:run_id",
            get(get_script_run),
        )
        .route(
            "/api/v1/bots/:bot_id/script-runs/:run_id/cancel",
            post(cancel_script_run),
        )
        .layer(middleware::from_fn_with_state(auth, authorize))
        .layer(middleware::from_fn_with_state(state.idempotency.clone(),|State(store):State<IdempotencyStore>,request:axum::extract::Request,next:Next|async move{
            if request.extensions().get::<crate::owner::Probe>().is_some(){
                return if matches!(tokio::task::spawn_blocking(move||store.validate()).await,Ok(Ok(()))){StatusCode::OK}else{StatusCode::SERVICE_UNAVAILABLE}.into_response()
            }
            next.run(request).await
        }))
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

fn load_idempotency(
    path: &std::path::Path,
) -> std::io::Result<HashMap<IdempotencyKey, IdempotencyRecord>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error),
    };
    let records = serde_json::from_slice::<Vec<PersistedIdempotencyRecord>>(&bytes)?;
    let mut index = HashMap::new();
    for record in records {
        let kind = match record.kind.as_str() {
            "action" => "action",
            "script" => "script",
            _ => return Err(std::io::Error::other("unknown admission kind")),
        };
        let key = (record.bot_id, record.key, kind);
        let entry = IdempotencyRecord {
            fingerprint: record.fingerprint,
            run_id: record.run_id,
        };
        if key.0.trim().is_empty()
            || entry.fingerprint.is_empty()
            || entry.run_id.0.trim().is_empty()
            || key.1.trim().is_empty()
            || index.insert(key, entry).is_some()
        {
            return Err(std::io::Error::other(
                "invalid or duplicate admission evidence",
            ));
        }
    }
    Ok(index)
}

fn persist_idempotency(
    path: &std::path::Path,
    index: &HashMap<(String, String, &'static str), IdempotencyRecord>,
) -> Result<(), V1Error> {
    let mut records = index
        .iter()
        .map(|((bot_id, key, kind), record)| PersistedIdempotencyRecord {
            bot_id: bot_id.clone(),
            key: key.clone(),
            kind: (*kind).into(),
            fingerprint: record.fingerprint.clone(),
            run_id: record.run_id.clone(),
        })
        .collect::<Vec<_>>();
    records.sort_by(|a, b| (&a.bot_id, &a.key, &a.kind).cmp(&(&b.bot_id, &b.key, &b.kind)));
    if let Some(parent) = path.parent() {
        let created = !parent
            .try_exists()
            .map_err(|error| V1Error::Internal(error.to_string()))?;
        std::fs::create_dir_all(parent).map_err(|error| V1Error::Internal(error.to_string()))?;
        #[cfg(unix)]
        if created {
            std::fs::File::open(
                parent
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new(".")),
            )
            .and_then(|f| f.sync_all())
            .map_err(|error| V1Error::Internal(error.to_string()))?;
        }
    }
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&records)?)?;
        file.sync_all()?;
        std::fs::rename(temp, path)?;
        #[cfg(unix)]
        std::fs::File::open(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new(".")),
        )?
        .sync_all()?;
        Ok(())
    };
    write().map_err(|error| V1Error::Internal(error.to_string()))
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
            "prayerlang_runs",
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
    let script_execution = bot.script_execution().await?;
    let prayerlang = queue.rendered_prayerlang().to_owned();
    Ok(Json(crate::contracts::V1QueueResponse {
        scheduler: queue,
        prayerlang,
        script_execution,
    }))
}

async fn get_normal_queue(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
) -> Result<Json<prayer_sdk::QueueLaneSnapshot>, V1Error> {
    Ok(Json(state.sdk.bot(bot_id).await?.normal_queue().await?))
}

async fn get_override_queue(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
) -> Result<Json<prayer_sdk::QueueLaneSnapshot>, V1Error> {
    Ok(Json(state.sdk.bot(bot_id).await?.override_queue().await?))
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

fn idempotency_key(headers: &HeaderMap, body: Option<&str>) -> Result<Option<String>, V1Error> {
    if headers.get_all("idempotency-key").iter().nth(1).is_some() {
        return Err(V1Error::Validation("Expected one Idempotency-Key".into()));
    }
    let header = headers
        .get("idempotency-key")
        .map(|value| value.to_str().map(|value| value.trim().to_owned()))
        .transpose()
        .map_err(|_| V1Error::Validation("Idempotency-Key must be valid ASCII".into()))?;
    let body = body.map(str::trim).map(str::to_owned);
    if header.as_deref().is_some_and(str::is_empty) || body.as_deref().is_some_and(str::is_empty) {
        return Err(V1Error::Validation(
            "Idempotency-Key must not be blank".into(),
        ));
    }
    if header.is_some() && body.is_some() && header != body {
        return Err(V1Error::IdempotencyConflict);
    }
    Ok(header.or(body))
}

fn action_fingerprint(request: &V1ActionRunRequest) -> Result<String, V1Error> {
    serde_json::to_string(&request.actions).map_err(|e| V1Error::Internal(e.to_string()))
}

// QUERY carries the same typed body as admission without placing scripts
// in URLs or invoking a scheduler. GET remains a key-only diagnostic.
async fn check_action_receipt(
    State(state): State<V1State>,
    Path(bot): Path<String>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: Result<Json<V1ActionRunRequest>, JsonRejection>,
) -> Result<Response, V1Error> {
    if method.as_str() != "QUERY" {
        return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    let Json(request) = body.map_err(|_| V1Error::Validation("invalid action intent".into()))?;
    idempotency_key(&headers, request.idempotency_key.as_deref())?;
    let fingerprint = action_fingerprint(&request)?;
    lookup_receipt(state, bot, headers, "action", Some(fingerprint)).await
}
async fn check_script_receipt(
    State(state): State<V1State>,
    Path(bot): Path<String>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: Result<Json<V1ScriptRunRequest>, JsonRejection>,
) -> Result<Response, V1Error> {
    if method.as_str() != "QUERY" {
        return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    let Json(request) = body.map_err(|_| V1Error::Validation("invalid script intent".into()))?;
    idempotency_key(&headers, request.idempotency_key.as_deref())?;
    lookup_receipt(state, bot, headers, "script", Some(request.script)).await
}
async fn action_run_receipt(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, V1Error> {
    lookup_receipt(state, bot_id, headers, "action", None).await
}
async fn script_run_receipt(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, V1Error> {
    lookup_receipt(state, bot_id, headers, "script", None).await
}
async fn lookup_receipt(
    state: V1State,
    bot_id: String,
    headers: HeaderMap,
    kind: &'static str,
    expected: Option<String>,
) -> Result<Response, V1Error> {
    if headers.get_all("idempotency-key").iter().nth(1).is_some() {
        return Err(V1Error::Validation("Expected one Idempotency-Key".into()));
    }
    let key = idempotency_key(&headers, None)?
        .ok_or_else(|| V1Error::Validation("Idempotency-Key is required".into()))?;
    let selector = bot_id;
    let bot_id = match state.sdk.bot(selector.clone()).await {
        Ok(bot) => bot.id().to_string(),
        Err(SdkError::BotNotFound { .. }) => selector.clone(),
        Err(e) => return Err(e.into()),
    };
    let key = (bot_id.clone(), key, kind);
    let lock = state
        .idempotency
        .flights
        .lock()
        .await
        .get(&(String::new(), key.1.clone(), kind))
        .and_then(Weak::upgrade);
    let _guard = match lock {
        Some(l) => Some(l.lock_owned().await),
        None => None,
    };
    let receipt = state
        .idempotency
        .resolve(&state.sdk, &selector, &key, false)
        .await?;
    if let (Some(expected), Some(record)) = (&expected, &receipt) {
        if &record.fingerprint != expected {
            return Err(V1Error::IdempotencyConflict);
        }
    }
    let run_id = receipt.map(|record| record.run_id.0);
    let body = if expected.is_some() {
        Json(json!({"botId":bot_id,"runId":run_id,"intentVerified":run_id.is_some()}))
            .into_response()
    } else {
        Json(ActionRunReceipt { bot_id, run_id }).into_response()
    };
    Ok(([("cache-control", "no-store")], body).into_response())
}

async fn start_action_run(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<V1ActionRunRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1ActionRunResponse>), V1Error> {
    let Json(request) = body.map_err(|error| V1Error::Validation(error.body_text()))?;
    if request.actions.is_empty() || request.actions.len() > MAX_ACTIONS {
        return Err(V1Error::Validation(format!(
            "actions must contain 1 to {MAX_ACTIONS} entries"
        )));
    }
    let key = idempotency_key(&headers, request.idempotency_key.as_deref())?;
    if key.is_none() && request.actions.iter().any(|a| a.0.is_shipment()) {
        return Err(V1Error::Validation("shipment requires an idempotency key".into()));
    }
    if key.is_none()
        && request
            .actions
            .iter()
            .any(|a| matches!(a.0, Action::FacilityJobAdd(_)))
    {
        return Err(V1Error::Validation(
            "facility_job_add requires an idempotency key".into(),
        ));
    }
    let fingerprint = action_fingerprint(&request)?;
    let selector = bot_id;
    let bot = state.sdk.bot(selector.clone()).await?;
    let bot_id = bot.id().to_string();
    let idempotency_key = key.map(|key| (bot_id.clone(), key, "action"));
    let _flight = match idempotency_key.as_ref() {
        Some(key) => Some(state.idempotency.key_guard(key).await),
        None => None,
    };
    if let Some(key) = idempotency_key.as_ref() {
        if let Some(existing) = state
            .idempotency
            .resolve(&state.sdk, &selector, key, true)
            .await?
        {
            if existing.fingerprint != fingerprint {
                return Err(V1Error::IdempotencyConflict);
            }
            let run = bot.action_run(existing.run_id).await?;
            return Ok((
                StatusCode::OK,
                Json(action_run_response(bot.id().to_string(), &run).await?),
            ));
        }
    }
    let actions = request
        .actions
        .into_iter()
        .map(Action::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(key) = idempotency_key {
        let store = state.idempotency.clone();
        // A dropped HTTP connection must not strand the lane mid-reservation.
        let run = tokio::spawn(async move {
            let _guard = _flight;
            bot.start_keyed_actions_with_reservation(actions, key.1.clone(), |run_id| async move {
                store
                    .write_mapping(
                        key,
                        IdempotencyRecord {
                            fingerprint,
                            run_id,
                        },
                        true,
                    )
                    .await
                    .map_err(|_| {
                        SdkError::InvalidRuntimeState("Could not persist action key".into())
                    })
            })
            .await
        })
        .await
        .map_err(|error| V1Error::Internal(error.to_string()))??;
        return Ok((
            StatusCode::ACCEPTED,
            Json(action_run_response(bot_id, &run).await?),
        ));
    }
    let run = bot.start_actions(actions).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(action_run_response(bot.id().to_string(), &run).await?),
    ))
}

async fn execute_action_override(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    body: Result<Json<V1ActionOverrideRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1OverrideResponse>), V1Error> {
    let Json(request) = body.map_err(|error| V1Error::Validation(error.body_text()))?;
    if request.actions.is_empty() || request.actions.len() > MAX_ACTIONS {
        return Err(V1Error::Validation(format!(
            "actions must contain 1 to {MAX_ACTIONS} entries"
        )));
    }
    let actions = request
        .actions
        .into_iter()
        .map(Action::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    state
        .sdk
        .bot(bot_id)
        .await?
        .execute_action_override(
            actions,
            prayer_sdk::OverrideOptions {
                return_to_origin: request.return_to_origin,
            },
        )
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(V1OverrideResponse { accepted: true }),
    ))
}

async fn execute_script_override(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    body: Result<Json<V1ScriptOverrideRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1OverrideResponse>), V1Error> {
    let Json(request) = body.map_err(|error| V1Error::Validation(error.body_text()))?;
    if request.script.trim().is_empty() {
        return Err(V1Error::Validation("script must not be blank".into()));
    }
    state
        .sdk
        .bot(bot_id)
        .await?
        .execute_script_override(
            request.script,
            prayer_sdk::OverrideOptions {
                return_to_origin: request.return_to_origin,
            },
        )
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(V1OverrideResponse { accepted: true }),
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
        prayerlang: run.prayerlang().into(),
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

async fn start_script_run(
    State(state): State<V1State>,
    Path(bot_id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<V1ScriptRunRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<V1ScriptRunResponse>), V1Error> {
    let Json(request) = body.map_err(|error| V1Error::Validation(error.body_text()))?;
    if request.script.trim().is_empty() {
        return Err(V1Error::Validation("script must not be empty".into()));
    }
    let key = idempotency_key(&headers, request.idempotency_key.as_deref())?;
    let fingerprint = request.script.clone();
    let selector = bot_id;
    let bot = state.sdk.bot(selector.clone()).await?;
    let bot_id = bot.id().to_string();
    let idempotency_key = key.map(|key| (bot_id.clone(), key, "script"));
    let _flight = match idempotency_key.as_ref() {
        Some(key) => Some(state.idempotency.key_guard(key).await),
        None => None,
    };
    if let Some(key) = idempotency_key.as_ref() {
        if let Some(existing) = state
            .idempotency
            .resolve(&state.sdk, &selector, key, true)
            .await?
        {
            if existing.fingerprint != fingerprint {
                return Err(V1Error::IdempotencyConflict);
            }
            let run = bot.script_run(existing.run_id).await?;
            return Ok((
                StatusCode::OK,
                Json(script_run_response(bot.id().to_string(), &run).await?),
            ));
        }
    }
    let run = if let Some(key) = idempotency_key {
        let store = state.idempotency.clone();
        let submitter = bot;
        tokio::spawn(async move {
            let _flight = _flight;
            let run = submitter
                .start_keyed_script(request.script, key.1.clone())
                .await
                .map_err(|e| match e {
                    SdkError::KeyConflict => V1Error::IdempotencyConflict,
                    e => V1Error::from(e),
                })?;
            store
                .insert_and_persist(
                    key,
                    IdempotencyRecord {
                        fingerprint,
                        run_id: run.id().clone(),
                    },
                )
                .await?;
            Ok::<_, V1Error>(run)
        })
        .await
        .map_err(|e| V1Error::Internal(e.to_string()))??
    } else {
        bot.start_script(request.script).await?
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(script_run_response(bot_id, &run).await?),
    ))
}

async fn get_script_run(
    State(state): State<V1State>,
    Path((bot_id, run_id)): Path<(String, String)>,
) -> Result<Json<V1ScriptRunResponse>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    let run = bot.script_run(RunId(run_id)).await?;
    Ok(Json(script_run_response(bot.id().to_string(), &run).await?))
}

async fn cancel_script_run(
    State(state): State<V1State>,
    Path((bot_id, run_id)): Path<(String, String)>,
    body: Option<Json<V1CancelRequest>>,
) -> Result<Json<V1ScriptRunResponse>, V1Error> {
    let bot = state.sdk.bot(bot_id).await?;
    let run = bot.script_run(RunId(run_id)).await?;
    let _ = run
        .cancel(
            body.and_then(|Json(body)| body.reason)
                .unwrap_or_else(|| "cancelled by HTTP client".into()),
        )
        .await?;
    Ok(Json(script_run_response(bot.id().to_string(), &run).await?))
}

async fn script_run_response(
    bot_id: String,
    run: &ScriptRunHandle,
) -> Result<V1ScriptRunResponse, V1Error> {
    let status = run.status().await?;
    let progress = run.progress(&status).await?;
    let identity = |run_version| V1RunIdentity {
        progress: Some(progress.clone()),
        run_id: run.id().0.clone(),
        bot_id: bot_id.clone(),
        run_version,
        prayerlang: run.prayerlang().into(),
    };
    Ok(match status {
        RunStatus::Running => V1ScriptRunResponse::Running { run: identity(1) },
        RunStatus::Terminal(outcome) => match &outcome {
            prayer_sdk::ScriptRunOutcome::Success { .. } => V1ScriptRunResponse::Succeeded {
                run: identity(2),
                outcome,
            },
            prayer_sdk::ScriptRunOutcome::Error { kind, .. } => match kind {
                prayer_sdk::ScriptErrorKind::Cancelled => V1ScriptRunResponse::Cancelled {
                    run: identity(2),
                    outcome,
                },
                prayer_sdk::ScriptErrorKind::UserHalt | prayer_sdk::ScriptErrorKind::Shutdown => {
                    V1ScriptRunResponse::Halted {
                        run: identity(2),
                        outcome,
                    }
                }
                _ => V1ScriptRunResponse::Failed {
                    run: identity(2),
                    outcome,
                },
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

    #[test]
    fn idempotency_keys_are_trimmed_and_blank_values_are_rejected() {
        let mut headers = HeaderMap::new();
        headers.insert("idempotency-key", " durable-key ".parse().unwrap());
        assert_eq!(
            idempotency_key(&headers, Some("durable-key")).unwrap(),
            Some("durable-key".into())
        );
        headers.insert("idempotency-key", "   ".parse().unwrap());
        assert!(matches!(
            idempotency_key(&headers, None),
            Err(V1Error::Validation(_))
        ));
    }
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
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
    async fn selector_migration_rejects_reassignment_before_scheduling() {
        for kind in ["action", "script"] {
            let sdk = test_sdk().await;
            let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
            let router = || {
                router_with_store(
                    sdk.clone(),
                    IdempotencyStore::new(path.clone()),
                    AuthState {
                        token: Some("sample".into()),
                    },
                )
            };
            let request = |selector: &str, get: bool, key: &str| {
                let body = if kind == "action" {
                    json!({"actions":[{"type":"wait","request":{"ticks":1}}]})
                } else {
                    json!({"script":"rename_ship Sample;"})
                };
                let suffix = if get { "run-receipt" } else { "runs" };
                Request::builder()
                    .method(if get { "GET" } else { "POST" })
                    .uri(format!("/api/v1/bots/{selector}/{kind}-{suffix}"))
                    .header("authorization", "Bearer sample")
                    .header("idempotency-key", key)
                    .header("content-type", "application/json")
                    .body(if get {
                        Body::empty()
                    } else {
                        Body::from(body.to_string())
                    })
                    .unwrap()
            };
            let original = router()
                .oneshot(request("Miner", false, "key"))
                .await
                .unwrap();
            let status = original.status();
            let data = json(original).await;
            assert_eq!(status, 202, "{data}");
            let store = IdempotencyStore::new(path.clone());
            let key = ("bot-1".to_string(), "key".to_string(), kind);
            let record = store.get(&key).await.unwrap().unwrap();
            std::fs::remove_file(store.entry(&key)).unwrap();
            let restored = router()
                .oneshot(request("Miner", true, "key"))
                .await
                .unwrap();
            let receipt = json(restored).await;
            assert_eq!(receipt["runId"], record.run_id.0);
            let mut probe = request("Miner", false, "key");
            *probe.method_mut() = axum::http::Method::from_bytes(b"QUERY").unwrap();
            *probe.uri_mut() = request("Miner", true, "key").uri().clone();
            let verified = json(router().oneshot(probe).await.unwrap()).await;
            assert_eq!(verified["intentVerified"], true);
            assert_eq!(verified["runId"], record.run_id.0);
            std::fs::remove_dir_all(path.with_extension("aliases")).unwrap();
            persist_idempotency(
                &path,
                &HashMap::from([(("Miner".into(), "key".into(), kind), record.clone())]),
            )
            .unwrap();
            for selector in ["miner", "bot-1"] {
                for get in [true, false] {
                    let response = router()
                        .oneshot(request(selector, get, "key"))
                        .await
                        .unwrap();
                    let status = response.status();
                    let body = json(response).await;
                    assert_eq!(status, 200, "{body}");
                    assert_eq!(body["runId"], record.run_id.0);
                }
            }
            sdk.rename_test_bot("bot-1", "renamed").await.unwrap();
            sdk.inject_test_bot("bot-2", "Miner").await.unwrap();
            for get in [false, true] {
                assert_eq!(
                    router()
                        .oneshot(request("Miner", get, "key"))
                        .await
                        .unwrap()
                        .status(),
                    409
                );
                let old = router()
                    .oneshot(request("bot-1", get, "key"))
                    .await
                    .unwrap();
                assert_eq!(json(old).await["runId"], record.run_id.0);
            }
            assert!(store
                .get(&("bot-2".into(), "key".into(), kind))
                .await
                .unwrap()
                .is_none());
        }
    }

    #[tokio::test]
    async fn readiness_validates_index_receipts_and_ledger() {
        let sdk = test_sdk().await;
        let dir = sdk.administration().mutation_directory();
        let index = dir.with_extension("index");
        let store = IdempotencyStore::new(index.clone());
        let core = crate::build_v1_resource_router(Arc::new(sdk.administration())).merge(
            router_with_store(sdk.clone(), store, AuthState { token: None }),
        );
        let owner = crate::owner::ApiOwner::with_core(sdk, core, "initial".into());
        owner.initialize(async { Ok(()) }).await.unwrap();
        let check = || {
            owner
                .router()
                .oneshot(Request::get("/ready").body(Body::empty()).unwrap())
        };
        assert_eq!(check().await.unwrap().status(), 200);
        for path in [
            index.clone(),
            dir.join("admin.json"),
            dir.with_extension("receipts").join("broken.json"),
            dir.with_extension("lanes").join("broken.json"),
            index.with_extension("keys").join("bad.json"),
        ] {
            std::fs::write(&path, b"{").unwrap();
            assert_eq!(check().await.unwrap().status(), 503, "{}", path.display());
            std::fs::remove_file(path).unwrap();
        }
        std::fs::create_dir(&index).unwrap();
        assert_eq!(check().await.unwrap().status(), 503);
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
    async fn shipments_require_key_and_preserve_the_original_run() {
        let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
        let app = router_with_store(
            test_sdk().await,
            IdempotencyStore::new(path),
            AuthState { token: None },
        );
        let submit = |action: Value, keyed: bool| {
            let mut post = Request::builder()
                .method("POST")
                .uri("/api/v1/bots/bot-1/action-runs")
                .header("content-type", "application/json");
            if keyed {
                post = post.header("idempotency-key", "shipment");
            }
            app.clone().oneshot(
                post.body(Body::from(json!({"actions":[action]}).to_string())).unwrap()
            )
        };
        let mut deliver = json!({"type":"deliver_shipment","request":{
            "shipment_id":"order","package_id":"parcel"
        }});
        assert_eq!(submit(deliver.clone(), false).await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
        let mut invalid = deliver.clone();
        invalid["request"]["carrier"] = json!("faction");
        assert_eq!(submit(invalid, true).await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
        let first = submit(deliver.clone(), true).await.unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        let retry = submit(deliver.clone(), true).await.unwrap();
        assert_eq!(retry.status(), StatusCode::OK);
        assert_eq!(json(first).await["runId"], json(retry).await["runId"]);
        deliver["request"]["package_id"] = json!("different");
        assert_eq!(submit(deliver, true).await.unwrap().status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn facility_job_add_reuses_the_action_key_and_rejects_changed_intent() {
        let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
        let sdk = test_sdk().await;
        let app = router_with_store(
            sdk.clone(),
            IdempotencyStore::new(path.clone()),
            AuthState { token: None },
        );
        let submit = |app: &Router, request: Value, key: Option<&str>| {
            let mut post = Request::builder()
                .method("POST")
                .uri("/api/v1/bots/bot-1/action-runs")
                .header("content-type", "application/json");
            if let Some(key) = key {
                post = post.header("idempotency-key", key);
            }
            app.clone().oneshot(
                post.body(Body::from(
                    json!({
                        "actions":[{"type":"facility_job_add","request":request}]
                    })
                    .to_string(),
                ))
                .unwrap(),
            )
        };
        let request = json!({"facility_id":"f","recipe_id":"r"});
        let key = Some("job-attempt");
        assert_eq!(
            submit(&app, request.clone(), None).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        for invalid in [
            json!({"facility_id":"f"}),
            json!({"recipe_id":"r"}),
            json!({"facility_id":"f","recipe_id":"r","quantity":2}),
            json!({"facility_id":"f","recipe_id":"r","direction":"reverse"}),
        ] {
            assert_eq!(
                submit(&app, invalid, key).await.unwrap().status(),
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
        for recipe in [" ", "pack_package", "unpack_package"] {
            let invalid = json!({"facility_id":"f","recipe_id":recipe});
            assert_eq!(
                submit(&app, invalid, key).await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
        }
        // Simulate a failed atomic write, then retry the same key on the same host.
        std::fs::write(path.with_extension("keys"), b"blocked").unwrap();
        let failed = submit(&app, request.clone(), key).await.unwrap();
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(sdk
            .bot("bot-1")
            .await
            .unwrap()
            .queue()
            .await
            .unwrap()
            .owner
            .is_none());
        std::fs::remove_file(path.with_extension("keys")).unwrap();
        let first = submit(&app, request.clone(), key).await.unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        let reloaded = router_with_store(
            sdk.clone(),
            IdempotencyStore::new(path.clone()),
            AuthState { token: None },
        );
        let same_host = submit(&app, request.clone(), key).await.unwrap();
        assert_eq!(same_host.status(), StatusCode::OK);
        let retry = submit(&reloaded, request, key).await.unwrap();
        assert_eq!(retry.status(), StatusCode::OK);
        let first = json(first).await;
        assert!(first["runId"].is_string());
        assert_eq!(first["runId"], json(retry).await["runId"]);
        assert_eq!(first["runId"], json(same_host).await["runId"]);
        std::fs::write(&path, b"[").unwrap();
        let damaged = router_with_store(
            sdk,
            IdempotencyStore::new(path.clone()),
            AuthState { token: None },
        );
        let rejected = submit(&damaged, json!({"facility_id":"f","recipe_id":"r"}), key)
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(std::fs::read(path).unwrap(), b"[");
        let changed = submit(&app, json!({"facility_id":"g","recipe_id":"r"}), key)
            .await
            .unwrap();
        assert_eq!(changed.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn idempotency_index_round_trips_atomically() {
        let path =
            std::env::temp_dir().join(format!("prayer-v1-idempotency-{}.json", Uuid::new_v4()));
        let mut index = HashMap::new();
        index.insert(
            ("bot".into(), "key".into(), "action"),
            IdempotencyRecord {
                fingerprint: "digest".into(),
                run_id: RunId("run".into()),
            },
        );
        persist_idempotency(&path, &index).expect("persist");
        let restored = load_idempotency(&path).unwrap();
        assert_eq!(
            restored
                .get(&("bot".into(), "key".into(), "action"))
                .expect("record")
                .run_id,
            RunId("run".into())
        );
    }

    #[tokio::test]
    async fn action_receipt_reads_only_the_exact_persisted_action_key() {
        let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
        let store = IdempotencyStore::new(path.clone());
        for (kind, key) in [("script", "other"), ("action", "a/b")] {
            store
                .insert_and_persist(
                    ("bot".into(), key.into(), kind),
                    IdempotencyRecord {
                        fingerprint: r#"[{"type":"dock"}]"#.into(),
                        run_id: RunId("original".into()),
                    },
                )
                .await
                .unwrap();
        }
        let entry = store.entry(&("bot".into(), "a/b".into(), "action"));
        let bytes = std::fs::read(&entry).unwrap();
        let store = IdempotencyStore::new(path.clone());
        let sdk = test_sdk().await;
        let app = router_with_store(
            sdk.clone(),
            store.clone(),
            AuthState {
                token: Some("test-token".into()),
            },
        );
        let without_auth = router_with_store(sdk, store.clone(), AuthState { token: None });
        let request = || Request::builder().uri("/api/v1/bots/bot/action-run-receipt");
        for (router, token) in [
            (&app, None),
            (&app, Some("Bearer wrong")),
            (&without_auth, Some("Bearer test-token")),
        ] {
            let mut req = request().header("Idempotency-Key", "a/b");
            if let Some(token) = token {
                req = req.header("Authorization", token);
            }
            let response = router
                .clone()
                .oneshot(req.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        for (bot, key, expected) in [
            ("bot", "a/b", Some("original")),
            ("another", "a/b", None),
            ("bot", "other", None),
            ("bot", "missing", None),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/bots/{bot}/action-run-receipt"))
                        .header("Authorization", "Bearer test-token")
                        .header("Idempotency-Key", key)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let body = json(response).await;
            assert_eq!(body["botId"], bot);
            assert_eq!(body["runId"], json!(expected));
            assert!(body.get("intentVerified").is_none());
        }
        for req in [
            request(),
            request().header("Idempotency-Key", "   "),
            request().header("Idempotency-Key", &b"\xff"[..]),
            request()
                .header("Idempotency-Key", "a/b")
                .header("Idempotency-Key", "other"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    req.header("Authorization", "Bearer test-token")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert!(store.flights.lock().await.is_empty());
        assert_eq!(std::fs::read(entry).unwrap(), bytes);
    }

    #[tokio::test]
    async fn idempotency_single_flight_allows_unrelated_keys_to_overlap() {
        let path = std::env::temp_dir().join(format!(
            "prayer-v1-idempotency-overlap-{}.json",
            Uuid::new_v4()
        ));
        let store = IdempotencyStore::new(path);
        let first = ("bot-a".into(), "key-a".into(), "script");
        let second = ("bot-b".into(), "key-b".into(), "script");
        let _first_guard = store.key_guard(&first).await;

        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            store.key_guard(&second),
        )
        .await
        .expect("an unrelated key must not wait for the first key");
    }

    #[tokio::test]
    async fn idempotency_single_flight_serializes_the_same_key() {
        let path = std::env::temp_dir().join(format!(
            "prayer-v1-idempotency-serial-{}.json",
            Uuid::new_v4()
        ));
        let store = IdempotencyStore::new(path);
        let key = ("bot-a".into(), "same-key".into(), "script");
        let first_guard = store.key_guard(&key).await;
        let waiting = {
            let store = store.clone();
            let key = key.clone();
            tokio::spawn(async move { store.key_guard(&key).await })
        };

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !waiting.is_finished(),
            "same-key waiter must remain blocked"
        );
        drop(first_guard);
        tokio::time::timeout(std::time::Duration::from_millis(100), waiting)
            .await
            .expect("same-key waiter should proceed after release")
            .expect("same-key task should succeed");
    }

    #[tokio::test]
    async fn concurrent_idempotency_persistence_keeps_the_latest_complete_snapshot() {
        let path = std::env::temp_dir().join(format!(
            "prayer-v1-idempotency-concurrent-{}.json",
            Uuid::new_v4()
        ));
        let store = IdempotencyStore::new(path.clone());
        let mut inserts = tokio::task::JoinSet::new();
        for index in 0..8 {
            let store = store.clone();
            inserts.spawn(async move {
                store
                    .insert_and_persist(
                        (format!("bot-{index}"), format!("key-{index}"), "script"),
                        IdempotencyRecord {
                            fingerprint: format!("fingerprint-{index}"),
                            run_id: RunId(format!("run-{index}")),
                        },
                    )
                    .await
            });
        }
        while let Some(result) = inserts.join_next().await {
            result
                .expect("idempotency task")
                .expect("persist idempotency record");
        }

        let restored = IdempotencyStore::new(path);
        for index in 0..8 {
            assert_eq!(
                restored
                    .get(&(format!("bot-{index}"), format!("key-{index}"), "script"))
                    .await
                    .unwrap()
                    .unwrap()
                    .run_id
                    .0,
                format!("run-{index}")
            );
        }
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
    async fn revision_swap_during_keyed_admission() {
        use crate::owner::{ApiOwner, HANDLER_SCHEMA};
        use std::time::Duration;
        let sdk = test_sdk().await;
        let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
        let core = router_with_store(
            sdk.clone(),
            IdempotencyStore::new(path.clone()),
            AuthState { token: None },
        )
        .route(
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
        let request = || {
            Request::post("/api/v1/bots/bot-1/action-runs")
                .header("content-type", "application/json")
                .header("idempotency-key", "fixed")
                .body(Body::from(
                    json!({"actions":[{"type":"wait","request":{"ticks":1}}]}).to_string(),
                ))
                .unwrap()
        };
        assert_eq!(app.clone().oneshot(request()).await.unwrap().status(), 503);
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
        let meta = || Request::get("/api/v1/meta").header("prefer", "return=minimal");
        let old_request = tokio::spawn(
            app.clone()
                .oneshot(meta().header("x-delay", "one").body(Body::empty()).unwrap()),
        );
        tokio::time::timeout(budget, entered.notified())
            .await
            .unwrap();
        let started = Instant::now();
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..32 {
            tasks.spawn(app.clone().oneshot(request()));
        }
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
        for _ in 0..32 {
            tasks.spawn(app.clone().oneshot(request()));
        }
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
        let mut accepted = 0;
        let mut ids = std::collections::HashSet::new();
        while let Some(r) = tasks.join_next().await {
            let response = r.unwrap().unwrap();
            let status = response.status();
            let body = json(response).await;
            assert!(status.is_success(), "{status} {body}");
            accepted += usize::from(status == StatusCode::ACCEPTED);
            ids.insert(body["runId"].as_str().unwrap().to_owned());
        }
        assert_eq!((accepted, ids.len()), (1, 1));
        let cold = IdempotencyStore::new(path);
        let record = cold
            .get(&("bot-1".into(), "fixed".into(), "action"))
            .await
            .unwrap()
            .unwrap();
        assert!(ids.contains(&record.run_id.0));
        eprintln!(
            "64 requests, 1 admission, 2 cutovers, 0 interruptions, elapsed {:?}",
            started.elapsed()
        );
    }
}

#[cfg(test)]
#[path = "../../spacemolt-lib-rs/tests/mock_socket.rs"]
mod mock_socket;

#[cfg(test)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires built TypeScript SDK and reference server"]
async fn compiled_recovery_drill() {
    use crate::owner::ApiOwner;
    use spacemolt_lib_rs::{
        account::{Account, AccountOptions},
        protocol::RawFrame,
    };
    use std::time::Duration;
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&root).unwrap();
    let sdk = Arc::new(prayer_sdk::sdk_from_options(
        prayer_sdk::options_from_client(
            Arc::new(spacemolt_lib_rs::SpacemoltClient::default()),
            "http://example.invalid",
        )
        .with_state_directory(&root),
    ));
    sdk.inject_test_bot("bot-1", "sample").await.unwrap();
    let factory = Arc::new(mock_socket::MockSocketFactory::new());
    let account = Account::with_socket_factory(
        AccountOptions {
            url: "ws://mock".into(),
            query_timeout_ms: 150,
            mutation_timeout_ms: 150,
            fast_mutation_timeout_ms: 150,
            ..Default::default()
        },
        factory.clone(),
    );
    account.connect().await.unwrap();
    let socket = factory.latest();
    socket.server_send(RawFrame{kind:"logged_in".into(),request_id:None,payload:Some(json!({"player":{"id":"bot-1","username":"sample"},"ship":{"id":"ship","fuel":100,"max_fuel":100},"location":{"system_id":"alpha","poi_id":"poi","docked_at":"base"}}))});
    sdk.attach_test_account("bot-1", account.clone())
        .await
        .unwrap();
    let store = IdempotencyStore::new(root.join("index.json"));
    let defaults: V1ActionRunRequest = serde_json::from_value(json!({"actions":[
        {"type":"buy","request":{"item":"ore","quantity":2,"place_order":false,"max_price":null}},
        {"type":"commission_ship","request":{"ship_class":"sample","provide_materials":false}},
        {"type":"craft","request":{"quantity":2,"recipe_id":"sample"}}
    ]}))
    .unwrap();
    for (kind, key, fingerprint) in [
        ("action", "defaults", action_fingerprint(&defaults).unwrap()),
        ("script", "script", "wait 1;".to_string()),
    ] {
        store
            .insert_and_persist(
                ("bot-1".into(), key.into(), kind),
                IdempotencyRecord {
                    fingerprint,
                    run_id: RunId(key.into()),
                },
            )
            .await
            .unwrap();
    }
    let core =
        crate::build_v1_resource_router(Arc::new(sdk.administration())).merge(router_with_store(
            sdk.clone(),
            store,
            AuthState {
                token: Some("sample".into()),
            },
        ));
    let owner = ApiOwner::with_core(sdk, core, "initial".into());
    owner.initialize(async { Ok(()) }).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let router = owner.router();
    let host = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut client = std::process::Command::new("node")
        .arg("../reference-client-ts/scripts/recovery-drill.mjs")
        .arg(url)
        .arg(root.join("jobs.json"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut cursor = 0;
    let mut writes = 0;
    let start = Instant::now();
    while client.try_wait().unwrap().is_none() {
        // Include time for a cold Node process on a busy build worker.
        if start.elapsed() > Duration::from_secs(90) {
            let _ = client.kill();
            let output = client.wait_with_output().unwrap();
            panic!(
                "drill stalled after {cursor} frames and {writes} writes: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        for frame in socket.sent().into_iter().skip(cursor) {
            cursor += 1;
            if frame.action == "deposit" {
                writes += 1;
                let stale = owner.revision();
                for compact in [true, false] {
                    let revision = owner.profile(&owner.revision(), compact).await.unwrap();
                    assert!(owner.profile(&stale, true).await.is_err());
                    let request = axum::http::Request::get("/api/v1/meta")
                        .header("prefer", "return=minimal")
                        .header("authorization", "Bearer sample")
                        .body(Body::empty())
                        .unwrap();
                    let response = tower::ServiceExt::oneshot(owner.router(), request)
                        .await
                        .unwrap();
                    assert_eq!(response.status(), if compact { 204 } else { 200 });
                    assert_eq!(revision.generation, if compact { 2 } else { 3 });
                }
                tokio::time::sleep(Duration::from_millis(400)).await;
                socket.server_send(RawFrame{kind:"action_result".into(),request_id:frame.request_id,payload:Some(json!({"command":"deposit","tick":42,"result":{"details":{"action":"faction_deposit_credits","amount":7,"player_credits":93,"faction_credits":107}}}))});
            } else {
                let response = match frame.action.as_str() {
                    "list_ships" => {
                        json!({"active_ship_class":"test","active_ship_id":"ship","count":1,"ships":[{"ship_id":"ship","class_id":"test","is_active":true}]})
                    }
                    _ => json!({}),
                };
                socket.server_send(RawFrame {
                    kind: "result".into(),
                    request_id: frame.request_id,
                    payload: Some(json!({"result":"ok","structuredContent":response})),
                });
            }
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let output = client.wait_with_output().unwrap();
    host.abort();
    assert!(
        output.status.success(),
        "{} {:?}",
        String::from_utf8_lossy(&output.stderr),
        socket.sent()
    );
    let check = axum::http::Request::get("/ready")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        tower::ServiceExt::oneshot(owner.router(), check)
            .await
            .unwrap()
            .status(),
        200
    );
    assert!(account.ready());
    assert_eq!(
        (factory.len(), writes, owner.revision().generation),
        (1, 1, 3)
    );
    eprintln!(
        "{}{} upstream frames, 1 mutation, 1 socket, 2 cutovers, elapsed {:?}",
        String::from_utf8_lossy(&output.stdout),
        cursor,
        start.elapsed()
    );
}

/// Apply the v1 authentication, request ID and body-size policy to a trusted
/// embedding host's additional routes. Merge before handing the router to
/// `ApiOwner::with_core` so extensions share its readiness and shutdown gate.
/// Mutating actions must still use the keyed action-run API.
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
