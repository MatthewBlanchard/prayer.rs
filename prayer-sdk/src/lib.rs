//! Embeddable Prayer application facade.
//!
//! This crate owns in-process Prayer lifecycle and coordination. HTTP hosts
//! should adapt their wire contracts to this API instead of reaching into the
//! runtime or SpaceMolt account transport directly.
//!
//! The normal path is [`PrayerSdk::connect`] → [`PrayerSdk::bot`] → typed
//! action runs. Common imports are collected in [`prelude`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub use prayer_actions::{
    Action, BuyRequest, CommissionShipRequest, CraftRequest, FacilityAccessRequest,
    FacilityJobAddRequest, FacilityNameRequest, FacilityOutputPriceRequest, FacilityUpgradeRequest,
    ItemId, RecycleRequest, RunId, SayRequest, SellRequest,
    ServiceTransferRequest, ShipmentAcceptance, ShipmentDelivery, TradeItem, TradeOfferRequest,
    TransferEndpoint, TransferItem, TransferRequest, TransferSubject,
};
use prayer_actions::{ActionEnvelope, ActionOrigin};
use prayer_runtime::execution::ActionBatchOutcome;
use prayer_runtime::operation_failure::OperationFailure;
use prayer_runtime::scheduler::{QueueClaim, QueueOwner};
use prayer_state::BotId;
use serde::{Deserialize, Serialize};
use spacemolt_lib_rs::auth::MemoryCredentialStore;
pub use spacemolt_lib_rs::{SpacemoltClient, SpacemoltClientOptions};
use thiserror::Error;
use uuid::Uuid;

#[doc(hidden)] pub mod fuel_routes;
pub mod administration;
pub mod combat;
mod forum;
pub mod observations;
pub mod intel;
#[doc(hidden)] #[allow(dead_code)] mod service;
#[doc(hidden)] pub mod spacemolt_origin;
#[doc(hidden)] pub mod spacemolt_projection;
#[doc(hidden)] pub mod state_mapping;

pub use administration::PrayerAdministration;
pub use prayer_state::contracts::*;
use service::RuntimeService;
pub use service::RuntimeServiceOptions;

/// Runtime-backed game state exposed directly while the SDK is alpha.
pub type BotState = prayer_state::BotState;
/// Runtime-backed catalog exposed directly while the SDK is alpha.
pub type Catalog = prayer_state::CatalogData;
/// Runtime-backed galaxy knowledge exposed directly while the SDK is alpha.
pub type Galaxy = prayer_state::GalaxyData;
/// Runtime-backed observed fleet entry exposed directly while the SDK is alpha.
pub type BotStateEntry = prayer_state::FleetEntry;
/// Runtime-backed station market exposed directly while the SDK is alpha.
pub type StationMarket = prayer_state::StationMarketData;

/// Exact station and allowed stable bot IDs for a one-shot market read.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarketBookRequest {
    pub poi_id: String,
    pub base_id: String,
    pub item_id: String,
    pub eligible_bot_ids: Vec<String>,
}

/// A direct upstream observation, independent of shared market snapshots.
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedMarketBook {
    pub poi_id: String,
    pub bot_id: String,
    pub book: spacemolt_lib_rs::commands::MarketDepthResponse,
}

/// Recovery decisions are part of the wire contract. Never infer them from messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Disposition { AwaitReceipt, Reconcile, Complete, Stop, RetrySameKey, WaitForOwner }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptReason {
    EmptyBook, NoMatchingAsk, InProgress, Confirmed, Rejected, Refused, UnknownEffect, Interrupted, Cancelled,
}

/// Generated native receipt shapes. Keep raw wire details in progress to preserve
/// the exact omitted fields of the original response.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ShipmentReceipt {
    Accepted(Box<spacemolt_lib_rs::schema::ShippingContractResponse>),
    Delivered(Box<spacemolt_lib_rs::schema::ShippingSettlementResponse>),
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunProgress {
    pub reason: ReceiptReason,
    pub disposition: Disposition,
    pub action_id: Option<String>,
    pub operation: Option<String>,
    pub request_id: Option<Uuid>,
    pub tick: Option<u64>,
    pub upstream_code: Option<String>,
    pub action_index: Option<usize>,
    /// Original authorized intent, separate from the native result.
    pub transfer: Option<prayer_actions::TransferRequest>,
    /// Original contract or settlement details from a verified shipment receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<ShipmentReceipt>")]
    pub shipment_details: Option<serde_json::Value>,
    pub native_success: Option<bool>,
}
impl RunProgress {
    fn disposition(reason: ReceiptReason) -> Disposition {
        match reason {
            ReceiptReason::InProgress => Disposition::AwaitReceipt,
            ReceiptReason::Confirmed => Disposition::Complete,
            ReceiptReason::UnknownEffect => Disposition::Reconcile,
            _ => Disposition::Stop,
        }
    }
    fn with_reason(mut self, reason: ReceiptReason) -> Self {
        self.reason = reason;
        self.disposition = Self::disposition(reason);
        self
    }
    fn new(reason: ReceiptReason) -> Self {
        Self {
            reason, disposition: Self::disposition(reason),
            action_id: None, operation: None, request_id: None, tick: None, upstream_code: None,
            action_index: None, transfer: None, shipment_details: None, native_success: None,
        }
    }
}

/// Terminal result of a submitted typed-action batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionRunOutcome {
    Succeeded,
    Failed { action_index: usize, message: String },
    Cancelled { reason: String },
    Halted { reason: String },
    /// The facility accepted a job. Production may still be pending.
    Queued { receipt: Box<spacemolt_lib_rs::schema::CraftJobResponse> },
}
impl From<ActionBatchOutcome> for ActionRunOutcome {
    fn from(value: ActionBatchOutcome) -> Self {
        match value {
            ActionBatchOutcome::Queued { receipt } => Self::Queued { receipt },
            ActionBatchOutcome::Succeeded => Self::Succeeded,
            ActionBatchOutcome::Failed { action_index, message } => Self::Failed { action_index, message },
            ActionBatchOutcome::Cancelled { reason } => Self::Cancelled { reason },
            ActionBatchOutcome::Halted { reason } => Self::Halted { reason },
        }
    }
}

/// Common application-facing imports.
pub mod prelude {
    pub use crate::{
        Action, ActionRunHandle, ActionRunOutcome, BotHandle, BotSelector, BotState, BotStateEntry,
        Catalog, Galaxy, LaneOwner, PrayerSdk, PrayerSdkOptions, PrayerState,
        QueueSnapshot, RunId, RunStatus, SdkClientError, SdkError, SdkExecutionError,
        StartupAccountStatus, StartupReport, StationMarket, WaitOptions,
    };
}

pub fn options_from_client(client: Arc<SpacemoltClient>, origin: impl Into<String>) -> PrayerSdkOptions {
    PrayerSdkOptions::new(client, origin)
}
pub fn options_from_client_options(options: SpacemoltClientOptions, origin: impl Into<String>) -> PrayerSdkOptions {
    PrayerSdkOptions::from_client_options(options, origin)
}
pub fn with_runtime_options(mut options: PrayerSdkOptions, runtime: RuntimeServiceOptions) -> PrayerSdkOptions {
    options.runtime = runtime;
    options
}
pub fn with_persistence_paths(
    mut options: PrayerSdkOptions,
    knowledge: impl Into<std::path::PathBuf>,
    sessions: impl Into<std::path::PathBuf>,
) -> PrayerSdkOptions {
    options.runtime.knowledge_state_path = knowledge.into();
    options.runtime.session_state_path = sessions.into();
    options
}
/// Constructs an embedding-host SDK without application bootstrap.
pub fn sdk_from_options(options: PrayerSdkOptions) -> PrayerSdk { PrayerSdk::new(options) }
/// Restores persisted sessions for a host-managed SDK.
pub async fn restore(sdk: &PrayerSdk) -> Result<(), SdkError> { sdk.restore().await }
/// Starts refresh workers for a host-managed SDK.
pub fn start_background_workers(sdk: &PrayerSdk) { sdk.start_background_workers(); }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
struct SessionId(Uuid);
impl SessionId { const fn into_uuid(self) -> Uuid { self.0 } }
impl From<Uuid> for SessionId { fn from(value: Uuid) -> Self { Self(value) } }
impl From<SessionId> for Uuid { fn from(value: SessionId) -> Self { value.0 } }

/// Construction inputs supplied by an embedding host.
#[derive(Clone)]
pub struct PrayerSdkOptions {
    client: Option<Arc<SpacemoltClient>>,
    spacemolt_base_url: String,
    runtime: RuntimeServiceOptions,
    clerk_api_key: Option<String>,
}

impl PrayerSdkOptions {
    fn new(client: Arc<SpacemoltClient>, spacemolt_base_url: impl Into<String>) -> Self {
        Self { client: Some(client), spacemolt_base_url: spacemolt_base_url.into(), runtime: Default::default(), clerk_api_key: None }
    }
    fn from_client_options(options: SpacemoltClientOptions, spacemolt_base_url: impl Into<String>) -> Self {
        Self::new(Arc::new(SpacemoltClient::new(options, MemoryCredentialStore::default())), spacemolt_base_url)
    }
    /// Configures Clerk discovery for the normal one-call bootstrap path.
    pub fn with_clerk_api_key(mut self, clerk_api_key: impl Into<String>) -> Self {
        self.clerk_api_key = Some(clerk_api_key.into());
        self.client = None;
        self
    }
    /// Overrides the production SpaceMolt origin for tests and custom hosts.
    pub fn with_spacemolt_origin(mut self, origin: impl Into<String>) -> Self {
        self.spacemolt_base_url = crate::spacemolt_origin::normalize_origin(&origin.into());
        self
    }
    /// Stores all durable SDK state beneath one application-owned directory.
    pub fn with_state_directory(mut self, directory: impl AsRef<std::path::Path>) -> Self {
        let dir = directory.as_ref();
        self.runtime.knowledge_state_path = dir.join("knowledge.json");
        self.runtime.session_state_path = dir.join("sessions.json");
        self
    }
}

impl Default for PrayerSdkOptions {
    fn default() -> Self {
        Self {
            client: None,
            spacemolt_base_url: crate::spacemolt_origin::DEFAULT_SPACEMOLT_ORIGIN.to_string(),
            runtime: Default::default(),
            clerk_api_key: None,
        }
    }
}

/// A stable bot id, player id, or unique username/label.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BotSelector(String);
impl BotSelector { pub fn as_str(&self) -> &str { &self.0 } }
impl From<&str> for BotSelector { fn from(v: &str) -> Self { Self(v.to_string()) } }
impl From<String> for BotSelector { fn from(v: String) -> Self { Self(v) } }
impl From<BotId> for BotSelector { fn from(v: BotId) -> Self { Self(v.as_str().to_string()) } }

/// Readiness result for one Clerk-owned SpaceMolt player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupAccountStatus {
    pub player_id: String,
    pub username: String,
    pub connected: bool,
    pub ready: bool,
    pub error: Option<String>,
}

/// Result of the initial owned-player discovery, connection, and cache hydration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupReport { pub accounts: Vec<StartupAccountStatus> }
impl StartupReport { pub fn is_ready(&self) -> bool { self.accounts.iter().all(|a| a.ready) } }

/// Stable description of the owner of a bot's exclusive action lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaneOwner {
    Controller { controller_kind: String },
    Manual,
}
impl From<&QueueOwner> for LaneOwner {
    fn from(owner: &QueueOwner) -> Self {
        match owner {
            QueueOwner::Manual { .. } => Self::Manual,
        }
    }
}

/// Structured upstream/client failure without exposing runtime planner types.
#[derive(Debug, Error)]
#[error("{inner}")]
pub struct SdkClientError { inner: OperationFailure }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkErrorDetails {
    pub server_code: Option<String>,
    pub upstream_message: Option<String>,
    pub retry_after_millis: Option<u64>,
}

/// Stable SDK execution error without exposing the runtime engine type.
#[derive(Debug, Error)]
#[error("{message}")]
pub struct SdkExecutionError { message: String }
impl From<prayer_runtime::engine::EngineError> for SdkExecutionError {
    fn from(error: prayer_runtime::engine::EngineError) -> Self { Self { message: error.to_string() } }
}

impl SdkClientError {
    pub fn is_retryable(&self) -> bool { self.inner.is_transient() }
    pub fn is_network(&self) -> bool { self.inner.is_network() }
    pub fn server_code(&self) -> Option<&str> { self.inner.server_code() }
    pub fn upstream_message(&self) -> Option<&str> { self.inner.upstream_message() }
    pub fn retry_after(&self) -> Option<Duration> { self.inner.retry_after() }
    pub fn details(&self) -> SdkErrorDetails {
        SdkErrorDetails {
            server_code: self.server_code().map(str::to_owned),
            upstream_message: self.upstream_message().map(str::to_owned),
            retry_after_millis: self.retry_after().map(|v| v.as_millis().min(u128::from(u64::MAX)) as u64),
        }
    }
    pub(crate) fn into_inner(self) -> OperationFailure { self.inner }
    pub(crate) fn as_inner(&self) -> &OperationFailure { &self.inner }
}
impl From<OperationFailure> for SdkClientError { fn from(inner: OperationFailure) -> Self { Self { inner } } }

/// Transport-neutral SDK failure.
#[derive(Debug, Error)]
pub enum SdkError {
    #[error("no stable idle eligible market owner")] MarketOwnerUnavailable,
    #[error("invalid upstream item book")] InvalidMarketBook,
    #[error("session not found")] SessionNotFound,
    #[error("bot not found: {selector}")] BotNotFound { selector: String },
    #[error("bot selector is ambiguous: {selector}")] AmbiguousBot { selector: String },
    #[error("SDK shutdown is in progress")] ShutdownInProgress,
    #[error("session action lane is busy (generation {generation}, owner {owner:?})")]
    LaneBusy { owner: LaneOwner, run_id: RunId, generation: u64 },
    #[error("run not found: {run_id:?}")] RunNotFound { run_id: RunId },
    #[error("timed out waiting for run: {run_id:?}")] WaitTimedOut { run_id: RunId },
    #[error("invalid session id")] InvalidSessionId,
    #[error("{0}")] BadRequest(String),
    #[error("{0}")] Command(String),
    #[error("runtime error: {0}")] Engine(#[from] SdkExecutionError),
    #[error("client error: {0}")] Client(#[from] SdkClientError),
    #[error("persistence error: {0}")] InvalidRuntimeState(String),
}
impl From<spacemolt_lib_rs::ClientError> for SdkError {
    fn from(value: spacemolt_lib_rs::ClientError) -> Self {
        match value {
            spacemolt_lib_rs::ClientError::UnknownAction(a) => Self::Command(format!("unknown action: {a}")),
            spacemolt_lib_rs::ClientError::NotImplemented(f) => Self::Command(format!("not implemented yet: {f}")),
            other => Self::Client(OperationFailure::Client(other).into()),
        }
    }
}
impl From<OperationFailure> for SdkError { fn from(v: OperationFailure) -> Self { Self::Client(v.into()) } }
impl From<prayer_runtime::engine::EngineError> for SdkError { fn from(v: prayer_runtime::engine::EngineError) -> Self { Self::Engine(v.into()) } }
impl From<serde_json::Error> for SdkError { fn from(e: serde_json::Error) -> Self { Self::InvalidRuntimeState(e.to_string()) } }

/// Root facade for embedding Prayer in a process.
pub struct PrayerSdk {
    service: Arc<RuntimeService>,
    client: Arc<SpacemoltClient>,
    startup_report: StartupReport,
    shutdown_gate: tokio::sync::Mutex<()>,
    shutdown_complete: AtomicBool,
}

#[cfg(test)]
#[derive(Debug, Clone, Default)]
struct CreateSession { label: Option<String> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationResult { pub player_id: String, pub password: String }

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct HostFleetVersions {
    pub world: prayer_state::WorldSnapshot,
    pub bots: Vec<(String, u64, bool)>,
}

pub struct HostBotSummary {
    pub id: BotId,
    pub username: Option<String>,
    pub connection: prayer_state::BotConnectionState,
    pub version: u64,
    pub observed_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Clone)]
struct SdkSessionHandle { id: SessionId, service: Arc<RuntimeService> }

/// Bot-facing handle over the internal execution session.
#[derive(Clone)]
pub struct BotHandle { bot_id: BotId, inner: SdkSessionHandle }

/// One immutable, internally consistent view of Prayer's maintained state.
#[derive(Debug, Clone)]
pub struct PrayerState { inner: prayer_state::StateSnapshot }

impl PrayerState {
    /// Selects an observed bot by stable id or unique username.
    pub fn bot(&self, selector: impl Into<BotSelector>) -> Result<&BotStateEntry, SdkError> {
        let sel = selector.into();
        if let Some(bot) = self.inner.fleet.bots.values().find(|b| b.id.as_str() == sel.as_str()) {
            return Ok(bot);
        }
        let mut matches = self.inner.fleet.bots.values().filter(|b| b.username.as_deref() == Some(sel.as_str()));
        let Some(bot) = matches.next() else { return Err(SdkError::BotNotFound { selector: sel.0 }) };
        if matches.next().is_some() { return Err(SdkError::AmbiguousBot { selector: sel.0 }); }
        Ok(bot)
    }
    /// Returns the remembered market book for a station/POI id.
    pub fn market(&self, station_id: &str) -> Option<&StationMarket> {
        self.inner.world.state.station_markets.get(station_id).map(Arc::as_ref)
    }
}
impl std::ops::Deref for PrayerState {
    type Target = prayer_state::StateSnapshot;
    fn deref(&self) -> &Self::Target { &self.inner }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus<T> { Running, Terminal(T) }

#[derive(Debug, Clone, Copy, Default)]
pub struct WaitOptions { timeout: Option<Duration> }
impl WaitOptions {
    pub fn with_timeout(mut self, timeout: Duration) -> Self { self.timeout = Some(timeout); self }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueueSnapshot {
    pub generation: u64,
    pub owner: Option<LaneOwner>,
    pub running_action: bool,
    pub pending_actions: usize,
    pub halted: bool,
    pub halt_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueueLaneSnapshot { pub active: bool, pub pending_actions: usize }

/// One cached galaxy route lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RouteQuery { pub from: String, pub to: String }

/// Controls how cached galaxy routes are selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteOptions { pub safe: bool }
impl Default for RouteOptions { fn default() -> Self { Self { safe: true } } }

/// An authoritative route selected from the server's cached all-pairs table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RouteSelection {
    pub from: String,
    pub from_system: String,
    pub to: String,
    pub to_system: String,
    pub hops: Vec<String>,
    /// Zero-based hop index to departure entrance ID. Missing entries are ordinary jumps.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub entrances: std::collections::BTreeMap<usize, String>,
    pub total_jumps: usize,
    pub cost: usize,
    pub safe: bool,
}

#[derive(Clone)]
pub struct ActionRunHandle { session_id: SessionId, run_id: RunId, service: Arc<RuntimeService> }

struct ActionLane { session_id: SessionId, run_id: RunId, claim: QueueClaim, service: Arc<RuntimeService> }

impl PrayerSdk {
    /// Select one authoritative route from the cached all-pairs route table.
    pub async fn route(&self, from: impl Into<String>, to: impl Into<String>, options: RouteOptions) -> Option<RouteSelection> {
        self.routes(&[RouteQuery { from: from.into(), to: to.into() }], options).await.into_iter().next().flatten()
    }

    /// Read one item through the existing market owner without refreshing shared state.
    pub async fn get_watched_market_book(&self, request: &MarketBookRequest) -> Result<WatchedMarketBook, SdkError> {
        self.service.watched_market_book(request).await
    }

    /// Select many routes while sharing one immutable world snapshot and cache.
    pub async fn routes(&self, queries: &[RouteQuery], options: RouteOptions) -> Vec<Option<RouteSelection>> {
        self.routes_with_passages(queries, options, false).await
    }

    pub async fn routes_with_passages(&self, queries: &[RouteQuery], options: RouteOptions, wormholes: bool) -> Vec<Option<RouteSelection>> {
        let galaxy = &self.service.route_galaxy();
        let mut passages = wormholes.then(|| prayer_runtime::navigation::passages::Passages::new(galaxy, options.safe));
        let resolve = |id: &String| -> Option<String> {
            if galaxy.system_records.contains_key(id) { Some(id.clone()) }
            else { galaxy.poi_records.get(id).map(|p| p.system_id.clone()) }
        };
        queries.iter().map(|q| {
            let (from_system, to_system) = (resolve(&q.from)?, resolve(&q.to)?);
            let mut entrances = std::collections::BTreeMap::new();
            let (hops, cost) = if let Some(network) = &mut passages {
                let (_, cost) = network.distance(&from_system, Some(&q.from), &to_system)?;
                let path = network.path(&from_system, Some(&q.from), &to_system)?;
                let hops = path.into_iter().enumerate().map(|(i, (system, via))| {
                    if let Some(id) = via { entrances.insert(i, id.to_owned()); }
                    system.to_owned()
                }).collect::<Vec<String>>();
                (hops, cost)
            } else {
                let hops = galaxy.route_hops(&from_system, &to_system, options.safe)?;
                let cost = if options.safe { galaxy.path_cost(&from_system, &to_system)? } else { galaxy.hop_distance(&from_system, &to_system)? };
                (hops, cost)
            };
            Some(RouteSelection {
                from: q.from.clone(), from_system, to: q.to.clone(), to_system,
                total_jumps: hops.len(), hops, entrances, cost, safe: options.safe,
            })
        }).collect()
    }

    /// Register a new SpaceMolt bot and attach it to this Prayer process.
    pub async fn register_bot(&self, username: String, empire: String, registration_code: String) -> Result<(BotHandle, RegistrationResult), SdkError> {
        self.ensure_running()?;
        let (id, result) = self.service.register_spacemolt_account(spacemolt_lib_rs::RegisterParams { username, empire, registration_code }).await?;
        Ok((self.bot_for_session(id.into()).await?, RegistrationResult { player_id: result.player_id, password: result.password }))
    }

    fn new(options: PrayerSdkOptions) -> Self {
        let base = options.spacemolt_base_url;
        let client = options.client.unwrap_or_else(|| {
            let mut co = SpacemoltClientOptions::from_origin(&base);
            co.clerk_api_key = options.clerk_api_key;
            Arc::new(SpacemoltClient::new(co, MemoryCredentialStore::default()))
        });
        Self {
            service: Arc::new(RuntimeService::with_spacemolt_client(Arc::clone(&client), base, options.runtime)),
            client,
            startup_report: StartupReport::default(),
            shutdown_gate: tokio::sync::Mutex::new(()),
            shutdown_complete: AtomicBool::new(false),
        }
    }

    /// Performs the complete normal SDK bootstrap.
    pub async fn connect(options: PrayerSdkOptions) -> Result<Self, SdkError> {
        if options.client.is_none() && options.clerk_api_key.is_none() {
            return Err(SdkError::BadRequest("PrayerSdkOptions requires with_clerk_api_key or an injected client".into()));
        }
        let mut sdk = Self::new(options);
        let owned_players = sdk.client.list_owned_players().await?;
        sdk.restore().await?;
        let mut accounts = Vec::with_capacity(owned_players.len());
        for player in owned_players {
            let status = match sdk.bot(player.id.as_str()).await {
                Ok(bot) => {
                    let snap = bot.state().await?;
                    let connected = snap.connection == prayer_state::BotConnectionState::Connected;
                    let ready = connected && snap.observed_at.is_some();
                    StartupAccountStatus {
                        player_id: player.id, username: player.username, connected, ready,
                        error: (!ready).then(|| if connected { "initial state has not been observed" } else { "SpaceMolt account is disconnected" }.to_string()),
                    }
                }
                Err(SdkError::BotNotFound { .. }) => StartupAccountStatus {
                    player_id: player.id, username: player.username, connected: false, ready: false,
                    error: Some("SpaceMolt account failed to connect".to_string()),
                },
                Err(error) => return Err(error),
            };
            accounts.push(status);
        }
        sdk.startup_report = StartupReport { accounts };
        Arc::clone(&sdk.service).start_idle_session_refresher();
        Ok(sdk)
    }

    pub fn startup_report(&self) -> &StartupReport { &self.startup_report }
    async fn restore(&self) -> Result<(), SdkError> { Arc::clone(&self.service).restore_persisted_sessions_on_startup().await }

    #[cfg(test)]
    async fn create_session(&self, request: CreateSession) -> Result<SessionId, SdkError> {
        self.ensure_running()?;
        self.service.create_session_with_label(request.label).map(SessionId::from)
    }
    #[cfg(test)]
    async fn session(&self, id: SessionId) -> Result<SdkSessionHandle, SdkError> {
        self.service.get_session(id.into_uuid()).await?;
        Ok(SdkSessionHandle { id, service: Arc::clone(&self.service) })
    }

    /// Returns an immutable cache-only fleet and world snapshot.
    pub async fn state(&self) -> PrayerState { PrayerState { inner: self.service.state_snapshot().await } }
    /// Raw host projection input. Application code should use [`Self::state`].
    #[doc(hidden)]
    pub async fn host_state(&self) -> prayer_state::StateSnapshot { self.service.state_snapshot().await }
    /// Lightweight bot revisions + world snapshot for incremental host serving.
    #[doc(hidden)]
    pub async fn host_fleet_versions(&self) -> HostFleetVersions { self.service.host_fleet_versions().await }
    /// Materializes `FleetEntry` records only for the requested bot ids.
    #[doc(hidden)]
    pub async fn host_fleet_entries_for(
        &self,
        bot_ids: &std::collections::HashSet<String>,
        galaxy: Arc<prayer_state::GalaxyData>,
    ) -> HashMap<String, prayer_state::FleetEntry> {
        self.service.host_fleet_entries_for(bot_ids, galaxy).await
    }

    /// Resolves a stable bot id, username, or session label to its execution handle.
    pub async fn bot(&self, selector: impl Into<BotSelector>) -> Result<BotHandle, SdkError> {
        let sel = selector.into();
        let id = self.service.session_for_bot_selector(sel.as_str()).await.map_err(|e| match e {
            SdkError::SessionNotFound => SdkError::BotNotFound { selector: sel.0.clone() },
            other => other,
        })?;
        self.bot_for_session(id.into()).await
    }

    async fn bot_for_session(&self, id: SessionId) -> Result<BotHandle, SdkError> {
        let inner = SdkSessionHandle { id, service: Arc::clone(&self.service) };
        Ok(BotHandle { bot_id: self.service.bot_id_for_session(id.into_uuid()).await?, inner })
    }

    /// Lists all bots currently represented in the maintained fleet cache.
    pub async fn bots(&self) -> Result<Vec<BotHandle>, SdkError> {
        let mut ids: Vec<_> = self.state().await.fleet.bots.keys().cloned().collect();
        ids.sort();
        let mut bots = Vec::with_capacity(ids.len());
        for id in ids { bots.push(self.bot(id).await?); }
        Ok(bots)
    }

    /// Return fuel percentages for cached pilots without refreshing the fleet.
    pub async fn fleet_fuel(&self) -> Vec<prayer_state::FleetFuelReading> { self.service.fleet_fuel().await }

    #[doc(hidden)]
    pub async fn host_bot_snapshots(&self) -> Vec<prayer_state::FleetEntry> {
        let mut bots = self.service.roster_snapshots().await;
        bots.sort_by(|a, b| a.id.cmp(&b.id));
        bots
    }

    #[doc(hidden)]
    pub async fn host_bot_summaries(&self) -> Vec<HostBotSummary> {
        let mut bots = self.service.roster_summaries().await;
        bots.sort_by(|a, b| a.id.cmp(&b.id));
        bots
    }

    /// Waits for active execution steps and pauses new steps until the guard drops.
    pub async fn pause_execution_steps(&self) -> impl Drop + '_ { self.service.step_gate.write().await }

    /// Flushes durable state, stops workers, and closes SpaceMolt accounts.
    pub async fn shutdown(&self) -> Result<(), SdkError> {
        let _shutdown = self.shutdown_gate.lock().await;
        if self.shutdown_complete.load(Ordering::Acquire) { return Ok(()); }
        self.service.request_shutdown();
        let saved = self.service.persist_sessions("SDK shutdown").await;
        self.client.close_all();
        self.service.stop_background_workers().await;
        self.service.flush_knowledge_persistence();
        saved?;
        self.shutdown_complete.store(true, Ordering::Release);
        Ok(())
    }

    #[cfg(test)] fn service(&self) -> &Arc<RuntimeService> { &self.service }
    /// Returns the narrow administration/planning facade.
    #[doc(hidden)] pub fn administration(&self) -> PrayerAdministration { PrayerAdministration { service: Arc::clone(&self.service) } }
    #[doc(hidden)] fn start_background_workers(&self) { Arc::clone(&self.service).start_idle_session_refresher(); }

    #[cfg(feature = "test-support")] #[doc(hidden)]
    pub async fn attach_test_account(&self, bot: &str, account: spacemolt_lib_rs::Account) -> Result<(), SdkError> {
        let id = self.bot(bot).await?.inner.id.into_uuid();
        let handle = self.service.get_session(id).await?;
        let mut s = handle.lock().await;
        s.spacemolt_account = Some(account);
        s.has_state = false;
        Ok(())
    }

    #[cfg(feature = "test-support")] #[doc(hidden)]
    pub async fn rename_test_bot(&self, id: &str, name: &str) -> Result<(), SdkError> {
        let session = self.service.session_for_bot_selector(id).await?;
        self.service.get_session(session).await?.lock().await.bot_state_mut().player.username = Some(name.into());
        Ok(())
    }

    #[cfg(feature = "test-support")] #[doc(hidden)]
    pub async fn inject_test_bot(&self, bot_id: impl Into<BotId>, username: impl Into<String>) -> Result<BotHandle, SdkError> {
        let id = self.service.create_session_with_label(None)?;
        let bot_id = bot_id.into();
        {
            let h = self.service.get_session(id).await?;
            let mut s = h.lock().await;
            s.bot_id = Some(bot_id.clone());
            self.service.index_bot_id(id, &bot_id);
            s.has_state = true;
            s.bot_state_mut().player.username = Some(username.into());
        }
        self.bot(bot_id.as_str()).await
    }

    fn ensure_running(&self) -> Result<(), SdkError> {
        if self.service.is_shutting_down() { Err(SdkError::ShutdownInProgress) } else { Ok(()) }
    }
}

/// Receipt for one idle status publication. Compare the version with the bot snapshot.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FreshState {
    pub bot_id: String,
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub state_version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FreshError {
    #[error("bot is busy or changed during refresh")] Conflict,
    #[error("status refresh limit reached")] Throttled,
    #[error("status refresh timed out")] Timeout,
    #[error("status refresh unavailable")] Unavailable,
}

impl BotHandle {
    pub fn id(&self) -> &str { self.bot_id.as_str() }

    /// Latest private planning snapshot for this bot, or None without a
    /// current membership, active intel facility and successful background page.
    pub async fn faction_intel(&self) -> Result<Option<intel::FactionIntel>, SdkError> {
        self.inner.ensure_running()?;
        self.inner.service.faction_intel(self.inner.id.into_uuid(), self.id()).await
    }

    /// Read the current player, ship, cargo, location and queue once.
    pub async fn fresh_state(&self) -> Result<FreshState, FreshError> {
        tokio::time::timeout(Duration::from_secs(4), self.inner.service.fresh_idle(self.inner.id.into_uuid(), self.id()))
            .await.map_err(|_| FreshError::Timeout)?
    }

    /// Returns the latest canonical cached bot snapshot without upstream I/O.
    pub async fn state(&self) -> Result<BotStateEntry, SdkError> { self.inner.state().await }
    #[doc(hidden)] pub async fn host_state(&self) -> Result<prayer_state::FleetEntry, SdkError> { self.inner.state().await }
    #[doc(hidden)]
    pub async fn host_summary(&self) -> Result<HostBotSummary, SdkError> {
        self.inner.service.bot_summary_for_session(self.inner.id.into_uuid()).await
    }
    pub async fn halt(&self, reason: Option<String>) -> Result<(), SdkError> { self.inner.halt(reason).await }

    pub async fn start_actions(&self, actions: impl IntoIterator<Item = Action>) -> Result<ActionRunHandle, SdkError> {
        self.inner.ensure_running()?;
        let actions: Vec<Action> = actions.into_iter().collect();
        validate_action_batch(&actions)?;
        let lane = self.inner.try_acquire_action_lane().await?;
        let (session_id, run_id) = (lane.session_id, lane.run_id());
        let envelopes = action_envelopes(&run_id, actions);
        if let Err(err) = lane.service.submit_action_batch(session_id.into_uuid(), &lane.claim, envelopes).await {
            let _ = lane.service.cancel_action_run(session_id.into_uuid(), &run_id, "action batch submission failed".into()).await;
            return Err(err);
        }
        if let Err(err) = lane.service.ensure_action_runner(session_id.into_uuid(), "sdk action run").await {
            let _ = lane.service.cancel_action_run(session_id.into_uuid(), &run_id, "action runner failed to start".into()).await;
            return Err(err);
        }
        Ok(ActionRunHandle { session_id, run_id, service: Arc::clone(&lane.service) })
    }

    pub async fn execute_actions(&self, actions: impl IntoIterator<Item = Action>) -> Result<ActionRunOutcome, SdkError> {
        self.start_actions(actions).await?.wait().await
    }

    pub async fn action_run(&self, run_id: RunId) -> Result<ActionRunHandle, SdkError> {
        self.inner.service.action_run(self.inner.id.into_uuid(), &run_id).await?
            .ok_or_else(|| SdkError::RunNotFound { run_id: run_id.clone() })?;
        Ok(ActionRunHandle { session_id: self.inner.id, run_id, service: Arc::clone(&self.inner.service) })
    }

    pub async fn queue(&self) -> Result<QueueSnapshot, SdkError> {
        let s = self.inner.service.scheduler_snapshot(self.inner.id.into_uuid()).await?;
        Ok(QueueSnapshot {
            generation: s.generation, owner: s.claim.as_ref().map(|c| (&c.owner).into()),
            running_action: s.running.is_some(), pending_actions: s.pending.len(),
            halted: s.halted, halt_reason: s.halt_reason,
        })
    }

    pub async fn normal_queue(&self) -> Result<QueueLaneSnapshot, SdkError> {
        let s = self.inner.service.scheduler_snapshot(self.inner.id.into_uuid()).await?;
        Ok(QueueLaneSnapshot { active: s.running.is_some(), pending_actions: s.pending.len() })
    }
}

impl ActionRunHandle {
    pub async fn progress(&self, status: &RunStatus<ActionRunOutcome>) -> Result<RunProgress, SdkError> {
        let reason = match status {
            RunStatus::Running => ReceiptReason::InProgress,
            RunStatus::Terminal(ActionRunOutcome::Succeeded | ActionRunOutcome::Queued { .. }) => ReceiptReason::Confirmed,
            RunStatus::Terminal(ActionRunOutcome::Failed { .. }) => ReceiptReason::Rejected,
            _ => ReceiptReason::Cancelled,
        };
        self.service.progress(self.session_id.into_uuid(), &self.run_id, reason).await
    }
    pub fn id(&self) -> &RunId { &self.run_id }

    pub async fn status(&self) -> Result<RunStatus<ActionRunOutcome>, SdkError> {
        let run = self.service.action_run(self.session_id.into_uuid(), &self.run_id).await?
            .ok_or_else(|| SdkError::RunNotFound { run_id: self.run_id.clone() })?;
        Ok(run.outcome.map_or(RunStatus::Running, |o| RunStatus::Terminal(o.into())))
    }

    /// Subscribe before reading status so an intervening completion cannot be missed.
    /// A notification is only a hint. The caller still reads the matching receipt.
    #[doc(hidden)]
    pub async fn wait_for_change(&self, limit: std::time::Duration) -> Result<(), SdkError> {
        let handle = self.service.get_session(self.session_id.into_uuid()).await?;
        let mut changed = handle.lock().await.action_changed.subscribe();
        if matches!(self.status().await?, RunStatus::Running) {
            let _ = tokio::time::timeout(limit, changed.changed()).await;
        }
        Ok(())
    }

    pub async fn wait(&self) -> Result<ActionRunOutcome, SdkError> { self.wait_with(WaitOptions::default()).await }

    pub async fn wait_with(&self, options: WaitOptions) -> Result<ActionRunOutcome, SdkError> {
        let wait = async {
            loop {
                if let RunStatus::Terminal(outcome) = self.status().await? { return Ok::<_, SdkError>(outcome); }
                self.wait_for_change(Duration::from_secs(2)).await?;
            }
        };
        match options.timeout {
            Some(t) => tokio::time::timeout(t, wait).await.map_err(|_| SdkError::WaitTimedOut { run_id: self.run_id.clone() })?,
            None => wait.await,
        }
    }

    pub async fn cancel(&self, reason: impl Into<String>) -> Result<ActionRunOutcome, SdkError> {
        let run = self.service.cancel_action_run(self.session_id.into_uuid(), &self.run_id, reason.into()).await?;
        run.outcome.map(Into::into).ok_or_else(|| SdkError::InvalidRuntimeState("cancelled run is not terminal".into()))
    }
}

fn validate_action_batch(actions: &[Action]) -> Result<(), SdkError> {
    if actions.is_empty() { return Err(SdkError::BadRequest("action batch must not be empty".into())); }
    for action in actions {
        if actions.len() != 1 && action.is_shipment() { return Err(SdkError::BadRequest("submit shipment alone".into())); }
        if actions.len() != 1 && matches!(action, Action::FacilityJobAdd(_)) { return Err(SdkError::BadRequest("submit facility_job_add alone".into())); }
        action.validate().map_err(SdkError::BadRequest)?;
    }
    Ok(())
}

fn action_envelopes(run_id: &RunId, actions: Vec<Action>) -> Vec<ActionEnvelope> {
    let origin = ActionOrigin::Manual { run_id: run_id.clone() };
    actions.into_iter().enumerate()
        .map(|(i, action)| ActionEnvelope::new(format!("{}-{i}", run_id.0), action, origin.clone()))
        .collect()
}

impl SdkSessionHandle {
    fn ensure_running(&self) -> Result<(), SdkError> {
        if self.service.is_shutting_down() { Err(SdkError::ShutdownInProgress) } else { Ok(()) }
    }
    async fn state(&self) -> Result<prayer_state::FleetEntry, SdkError> {
        self.service.bot_snapshot(self.id.into_uuid()).await
    }
    async fn halt(&self, reason: Option<String>) -> Result<(), SdkError> {
        self.ensure_running()?;
        self.service.halt(self.id.into_uuid(), reason).await
    }
    async fn try_acquire_action_lane(&self) -> Result<ActionLane, SdkError> {
        self.ensure_running()?;
        let run_id = RunId(Uuid::new_v4().to_string());
        let claim = self.service.try_acquire_action_lane(self.id.into_uuid(), run_id.clone()).await?;
        Ok(ActionLane { session_id: self.id, run_id, claim, service: Arc::clone(&self.service) })
    }
}

impl ActionLane {
    pub fn run_id(&self) -> RunId { self.run_id.clone() }
}

#[cfg(test)]
mod architecture_tests {
    use super::*;
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)] struct EmptyClerk;
    #[async_trait]
    impl spacemolt_lib_rs::auth::ClerkHttpClient for EmptyClerk {
        async fn request_json(&self, _: &str, url: &str, _: &str, _: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
            if url.ends_with("/api/registration-code") { Ok(serde_json::json!({ "registration_code": "rc", "players": [] })) }
            else { Err(format!("unexpected Clerk URL: {url}")) }
        }
    }

    fn isolated_options(name: &str) -> PrayerSdkOptions {
        let mut opts = PrayerSdkOptions::new(Arc::new(SpacemoltClient::default()), "https://game.spacemolt.com");
        let root = std::env::temp_dir().join(format!("prayer-sdk-{name}-{}", Uuid::new_v4()));
        opts.runtime.knowledge_state_path = root.join("knowledge.json");
        opts.runtime.session_state_path = root.join("sessions.json");
        opts.runtime.local_auth_bypass = true;
        opts
    }

    async fn add_observed_bot(sdk: &PrayerSdk, bot_id: &str, username: Option<&str>) -> SessionId {
        let id = sdk.create_session(CreateSession::default()).await.unwrap();
        let h = sdk.service().get_session(id.into_uuid()).await.unwrap();
        let mut s = h.lock().await;
        s.bot_id = Some(BotId::from(bot_id));
        s.has_state = true;
        s.bot_state_mut().location.system_id = Some("test-system".into());
        if let Some(u) = username { s.bot_state_mut().player.username = Some(u.into()); }
        id
    }

    async fn test_bot(name: &str) -> (PrayerSdk, BotHandle) {
        let sdk = PrayerSdk::new(isolated_options(name));
        let id = sdk.create_session(CreateSession::default()).await.unwrap();
        sdk.service().get_session(id.into_uuid()).await.unwrap().lock().await.bot_id = Some(BotId::from("test-bot"));
        let bot = sdk.bot("test-bot").await.unwrap();
        (sdk, bot)
    }

    #[test]
    fn ordinary_public_state_signatures_do_not_name_runtime_models() {
        let source = include_str!("lib.rs");
        for suffix in ["BotState", "FleetEntry", "CatalogData", "GalaxyData", "StationMarketData", "knowledge::StateSnapshot"] {
            let forbidden = ["prayer_", "runtime::", suffix].concat();
            assert!(!source.contains(&forbidden), "runtime state leaked: {forbidden}");
        }
    }

    #[test]
    fn clerk_bootstrap_uses_the_production_origin_by_default() {
        let opts = PrayerSdkOptions::default().with_clerk_api_key("sk_test");
        assert_eq!(opts.spacemolt_base_url, spacemolt_origin::DEFAULT_SPACEMOLT_ORIGIN);
        assert!(opts.client.is_none());
    }

    #[tokio::test]
    async fn connect_requires_clerk_or_an_injected_client() {
        assert!(matches!(PrayerSdk::connect(PrayerSdkOptions::default()).await, Err(SdkError::BadRequest(_))));
    }

    #[tokio::test]
    async fn one_call_bootstrap_reports_an_empty_owned_fleet_and_shuts_down() {
        let mut co = SpacemoltClientOptions::default();
        co.clerk_api_key = Some("sk_test".into());
        co.clerk_http_client = Some(Arc::new(EmptyClerk));
        let mut opts = isolated_options("one-call-bootstrap");
        opts.client = Some(Arc::new(SpacemoltClient::new(co, MemoryCredentialStore::default())));
        opts.runtime.local_auth_bypass = false;
        let sdk = PrayerSdk::connect(opts).await.unwrap();
        assert!(sdk.startup_report().accounts.is_empty() && sdk.startup_report().is_ready());
        sdk.shutdown().await.unwrap();
    }

    #[test]
    fn startup_report_distinguishes_partial_readiness() {
        let report = StartupReport { accounts: vec![
            StartupAccountStatus { player_id: "ready".into(), username: "Ready".into(), connected: true, ready: true, error: None },
            StartupAccountStatus { player_id: "offline".into(), username: "Offline".into(), connected: false, ready: false, error: Some("SpaceMolt account failed to connect".into()) },
        ] };
        assert!(!report.is_ready());
    }

    #[tokio::test]
    async fn duplicate_mutable_bot_names_are_ambiguous() {
        let sdk = PrayerSdk::new(isolated_options("ambiguous-selector"));
        for i in 0..2 { add_observed_bot(&sdk, &format!("duplicate-{i}"), Some("Duplicated")).await; }
        assert!(matches!(sdk.bot("Duplicated").await, Err(SdkError::AmbiguousBot { .. })));
        assert!(matches!(sdk.state().await.bot("Duplicated"), Err(SdkError::AmbiguousBot { .. })));
    }

    #[tokio::test]
    async fn stable_bot_id_wins_over_a_matching_mutable_name() {
        let sdk = PrayerSdk::new(isolated_options("stable-selector"));
        add_observed_bot(&sdk, "stable-id", Some("Original")).await;
        add_observed_bot(&sdk, "other-id", Some("stable-id")).await;
        assert_eq!(sdk.bot("stable-id").await.unwrap().id(), "stable-id");
        let snap = sdk.state().await;
        assert_eq!(snap.bot("stable-id").unwrap().id.as_str(), "stable-id");
        assert_eq!(snap.bot("Original").unwrap().id.as_str(), "stable-id");
    }

    #[tokio::test]
    async fn bot_start_validates_before_claiming() {
        let (_sdk, bot) = test_bot("public-action-run").await;
        assert!(matches!(bot.start_actions(Vec::<Action>::new()).await, Err(SdkError::BadRequest(_))));
        assert!(bot.queue().await.unwrap().owner.is_none());
        let run = bot.start_actions([Action::Wait { ticks: 100 }]).await.unwrap();
        assert_eq!(run.id(), &run.run_id);
        assert!(matches!(run.cancel("test cancellation").await.unwrap(), ActionRunOutcome::Cancelled { .. }));
    }

    #[tokio::test]
    async fn action_wait_wakes_on_cancel_and_late_subscription() {
        use std::time::Duration;
        let (_sdk, bot) = test_bot("action-wakeup").await;
        let run = bot.start_actions([Action::Wait { ticks: 100 }]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            let wait = || run.wait_for_change(Duration::from_secs(5));
            let (result, cancelled) = tokio::join!(biased; wait(), run.cancel("test"));
            result.unwrap();
            assert!(matches!(cancelled.unwrap(), ActionRunOutcome::Cancelled { .. }));
            wait().await.unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn dropping_action_handle_does_not_cancel_accepted_work() {
        let (_sdk, bot) = test_bot("detached-action-run").await;
        let run = bot.start_actions([Action::Wait { ticks: 100 }]).await.unwrap();
        let run_id = run.id().clone();
        drop(run);
        assert!(matches!(bot.action_run(run_id).await.unwrap().cancel("detached cleanup").await.unwrap(), ActionRunOutcome::Cancelled { .. }));
    }

    #[tokio::test]
    async fn shutdown_is_idempotent_and_rejects_new_work() {
        let sdk = PrayerSdk::new(isolated_options("shutdown"));
        Arc::clone(sdk.service()).start_idle_session_refresher();
        sdk.shutdown().await.unwrap();
        sdk.shutdown().await.unwrap();
        assert!(matches!(sdk.create_session(CreateSession::default()).await, Err(SdkError::ShutdownInProgress)));
    }

    fn crate_text(root: &Path) -> String {
        let (mut files, mut text) = (vec![root.to_path_buf()], String::new());
        while let Some(path) = files.pop() {
            for entry in std::fs::read_dir(path).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() { files.push(p); }
                else if p.extension().is_some_and(|e| e == "rs") { text.push_str(&std::fs::read_to_string(p).unwrap()); }
            }
        }
        text
    }

    #[test]
    fn sdk_has_no_http_or_environment_ownership() {
        let manifest = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
        let source = crate_text(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).replace("std::env::temp_dir()", "");
        assert!(!manifest.contains("axum"));
        assert!(!manifest.lines().any(|l| l.trim_start().strip_prefix("prayer-api").is_some_and(|s| s.trim_start().starts_with('='))));
        for forbidden in [["SPACEMOLT", "_CLERK_API_KEY"].concat(), ["std", "::env::"].concat(), ["Status", "Code"].concat()] {
            assert!(!source.contains(&forbidden), "forbidden SDK ownership: {forbidden}");
        }
    }

    #[test]
    fn canonical_hot_paths_do_not_recompose_game_state() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (lt, lc) = (["Runtime", "Game", "State", "Dto"].concat(), ["to_", "game_state"].concat());
        for rel in ["src/lib.rs", "src/knowledge/ingestion/service.rs", "src/service/execution/mod.rs"] {
            let src = std::fs::read_to_string(dir.join(rel)).unwrap();
            assert!(!src.contains(&lt) && !src.contains(&lc), "canonical hot path {rel} reintroduced legacy state composition");
        }
    }

    #[tokio::test]
    async fn non_http_consumer_can_create_and_read_a_session() {
        let sdk = PrayerSdk::new(isolated_options("embedding"));
        let id = sdk.create_session(CreateSession { label: Some("embedded-session".into()) }).await.unwrap();
        let session = sdk.session(id).await.unwrap();
        assert_eq!(session.id, id);
        assert_eq!(sdk.service().get_session(id.into_uuid()).await.unwrap().lock().await.label, "embedded-session");
    }

    #[tokio::test]
    async fn map_routes_do_not_wait_for_busy_sessions() {
        let sdk = PrayerSdk::new(isolated_options("route-galaxy"));
        let sid = sdk.create_session(CreateSession::default()).await.unwrap();
        let handle = sdk.service().get_session(sid.into_uuid()).await.unwrap();
        let _busy = handle.lock().await;
        let queries = [RouteQuery { from: "unknown".into(), to: "other".into() }];
        for wormholes in [false, true] {
            let read = sdk.routes_with_passages(&queries, RouteOptions { safe: true }, wormholes);
            let routes = tokio::time::timeout(std::time::Duration::from_secs(1), read).await.unwrap();
            assert!(matches!(routes.as_slice(), [None]));
        }
    }

    #[tokio::test]
    async fn cached_state_exposes_shared_facility_instances_without_refreshing() {
        let sdk = PrayerSdk::new(isolated_options("cached-state"));
        sdk.create_session(CreateSession::default()).await.unwrap();
        sdk.service().remember_facility_snapshot("station-alpha", prayer_state::PoiFacilitiesSnapshot { observed_at_unix: 42, current: None, faction_current: None });
        assert_eq!(sdk.state().await.world.state.galaxy.facilities_by_poi["station-alpha"].observed_at_unix, 42);
    }

    #[tokio::test]
    async fn aggregate_state_is_cache_only_and_reuses_canonical_arcs() {
        let sdk = PrayerSdk::new(isolated_options("aggregate-state"));
        let sid = sdk.create_session(CreateSession { label: Some("Scout".into()) }).await.unwrap();
        let bot_arc = {
            let h = sdk.service().get_session(sid.into_uuid()).await.unwrap();
            let mut s = h.lock().await;
            s.bot_id = Some(BotId::from("player-1"));
            s.has_state = true;
            s.bot_state_mut().player.username = Some("Scout".into());
            Arc::clone(&s.actor.observed)
        };
        let (first, second) = (sdk.state().await, sdk.state().await);
        let bot = sdk.session(sid).await.unwrap().state().await.unwrap();
        assert!(Arc::ptr_eq(&first.fleet.bots[&BotId::from("player-1")].state, &bot_arc));
        assert!(Arc::ptr_eq(&bot.state, &bot_arc) && Arc::ptr_eq(&first.world.state, &second.world.state));
        assert_eq!(sdk.bot("player-1").await.unwrap().id(), "player-1");
        let snaps: Vec<_> = first.fleet.bots.values().collect();
        assert_eq!((snaps.len(), snaps[0].id.as_str()), (1, "player-1"));
        assert!(Arc::ptr_eq(&snaps[0].state, &bot_arc));
    }

    #[tokio::test]
    async fn fleet_snapshot_keeps_two_bots_distinct_and_reports_versions() {
        let sdk = PrayerSdk::new(isolated_options("two-bots"));
        let mut sids = Vec::new();
        for (bot_id, sys, item, mission, ship_id, ver) in [
            ("bot-a", "sol", "iron", "mission-a", "ship-a", 3),
            ("bot-b", "vega", "water", "mission-b", "ship-b", 7),
        ] {
            let sid = sdk.create_session(CreateSession::default()).await.unwrap();
            sids.push(sid);
            let h = sdk.service().get_session(sid.into_uuid()).await.unwrap();
            let mut s = h.lock().await;
            s.bot_id = Some(BotId::from(bot_id));
            s.has_state = true;
            s.state_version = ver;
            let st = s.bot_state_mut();
            st.location.system_id = Some(sys.into());
            st.location.poi_id = Some(format!("{sys}-station"));
            st.cargo = Arc::new(HashMap::from([(item.into(), 5)]));
            st.missions = Arc::new(prayer_state::MissionData { active: vec![mission.into()], ..Default::default() });
            st.ship.id = Some(ship_id.into());
        }
        sdk.service().remember_facility_snapshot("sol-station", prayer_state::PoiFacilitiesSnapshot { observed_at_unix: 5, current: None, faction_current: None });
        let snap = sdk.state().await;
        let (a, b) = (&snap.fleet.bots[&BotId::from("bot-a")], &snap.fleet.bots[&BotId::from("bot-b")]);
        assert_eq!((a.state.location.system_id.as_deref(), b.state.location.system_id.as_deref()), (Some("sol"), Some("vega")));
        assert_eq!((a.state.cargo.get("iron"), b.state.cargo.get("water")), (Some(&5), Some(&5)));
        assert_eq!((a.state.missions.active.as_slice(), b.state.missions.active.as_slice()), (&["mission-a".to_string()][..], &["mission-b".to_string()][..]));
        assert_eq!((a.state.ship.id.as_deref(), b.state.ship.id.as_deref(), a.version, b.version, snap.world.version), (Some("ship-a"), Some("ship-b"), 3, 7, 1));
        sdk.service().get_session(sids[0].into_uuid()).await.unwrap().lock().await.touch_state();
        let adv = sdk.state().await;
        assert_ne!(adv.version, snap.version);
        assert_eq!(adv.fleet.bots[&BotId::from("bot-b")].version, 7);
    }

    #[tokio::test]
    async fn consumer_owned_snapshot_does_not_hold_runtime_locks() {
        let sdk = PrayerSdk::new(isolated_options("lock-free-snapshot"));
        let id = add_observed_bot(&sdk, "lock-test", None).await;
        let session = sdk.service().get_session(id.into_uuid()).await.unwrap();
        let retained = sdk.state().await;
        tokio::time::timeout(Duration::from_millis(100), session.lock()).await.expect("lock free").bot_state_mut().player.credits = Some(99);
        sdk.service().remember_facility_snapshot("station-after-snapshot", prayer_state::PoiFacilitiesSnapshot { observed_at_unix: 9, current: None, faction_current: None });
        assert_eq!(retained.fleet.bots[&BotId::from("lock-test")].state.player.credits.unwrap_or_default(), 0);
        assert!(!retained.world.state.galaxy.facilities_by_poi.contains_key("station-after-snapshot"));
    }
}

pub use spacemolt_lib_rs::MarketFeed;

/// Follow public order books from one docked bot. Use stable base IDs.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarketFeedRequest {
    pub bot_id: String,
    pub base_ids: Vec<String>,
    #[serde(default)] pub epoch: String,
    #[serde(default)] pub cursor: u64,
    #[serde(default)] pub wait_ms: u64,
}

impl PrayerSdk {
    pub async fn market_feed(&self, request: &MarketFeedRequest) -> Result<MarketFeed, SdkError> {
        let ids = &request.base_ids;
        if ids.is_empty() || ids.len() > 1024 || ids.iter().any(|s| s.is_empty() || s.len() > 256)
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() || request.wait_ms > 15000 {
            return Err(SdkError::BadRequest("expected 1–1024 distinct base IDs and waitMs <= 15000".into()));
        }
        let bot = self.bot(request.bot_id.clone()).await?;
        if bot.id() != request.bot_id { return Err(SdkError::MarketOwnerUnavailable); }
        let id = bot.inner.id.into_uuid();
        let account = self.service.spacemolt_account(id).await?;
        let feed = account.market_feed(bot.id(), ids, &request.epoch, request.cursor, Duration::from_millis(request.wait_ms)).await?;
        if !account.same_handle(&self.service.spacemolt_account(id).await?) { return Err(SdkError::MarketOwnerUnavailable); }
        Ok(feed)
    }
}

pub use spacemolt_lib_rs::commands::{ShippingListResponse, StationPassengersResponse};

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FreightPageRequest { pub bot_id: String, pub page: i64 }

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PassengerBoardRequest { pub bot_id: String, pub station_id: String }

impl BotHandle {
    /// Galaxy postings, oldest first. Read the last page for new arrivals.
    pub async fn freight_page(&self, page: i64) -> Result<ShippingListResponse, SdkError> {
        use spacemolt_lib_rs::commands::SpacemoltShippingListAllParams;
        if page < 1 { return Err(SdkError::BadRequest("expected a positive page".into())); }
        let account = self.inner.service.spacemolt_account(self.inner.id.into_uuid()).await?;
        let data = account.without_rate_limit_retries().commands().spacemolt_shipping()
            .list_all(Some(SpacemoltShippingListAllParams {
                filter_origin: None, eligible_as: Some("player".into()), include_ineligible: Some(true),
                page: Some(page), per_page: Some(50), sort: Some("age".into()),
                filter_destination: None, filter_service_level: None, filter_shipper: None,
            })).await?.into_typed()?;
        if data.page != page { return Err(SdkError::BadRequest("unexpected freight page".into())); }
        Ok(data)
    }
}
