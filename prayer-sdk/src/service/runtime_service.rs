use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use parking_lot::{Mutex as ParkingMutex, RwLock};
use prayer_runtime::economy::quartermaster::{FacilitySnapshot, FacilitySnapshotSource, QuartermasterPlanningSource};
use prayer_runtime::engine::{
    AgentSightingData, CatalogData, EngineExecutionResult, FactionGarageInfo, GalaxyData,
    MarketData, RuntimeEngine, RuntimeEvent, RuntimeSnapshot, SalvageData,
};
use prayer_runtime::navigation::{active_command_navigation_target, nearest_station_poi};
use prayer_runtime::operation_failure::OperationFailure;
use prayer_runtime::orchestration::{ApiOutcome, CommandPlanner, RuntimeOperation};
use prayer_runtime::snapshot::StateObservation;
use prayer_runtime::PersistedExecutionRun;
use prayer_scheduler::QueueOwner;
use prayer_state::{BotId, BotState};
#[cfg(test)]
use prayer_state::{StationMarketData, WildlifePoiSnapshotData};
use serde_json::Value;
use spacemolt_lib_rs::commands::{SpacemoltFactionInfoParams, SpacemoltSocialGetChatHistoryParams};
use spacemolt_lib_rs::{Account, ConnectOwnedOptions, SpacemoltClient};
use tokio::sync::{watch, Mutex, Notify};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::spacemolt_origin::DEFAULT_SPACEMOLT_ORIGIN;
use crate::state_mapping::{
    map_actor_active_commissions, map_actor_owned_ships, map_commander_session_state,
    map_faction_garage_value, map_focused_station_context, map_item_quantities, map_social_bots,
};
use crate::{
    ActiveGoRouteDto, CommanderFleetResponse, CommanderSessionStateResponse, CommanderStateResponse,
    CommanderStorageResponse, CommanderStorageRowDto, CommanderWorldStateResponse,
    FacilitiesSnapshotResponse, GameChatChannelSummaryDto, GameChatMessageDto, GameChatResponse,
    RuntimeFactionGarageShipProjectionDto, RuntimeHostSnapshotDto, RuntimeOwnedShipProjectionDto,
    RuntimeSnapshotResponse, RuntimeStationContextDto, ScriptRunnerDto, SdkError, SessionSummary,
    SocialBotDto, SocialResponse, StationShipyardResponse, StationStorageResponse, StepResponse,
};

mod accounts;
mod execution;
pub use execution::ActionLoopSummary;
mod facilities;
mod fresh_idle;
mod intel;
#[path = "../knowledge/mod.rs"]
mod knowledge;
mod market_book;
#[path = "persistence.rs"]
mod persistence;
mod refresh;
#[path = "sessions.rs"]
mod sessions;
#[path = "shipments.rs"]
mod shipments;
#[path = "storage_receipts.rs"]
mod storage_receipts;

use self::knowledge::*;
use self::persistence::*;
pub use self::sessions::*;

const MAX_STATUS_LINES: usize = 64;
const KNOWLEDGE_SCHEMA_VERSION: u32 = 5;
const SESSION_SCHEMA_VERSION: u32 = 3;
const FILE_LOCK_TIMEOUT_MS: u64 = 2_000;
const FILE_LOCK_STALE_SECS: u64 = 120;
const IDLE_SESSION_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
const MARKET_UPDATE_BATCH_WINDOW: Duration = Duration::from_secs(2);
const MOBILE_BASE_POI_ID: &str = "mobile_capital";
const MOBILE_BASE_STATION_ID: &str = "frontier_station";
const LEGACY_MOBILE_BASE_STATION_ID: &str = "mobile_base";
const MOBILE_BASE_NAME: &str = "Frontier Mobile Base";
const MOBILE_BASE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const FACILITY_POI_SNAPSHOT_TTL_SECS: i64 = 24 * 60 * 60;
const TAX_ESTIMATE_TTL_SECS: u64 = 180;

fn queue_owner_run_id(owner: &QueueOwner) -> prayer_actions::RunId {
    match owner { QueueOwner::Manual { run_id } | QueueOwner::Controller { run_id, .. } => run_id.clone() }
}

#[derive(Debug, Clone)]
struct StorageRowAccumulator {
    item_id: String,
    quantity: i64,
    source_kind: String,
    owner_id: Option<String>,
    owner_name: String,
    location_id: String,
    location_name: Option<String>,
    system_id: Option<String>,
    observed_by: Vec<String>,
    state_version: u64,
    details: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
struct StorageMarketPrice {
    median_buy_price: Option<f64>,
    median_sell_price: Option<f64>,
}

#[derive(Debug, Clone)]
pub(crate) struct CachedTaxEstimate {
    fetched_at: Instant,
    value: spacemolt_lib_rs::schema::TaxEstimateResponse,
}

#[derive(Debug, Clone)]
struct FactionTreasurySnapshot {
    faction_name: String,
    treasury: i64,
}

fn storage_row_key(k: &str, o: &str, l: &str, i: &str) -> String { format!("{k}:{o}:{l}:{i}") }

fn storage_market_prices(market: &MarketData) -> HashMap<String, StorageMarketPrice> {
    let agg = market.global_price_aggregates();
    let pos = |m: &HashMap<String, f64>, k: &String| m.get(k).copied().filter(|p| p.is_finite() && *p > 0.0);
    let mut prices = HashMap::new();
    for id in agg.median_buy_prices.keys().chain(agg.median_sell_prices.keys()) {
        if prices.contains_key(id) { continue; }
        let (buy, sell) = (pos(&agg.median_buy_prices, id), pos(&agg.median_sell_prices, id));
        if buy.is_some() || sell.is_some() {
            prices.insert(id.clone(), StorageMarketPrice { median_buy_price: buy, median_sell_price: sell });
        }
    }
    let unit = StorageMarketPrice { median_buy_price: Some(1.0), median_sell_price: Some(1.0) };
    prices.insert("credits".into(), unit.clone());
    prices.insert("tax_estimate".into(), unit);
    prices
}

fn storage_location_jumps(actor: &BotState, galaxy: &GalaxyData, system_id: Option<&str>) -> Option<i64> {
    let cur = actor.location.system_id.as_deref()?.trim();
    let tgt = system_id?.trim();
    if cur.is_empty() || tgt.is_empty() { return None; }
    galaxy.hop_distance(cur, tgt).and_then(|d| i64::try_from(d).ok())
}

fn insert_storage_row(rows: &mut HashMap<String, StorageRowAccumulator>, mut row: StorageRowAccumulator) {
    if row.quantity <= 0 && row.source_kind != "financial" { return; }
    row.observed_by.sort();
    row.observed_by.dedup();
    let owner = row.owner_id.as_deref().unwrap_or(&row.owner_name);
    let key = storage_row_key(&row.source_kind, owner, &row.location_id, &row.item_id);
    let Some(existing) = rows.get_mut(&key) else { rows.insert(key, row); return; };
    for obs in row.observed_by {
        if !existing.observed_by.iter().any(|k| k == &obs) { existing.observed_by.push(obs); }
    }
    existing.observed_by.sort();
    existing.observed_by.dedup();
    if row.state_version >= existing.state_version {
        existing.quantity = row.quantity;
        existing.owner_name = row.owner_name;
        existing.location_name = row.location_name;
        existing.system_id = row.system_id;
        existing.state_version = row.state_version;
        existing.details = row.details;
    }
}

async fn fetch_faction_treasury_snapshot(
    service: &RuntimeService,
    session_id: Uuid,
    faction_id: &str,
) -> Result<Option<FactionTreasurySnapshot>, SdkError> {
    let response = service.spacemolt_account(session_id).await?
        .commands().spacemolt_faction()
        .info(Some(SpacemoltFactionInfoParams { limit: None, offset: None, id: Some(faction_id.into()) }))
        .await.map_err(SdkError::from)?
        .into_typed().map_err(SdkError::from)?;
    let Some(treasury) = response.treasury else { return Ok(None) };
    let faction_name = if response.name.trim().is_empty() { faction_id.into() } else { response.name };
    Ok(Some(FactionTreasurySnapshot { faction_name, treasury }))
}

fn tax_estimate_net_owed(tax: &spacemolt_lib_rs::schema::TaxEstimateResponse) -> i64 {
    tax.income_tax_total.saturating_add(tax.property_tax_total).saturating_sub(tax.tax_prepaid).max(0)
}

fn duration_millis_u64(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

async fn await_with_halt<T, F: Future<Output = T>>(halt_rx: &mut Option<&mut watch::Receiver<bool>>, fut: F) -> Result<T, ()> {
    let Some(rx) = halt_rx.as_deref_mut() else { return Ok(fut.await) };
    if *rx.borrow() { return Err(()); }
    tokio::pin!(fut);
    let mut watch_closed = false;
    loop {
        tokio::select! {
            result = &mut fut => return Ok(result),
            changed = rx.changed(), if !watch_closed => match changed {
                Ok(()) if *rx.borrow() => return Err(()),
                Ok(()) => {}
                Err(_) => watch_closed = true,
            }
        }
    }
}

fn halted_step_response() -> StepResponse {
    StepResponse {
        executed: false, command_action: None, command_args: None,
        result_message: Some("halt requested".into()), halted: true,
        paused: false, resume_after_ms: None, error: None,
    }
}

fn json_preview(value: &Option<Value>) -> String {
    let Some(value) = value else { return "null".into() };
    let text = value.to_string();
    if text.chars().count() <= 400 { text } else { format!("{}...", text.chars().take(400).collect::<String>()) }
}

fn faction_storage_items_from_view_response(value: &spacemolt_lib_rs::schema::StorageResponse) -> HashMap<String, i64> {
    let mut totals = HashMap::new();
    if let spacemolt_lib_rs::schema::StorageResponse::ViewFactionStorageResponse(
        spacemolt_lib_rs::schema::ViewFactionStorageResponse { items, buckets, .. },
    ) = value {
        for item in items.iter().chain(buckets.iter().flat_map(|b| &b.items)) {
            if item.quantity > 0 { *totals.entry(item.item_id.clone()).or_default() += item.quantity; }
        }
    }
    totals
}

fn synthetic_social_bots_from_state(state: &BotState, session_label: &str, observed_at: DateTime<Utc>) -> Vec<SocialBotDto> {
    let system = state.location.system_id.as_deref().or(state.location.system_name.as_deref()).unwrap_or("unknown").to_string();
    let place = state.location.poi_name.as_deref().or(state.location.poi_id.as_deref()).unwrap_or("current location");
    let status = Some(format!("Seen by {session_label} at {place}"));
    let fallback_empire = state.location.empire.as_deref().or(state.player.empire.as_deref());
    let mut bots = Vec::new();
    for (i, item) in state.location.nearby_pirates.iter().enumerate() {
        bots.push(SocialBotDto {
            actor_kind: "pirate".into(), synthetic: true,
            player_id: Some(item.pirate_id.clone().unwrap_or_else(|| format!("pirate:{system}:{i}"))),
            username: item.name.clone().unwrap_or_else(|| format!("Pirate {}", i + 1)),
            faction_id: Some("synthetic:pirates".into()), faction_tag: Some("PIRATE".into()),
            clan_tag: None, ship_class: None, ship_name: item.name.clone(),
            status_message: status.clone(), primary_color: Some("#b45309".into()), secondary_color: None,
            in_combat: false, offline: false, last_seen_system: system.clone(),
            first_seen_utc: observed_at, last_seen_utc: observed_at, times_seen: 1,
        });
    }
    for (i, item) in state.location.nearby_empire_npcs.iter().enumerate() {
        let empire = item.empire.clone().or_else(|| fallback_empire.map(str::to_string)).unwrap_or_else(|| "empire".into());
        bots.push(SocialBotDto {
            actor_kind: "empire".into(), synthetic: true,
            player_id: item.npc_id.clone().or_else(|| Some(format!("empire:{empire}:{system}:{i}"))),
            username: item.name.clone().unwrap_or_else(|| format!("Empire NPC {}", i + 1)),
            faction_id: Some(format!("synthetic:empire:{empire}")), faction_tag: Some(empire_tag(&empire)),
            clan_tag: None, ship_class: item.ship_class.clone(), ship_name: item.ship_name.clone(),
            status_message: status.clone(), primary_color: Some("#2563eb".into()), secondary_color: None,
            in_combat: item.in_combat.unwrap_or(false), offline: false, last_seen_system: system.clone(),
            first_seen_utc: observed_at, last_seen_utc: observed_at, times_seen: 1,
        });
    }
    bots
}

fn normalize_chat_message(raw: spacemolt_lib_rs::schema::ChatHistoryMessage, default_system: Option<&str>, default_poi: Option<&str>) -> GameChatMessageDto {
    let fallback = |v: Option<&str>| v.filter(|s| !s.trim().is_empty()).map(str::to_string);
    GameChatMessageDto {
        id: raw.id, channel: raw.channel, sender_id: Some(raw.sender_id), sender: raw.sender, content: raw.content,
        timestamp_utc: DateTime::parse_from_rfc3339(&raw.timestamp_utc).ok().map(|dt| dt.with_timezone(&Utc)),
        system_id: raw.system_id.or_else(|| fallback(default_system)),
        poi_id: raw.poi_id.or_else(|| fallback(default_poi)),
        faction_id: raw.faction_id, target_id: raw.target_id, target_name: raw.target_name,
        empire_official: raw.empire_official.unwrap_or(false),
    }
}

fn empire_tag(empire: &str) -> String {
    let init: String = empire.split(['_', '-', ' ']).filter_map(|p| p.chars().next()).collect();
    (if init.is_empty() { empire.chars().take(3).collect() } else { init }).to_ascii_uppercase()
}

#[derive(Debug, Clone)]
pub struct RuntimeServiceOptions {
    pub knowledge_state_path: PathBuf,
    pub session_state_path: PathBuf,
    pub local_auth_bypass: bool,
    pub tax_estimate_ttl: Duration,
    pub script_wait_override: Option<Duration>,
    pub memory_size_breakdown: bool,
}

impl Default for RuntimeServiceOptions {
    fn default() -> Self {
        Self {
            knowledge_state_path: knowledge_state_path(),
            session_state_path: session_state_path(),
            local_auth_bypass: cfg!(test),
            tax_estimate_ttl: Duration::from_secs(TAX_ESTIMATE_TTL_SECS),
            script_wait_override: None,
            memory_size_breakdown: false,
        }
    }
}

/// Central runtime session service.
pub struct RuntimeService {
    pub options: RuntimeServiceOptions,
    shutting_down: AtomicBool,
    shutdown_notify: Notify,
    pub(crate) step_gate: tokio::sync::RwLock<()>,
    background_workers: ParkingMutex<Vec<tokio::task::JoinHandle<()>>>,
    sessions: SessionMap,
    session_store: Arc<SessionStore>,
    commander_state_sequence: AtomicU64,
    roster_sequence: AtomicU64,
    session_change_sequences: ParkingMutex<HashMap<Uuid, u64>>,
    session_tombstones: ParkingMutex<Vec<(u64, String)>>,
    session_labels: RwLock<HashMap<String, Uuid>>,
    session_summary_cache: ParkingMutex<HashMap<Uuid, SessionSummary>>,
    active_script_runs: Arc<ParkingMutex<HashMap<Uuid, ScriptRunInfo>>>,
    spacemolt_client: Arc<SpacemoltClient>,
    spacemolt_base_url: String,
    canonical_catalog_gate: Mutex<()>,
    canonical_catalog_loaded: AtomicBool,
    canonical_map_gate: Mutex<()>,
    canonical_map_loaded: AtomicBool,
    knowledge_state: KnowledgeStore,
    knowledge_metadata: RwLock<prayer_runtime::knowledge::WorldRuntimeMetadata>,
    market_watchers: ParkingMutex<HashMap<String, Uuid>>,
    observation_watchers_by_poi: ParkingMutex<HashMap<String, Uuid>>,
    faction_storage_watchers_by_key: ParkingMutex<HashMap<String, Uuid>>,
    faction_garage_watchers_by_key: ParkingMutex<HashMap<String, Uuid>>,
    knowledge_persistence: KnowledgePersistence,
    session_state_path: PathBuf,
    persistence_telemetry: Arc<PersistenceTelemetry>,
    account_state_tx: tokio::sync::mpsc::UnboundedSender<Uuid>,
    account_state_rx: ParkingMutex<Option<tokio::sync::mpsc::UnboundedReceiver<Uuid>>>,
    market_update_tx: tokio::sync::mpsc::UnboundedSender<Uuid>,
    market_update_rx: ParkingMutex<Option<tokio::sync::mpsc::UnboundedReceiver<Uuid>>>,
}

impl Default for RuntimeService {
    fn default() -> Self {
        Self::with_spacemolt_client(Arc::new(SpacemoltClient::default()), DEFAULT_SPACEMOLT_ORIGIN.into(), RuntimeServiceOptions::default())
    }
}

impl RuntimeService {
    /// Construct the service around a client configured by the embedding host.
    pub fn with_spacemolt_client(spacemolt_client: Arc<SpacemoltClient>, spacemolt_base_url: String, options: RuntimeServiceOptions) -> Self {
        let persistence_telemetry = Arc::new(PersistenceTelemetry::default());
        let knowledge_state_path = options.knowledge_state_path.clone();
        let knowledge_state = load_knowledge_state(&knowledge_state_path).unwrap_or_else(|error| {
            let failures = persistence_telemetry.load_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(path = %knowledge_state_path.display(), failures, %error, "failed to load knowledge cache; starting with empty knowledge");
            WorldState::default()
        });
        knowledge_state.galaxy.precompute_routes();
        let knowledge_persistence = KnowledgePersistence::start(knowledge_state_path, Arc::clone(&persistence_telemetry), Some(knowledge_state.knowledge_version));
        let session_state_path = options.session_state_path.clone();
        let sessions = SessionMap::default();
        let (account_state_tx, account_state_rx) = tokio::sync::mpsc::unbounded_channel();
        let (market_update_tx, market_update_rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            options, shutting_down: AtomicBool::new(false), shutdown_notify: Notify::new(),
            step_gate: tokio::sync::RwLock::new(()), background_workers: ParkingMutex::new(Vec::new()),
            session_store: Arc::new(SessionStore::new(Arc::clone(&sessions), session_state_path.clone(), Arc::clone(&persistence_telemetry))),
            sessions, commander_state_sequence: AtomicU64::new(1), roster_sequence: AtomicU64::new(1),
            session_change_sequences: Default::default(), session_tombstones: Default::default(),
            session_labels: Default::default(), session_summary_cache: Default::default(),
            active_script_runs: Default::default(), spacemolt_client, spacemolt_base_url,
            canonical_catalog_gate: Mutex::new(()), canonical_catalog_loaded: AtomicBool::new(false),
            canonical_map_gate: Mutex::new(()), canonical_map_loaded: AtomicBool::new(false),
            knowledge_state: KnowledgeStore::new(knowledge_state), knowledge_metadata: Default::default(),
            market_watchers: Default::default(), observation_watchers_by_poi: Default::default(),
            faction_storage_watchers_by_key: Default::default(), faction_garage_watchers_by_key: Default::default(),
            knowledge_persistence, session_state_path, persistence_telemetry,
            account_state_tx, account_state_rx: ParkingMutex::new(Some(account_state_rx)),
            market_update_tx, market_update_rx: ParkingMutex::new(Some(market_update_rx)),
        }
    }

    pub fn request_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.shutdown_notify.notify_waiters();
    }

    pub(crate) fn combat_weapon_readiness(&self, bot: &prayer_state::BotState) -> crate::combat::WeaponReadiness {
        crate::combat::weapon_readiness(bot, &self.knowledge_state.read().catalog)
    }

    pub fn is_shutting_down(&self) -> bool { self.shutting_down.load(Ordering::Acquire) }

    pub fn spawn_background(&self, future: impl Future<Output = ()> + Send + 'static) {
        if self.is_shutting_down() { return; }
        let worker = tokio::spawn(future);
        let mut workers = self.background_workers.lock();
        if self.is_shutting_down() { worker.abort(); } else { workers.push(worker); }
    }

    pub async fn stop_background_workers(&self) {
        self.request_shutdown();
        let workers = std::mem::take(&mut *self.background_workers.lock());
        for worker in workers {
            worker.abort();
            let _ = worker.await;
        }
    }

    pub async fn shutdown_requested(&self) {
        if !self.is_shutting_down() { self.shutdown_notify.notified().await; }
    }

    /// Create service instance.
    pub fn new() -> Self { Self::default() }

    pub fn script_wait_delay(&self, resume_after_ms: Option<u64>) -> Duration {
        self.options.script_wait_override.unwrap_or_else(|| Duration::from_millis(resume_after_ms.unwrap_or(0)))
    }

    /// Refresh the shared faction treasury balance for `faction_id`.
    pub async fn refresh_watched_faction_treasury(&self, id: Uuid, faction_id: &str) {
        if self.knowledge_metadata.read().faction_treasury_fetched_at_by_key.get(faction_id)
            .is_some_and(|t| t.elapsed() < IDLE_SESSION_REFRESH_INTERVAL)
        {
            return;
        }
        match fetch_faction_treasury_snapshot(self, id, faction_id).await {
            Ok(Some(snap)) => {
                self.knowledge_state.write().faction_treasury_by_faction.insert(
                    faction_id.into(),
                    FactionTreasuryInfo { faction_name: snap.faction_name, treasury: snap.treasury },
                );
                self.knowledge_metadata.write().faction_treasury_fetched_at_by_key.insert(faction_id.into(), Instant::now());
            }
            Ok(None) => {}
            Err(error) => warn!(%id, faction_id, %error, "faction treasury refresh unavailable"),
        }
    }

    pub fn note_session_changed(&self, id: Uuid) -> u64 {
        let seq = self.commander_state_sequence.fetch_add(1, Ordering::AcqRel) + 1;
        self.session_change_sequences.lock().insert(id, seq);
        seq
    }

    pub fn note_roster_changed(&self, id: Uuid) -> (u64, u64) {
        (self.roster_sequence.fetch_add(1, Ordering::AcqRel) + 1, self.note_session_changed(id))
    }

    #[cfg(test)]
    pub fn note_session_removed(&self, id: Uuid, handle: String) {
        self.roster_sequence.fetch_add(1, Ordering::AcqRel);
        let state = self.commander_state_sequence.fetch_add(1, Ordering::AcqRel) + 1;
        self.session_change_sequences.lock().remove(&id);
        let mut tombstones = self.session_tombstones.lock();
        tombstones.push((state, handle));
        if let Some(excess) = tombstones.len().checked_sub(4096).filter(|&n| n > 0) { tombstones.drain(..excess); }
    }

    pub fn roster_version(&self) -> u64 { self.roster_sequence.load(Ordering::Acquire) }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
