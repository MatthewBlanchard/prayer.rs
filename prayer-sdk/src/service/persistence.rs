#[path = "jump_arrival.rs"]
mod jump_arrival;
use super::knowledge::WorldState;
use super::sessions::SessionHandle;
use super::*;

#[derive(Default)]
pub struct PersistenceTelemetry {
    pub load_failures: AtomicU64,
    pub save_failures: AtomicU64,
}

pub struct KnowledgePersistenceRequest {
    pub snapshot: Arc<WorldState>,
    pub context: &'static str,
}

pub struct KnowledgePersistence {
    pending: Arc<ParkingMutex<Option<KnowledgePersistenceRequest>>>,
    wake_tx: mpsc::SyncSender<()>,
    path: PathBuf,
    telemetry: Arc<PersistenceTelemetry>,
}

impl KnowledgePersistence {
    pub fn start(
        path: PathBuf,
        telemetry: Arc<PersistenceTelemetry>,
        persisted_version: Option<u64>,
    ) -> Self {
        let pending = Arc::new(ParkingMutex::new(None));
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let worker_pending = Arc::clone(&pending);
        let worker_path = path.clone();
        let worker_telemetry = Arc::clone(&telemetry);
        if let Err(err) = thread::Builder::new()
            .name("knowledge-persistence".to_string())
            .spawn(move || {
                run_knowledge_persistence_worker(
                    worker_path,
                    worker_telemetry,
                    worker_pending,
                    wake_rx,
                    persisted_version,
                );
            })
        {
            let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(
                path = %path.display(),
                failures,
                error = %err,
                "failed to start knowledge persistence worker"
            );
        }
        Self {
            pending,
            wake_tx,
            path,
            telemetry,
        }
    }

    pub fn publish(&self, snapshot: WorldState, context: &'static str) {
        self.publish_shared(Arc::new(snapshot), context);
    }

    pub fn publish_shared(&self, snapshot: Arc<WorldState>, context: &'static str) {
        let request = KnowledgePersistenceRequest { snapshot, context };
        let queued = {
            let mut pending = self.pending.lock();
            replace_pending_knowledge_snapshot(&mut pending, request)
        };
        if !queued {
            return;
        }
        match self.wake_tx.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => {}
            Err(TrySendError::Disconnected(())) => {
                let failures = self.telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(
                    path = %self.path.display(),
                    failures,
                    context,
                    "knowledge persistence worker is unavailable"
                );
            }
        }
    }
}

pub fn replace_pending_knowledge_snapshot(
    pending: &mut Option<KnowledgePersistenceRequest>,
    request: KnowledgePersistenceRequest,
) -> bool {
    if pending.as_ref().is_some_and(|current| {
        current.snapshot.knowledge_version >= request.snapshot.knowledge_version
    }) {
        return false;
    }
    *pending = Some(request);
    true
}

pub fn run_knowledge_persistence_worker(
    path: PathBuf,
    telemetry: Arc<PersistenceTelemetry>,
    pending: Arc<ParkingMutex<Option<KnowledgePersistenceRequest>>>,
    wake_rx: mpsc::Receiver<()>,
    mut latest_attempted_version: Option<u64>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(
                path = %path.display(),
                failures,
                error = %err,
                "failed to initialize knowledge persistence worker runtime"
            );
            return;
        }
    };

    while wake_rx.recv().is_ok() {
        let Some(request) = pending.lock().take() else {
            continue;
        };
        let version = request.snapshot.knowledge_version;
        if latest_attempted_version.is_some_and(|latest| version <= latest) {
            continue;
        }
        // Advance before the write so a failed newer snapshot can never be
        // followed by an older snapshot that happened to publish later.
        latest_attempted_version = Some(version);
        let write_path = path.clone();
        let snapshot = Arc::clone(&request.snapshot);
        let result = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || save_knowledge_state(&write_path, &snapshot)).await
        });
        match result {
            Ok(Ok(())) => {
                debug!(
                    path = %path.display(),
                    knowledge_version = version,
                    context = request.context,
                    "knowledge cache persisted"
                );
            }
            Ok(Err(err)) => {
                let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(
                    path = %path.display(),
                    knowledge_version = version,
                    failures,
                    error = %err,
                    context = request.context,
                    "knowledge cache save failed"
                );
            }
            Err(err) => {
                let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(
                    path = %path.display(),
                    knowledge_version = version,
                    failures,
                    error = %err,
                    context = request.context,
                    "knowledge cache save task failed"
                );
            }
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedWorldKnowledgeV4 {
    pub knowledge_schema_version: u32,
    pub state: WorldState,
}

#[derive(serde::Serialize)]
struct PersistedWorldKnowledgeRef<'a> {
    knowledge_schema_version: u32,
    state: &'a WorldState,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedRuntimeSessionsV1 {
    session_schema_version: u32,
    sessions: Vec<PersistedRuntimeSession>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Dispatch {
    pub request_id: Uuid,
    pub index: Option<usize>,
    pub claim: Option<prayer_scheduler::QueueClaim>,
    pub action: prayer_actions::ActionEnvelope,
    #[serde(default)]
    pub base_id: Option<String>,
    #[serde(default)]
    pub player_id: Option<String>,
    #[serde(default)]
    pub ship_id: Option<String>,
    pub operation: String,
    pub arguments: Option<serde_json::Value>,
    pub started: DateTime<Utc>,
    pub interrupt: bool,
}

impl Dispatch {
    // Only the live planner can consume a crossing withdrawal and decide
    // whether a remainder order is needed. Never replace the durable buy.
    pub(super) fn synchronous_storage_proof(
        &self,
        frame: &spacemolt_lib_rs::protocol::RawFrame,
    ) -> Option<bool> {
        use prayer_actions::{
            Action, TransferEndpoint as E, TransferRequest, TransferSubject as S,
        };
        let Action::Buy(buy) = &self.action.action else {
            return self.transfer_proof(frame);
        };
        let args = self.arguments.as_ref()?;
        let n = args["quantity"].as_u64()?;
        if self.operation != "spacemolt_storage/withdraw"
            || n == 0
            || n > buy.quantity
            || args != &serde_json::json!({"target":"self","item_id":buy.item,"quantity":n})
        {
            return None;
        }
        let mut lowered = self.clone();
        lowered.action.action = Action::Transfer(TransferRequest {
            from: E::Storage,
            to: E::Cargo,
            subject: S::Item {
                id: buy.item.clone(),
                quantity: Some(n),
            },
        });
        lowered.transfer_proof(frame)
    }

    pub(super) fn valid_delta(&self, result: &serde_json::Value) -> bool {
        use spacemolt_lib_rs::schema::{V2GameStateCargoItem, V2GameStatePlayer, V2GameStateShip};
        fn typed<T: serde::de::DeserializeOwned + serde::Serialize>(v: &serde_json::Value) -> bool {
            serde_json::from_value::<T>(v.clone())
                .ok()
                .and_then(|t| serde_json::to_value(t).ok())
                .as_ref()
                == Some(v)
        }
        let mut balance = None;
        for v in [
            result.get("credits"),
            result.pointer("/player/credits"),
            result.pointer("/details/player_credits"),
        ]
        .into_iter()
        .flatten()
        {
            let Some(n) = v.as_i64() else { return false };
            if balance.replace(n).is_some_and(|old| old != n) {
                return false;
            }
        }
        result.get("player").is_none_or(|p| {
            typed::<V2GameStatePlayer>(p)
                && p.get("id").is_none_or(|id| {
                    id.as_str()
                        .is_some_and(|id| Some(id) == self.player_id.as_deref())
                })
        }) && result.get("ship").is_none_or(|p| {
            typed::<V2GameStateShip>(p)
                && p.get("id").is_none_or(|id| {
                    id.as_str()
                        .is_some_and(|id| Some(id) == self.ship_id.as_deref())
                })
        }) && result
            .get("cargo")
            .is_none_or(typed::<Vec<V2GameStateCargoItem>>)
    }

    /// Match correlation, command and positive evidence. Do not promote a
    /// pending acknowledgement, arbitrary delta or balance change to success.
    pub(super) fn transfer_proof(
        &self,
        frame: &spacemolt_lib_rs::protocol::RawFrame,
    ) -> Option<bool> {
        use serde_json::Value;
        if !matches!(
            self.operation.as_str(),
            "spacemolt_storage/deposit" | "spacemolt_storage/withdraw"
        ) || frame.request_id.as_deref() != Some(self.request_id.to_string().as_str())
        {
            return None;
        }
        let payload = frame.payload.as_ref()?;
        let command = self.operation.rsplit('/').next()?;
        if payload.get("pending_command").is_some()
            || payload.get("pending") == Some(&Value::Bool(true))
        {
            return None;
        }
        if matches!(frame.kind.as_str(), "error" | "action_error") {
            if payload
                .as_object()?
                .keys()
                .any(|k| !matches!(k.as_str(), "command" | "tick" | "message" | "code"))
                || payload.get("command").is_some_and(|v| v != command)
                || (frame.kind == "action_error"
                    && (payload["command"] != command || payload["tick"].as_u64().is_none()))
                || payload["message"].as_str()?.trim().is_empty()
            {
                return None;
            }
            return matches!(
                payload["code"].as_str()?,
                "invalid_request"
                    | "invalid_params"
                    | "insufficient_credits"
                    | "insufficient_items"
                    | "not_docked"
                    | "permission_denied"
                    | "rate_limited"
            )
            .then_some(false);
        }
        fn clean(v: &Value, command: &str) -> bool {
            match v {
                Value::Array(values) => values.iter().all(|v| clean(v, command)),
                Value::Object(obj) => obj.iter().all(|(k, v)| match k.as_str() {
                    "error" | "code" | "pending_command" | "errors" => false,
                    "pending" | "isError" | "is_error" => v == false,
                    "success" | "ok" => v == true,
                    "status" => v == "ok" || v == "success",
                    "command" => v == command,
                    _ => clean(v, command),
                }),
                _ => true,
            }
        }
        if !clean(payload, command) {
            return None;
        }
        if payload.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "command"
                    | "tick"
                    | "result"
                    | "structuredContent"
                    | "structured_content"
                    | "success"
                    | "pending"
                    | "message"
                    | "state"
                    | "state_delta"
                    | "isError"
                    | "is_error"
            )
        }) {
            return None;
        }
        let result = match frame.kind.as_str() {
            "result"
                if payload
                    .get("result")
                    .is_none_or(|r| r == "ok" || r.is_null()) =>
            {
                match (
                    payload.get("structuredContent"),
                    payload.get("structured_content"),
                ) {
                    (Some(v), None) | (None, Some(v)) => v,
                    _ => return None,
                }
            }
            "action_result"
                if payload.get("command")? == command
                    && payload.get("tick")?.as_u64().is_some()
                    && payload.get("structuredContent").is_none()
                    && payload.get("structured_content").is_none() =>
            {
                payload.get("result")?
            }
            _ => return None,
        };
        // Nested alternate result envelopes cannot attest to this operation.
        for extra in [
            payload.get("state"),
            payload.get("state_delta"),
            result.get("state"),
            result.get("state_delta"),
        ]
        .into_iter()
        .flatten()
        {
            if extra.as_object()?.iter().any(|(k, v)| {
                !matches!(k.as_str(), "player" | "credits" | "ship" | "cargo")
                    || result.get(k).is_some_and(|old| old != v)
            }) {
                return None;
            }
            let mut combined = result.clone();
            combined.as_object_mut()?.extend(extra.as_object()?.clone());
            if !self.valid_delta(&combined) {
                return None;
            }
        }
        if !self.valid_delta(result)
            || result.as_object()?.keys().any(|k| {
                if frame.kind == "action_result"
                    && matches!(k.as_str(), "credits" | "player" | "ship" | "cargo")
                {
                    return false;
                }
                !matches!(
                    k.as_str(),
                    "command"
                        | "tick"
                        | "message"
                        | "success"
                        | "details"
                        | "state"
                        | "state_delta"
                        | "pending"
                )
            })
            || result
                .get("tick")
                .is_some_and(|v| Some(v) != payload.get("tick"))
        {
            return None;
        }
        self.typed_transfer(command, result.get("details")?)
    }

    pub(super) fn typed_transfer(&self, command: &str, d: &serde_json::Value) -> Option<bool> {
        use prayer_actions::{Action, TransferEndpoint as E, TransferSubject as S};
        use spacemolt_lib_rs::schema::*;
        let Action::Transfer(intent) = &self.action.action else {
            return None;
        };
        let args = self.arguments.as_ref()?;
        let endpoint = match (command, &intent.from, &intent.to) {
            ("deposit", E::Cargo, to) if args["source"] == "cargo" => to,
            ("withdraw", from, E::Cargo) if args.get("source").is_none() => from,
            _ => return None,
        };
        let target = match endpoint {
            E::Faction => "faction",
            E::Storage => "self",
            E::Player(name) if !name.is_empty() && !matches!(name.as_str(), "self" | "faction") => {
                name.as_str()
            }
            _ => return None,
        };
        if args["target"] != target
            || d.get("base_id")
                .is_some_and(|v| v.as_str() != self.base_id.as_deref() || v.as_str().is_none())
            || [
                "result",
                "details",
                "structuredContent",
                "structured_content",
                "destination",
                "ship_id",
                "faction_id",
            ]
            .iter()
            .any(|k| d.get(k).is_some())
        {
            return None;
        }
        for field in ["source", "target", "item_id", "quantity", "items"] {
            if d.get(field).is_some() && d.get(field) != args.get(field) {
                return None;
            }
        }
        macro_rules! valid {
            ($t:ty) => {
                serde_json::from_value::<$t>(d.clone())
                    .ok()
                    .and_then(|value| serde_json::to_value(value).ok())
                    .is_some_and(|canonical| {
                        d.as_object().is_some_and(|fields| {
                            fields.iter().all(|(key, value)| {
                                matches!(key.as_str(), "source" | "target" | "base_id")
                                    || canonical.get(key) == Some(value)
                            })
                        })
                    })
            };
        }
        if d.as_object()?
            .iter()
            .any(|(k, v)| k != "results" && (v.is_object() || v.is_array()))
        {
            return None;
        }
        if args.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "target" | "source" | "quantity" | "item_id" | "items"
            )
        }) {
            return None;
        }
        let action = d.get("action")?.as_str()?;
        if let S::Items { items } = &intent.subject {
            if let [item] = items.as_slice() {
                let mut scalar = self.clone();
                let Action::Transfer(request) = &mut scalar.action.action else {
                    return None;
                };
                request.subject = S::Item {
                    id: item.id.clone(),
                    quantity: Some(item.quantity),
                };
                return scalar.typed_transfer(command, d);
            }
            let lines = args.get("items")?.as_array()?;
            let results = d.get("results")?.as_array()?;
            if !matches!(
                (command, action),
                ("deposit", "bulk_deposit") | ("withdraw", "bulk_withdraw")
            ) || !matches!(endpoint, E::Storage | E::Faction)
                || d["target"] != target
                || !valid!(BulkStorageResponse)
                || d["failed"] != 0
                || d["requested"] != items.len()
                || d["succeeded"] != items.len()
                || items.is_empty()
                || lines.len() != items.len()
                || results.len() != items.len()
                || ["amount", "recipient", "credits_sent", "item_id", "quantity"]
                    .iter()
                    .any(|k| d.get(k).is_some())
            {
                return None;
            }
            let mut seen = std::collections::HashSet::new();
            for item in items {
                let id = serde_json::to_value(&item.id).ok()?;
                if !seen.insert(id.as_str()?.to_owned()) || item.quantity == 0 {
                    return None;
                }
                for list in [lines, results] {
                    let line = list.iter().find(|v| v["item_id"] == id)?;
                    if line["quantity"] != item.quantity
                        || line.as_object()?.keys().any(|k| {
                            !matches!(k.as_str(), "item_id" | "quantity" | "success" | "message")
                        })
                    {
                        return None;
                    }
                }
            }
            return results.iter().all(|r| r["success"] == true).then_some(true);
        }
        let (id, n) = match &intent.subject {
            S::Credits { quantity } => (serde_json::json!("credits"), *quantity),
            S::Item {
                id,
                quantity: Some(n),
            } => (serde_json::to_value(id).ok()?, *n),
            _ => return None,
        };
        if n == 0
            || args["quantity"] != n
            || args["item_id"] != id
            || args.get("items").is_some()
            || d.get("results").is_some()
        {
            return None;
        }
        let credits = matches!(intent.subject, S::Credits { .. });
        if credits != (id == "credits") {
            return None;
        }
        if matches!(endpoint, E::Player(_)) {
            return (action == "send_gift"
                && command == "deposit"
                && valid!(SendGiftResponse)
                && d["recipient"] == target
                && d["base_id"] == self.base_id.as_ref()?.as_str()
                && d["source"] == "cargo"
                && d.get("amount").is_none()
                && if credits {
                    d["credits_sent"] == n
                        && d.get("item_id").is_none()
                        && d.get("quantity").is_none()
                } else {
                    d["item_id"] == id && d["quantity"] == n && d.get("credits_sent").is_none()
                })
            .then_some(true);
        }
        if d.get("recipient").is_some()
            || d.get("credits_sent").is_some()
            || d.get("amount").is_some() != credits
        {
            return None;
        }
        match (command, target, credits, action) {
            ("deposit", "faction", true, "faction_deposit_credits") => {
                d["amount"] == n && valid!(FactionDepositCreditsResponse)
            }
            ("withdraw", "faction", true, "faction_withdraw_credits") => {
                d["amount"] == n && valid!(FactionWithdrawCreditsResponse)
            }
            ("deposit", "self", false, "deposit_items") => valid!(DepositItemsResponse),
            ("withdraw", "self", false, "withdraw_items") => valid!(WithdrawItemsResponse),
            ("deposit", "faction", false, "faction_deposit_items") => {
                valid!(FactionDepositItemsResponse)
            }
            ("withdraw", "faction", false, "faction_withdraw_items") => {
                valid!(FactionWithdrawItemsResponse)
            }
            _ => false,
        }
        .then_some(true)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedRuntimeSession {
    #[serde(default)]
    pub(super) script_key: Option<(String, String, prayer_actions::RunId)>,
    #[serde(default)]
    pub(super) dispatch: Option<Dispatch>,
    #[serde(default)]
    pub(super) hold: Option<Dispatch>,
    // An imported, unacknowledged write may predate typed dispatch records.
    // Preserve it opaquely until the exact effect has been reconciled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending_write: Option<serde_json::Value>,

    pub id: Uuid,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub created_utc: DateTime<Utc>,
    pub last_updated_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<PersistedExecutionRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_execution: Option<ScriptExecutionDto>,
    #[serde(default)]
    pub current_control_input: Option<String>,
    #[serde(default)]
    pub status_lines: Vec<String>,
    #[serde(default)]
    pub spacemolt_account_selector: Option<String>,
    #[serde(default)]
    pub spacemolt_base_url: Option<String>,
}

pub fn prayerrs_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("prayerrs")
}

pub fn knowledge_state_path() -> PathBuf {
    prayerrs_data_dir().join("knowledge-state.json")
}

pub fn session_state_path() -> PathBuf {
    prayerrs_data_dir().join("runtime-sessions.json")
}

pub fn load_knowledge_state(path: &Path) -> Result<WorldState, io::Error> {
    if !path.exists() {
        return Ok(WorldState::default());
    }
    let data = fs::read(path)?;
    let value: serde_json::Value = serde_json::from_slice(&data).map_err(io::Error::other)?;
    let Some(schema_version) = value
        .get("knowledge_schema_version")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(io::Error::other("missing knowledge_schema_version"));
    };
    let value = match schema_version as u32 {
        KNOWLEDGE_SCHEMA_VERSION => value,
        unsupported => {
            return Err(io::Error::other(format!(
                "unsupported knowledge schema version {unsupported}"
            )))
        }
    };
    let mut persisted: PersistedWorldKnowledgeV4 =
        serde_json::from_value(value).map_err(io::Error::other)?;
    // Managed-order automation used reserved ids. Drop those legacy rows while
    // preserving user-authored virtual market and craft orders.
    persisted
        .state
        .virtual_orders
        .retain(|order| !order.id.starts_with("qm:"));
    persisted
        .state
        .virtual_craft_orders
        .retain(|order| !order.id.starts_with("qmc:"));
    Ok(persisted.state)
}

fn migrate_knowledge_v3_to_v4(
    mut value: serde_json::Value,
) -> Result<serde_json::Value, io::Error> {
    let state = value
        .get_mut("state")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| io::Error::other("knowledge v3 payload is missing state"))?;

    if let Some(sightings) = state
        .get_mut("agent_sightings")
        .and_then(serde_json::Value::as_object_mut)
    {
        for sighting in sightings.values_mut() {
            migrate_agent_sighting(sighting);
        }
    }
    if let Some(systems) = state
        .get_mut("system_agents_by_system")
        .and_then(serde_json::Value::as_object_mut)
    {
        for sightings in systems
            .values_mut()
            .filter_map(serde_json::Value::as_array_mut)
        {
            for sighting in sightings {
                migrate_agent_sighting(sighting);
            }
        }
    }
    if let Some(pois) = state
        .get_mut("wildlife_by_poi")
        .and_then(serde_json::Value::as_object_mut)
    {
        for creature in pois
            .values_mut()
            .filter_map(|snapshot| snapshot.get_mut("creatures"))
            .filter_map(serde_json::Value::as_array_mut)
            .flatten()
        {
            migrate_wildlife_creature(creature);
        }
    }
    if let Some(garages) = state
        .get_mut("faction_garage_by_faction")
        .and_then(serde_json::Value::as_object_mut)
    {
        for ship in garages
            .values_mut()
            .filter_map(|garage| garage.get_mut("ships"))
            .filter_map(serde_json::Value::as_array_mut)
            .flatten()
        {
            migrate_faction_garage_ship(ship);
        }
    }
    if let Some(pois) = state
        .get_mut("salvage_by_poi")
        .and_then(serde_json::Value::as_object_mut)
    {
        for salvage in pois.values_mut() {
            if let Some(lootables) = salvage
                .get_mut("visible_lootables")
                .and_then(serde_json::Value::as_array_mut)
            {
                for lootable in lootables {
                    migrate_lootable(lootable);
                }
            }
            if let Some(by_poi) = salvage
                .get_mut("lootables_by_poi")
                .and_then(serde_json::Value::as_object_mut)
            {
                for lootables in by_poi
                    .values_mut()
                    .filter_map(serde_json::Value::as_array_mut)
                {
                    for lootable in lootables {
                        migrate_lootable(lootable);
                    }
                }
            }
        }
    }
    value["knowledge_schema_version"] = serde_json::Value::from(KNOWLEDGE_SCHEMA_VERSION);
    migrate_embedded_galaxy_catalog(value)
}

fn migrate_embedded_galaxy_catalog(
    mut value: serde_json::Value,
) -> Result<serde_json::Value, io::Error> {
    let state = value
        .get_mut("state")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| io::Error::other("knowledge payload is missing state"))?;
    if state.contains_key("catalog") {
        return Ok(value);
    }
    let galaxy = state
        .get_mut("galaxy")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| io::Error::other("knowledge payload is missing galaxy"))?;
    let mut catalog = serde_json::Map::new();
    for (old, new) in [
        ("catalog_version", "version"),
        ("item_catalog_entries", "items"),
        ("ship_catalog_entries", "ships"),
        ("recipe_catalog_entries", "recipes"),
        ("facility_catalog_entries", "facilities"),
        ("skill_catalog_entries", "skills"),
    ] {
        if let Some(bucket) = galaxy.remove(old) {
            catalog.insert(new.to_string(), bucket);
        }
    }
    for obsolete_ids in [
        "item_ids",
        "ship_ids",
        "recipe_ids",
        "facility_ids",
        "skill_ids",
    ] {
        galaxy.remove(obsolete_ids);
    }
    state.insert("catalog".to_string(), serde_json::Value::Object(catalog));
    Ok(value)
}

fn migrate_agent_sighting(value: &mut serde_json::Value) {
    const CONTACT_FIELDS: &[&str] = &[
        "player_id",
        "username",
        "faction_id",
        "faction_tag",
        "clan_tag",
        "ship_class",
        "ship_name",
        "status_message",
        "primary_color",
        "secondary_color",
        "in_combat",
        "offline",
    ];
    let Some(row) = value.as_object_mut() else {
        return;
    };
    if row.contains_key("contact") {
        return;
    }
    let mut contact = serde_json::Map::new();
    for field in CONTACT_FIELDS {
        if let Some(mut item) = row.remove(*field) {
            if item.as_str().is_some_and(str::is_empty) {
                item = serde_json::Value::Null;
            }
            if !item.is_null() {
                contact.insert((*field).to_string(), item);
            }
        }
    }
    contact
        .entry("in_combat".to_string())
        .or_insert(serde_json::Value::Bool(false));
    row.insert("contact".to_string(), serde_json::Value::Object(contact));
}

fn migrate_wildlife_creature(value: &mut serde_json::Value) {
    const FACT_FIELDS: &[&str] = &[
        "creature_id",
        "species",
        "name",
        "role",
        "hull",
        "max_hull",
        "in_combat",
    ];
    let Some(row) = value.as_object_mut() else {
        return;
    };
    if row.contains_key("creature") {
        return;
    }
    let mut creature = serde_json::Map::new();
    for field in FACT_FIELDS {
        if let Some(item) = row.remove(*field) {
            creature.insert((*field).to_string(), item);
        }
    }
    row.insert("creature".to_string(), serde_json::Value::Object(creature));
}

fn migrate_faction_garage_ship(value: &mut serde_json::Value) {
    const SHIP_FIELDS: &[&str] = &[
        "ship_id",
        "class_id",
        "class_name",
        "custom_name",
        "depositor_id",
        "depositor_name",
        "deposited_tick",
    ];
    let Some(row) = value.as_object_mut() else {
        return;
    };
    if row.contains_key("ship") {
        return;
    }
    let mut ship = serde_json::Map::new();
    for field in SHIP_FIELDS {
        if let Some(mut item) = row.remove(*field) {
            if item.as_str().is_some_and(str::is_empty) {
                item = serde_json::Value::Null;
            }
            if !item.is_null() {
                ship.insert((*field).to_string(), item);
            }
        }
    }
    ship.entry("deposited_tick".to_string())
        .or_insert(serde_json::Value::from(0));
    ship.entry("depositor_id".to_string())
        .or_insert(serde_json::Value::String(String::new()));
    row.insert("ship".to_string(), serde_json::Value::Object(ship));
}

fn migrate_lootable(value: &mut serde_json::Value) {
    let Some(row) = value.as_object_mut() else {
        return;
    };
    let Some(modules) = row
        .get_mut("modules")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for module in modules {
        let Some(module) = module.as_object_mut() else {
            continue;
        };
        if let Some(kind) = module.remove("module_type") {
            module.insert("type".to_string(), kind);
        }
        if module.get("wear").is_none_or(serde_json::Value::is_null) {
            module.insert("wear".to_string(), serde_json::Value::from(0.0));
        }
    }
}

#[cfg(test)]
mod knowledge_schema_tests {
    use super::*;

    fn temporary_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("prayerrs-{label}-{}.json", Uuid::new_v4()))
    }

    #[test]
    fn knowledge_loader_rejects_missing_schema_version() {
        let path = temporary_path("missing-knowledge-schema");
        fs::write(&path, br#"{"state":{}}"#).expect("write stale payload");
        let error = load_knowledge_state(&path).expect_err("missing schema must fail");
        let _ = fs::remove_file(path);
        assert!(error
            .to_string()
            .contains("missing knowledge_schema_version"));
    }

    #[test]
    fn knowledge_loader_rejects_old_schema_version() {
        let path = temporary_path("old-knowledge-schema");
        fs::write(&path, br#"{"knowledge_schema_version":2,"state":{}}"#)
            .expect("write stale payload");
        let error = load_knowledge_state(&path).expect_err("old schema must fail");
        let _ = fs::remove_file(path);
        assert!(error
            .to_string()
            .contains("unsupported knowledge schema version 2"));
    }

    #[test]
    fn canonical_galaxy_and_survey_facts_survive_restart() {
        let path = temporary_path("canonical-galaxy-restart");
        let mut state = WorldState::default();
        let galaxy = Arc::make_mut(&mut state.galaxy);
        galaxy.system_records.insert(
            "sol".into(),
            prayer_state::SystemKnowledge {
                id: "sol".into(),
                name: Some("Sol".into()),
                poi_count: Some(5),
                pois_complete: true,
                last_surveyed_unix: Some(200),
                faint_signatures: vec![serde_json::json!({"kind": "mineral"})],
                wildlife: vec![serde_json::json!({"species": "manta"})],
                bloom_status: Some("active".into()),
                observed_at_unix: 200,
                ..Default::default()
            },
        );
        for index in 0..5 {
            let id = format!("poi-{index}");
            galaxy.poi_records.insert(
                id.clone(),
                prayer_state::PoiKnowledge {
                    id: id.clone(),
                    system_id: "sol".into(),
                    info: prayer_state::PoiInfoData {
                        id: id.clone(),
                        system_id: "sol".into(),
                        name: format!("POI {index}"),
                        ..Default::default()
                    },
                    resources: vec![prayer_state::PoiResourceData {
                        resource_id: "iron".into(),
                        ..Default::default()
                    }],
                    resources_complete: true,
                    last_observed_unix: Some(200),
                    ..Default::default()
                },
            );
        }

        save_knowledge_state(&path, &state).expect("save canonical knowledge");
        let restored = load_knowledge_state(&path).expect("load canonical knowledge");
        let _ = fs::remove_file(path);
        let system = &restored.galaxy.system_records["sol"];
        assert_eq!(system.last_surveyed_unix, Some(200));
        assert_eq!(system.poi_count, Some(5));
        assert_eq!(restored.galaxy.poi_records.len(), 5);
        assert!(restored
            .galaxy
            .poi_records
            .values()
            .all(|poi| !poi.info.name.is_empty() && poi.resources_complete));
    }

    #[test]
    fn knowledge_v3_migration_preserves_sighting_and_wildlife_facts() {
        let mut expected = WorldState::default();
        expected.agent_sightings.insert(
            "player_1".to_string(),
            prayer_state::AgentSightingData {
                contact: spacemolt_lib_rs::schema::NearbyPlayer {
                    player_id: "player_1".to_string(),
                    username: "Scout".to_string(),
                    in_combat: true,
                    ..prayer_state::AgentSightingData::default().contact
                },
                last_seen_system: "sol".to_string(),
                first_seen_unix: 10,
                last_seen_unix: 20,
                times_seen: 2,
            },
        );
        expected.wildlife_by_poi.insert(
            "asteroid_1".to_string(),
            prayer_state::WildlifePoiSnapshotData {
                system_id: "sol".to_string(),
                poi_id: "asteroid_1".to_string(),
                creature_count: 1,
                observed_at_unix: 20,
                creatures: vec![prayer_state::WildlifeCreatureData {
                    creature: spacemolt_lib_rs::schema::CreatureInfo {
                        brand_faction: None,
                        brand_ranch: None,
                        branded: None,
                        creature_id: "creature_1".to_string(),
                        hull: 8,
                        in_combat: false,
                        max_hull: 10,
                        name: "Drifter".to_string(),
                        role: "grazer".to_string(),
                        species: "void_manta".to_string(),
                    },
                    system_id: "sol".to_string(),
                    poi_id: "asteroid_1".to_string(),
                    observed_at_unix: 20,
                }],
            },
        );
        Arc::make_mut(&mut expected.catalog).version = Some("0.377.0".to_string());

        let mut legacy = serde_json::to_value(PersistedWorldKnowledgeV4 {
            knowledge_schema_version: 3,
            state: expected.clone(),
        })
        .expect("serialize canonical fixture");
        let state = legacy["state"].as_object_mut().expect("state object");
        let old_catalog = state
            .remove("catalog")
            .and_then(|value| value.as_object().cloned())
            .expect("catalog object");
        let galaxy = state["galaxy"].as_object_mut().expect("galaxy object");
        for (new, old) in [
            ("version", "catalog_version"),
            ("items", "item_catalog_entries"),
            ("ships", "ship_catalog_entries"),
            ("recipes", "recipe_catalog_entries"),
            ("facilities", "facility_catalog_entries"),
            ("skills", "skill_catalog_entries"),
        ] {
            galaxy.insert(
                old.to_string(),
                old_catalog
                    .get(new)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            );
        }
        let sighting = state["agent_sightings"]["player_1"]
            .as_object_mut()
            .expect("sighting object");
        let contact = sighting
            .remove("contact")
            .and_then(|value| value.as_object().cloned())
            .expect("contact object");
        sighting.extend(contact);
        let creature = state["wildlife_by_poi"]["asteroid_1"]["creatures"][0]
            .as_object_mut()
            .expect("creature observation");
        let facts = creature
            .remove("creature")
            .and_then(|value| value.as_object().cloned())
            .expect("creature facts");
        creature.extend(facts);

        let migrated = migrate_knowledge_v3_to_v4(legacy).expect("migrate v3 fixture");
        let restored: PersistedWorldKnowledgeV4 =
            serde_json::from_value(migrated).expect("deserialize migrated fixture");
        assert_eq!(restored.knowledge_schema_version, KNOWLEDGE_SCHEMA_VERSION);
        assert_eq!(restored.state.agent_sightings, expected.agent_sightings);
        assert_eq!(restored.state.wildlife_by_poi, expected.wildlife_by_poi);
        assert_eq!(restored.state.catalog, expected.catalog);
    }
}

pub fn load_runtime_sessions(path: &Path) -> Result<Vec<PersistedRuntimeSession>, io::Error> {
    let mut records = HashMap::new();
    for record in load_legacy(path)? {
        if records.insert(record.id, record).is_some() {
            return Err(io::Error::other("duplicate session"));
        }
    }
    let root = path.with_extension("lanes");
    if root.try_exists()? {
        for file in fs::read_dir(root)? {
            let file = file?.path();
            if file.extension() != Some(std::ffi::OsStr::new("json")) {
                continue;
            }
            let record: PersistedRuntimeSession = serde_json::from_slice(&fs::read(&file)?)?;
            if file.file_stem() != Some(std::ffi::OsStr::new(&record.id.to_string())) {
                return Err(io::Error::other("session identity mismatch"));
            }
            if let Some(old) = records.insert(record.id, record.clone()) {
                if old.bot_id.is_some() && old.bot_id != record.bot_id {
                    return Err(io::Error::other("conflicting bot identity"));
                }
            }
        }
    }
    let mut records: Vec<_> = records.into_values().collect();
    records.sort_by_key(|record| record.created_utc);
    Ok(records)
}

fn load_legacy(path: &Path) -> io::Result<Vec<PersistedRuntimeSession>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let data = fs::read(path)?;
    if data.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_slice(&data).map_err(io::Error::other)?;
    parse_runtime_sessions_value(value)
}

pub fn parse_runtime_sessions_value(
    value: serde_json::Value,
) -> Result<Vec<PersistedRuntimeSession>, io::Error> {
    let Some(schema_version) = value
        .get("session_schema_version")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(io::Error::other("missing session_schema_version"));
    };
    match schema_version as u32 {
        SESSION_SCHEMA_VERSION => {
            let persisted: PersistedRuntimeSessionsV1 =
                serde_json::from_value(value).map_err(io::Error::other)?;
            Ok(persisted.sessions)
        }
        unsupported => Err(io::Error::other(format!(
            "unsupported session schema version {unsupported}"
        ))),
    }
}

pub struct FileLockGuard {
    lock_path: PathBuf,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

pub fn acquire_file_lock(path: &Path) -> Result<FileLockGuard, io::Error> {
    let lock_path = path.with_extension("lock");
    let started = Instant::now();
    loop {
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&lock_path)
        {
            Ok(_) => return Ok(FileLockGuard { lock_path }),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if let Ok(metadata) = fs::metadata(&lock_path) {
                    if let Ok(modified) = metadata.modified() {
                        if modified
                            .elapsed()
                            .map(|elapsed| elapsed.as_secs() >= FILE_LOCK_STALE_SECS)
                            .unwrap_or(false)
                        {
                            let _ = fs::remove_file(&lock_path);
                            continue;
                        }
                    }
                }
                if started.elapsed() >= Duration::from_millis(FILE_LOCK_TIMEOUT_MS) {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        format!(
                            "timed out acquiring lock file {}",
                            lock_path.as_path().display()
                        ),
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn save_knowledge_state(path: &Path, state: &WorldState) -> Result<(), io::Error> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let _guard = acquire_file_lock(path)?;
    let payload = PersistedWorldKnowledgeRef {
        knowledge_schema_version: KNOWLEDGE_SCHEMA_VERSION,
        state,
    };
    let tmp = path.with_extension("tmp");
    {
        let file = fs::File::create(&tmp)?;
        let mut writer = io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, &payload).map_err(io::Error::other)?;
        io::Write::flush(&mut writer)?;
    }
    fs::rename(tmp, path)?;
    Ok(())
}

// The lane head is replaced atomically. Receipts are immutable and addressed
// independently, so an admission never rewrites another pilot or its history.
fn durable_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let write = || sync_checkpoint(path, bytes);
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(write)
    } else {
        write()
    }
}
fn sync_checkpoint(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if path.file_name().is_some_and(|v| v == "delayed-sync.json") {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let parent = path.parent().unwrap();
    if !parent.try_exists()? {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        fs::File::open(
            parent
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?
        .sync_all()?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn checkpoint_error(error: impl std::fmt::Display) -> SdkError {
    SdkError::InvalidRuntimeState(format!("session checkpoint failed: {error}"))
}

pub(super) type SessionMap = Arc<RwLock<HashMap<Uuid, Arc<Mutex<SessionHandle>>>>>;

// Guards can outlive their caller. Share the same writer with their exit path
// so an older snapshot cannot overwrite a terminal checkpoint.
pub(super) struct SessionStore {
    pub(super) sessions: SessionMap,
    pub(super) session_state_path: PathBuf,
    pub(super) persistence_telemetry: Arc<PersistenceTelemetry>,
    #[cfg(test)]
    pub(super) writer: Mutex<()>,
}

impl SessionStore {
    async fn records(&self, except: Option<Uuid>) -> Vec<PersistedRuntimeSession> {
        let entries: Vec<(Uuid, Arc<Mutex<SessionHandle>>)> = self
            .sessions
            .read()
            .iter()
            .filter(|(id, _)| Some(**id) != except)
            .map(|(id, session)| (*id, session.clone()))
            .collect();
        let mut out = Vec::with_capacity(entries.len());
        for (id, session) in entries {
            let session = session.lock().await;
            match Self::record(id, &session) {
                Ok(record) => out.push(record),
                Err(error) => {
                    warn!(session_id = %id, %error, "skipping session with invalid execution checkpoint")
                }
            }
        }
        out
    }

    fn record(id: Uuid, session: &SessionHandle) -> Result<PersistedRuntimeSession, SdkError> {
        Ok(PersistedRuntimeSession {
            script_key: session.script_key.clone(),
            dispatch: session.dispatch.clone(),
            hold: session.hold.clone(),
            pending_write: session.pending_write.clone(),

            id,
            label: session.label.clone(),
            bot_id: session.bot_id.as_ref().map(ToString::to_string),
            created_utc: session.created_utc,
            last_updated_utc: session.last_updated_utc,
            execution: Some(session.engine.execution_checkpoint()?),
            script_execution: session.script_execution.clone(),
            current_control_input: session.current_control_input.clone(),
            status_lines: session.status_lines.clone(),
            spacemolt_account_selector: session.spacemolt_account_selector.clone(),
            spacemolt_base_url: session.spacemolt_base_url.clone(),
        })
    }

    fn archive_path(&self, id: Uuid, kind: &str, key: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        self.session_state_path
            .with_extension("receipts")
            .join(format!("{id}-{kind}-{:x}.json", Sha256::digest(key)))
    }
    pub(super) fn read<T: serde::de::DeserializeOwned>(
        &self,
        id: Uuid,
        kind: &str,
        key: &str,
    ) -> Result<Option<T>, SdkError> {
        match fs::read(self.archive_path(id, kind, key)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(checkpoint_error),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(checkpoint_error(e)),
        }
    }
    pub(super) fn archive(
        &self,
        id: Uuid,
        kind: &str,
        key: &str,
        value: &impl serde::Serialize,
    ) -> Result<(), SdkError> {
        let path = self.archive_path(id, kind, key);
        let bytes = serde_json::to_vec(value).map_err(checkpoint_error)?;
        if path.try_exists().map_err(checkpoint_error)? {
            let old: serde_json::Value = self
                .read(id, kind, key)?
                .ok_or_else(|| checkpoint_error("missing receipt"))?;
            if old != serde_json::to_value(value).map_err(checkpoint_error)? {
                return Err(checkpoint_error("conflicting immutable receipt"));
            }
            return Ok(());
        }
        durable_write(&path, &bytes).map_err(checkpoint_error)
    }
    // Caller holds this session's mutex through publication, including terminal
    // transitions. Never acquire a second session or the fleet writer here.
    pub(super) fn commit(&self, id: Uuid, session: &SessionHandle) -> Result<(), SdkError> {
        let value = Self::record(id, session)?;
        let bytes = serde_json::to_vec(&value).map_err(checkpoint_error)?;
        let path = self
            .session_state_path
            .with_extension("lanes")
            .join(format!("{id}.json"));
        durable_write(&path, &bytes).map_err(checkpoint_error)
    }
    pub(super) async fn fence(
        &self,
        id: Uuid,
        claim: &Option<prayer_scheduler::QueueClaim>,
        operation: &str,
        arguments: Option<serde_json::Value>,
        facility: bool,
    ) -> Result<Option<Uuid>, SdkError> {
        let handle = self
            .sessions
            .read()
            .get(&id)
            .cloned()
            .ok_or(SdkError::SessionNotFound)?;
        let mut session = handle.lock().await;
        if &session.engine.normal_lane_claim() != claim {
            return Ok(None);
        }
        self.reconcile(id, &mut session)?;
        if session.hold.is_some() || session.pending_write.is_some() {
            return Err(checkpoint_error("unresolved effect on this account"));
        }
        let snapshot = session.engine.scheduler_snapshot();
        let interrupt = snapshot.interrupt.is_some();
        let action = snapshot
            .interrupt
            .or(snapshot.running)
            .ok_or_else(|| checkpoint_error("no active action"))?
            .envelope;
        if facility
            && !claim
                .as_ref()
                .is_some_and(|c| session.engine.begin_facility_dispatch(c))
        {
            return Ok(None);
        }
        let request_id = Uuid::new_v4();
        let index = claim
            .as_ref()
            .and_then(|c| session.engine.action_run(&queue_owner_run_id(&c.owner)))
            .and_then(|r| r.actions.iter().position(|a| a == &action));
        session.dispatch = Some(Dispatch {
            index,
            request_id,
            claim: claim.clone(),
            action,
            base_id: session.actor.observed.location.docked_at.clone(),
            player_id: session.bot_id.as_ref().map(ToString::to_string),
            ship_id: session
                .spacemolt_account
                .as_ref()
                .and_then(|a| a.ship()?.id),
            operation: operation.into(),
            arguments,
            started: Utc::now(),
            interrupt,
        });
        if let Err(error) = self.commit(id, &session) {
            session.dispatch = None;
            return Err(error);
        }
        Ok(Some(request_id))
    }

    pub(super) fn track(self: &Arc<Self>, id: Uuid, account: &Account, request: Uuid) -> Account {
        let store = Arc::downgrade(self);
        account.tracked_mutation(request, move |frame| {
            if let Some(store) = store.upgrade() {
                if let Err(error) = store.archive(id, "wire", &request.to_string(), frame) {
                    warn!(%id,%error,"cannot persist native receipt");
                } else if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move {
                        let handle = store.sessions.read().get(&id).cloned();
                        if let Some(handle) = handle {
                            let mut session = handle.lock().await;
                            if session
                                .hold
                                .as_ref()
                                .is_some_and(|e| e.request_id == request)
                            {
                                if let Err(err) = store.reconcile(id, &mut session) {
                                    warn!(%id,%err,"receipt remains held")
                                }
                            }
                        }
                    });
                }
            }
        })
    }

    pub(super) fn proof(
        &self,
        id: Uuid,
        effect: &Dispatch,
    ) -> Result<Option<spacemolt_lib_rs::protocol::RawFrame>, SdkError> {
        let frame: Option<spacemolt_lib_rs::protocol::RawFrame> =
            self.read(id, "wire", &effect.request_id.to_string())?;
        if let Some(value) = &frame {
            if value.request_id != Some(effect.request_id.to_string()) {
                return Err(checkpoint_error("receipt identity mismatch"));
            }
        }
        Ok(frame)
    }

    pub(super) fn quarantine(&self, id: Uuid, session: &mut SessionHandle) -> Result<(), SdkError> {
        if let Some(effect) = session.dispatch.take() {
            session.hold = Some(effect.clone());
            if let Some(claim) = &effect.claim {
                self.archive(
                    id,
                    "uncertain",
                    &queue_owner_run_id(&claim.owner).0,
                    &effect,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn reconcile(&self, id: Uuid, session: &mut SessionHandle) -> Result<(), SdkError> {
        let Some(effect) = session.hold.clone() else {
            return Ok(());
        };
        let Some(claim) = effect.claim.as_ref() else {
            return Ok(());
        };
        let run = queue_owner_run_id(&claim.owner);
        if let Some(marker) = &session.pending_write {
            // Older markers carry no request ID. Require both the complete
            // command and its separately journaled dispatch before retiring one.
            let expected =
                serde_json::json!({"action": effect.operation, "payload": effect.arguments});
            if marker != &expected
                || session.dispatch.is_some()
                || effect.player_id.is_none()
                || effect.player_id != session.bot_id.as_ref().map(ToString::to_string)
                || effect.index.is_none_or(|index| {
                    session.engine.action_run(&run)
                        .is_none_or(|r| r.actions.get(index) != Some(&effect.action))
                })
                || self.read::<serde_json::Value>(id, "uncertain", &run.0)?
                    != Some(serde_json::to_value(&effect).map_err(checkpoint_error)?)
            {
                return Ok(());
            }
        }
        let Some(frame) = self.proof(id, &effect)? else {
            return Ok(());
        };
        if effect.interrupt {
            return Ok(());
        }
        let Some(success) = effect.transfer_proof(&frame).or_else(|| {
            let index = effect.index?;
            let current = session.engine.action_run(&run)?;
            if current.actions.get(index) != Some(&effect.action) || session.dispatch.is_some() {
                return None;
            }
            if effect.action.action.is_shipment() {
                if current.actions.len() != 1 {
                    return None;
                }
                return effect.shipment_proof(session.bot_id.as_ref(), &frame);
            }
            self.native_storage_receipt(&effect, session.bot_id.as_ref(), &frame)
        }) else {
            return Ok(());
        };
        let before = session.engine.execution_checkpoint()?;
        if success {
            if !session
                .engine
                .reconcile_final_receipt(&run, &effect.action)?
                && !(frame
                    .payload
                    .as_ref()
                    .is_some_and(|p| p["command"] == "storage")
                    && super::storage_receipts::stopped_transfer_prefix(session, &effect, &run))
            {
                return Ok(());
            }
        } else {
            let Some(current) = session.engine.action_run(&run) else {
                return Ok(());
            };
            if current.outcome.is_none() {
                session
                    .engine
                    .fail_action_run(if effect.action.action.is_shipment() {
                        "Shipment refused by upstream".into()
                    } else {
                        "Transfer refused by upstream".into()
                    })?;
            }
        }
        if let Err(error) = self.archive(
            id,
            if success { "confirmed" } else { "refused" },
            &run.0,
            &effect,
        ) {
            session.engine.restore_execution_checkpoint(before)?;
            return Err(error);
        }
        session.hold = None;
        let marker = session.pending_write.take();
        if let Err(err) = self.commit(id, session) {
            session.pending_write = marker;
            session.hold = Some(effect);
            session.engine.restore_execution_checkpoint(before)?;
            return Err(err);
        }
        Ok(())
    }

    pub(super) async fn checkpoint_script_exit(
        &self,
        id: Uuid,
        handle: &Arc<Mutex<SessionHandle>>,
        finish: impl FnOnce(&mut SessionHandle) -> Result<bool, SdkError>,
    ) -> Result<(), SdkError> {
        #[cfg(test)]
        let _writer = self.writer.lock().await;
        let mut session = handle.lock().await;
        if !self
            .sessions
            .read()
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, handle))
        {
            return Ok(());
        }
        if finish(&mut session)? {
            self.quarantine(id, &mut session)?;
            self.commit(id, &session)?;
        }
        Ok(())
    }
}

impl RuntimeService {
    pub(crate) async fn progress(
        &self,
        id: Uuid,
        run: &prayer_actions::RunId,
        reason: crate::ReceiptReason,
    ) -> Result<crate::RunProgress, SdkError> {
        let handle = self.get_session(id).await?;
        let session = handle.lock().await;
        let matches = |e: &&Dispatch| {
            e.claim
                .as_ref()
                .is_some_and(|c| queue_owner_run_id(&c.owner) == *run)
        };
        let hold = session.hold.as_ref().filter(matches);
        let confirmed: Option<Dispatch> = self.session_store.read(id, "confirmed", &run.0)?;
        let refused: Option<Dispatch> = self.session_store.read(id, "refused", &run.0)?;
        let unknown: Option<Dispatch> = self.session_store.read(id, "uncertain", &run.0)?;
        let mut progress = crate::RunProgress::new(
            if hold.is_some()
                || (session.pending_write.is_some() && session.engine.action_run(run).is_some())
                || (unknown.is_some() && confirmed.is_none() && refused.is_none())
            {
                crate::ReceiptReason::UnknownEffect
            } else {
                reason
            },
        );
        if progress.reason == crate::ReceiptReason::Rejected && hold.is_none()
            && unknown.is_none() && session.pending_write.is_none()
        {
            use prayer_runtime::execution::{ActionBatchOutcome, LocalBuyStop, PersistedActionRun};
            let saved = match session.engine.action_run(run) {
                Some(active) => Some(active),
                None => self.session_store.read::<PersistedActionRun>(id, "action", &run.0)?,
            };
            if let Some(PersistedActionRun {
                run_id, actions, local_buy_stop: Some(stop),
                outcome: Some(ActionBatchOutcome::Failed { action_index, .. }), ..
            }) = saved {
                if let Some(step) = actions.get(action_index).filter(|a|
                    run_id == *run && matches!(a.action, prayer_actions::Action::Buy(_))
                ) {
                    progress.reason = match stop {
                        LocalBuyStop::EmptyBook => crate::ReceiptReason::EmptyBook,
                        LocalBuyStop::NoMatchingAsk => crate::ReceiptReason::NoMatchingAsk,
                    };
                    progress.action_id = Some(step.id.0.clone());
                    progress.action_index = Some(action_index);
                    return Ok(progress);
                }
            }
        }
        let last: Option<Dispatch> = self.session_store.read(id, "last", &run.0)?;
        if let Some(effect) = hold
            .or(confirmed.as_ref())
            .or(refused.as_ref())
            .or(unknown.as_ref())
            .or(session.dispatch.as_ref().filter(matches))
            .or(last.as_ref())
        {
            progress.action_id = Some(effect.action.id.0.clone());
            progress.action_index = effect.index;
            progress.operation = Some(effect.operation.clone());
            progress.request_id = Some(effect.request_id);
            progress.interrupt = effect.interrupt;
            if let prayer_actions::Action::Transfer(intent)
                | prayer_actions::Action::TransferAt { transfer: intent, .. } = &effect.action.action
            {
                progress.transfer = Some(intent.clone());
            }
            if hold.is_some() && session.pending_write.is_some() {
                // The marker is still unresolved even if a wire row exists.
                return Ok(progress);
            }
            if let Some(frame) = self.session_store.proof(id, effect)? {
                progress.native_success = effect.transfer_proof(&frame).or_else(|| {
                    self.session_store.native_storage_receipt(
                        effect,
                        session.bot_id.as_ref(),
                        &frame,
                    )
                });
                if effect.action.action.is_shipment() {
                    progress.native_success = effect.shipment_proof(session.bot_id.as_ref(), &frame);
                    if progress.native_success == Some(true) {
                        progress.shipment_details = frame.payload.as_ref()
                            .and_then(|p| p.pointer("/result/details")).cloned();
                    }
                }
                if progress.native_success == Some(false)
                    && progress.reason == crate::ReceiptReason::Rejected
                {
                    progress.reason = crate::ReceiptReason::Refused;
                }
                if let Some(payload) = frame.payload {
                    progress.tick = payload.get("tick").and_then(|v| v.as_u64());
                    progress.upstream_code = payload
                        .get("code")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                }
            }
        }
        Ok(progress)
    }
    pub async fn persisted_session_records(&self) -> Vec<PersistedRuntimeSession> {
        let mut records = self.session_store.records(None).await;
        records.sort_by_key(|record| record.created_utc);
        records
    }

    pub(super) async fn persist_required(&self, id: Uuid) -> Result<(), SdkError> {
        let handle = self.get_session(id).await?;
        let session = handle.lock().await;
        self.session_store.commit(id, &session)
    }
    pub async fn persist_sessions(&self, context: &'static str) -> Result<(), SdkError> {
        let mut result = Ok(());
        let ids: Vec<_> = self.sessions.read().keys().copied().collect();
        for id in ids {
            if let Err(err) = self.persist_required(id).await {
                self.session_store
                    .persistence_telemetry
                    .save_failures
                    .fetch_add(1, Ordering::Relaxed);
                warn!(%id,%err,context,"session checkpoint failed");
                result = Err(err);
            }
        }
        result
    }

    /// Restore persisted runtime sessions and kick non-halted scripts once.
    pub async fn restore_persisted_sessions_on_startup(self: Arc<Self>) -> Result<(), SdkError> {
        let records = match load_runtime_sessions(&self.session_state_path) {
            Ok(records) => records,
            Err(err) => {
                let failures = self
                    .persistence_telemetry
                    .load_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                warn!(
                    path = %self.session_state_path.display(),
                    failures,
                    error = %err,
                    "failed to load runtime session store"
                );
                return Err(SdkError::InvalidRuntimeState(err.to_string()));
            }
        };

        let mut startup_runs = Vec::new();
        if records.is_empty() {
            info!(
                path = %self.session_state_path.display(),
                "startup session hydration: no persisted runtime sessions"
            );
        } else {
            info!(
                path = %self.session_state_path.display(),
                count = records.len(),
                "startup session hydration: loaded persisted runtime sessions"
            );

            for record in records {
                if self.sessions.read().contains_key(&record.id) {
                    info!(
                        id = %record.id,
                        label = %record.label,
                        "startup session hydration: skipping already-loaded session"
                    );
                    continue;
                }
                info!(
                    id = %record.id,
                    label = %record.label,
                    has_spacemolt_account_selector = record.spacemolt_account_selector.is_some()
                        && record.spacemolt_base_url.is_some(),
                    has_control_input = record.current_control_input.is_some(),
                    status_lines = record.status_lines.len(),
                    "startup session hydration: hydrating persisted session"
                );

                match self.restore_persisted_session(record).await {
                    Ok(Some(id)) => {
                        info!(%id, "startup session hydration: restored automation awaiting live account reconciliation");
                        startup_runs.push(id);
                    }
                    Ok(None) => {
                        info!(
                            "startup session hydration: persisted session skipped during restore"
                        );
                    }
                    Err(err) => return Err(err),
                }
            }
        }

        if !self.options.local_auth_bypass {
            match Arc::clone(&self)
                .connect_owned_spacemolt_accounts_on_startup()
                .await
            {
                Ok(()) => Arc::clone(&self).spawn_canonical_data_hydration(),
                Err(err) => {
                    warn!(error = %err, "startup owned account reconciliation failed");
                    let service = Arc::clone(&self);
                    self.spawn_background(async move {
                        let mut attempt = 1u64;
                        loop {
                            if service.is_shutting_down() {
                                break;
                            }
                            let delay = std::time::Duration::from_secs(30.min(attempt * 10));
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => {}
                                _ = service.shutdown_requested() => break,
                            }
                            if service.is_shutting_down() {
                                break;
                            }
                            info!(attempt, ?delay, "retrying owned account reconciliation");
                            match Arc::clone(&service)
                                .connect_owned_spacemolt_accounts_on_startup()
                                .await
                            {
                                Ok(()) => {
                                    info!(attempt, "owned account reconciliation retry succeeded");
                                    Arc::clone(&service).spawn_canonical_data_hydration();
                                    break;
                                }
                                Err(err) => {
                                    warn!(attempt, error = %err, "owned account reconciliation retry failed");
                                    attempt = attempt.saturating_add(1);
                                }
                            }
                        }
                    });
                }
            }
        } else {
            // Local-auth test hosts have no SpaceMolt account, so catalog hydration
            // can proceed while authenticated v2 map hydration reports unavailable.
            Arc::clone(&self).spawn_canonical_data_hydration();
        }

        for id in startup_runs {
            self.resume_attached_runner(id).await?;
        }

        let _ = self.persist_sessions("after startup account reconciliation")
            .await;

        info!("startup session hydration: complete");
        Ok(())
    }

    pub(super) async fn resume_attached_runner(
        self: &Arc<Self>,
        id: Uuid,
    ) -> Result<bool, SdkError> {
        let handle = self.get_session(id).await?;
        let _guard = self.admission_guard(id).await?;
        let (expected, account, arrival) = {
            let s = handle.lock().await;
            let Some(expected) = s.restored_runner.clone() else {
                return Ok(false);
            };
            let arrival = self.session_store.arrived_jump(id, &s);
            if self.is_shutting_down()
                || s.dispatch.is_some()
                || s.pending_write.is_some()
                || (s.hold.is_some() && arrival.is_none())
                || self.active_script_runs.lock().contains_key(&id)
                || ((!self.options.local_auth_bypass || arrival.is_some())
                    && !s.spacemolt_account.as_ref().is_some_and(Account::ready))
                || serde_json::to_value(s.engine.execution_checkpoint()?).map_err(checkpoint_error)?
                    != expected
            {
                return Ok(false);
            }
            (expected, s.spacemolt_account.clone(), arrival)
        };
        if let Some(step) = &arrival {
            let Some(account) = &account else { return Ok(false) };
            let Ok(Ok(reply)) = tokio::time::timeout(
                Duration::from_secs(15),
                account.commands().spacemolt().get_status(),
            ).await else { return Ok(false) };
            if !reply.into_typed().is_ok_and(|status| step.observed(&status)) {
                return Ok(false);
            }
        }
        if !self.clone().prepare_restored_session_for_resume(id).await {
            return Ok(false);
        }
        let mut s = handle.lock().await;
        if self.is_shutting_down()
            || s.restored_runner.as_ref() != Some(&expected)
            || s.dispatch.is_some()
            || s.pending_write.is_some()
            || s.hold.is_some() != arrival.is_some()
            || self.session_store.arrived_jump(id, &s) != arrival
            || self.active_script_runs.lock().contains_key(&id)
            || account.as_ref().is_some_and(|a| !a.ready()
                || !s.spacemolt_account.as_ref().is_some_and(|b| a.same_handle(b)))
            || serde_json::to_value(s.engine.execution_checkpoint()?).map_err(checkpoint_error)?
                != expected
        {
            return Ok(false);
        }
        if let Some(step) = arrival {
            if !step.projected(&s) {
                return Ok(false);
            }
            self.session_store.finish_jump(id, &mut s, &step)?;
        }
        let origin = if s.engine.has_unfinished_action_run() {
            "sdk action restore"
        } else {
            "startup restore"
        };
        let guard = self.begin_script_run_locked(id, origin, &handle, &mut s)?;
        s.restored_runner = None;
        drop(s);
        self.spawn_registered_runner(id, origin, guard);
        Ok(true)
    }

    pub async fn connect_owned_spacemolt_accounts_on_startup(
        self: Arc<Self>,
    ) -> Result<(), SdkError> {
        let base_url = self.spacemolt_base_url.clone();
        let client = Arc::clone(&self.spacemolt_client);
        let (account_tx, mut account_rx) = tokio::sync::mpsc::unbounded_channel();
        // connect_owned returns the successful subset even if every individual
        // socket failed. Retry missing identities without reattaching healthy ones.
        let handles = self.sessions.read().values().cloned().collect::<Vec<_>>();
        let mut attached_ids = HashSet::new();
        for handle in handles {
            let session = handle.lock().await;
            if session.restored_runner.is_none()
                && session
                    .spacemolt_account
                    .as_ref()
                    .is_some_and(Account::ready)
            {
                if let Some(bot) = &session.bot_id {
                    attached_ids.insert(bot.as_str().to_owned());
                }
            }
        }
        let expected = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let selected = expected.clone();
        let connect = client.connect_owned(
            ConnectOwnedOptions::new(move |player| {
                if attached_ids.contains(&player.id) {
                    return false;
                }
                selected.fetch_add(1, Ordering::Relaxed);
                true
            })
            .on_connect(move |account| {
                let _ = account_tx.send(account);
            }),
        );
        let install = async {
            let mut created = 0;
            let mut attached = 0;
            let mut canonical_hydration_started = false;
            let mut refreshes = tokio::task::JoinSet::new();
            let refresh_limit = Arc::new(tokio::sync::Semaphore::new(3));
            let mut refresh_queued = HashSet::new();
            while let Some(account) = account_rx.recv().await {
                let (newly_created, installed) = self
                    .attach_connected_owned_spacemolt_accounts(vec![account], base_url.clone())
                    .await?;
                created += newly_created;
                attached += installed.len();
                if !canonical_hydration_started {
                    canonical_hydration_started = true;
                    Arc::clone(&self).spawn_canonical_data_hydration();
                }
                for id in installed {
                    if !refresh_queued.insert(id) {
                        continue;
                    }
                    let service = Arc::clone(&self);
                    let refresh_limit = Arc::clone(&refresh_limit);
                    refreshes.spawn(async move {
                        let _permit = refresh_limit.acquire_owned().await.expect("semaphore open");
                        let result = service.refresh_state(id).await;
                        if let Err(e) = service.resume_attached_runner(id).await {
                            return (id, Err(e));
                        }
                        (id, result)
                    });
                }
                info!(
                    created,
                    attached,
                    refresh_queued = refresh_queued.len(),
                    "startup owned account connect: progress"
                );
            }
            let refresh_total = refresh_queued.len();
            let mut refreshed = 0;
            let mut failed = 0;
            while let Some(result) = refreshes.join_next().await {
                match result {
                    Ok((_id, Ok(_state))) => refreshed += 1,
                    Ok((id, Err(err))) => {
                        failed += 1;
                        warn!(%id, error = %err, "startup owned account connect: state refresh failed");
                    }
                    Err(err) => {
                        failed += 1;
                        warn!(error = %err, "startup owned account connect: refresh task failed");
                    }
                }
                info!(
                    attached,
                    refreshed,
                    failed,
                    remaining = refresh_total.saturating_sub(refreshed + failed),
                    "startup owned account refresh: progress"
                );
            }
            Ok::<_, SdkError>((created, attached))
        };
        let (connected, installed) = tokio::join!(connect, install);
        let accounts = connected.map_err(SdkError::from)?;
        let (created, attached) = installed?;
        if attached != expected.load(Ordering::Relaxed)
            || accounts.iter().any(|account| !account.ready())
        {
            return Err(SdkError::InvalidRuntimeState(
                "owned account attachment incomplete".into(),
            ));
        }
        info!(
            created,
            "startup owned account connect: runtime sessions installed"
        );
        Ok(())
    }

    pub async fn prepare_restored_session_for_resume(self: Arc<Self>, id: Uuid) -> bool {
        info!(%id, "startup session hydration: refreshing restored session state");
        if let Err(err) = self.refresh_state(id).await {
            warn!(%id, error = %err, "startup restored session refresh failed");
            return false;
        } else {
            info!(
                id = %id,
                "startup session hydration: state refresh complete"
            );
        }
        if let Err(err) = self.reanalyze_restored_script_with_actor_world(id).await {
            warn!(%id, error = %err, "startup restored script reanalysis failed");
            return false;
        }
        true
    }
}

impl RuntimeService {
    pub(crate) fn validate_journals(&self) -> io::Result<()> {
        let path = &self.options.session_state_path;
        if path.try_exists()? && fs::read(path)?.iter().all(u8::is_ascii_whitespace) {
            return Err(io::Error::other("empty session store"));
        }
        load_runtime_sessions(path)?;
        for extension in ["lanes", "receipts"] {
            let dir = path.with_extension(extension);
            fs::create_dir_all(&dir)?;
            let probe = dir.join(format!("{}.tmp", Uuid::new_v4()));
            fs::File::create_new(&probe)?;
            fs::remove_file(probe)?;
            for entry in fs::read_dir(dir)? {
                let file = entry?.path();
                if file.extension().is_some_and(|v| v == "tmp") {
                    continue;
                }
                if file.extension().is_none_or(|v| v != "json") {
                    return Err(io::Error::other("unexpected journal file"));
                }
                if extension == "lanes" {
                    continue;
                }
                let stem = file
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .ok_or(io::Error::other("invalid receipt"))?;
                let (name, hash) = stem
                    .rsplit_once('-')
                    .ok_or(io::Error::other("invalid receipt"))?;
                if hash.len() != 64
                    || !hash.bytes().all(|v| v.is_ascii_hexdigit())
                    || name
                        .get(..36)
                        .and_then(|v| Uuid::parse_str(v).ok())
                        .is_none()
                {
                    return Err(io::Error::other("invalid receipt identity"));
                }
                let bytes = fs::read(file.as_path())?;
                let key = match name.get(37..) {
                    Some("action") => {
                        serde_json::from_slice::<prayer_runtime::execution::PersistedActionRun>(
                            &bytes,
                        )?
                        .run_id
                        .0
                    }
                    Some("script") => {
                        serde_json::from_slice::<ScriptExecutionDto>(&bytes)?
                            .run_id
                            .ok_or(io::Error::other("missing run"))?
                            .0
                    }
                    Some("script-key") => {
                        serde_json::from_slice::<(String, String, prayer_actions::RunId)>(&bytes)?.0
                    }
                    Some("action-key") => {
                        serde_json::from_slice::<(
                            String,
                            Vec<prayer_actions::Action>,
                            prayer_actions::RunId,
                        )>(&bytes)?
                        .0
                    }
                    Some("jump-step") => {
                        serde_json::from_slice::<Dispatch>(&bytes)?.request_id.to_string()
                    }
                    Some("wire") => {
                        serde_json::from_slice::<spacemolt_lib_rs::protocol::RawFrame>(&bytes)?
                            .request_id
                            .ok_or(io::Error::other("missing request"))?
                    }
                    Some("last" | "uncertain" | "confirmed" | "refused") => {
                        let effect = serde_json::from_slice::<Dispatch>(&bytes)?;
                        queue_owner_run_id(
                            &effect.claim.ok_or(io::Error::other("missing claim"))?.owner,
                        )
                        .0
                    }
                    _ => return Err(io::Error::other("invalid journal kind")),
                };
                use sha2::{Digest, Sha256};
                if key.trim().is_empty() || format!("{:x}", Sha256::digest(key)) != hash {
                    return Err(io::Error::other("incorrect receipt identity"));
                }
            }
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_sync_does_not_starve_unrelated_timers() {
    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let mut tasks = tokio::task::JoinSet::new();
    for n in 0..4 {
        let path = root.join(n.to_string()).join("delayed-sync.json");
        tasks.spawn(async move { durable_write(&path, b"{}").unwrap() });
    }
    let start = std::time::Instant::now();
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    eprintln!("four 300ms syncs, 40ms timer elapsed {:?}", start.elapsed());
    assert!(start.elapsed().as_millis() < 220);
    while let Some(t) = tasks.join_next().await {
        t.unwrap()
    }
    fs::remove_dir_all(root).unwrap();
}
