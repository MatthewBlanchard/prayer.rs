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
use prayer_runtime::engine::{
    CatalogData, EngineExecutionResult, FactionGarageInfo, GalaxyData,
    MarketData, RuntimeEngine, RuntimeSnapshot, SalvageData,
};
use prayer_runtime::navigation::nearest_station_poi;
use prayer_runtime::operation_failure::OperationFailure;
use prayer_runtime::orchestration::{ApiOutcome, CommandPlanner, RuntimeOperation};
use prayer_runtime::snapshot::StateObservation;
use prayer_runtime::scheduler::QueueOwner;
use prayer_state::{BotId, BotState};
use serde_json::Value;
use spacemolt_lib_rs::commands::{SpacemoltFactionInfoParams, SpacemoltSocialGetChatHistoryParams};
use spacemolt_lib_rs::{Account, ConnectOwnedOptions, SpacemoltClient};
use tokio::sync::{watch, Mutex, Notify};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::spacemolt_origin::DEFAULT_SPACEMOLT_ORIGIN;
use crate::{SdkError, StepResponse};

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

fn queue_owner_run_id(owner: &QueueOwner) -> prayer_actions::RunId {
    match owner { QueueOwner::Manual { run_id } => run_id.clone() }
}

#[derive(Debug, Clone)]
struct FactionTreasurySnapshot {
    faction_name: String,
    treasury: i64,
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
        executed: false, command_action: None,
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

#[derive(Debug, Clone)]
pub struct RuntimeServiceOptions {
    pub knowledge_state_path: PathBuf,
    /// Coalescing window for world cache writes, 1–300 seconds (default 15).
    /// Explicit flushes bypass the window. Session writes are independent.
    pub knowledge_persist_secs: Option<u64>,
    pub session_state_path: PathBuf,
    pub local_auth_bypass: bool,
    pub script_wait_override: Option<Duration>,
}

impl Default for RuntimeServiceOptions {
    fn default() -> Self {
        Self {
            knowledge_state_path: knowledge_state_path(),
            knowledge_persist_secs: None,
            session_state_path: session_state_path(),
            local_auth_bypass: cfg!(test),
            script_wait_override: None,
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
    roster_sequence: AtomicU64,
    session_labels: RwLock<HashMap<String, Uuid>>,
    bot_id_index: RwLock<HashMap<String, Uuid>>,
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
    market_update_tx: tokio::sync::mpsc::UnboundedSender<String>,
    market_update_rx: ParkingMutex<Option<tokio::sync::mpsc::UnboundedReceiver<String>>>,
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
        let knowledge_persistence = KnowledgePersistence::start_with_debounce(
            knowledge_state_path,
            Arc::clone(&persistence_telemetry),
            Some(knowledge_state.knowledge_version),
            knowledge_persist_interval(options.knowledge_persist_secs),
        );
        let session_state_path = options.session_state_path.clone();
        let sessions = SessionMap::default();
        let (account_state_tx, account_state_rx) = tokio::sync::mpsc::unbounded_channel();
        let (market_update_tx, market_update_rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            options, shutting_down: AtomicBool::new(false), shutdown_notify: Notify::new(),
            step_gate: tokio::sync::RwLock::new(()), background_workers: ParkingMutex::new(Vec::new()),
            session_store: Arc::new(SessionStore::new(Arc::clone(&sessions), session_state_path.clone(), Arc::clone(&persistence_telemetry))),
            sessions, roster_sequence: AtomicU64::new(1),
            session_labels: Default::default(),
            bot_id_index: Default::default(),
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

    pub(crate) fn combat_equipment(&self, bot: &prayer_state::BotState) -> (Vec<crate::combat::Weapon>, Vec<crate::combat::Ammunition>) {
        crate::combat::equipment(bot, &self.knowledge_state.read().catalog)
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
                let next = FactionTreasuryInfo { faction_name: snap.faction_name, treasury: snap.treasury };
                if self.knowledge_state.read().faction_treasury_by_faction.get(faction_id) != Some(&next) {
                    self.knowledge_state.write().faction_treasury_by_faction.insert(faction_id.into(), next);
                }
                self.knowledge_metadata.write().faction_treasury_fetched_at_by_key.insert(faction_id.into(), Instant::now());
            }
            Ok(None) => {}
            Err(error) => warn!(%id, faction_id, %error, "faction treasury refresh unavailable"),
        }
    }

    pub(crate) fn route_galaxy(&self) -> Arc<GalaxyData> {
        Arc::clone(&self.knowledge_state.read().galaxy)
    }

    pub fn knowledge_version(&self) -> u64 { self.knowledge_state.read().knowledge_version }

    pub fn flush_knowledge_persistence(&self) { self.knowledge_persistence.flush(); }

    pub(crate) fn index_bot_id(&self, id: Uuid, bot_id: &BotId) {
        let key = bot_id.as_str();
        if self.bot_id_index.read().get(key) == Some(&id) {
            return;
        }
        self.bot_id_index.write().insert(key.to_string(), id);
    }

    pub fn note_session_changed(&self, _id: Uuid) -> u64 {
        self.roster_sequence.load(Ordering::Acquire)
    }

    pub fn note_roster_changed(&self, _id: Uuid) -> (u64, u64) {
        let roster = self.roster_sequence.fetch_add(1, Ordering::AcqRel).saturating_add(1);
        (roster, roster)
    }

    pub fn note_session_removed(&self, _id: Uuid, _handle: String) {
        self.roster_sequence.fetch_add(1, Ordering::AcqRel);
    }

    pub fn roster_version(&self) -> u64 { self.roster_sequence.load(Ordering::Acquire) }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
