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
    pub fn start(path: PathBuf, telemetry: Arc<PersistenceTelemetry>, persisted_version: Option<u64>) -> Self {
        let pending = Arc::new(ParkingMutex::new(None));
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let (wp, wpath, wt) = (Arc::clone(&pending), path.clone(), Arc::clone(&telemetry));
        if let Err(err) = thread::Builder::new().name("knowledge-persistence".into())
            .spawn(move || run_knowledge_persistence_worker(wpath, wt, wp, wake_rx, persisted_version))
        {
            let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(path = %path.display(), failures, error = %err, "failed to start knowledge persistence worker");
        }
        Self { pending, wake_tx, path, telemetry }
    }

    pub fn publish(&self, snapshot: WorldState, context: &'static str) {
        self.publish_shared(Arc::new(snapshot), context);
    }

    pub fn publish_shared(&self, snapshot: Arc<WorldState>, context: &'static str) {
        let request = KnowledgePersistenceRequest { snapshot, context };
        if !replace_pending_knowledge_snapshot(&mut self.pending.lock(), request) { return; }
        if let Err(TrySendError::Disconnected(())) = self.wake_tx.try_send(()) {
            let failures = self.telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(path = %self.path.display(), failures, context, "knowledge persistence worker is unavailable");
        }
    }
}

pub fn replace_pending_knowledge_snapshot(
    pending: &mut Option<KnowledgePersistenceRequest>,
    request: KnowledgePersistenceRequest,
) -> bool {
    if pending.as_ref().is_some_and(|c| c.snapshot.knowledge_version >= request.snapshot.knowledge_version) {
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
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(err) => {
            let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(path = %path.display(), failures, error = %err, "failed to initialize knowledge persistence worker runtime");
            return;
        }
    };
    while wake_rx.recv().is_ok() {
        let Some(request) = pending.lock().take() else { continue };
        let version = request.snapshot.knowledge_version;
        if latest_attempted_version.is_some_and(|latest| version <= latest) { continue; }
        latest_attempted_version = Some(version);
        let (write_path, snapshot) = (path.clone(), Arc::clone(&request.snapshot));
        let res = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || save_knowledge_state(&write_path, &snapshot)).await
        });
        match res {
            Ok(Ok(())) => debug!(path = %path.display(), knowledge_version = version, context = request.context, "knowledge cache persisted"),
            Ok(Err(err)) => {
                let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(path = %path.display(), knowledge_version = version, failures, error = %err, context = request.context, "knowledge cache save failed");
            }
            Err(err) => {
                let failures = telemetry.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                warn!(path = %path.display(), knowledge_version = version, failures, error = %err, context = request.context, "knowledge cache save task failed");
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
    #[serde(default)] pub base_id: Option<String>,
    #[serde(default)] pub player_id: Option<String>,
    #[serde(default)] pub ship_id: Option<String>,
    pub operation: String,
    pub arguments: Option<serde_json::Value>,
    pub started: DateTime<Utc>,
}

fn has_extra_keys(obj: &serde_json::Map<String, serde_json::Value>, allowed: &[&str]) -> bool {
    obj.keys().any(|k| !allowed.contains(&k.as_str()))
}

impl Dispatch {
    pub(super) fn synchronous_storage_proof(&self, frame: &spacemolt_lib_rs::protocol::RawFrame) -> Option<bool> {
        use prayer_actions::{Action, TransferEndpoint as E, TransferRequest, TransferSubject as S};
        let Action::Buy(buy) = &self.action.action else { return self.transfer_proof(frame) };
        let args = self.arguments.as_ref()?;
        let n = args["quantity"].as_u64()?;
        if self.operation != "spacemolt_storage/withdraw" || n == 0 || n > buy.quantity
            || args != &serde_json::json!({"target":"self","item_id":buy.item,"quantity":n})
        {
            return None;
        }
        let mut lowered = self.clone();
        lowered.action.action = Action::Transfer(TransferRequest {
            from: E::Storage, to: E::Cargo, subject: S::Item { id: buy.item.clone(), quantity: Some(n) },
        });
        lowered.transfer_proof(frame)
    }

    pub(super) fn valid_delta(&self, result: &serde_json::Value) -> bool {
        use spacemolt_lib_rs::schema::{V2GameStateCargoItem, V2GameStatePlayer, V2GameStateShip};
        fn typed<T: serde::de::DeserializeOwned + serde::Serialize>(v: &serde_json::Value) -> bool {
            serde_json::from_value::<T>(v.clone()).ok().and_then(|t| serde_json::to_value(t).ok()).as_ref() == Some(v)
        }
        let mut balance = None;
        for v in [result.get("credits"), result.pointer("/player/credits"), result.pointer("/details/player_credits")].into_iter().flatten() {
            let Some(n) = v.as_i64() else { return false };
            if balance.replace(n).is_some_and(|old| old != n) { return false; }
        }
        let id_ok = |p: &serde_json::Value, expected: Option<&str>| {
            p.get("id").is_none_or(|id| id.as_str().is_some_and(|id| Some(id) == expected))
        };
        result.get("player").is_none_or(|p| typed::<V2GameStatePlayer>(p) && id_ok(p, self.player_id.as_deref()))
            && result.get("ship").is_none_or(|p| typed::<V2GameStateShip>(p) && id_ok(p, self.ship_id.as_deref()))
            && result.get("cargo").is_none_or(typed::<Vec<V2GameStateCargoItem>>)
    }

    /// Match correlation, command and positive evidence. Do not promote a
    /// pending acknowledgement, arbitrary delta or balance change to success.
    pub(super) fn transfer_proof(&self, frame: &spacemolt_lib_rs::protocol::RawFrame) -> Option<bool> {
        use serde_json::Value;
        if !matches!(self.operation.as_str(), "spacemolt_storage/deposit" | "spacemolt_storage/withdraw")
            || frame.request_id.as_deref() != Some(self.request_id.to_string().as_str())
        {
            return None;
        }
        let payload = frame.payload.as_ref()?;
        let command = self.operation.rsplit('/').next()?;
        if payload.get("pending_command").is_some() || payload.get("pending") == Some(&Value::Bool(true)) {
            return None;
        }
        if matches!(frame.kind.as_str(), "error" | "action_error") {
            if has_extra_keys(payload.as_object()?, &["command", "tick", "message", "code"])
                || payload.get("command").is_some_and(|v| v != command)
                || (frame.kind == "action_error" && (payload["command"] != command || payload["tick"].as_u64().is_none()))
                || payload["message"].as_str()?.trim().is_empty()
            {
                return None;
            }
            return matches!(payload["code"].as_str()?,
                "invalid_request" | "invalid_params" | "insufficient_credits" | "insufficient_items"
                | "not_docked" | "permission_denied" | "rate_limited"
            ).then_some(false);
        }
        fn clean(v: &Value, cmd: &str) -> bool {
            match v {
                Value::Array(vs) => vs.iter().all(|v| clean(v, cmd)),
                Value::Object(obj) => obj.iter().all(|(k, v)| match k.as_str() {
                    "error" | "code" | "pending_command" | "errors" => false,
                    "pending" | "isError" | "is_error" => v == false,
                    "success" | "ok" => v == true,
                    "status" => v == "ok" || v == "success",
                    "command" => v == cmd,
                    _ => clean(v, cmd),
                }),
                _ => true,
            }
        }
        if !clean(payload, command) || has_extra_keys(payload.as_object()?, &[
            "command", "tick", "result", "structuredContent", "structured_content",
            "success", "pending", "message", "state", "state_delta", "isError", "is_error",
        ]) {
            return None;
        }
        let result = match frame.kind.as_str() {
            "result" if payload.get("result").is_none_or(|r| r == "ok" || r.is_null()) => {
                match (payload.get("structuredContent"), payload.get("structured_content")) {
                    (Some(v), None) | (None, Some(v)) => v,
                    _ => return None,
                }
            }
            "action_result"
                if payload.get("command")? == command
                    && payload.get("tick")?.as_u64().is_some()
                    && payload.get("structuredContent").is_none()
                    && payload.get("structured_content").is_none() => payload.get("result")?,
            _ => return None,
        };
        for extra in [payload.get("state"), payload.get("state_delta"), result.get("state"), result.get("state_delta")].into_iter().flatten() {
            let obj = extra.as_object()?;
            if obj.iter().any(|(k, v)| !matches!(k.as_str(), "player" | "credits" | "ship" | "cargo") || result.get(k).is_some_and(|old| old != v)) {
                return None;
            }
            let mut combined = result.clone();
            combined.as_object_mut()?.extend(obj.clone());
            if !self.valid_delta(&combined) { return None; }
        }
        let res_allowed: &[&str] = if frame.kind == "action_result" {
            &["command", "tick", "message", "success", "details", "state", "state_delta", "pending", "credits", "player", "ship", "cargo"]
        } else {
            &["command", "tick", "message", "success", "details", "state", "state_delta", "pending"]
        };
        if !self.valid_delta(result)
            || has_extra_keys(result.as_object()?, res_allowed)
            || result.get("tick").is_some_and(|v| Some(v) != payload.get("tick"))
        {
            return None;
        }
        self.typed_transfer(command, result.get("details")?)
    }

    pub(super) fn typed_transfer(&self, command: &str, d: &serde_json::Value) -> Option<bool> {
        use prayer_actions::{Action, TransferEndpoint as E, TransferSubject as S};
        use spacemolt_lib_rs::schema::*;
        let Action::Transfer(intent) = &self.action.action else { return None };
        let args = self.arguments.as_ref()?;
        let endpoint = match (command, &intent.from, &intent.to) {
            ("deposit", E::Cargo, to) if args["source"] == "cargo" => to,
            ("withdraw", from, E::Cargo) if args.get("source").is_none() => from,
            _ => return None,
        };
        let target = match endpoint {
            E::Faction => "faction",
            E::Storage => "self",
            E::Player(n) if !n.is_empty() && !matches!(n.as_str(), "self" | "faction") => n.as_str(),
            _ => return None,
        };
        let d_obj = d.as_object()?;
        if args["target"] != target
            || d.get("base_id").is_some_and(|v| v.as_str() != self.base_id.as_deref() || v.as_str().is_none())
            || ["result", "details", "structuredContent", "structured_content", "destination", "ship_id", "faction_id"].iter().any(|k| d.get(k).is_some())
            || ["source", "target", "item_id", "quantity", "items"].iter().any(|f| d.get(f).is_some() && d.get(f) != args.get(f))
            || d_obj.iter().any(|(k, v)| k != "results" && (v.is_object() || v.is_array()))
            || has_extra_keys(args.as_object()?, &["target", "source", "quantity", "item_id", "items"])
        {
            return None;
        }
        macro_rules! valid {
            ($t:ty) => {
                serde_json::from_value::<$t>(d.clone()).ok().and_then(|v| serde_json::to_value(v).ok())
                    .is_some_and(|c| d_obj.iter().all(|(k, v)| matches!(k.as_str(), "source" | "target" | "base_id") || c.get(k) == Some(v)))
            };
        }
        let action = d.get("action")?.as_str()?;
        if let S::Items { items } = &intent.subject {
            if let [item] = items.as_slice() {
                let mut scalar = self.clone();
                let Action::Transfer(req) = &mut scalar.action.action else { return None };
                req.subject = S::Item { id: item.id.clone(), quantity: Some(item.quantity) };
                return scalar.typed_transfer(command, d);
            }
            let (lines, results) = (args.get("items")?.as_array()?, d.get("results")?.as_array()?);
            if !matches!((command, action), ("deposit", "bulk_deposit") | ("withdraw", "bulk_withdraw"))
                || !matches!(endpoint, E::Storage | E::Faction)
                || d["target"] != target || !valid!(BulkStorageResponse)
                || d["failed"] != 0 || d["requested"] != items.len() || d["succeeded"] != items.len()
                || items.is_empty() || lines.len() != items.len() || results.len() != items.len()
                || ["amount", "recipient", "credits_sent", "item_id", "quantity"].iter().any(|k| d.get(k).is_some())
            {
                return None;
            }
            let mut seen = HashSet::new();
            for item in items {
                let id = serde_json::to_value(&item.id).ok()?;
                if !seen.insert(id.as_str()?.to_owned()) || item.quantity == 0 { return None; }
                for list in [lines, results] {
                    let line = list.iter().find(|v| v["item_id"] == id)?;
                    if line["quantity"] != item.quantity || has_extra_keys(line.as_object()?, &["item_id", "quantity", "success", "message"]) {
                        return None;
                    }
                }
            }
            return results.iter().all(|r| r["success"] == true).then_some(true);
        }
        let (id, n) = match &intent.subject {
            S::Credits { quantity } => (serde_json::json!("credits"), *quantity),
            S::Item { id, quantity: Some(n) } => (serde_json::to_value(id).ok()?, *n),
            _ => return None,
        };
        let credits = matches!(intent.subject, S::Credits { .. });
        if n == 0 || args["quantity"] != n || args["item_id"] != id || args.get("items").is_some()
            || d.get("results").is_some() || credits != (id == "credits")
        {
            return None;
        }
        if matches!(endpoint, E::Player(_)) {
            return (action == "send_gift" && command == "deposit" && valid!(SendGiftResponse)
                && d["recipient"] == target && d["base_id"] == self.base_id.as_ref()?.as_str()
                && d["source"] == "cargo" && d.get("amount").is_none()
                && if credits {
                    d["credits_sent"] == n && d.get("item_id").is_none() && d.get("quantity").is_none()
                } else {
                    d["item_id"] == id && d["quantity"] == n && d.get("credits_sent").is_none()
                }).then_some(true);
        }
        if d.get("recipient").is_some() || d.get("credits_sent").is_some() || d.get("amount").is_some() != credits {
            return None;
        }
        match (command, target, credits, action) {
            ("deposit", "faction", true, "faction_deposit_credits") => d["amount"] == n && valid!(FactionDepositCreditsResponse),
            ("withdraw", "faction", true, "faction_withdraw_credits") => d["amount"] == n && valid!(FactionWithdrawCreditsResponse),
            ("deposit", "self", false, "deposit_items") => valid!(DepositItemsResponse),
            ("withdraw", "self", false, "withdraw_items") => valid!(WithdrawItemsResponse),
            ("deposit", "faction", false, "faction_deposit_items") => valid!(FactionDepositItemsResponse),
            ("withdraw", "faction", false, "faction_withdraw_items") => valid!(FactionWithdrawItemsResponse),
            _ => false,
        }.then_some(true)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
/// Durable roster entry: who the bot is and how to reach its SpaceMolt
/// account. Legacy files may still carry `execution`, `dispatch`, `hold`,
/// `pending_write` or other in-flight fields; serde drops them on load.
pub struct PersistedRuntimeSession {
    pub id: Uuid,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub bot_id: Option<String>,
    pub created_utc: DateTime<Utc>,
    pub last_updated_utc: DateTime<Utc>,
    #[serde(default)] pub current_control_input: Option<String>,
    #[serde(default)] pub status_lines: Vec<String>,
    #[serde(default)] pub spacemolt_account_selector: Option<String>,
    #[serde(default)] pub spacemolt_base_url: Option<String>,
}

pub fn prayerrs_data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("prayerrs")
}
pub fn knowledge_state_path() -> PathBuf { prayerrs_data_dir().join("knowledge-state.json") }
pub fn session_state_path() -> PathBuf { prayerrs_data_dir().join("runtime-sessions.json") }

pub fn load_knowledge_state(path: &Path) -> Result<WorldState, io::Error> {
    if !path.exists() { return Ok(WorldState::default()); }
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)?;
    let version = value.get("knowledge_schema_version").and_then(serde_json::Value::as_u64)
        .ok_or_else(|| io::Error::other("missing knowledge_schema_version"))? as u32;
    if version != KNOWLEDGE_SCHEMA_VERSION {
        return Err(io::Error::other(format!("unsupported knowledge schema version {version}")));
    }
    Ok(serde_json::from_value::<PersistedWorldKnowledgeV4>(value).map_err(io::Error::other)?.state)
}

#[cfg(test)]
fn wrap_fields(
    value: &mut serde_json::Value,
    dest: &str,
    fields: &[&str],
    drop_empty: bool,
    defaults: &[(&str, serde_json::Value)],
) {
    let Some(row) = value.as_object_mut() else { return };
    if row.contains_key(dest) { return; }
    let mut nested = serde_json::Map::new();
    for &f in fields {
        if let Some(item) = row.remove(f) {
            if !drop_empty || (!item.is_null() && !item.as_str().is_some_and(str::is_empty)) {
                nested.insert(f.to_string(), item);
            }
        }
    }
    for (k, v) in defaults { nested.entry((*k).to_string()).or_insert_with(|| v.clone()); }
    row.insert(dest.to_string(), serde_json::Value::Object(nested));
}

#[cfg(test)]
fn migrate_knowledge_v3_to_v4(mut value: serde_json::Value) -> Result<serde_json::Value, io::Error> {
    use serde_json::Value;
    const CONTACT: &[&str] = &["player_id", "username", "faction_id", "faction_tag", "clan_tag", "ship_class", "ship_name", "status_message", "primary_color", "secondary_color", "in_combat", "offline"];
    const CREATURE: &[&str] = &["creature_id", "species", "name", "role", "hull", "max_hull", "in_combat"];
    const SHIP: &[&str] = &["ship_id", "class_id", "class_name", "custom_name", "depositor_id", "depositor_name", "deposited_tick"];
    let state = value.get_mut("state").and_then(Value::as_object_mut)
        .ok_or_else(|| io::Error::other("knowledge v3 payload is missing state"))?;
    if let Some(m) = state.get_mut("agent_sightings").and_then(Value::as_object_mut) {
        for v in m.values_mut() { wrap_fields(v, "contact", CONTACT, true, &[("in_combat", Value::Bool(false))]); }
    }
    if let Some(m) = state.get_mut("system_agents_by_system").and_then(Value::as_object_mut) {
        for v in m.values_mut().filter_map(Value::as_array_mut).flatten() {
            wrap_fields(v, "contact", CONTACT, true, &[("in_combat", Value::Bool(false))]);
        }
    }
    if let Some(m) = state.get_mut("wildlife_by_poi").and_then(Value::as_object_mut) {
        for v in m.values_mut().filter_map(|s| s.get_mut("creatures")?.as_array_mut()).flatten() {
            wrap_fields(v, "creature", CREATURE, false, &[]);
        }
    }
    if let Some(m) = state.get_mut("faction_garage_by_faction").and_then(Value::as_object_mut) {
        for v in m.values_mut().filter_map(|g| g.get_mut("ships")?.as_array_mut()).flatten() {
            wrap_fields(v, "ship", SHIP, true, &[("deposited_tick", Value::from(0)), ("depositor_id", Value::String(String::new()))]);
        }
    }
    if let Some(m) = state.get_mut("salvage_by_poi").and_then(Value::as_object_mut) {
        for s in m.values_mut() {
            let migrate_loot = |l: &mut Value| {
                for md in l.get_mut("modules").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                    if let Some(k) = md.remove("module_type") { md.insert("type".into(), k); }
                    if md.get("wear").is_none_or(Value::is_null) { md.insert("wear".into(), Value::from(0.0)); }
                }
            };
            for l in s.get_mut("visible_lootables").and_then(Value::as_array_mut).into_iter().flatten() { migrate_loot(l); }
            for l in s.get_mut("lootables_by_poi").and_then(Value::as_object_mut).into_iter().flat_map(|b| b.values_mut()).filter_map(Value::as_array_mut).flatten() { migrate_loot(l); }
        }
    }
    value["knowledge_schema_version"] = Value::from(KNOWLEDGE_SCHEMA_VERSION);
    let state = value.get_mut("state").and_then(Value::as_object_mut)
        .ok_or_else(|| io::Error::other("knowledge payload is missing state"))?;
    if !state.contains_key("catalog") {
        let galaxy = state.get_mut("galaxy").and_then(Value::as_object_mut)
            .ok_or_else(|| io::Error::other("knowledge payload is missing galaxy"))?;
        let mut catalog = serde_json::Map::new();
        for (old, new) in [("catalog_version", "version"), ("item_catalog_entries", "items"), ("ship_catalog_entries", "ships"), ("recipe_catalog_entries", "recipes"), ("facility_catalog_entries", "facilities"), ("skill_catalog_entries", "skills")] {
            if let Some(b) = galaxy.remove(old) { catalog.insert(new.into(), b); }
        }
        for obs in ["item_ids", "ship_ids", "recipe_ids", "facility_ids", "skill_ids"] { galaxy.remove(obs); }
        state.insert("catalog".into(), Value::Object(catalog));
    }
    Ok(value)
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
        fs::write(&path, br#"{"state":{}}"#).unwrap();
        let err = load_knowledge_state(&path).unwrap_err();
        let _ = fs::remove_file(path);
        assert!(err.to_string().contains("missing knowledge_schema_version"));
    }

    #[test]
    fn knowledge_loader_rejects_old_schema_version() {
        let path = temporary_path("old-knowledge-schema");
        fs::write(&path, br#"{"knowledge_schema_version":2,"state":{}}"#).unwrap();
        let err = load_knowledge_state(&path).unwrap_err();
        let _ = fs::remove_file(path);
        assert!(err.to_string().contains("unsupported knowledge schema version 2"));
    }

    #[test]
    fn canonical_galaxy_and_survey_facts_survive_restart() {
        let path = temporary_path("canonical-galaxy-restart");
        let mut state = WorldState::default();
        let galaxy = Arc::make_mut(&mut state.galaxy);
        galaxy.system_records.insert("sol".into(), prayer_state::SystemKnowledge {
            id: "sol".into(), name: Some("Sol".into()), poi_count: Some(5), pois_complete: true,
            last_surveyed_unix: Some(200), faint_signatures: vec![serde_json::json!({"kind": "mineral"})],
            wildlife: vec![serde_json::json!({"species": "manta"})], bloom_status: Some("active".into()),
            observed_at_unix: 200, ..Default::default()
        });
        for i in 0..5 {
            let id = format!("poi-{i}");
            galaxy.poi_records.insert(id.clone(), prayer_state::PoiKnowledge {
                id: id.clone(), system_id: "sol".into(),
                info: prayer_state::PoiInfoData { id: id.clone(), system_id: "sol".into(), name: format!("POI {i}"), ..Default::default() },
                resources: vec![prayer_state::PoiResourceData { resource_id: "iron".into(), ..Default::default() }],
                resources_complete: true, last_observed_unix: Some(200), ..Default::default()
            });
        }
        save_knowledge_state(&path, &state).unwrap();
        let restored = load_knowledge_state(&path).unwrap();
        let _ = fs::remove_file(path);
        let sys = &restored.galaxy.system_records["sol"];
        assert_eq!((sys.last_surveyed_unix, sys.poi_count, restored.galaxy.poi_records.len()), (Some(200), Some(5), 5));
        assert!(restored.galaxy.poi_records.values().all(|p| !p.info.name.is_empty() && p.resources_complete));
    }

    #[test]
    fn knowledge_v3_migration_preserves_sighting_and_wildlife_facts() {
        let mut expected = WorldState::default();
        expected.agent_sightings.insert("player_1".into(), prayer_state::AgentSightingData {
            contact: spacemolt_lib_rs::schema::NearbyPlayer {
                player_id: "player_1".into(), username: "Scout".into(), in_combat: true,
                ..prayer_state::AgentSightingData::default().contact
            },
            last_seen_system: "sol".into(), first_seen_unix: 10, last_seen_unix: 20, times_seen: 2,
        });
        expected.wildlife_by_poi.insert("asteroid_1".into(), prayer_state::WildlifePoiSnapshotData {
            system_id: "sol".into(), poi_id: "asteroid_1".into(), creature_count: 1, observed_at_unix: 20,
            creatures: vec![prayer_state::WildlifeCreatureData {
                creature: spacemolt_lib_rs::schema::CreatureInfo {
                    brand_faction: None, brand_ranch: None, branded: None, creature_id: "creature_1".into(),
                    hull: 8, in_combat: false, max_hull: 10, name: "Drifter".into(), role: "grazer".into(), species: "void_manta".into(),
                },
                system_id: "sol".into(), poi_id: "asteroid_1".into(), observed_at_unix: 20,
            }],
        });
        Arc::make_mut(&mut expected.catalog).version = Some("0.377.0".into());

        let mut legacy = serde_json::to_value(PersistedWorldKnowledgeV4 { knowledge_schema_version: 3, state: expected.clone() }).unwrap();
        let state = legacy["state"].as_object_mut().unwrap();
        let old_cat = state.remove("catalog").unwrap().as_object().cloned().unwrap();
        let galaxy = state["galaxy"].as_object_mut().unwrap();
        for (new, old) in [("version", "catalog_version"), ("items", "item_catalog_entries"), ("ships", "ship_catalog_entries"), ("recipes", "recipe_catalog_entries"), ("facilities", "facility_catalog_entries"), ("skills", "skill_catalog_entries")] {
            galaxy.insert(old.into(), old_cat.get(new).cloned().unwrap_or(serde_json::Value::Null));
        }
        let flatten = |v: &mut serde_json::Value, key: &str| {
            let obj = v.as_object_mut().unwrap();
            let inner = obj.remove(key).unwrap().as_object().cloned().unwrap();
            obj.extend(inner);
        };
        flatten(&mut state["agent_sightings"]["player_1"], "contact");
        flatten(&mut state["wildlife_by_poi"]["asteroid_1"]["creatures"][0], "creature");

        let restored: PersistedWorldKnowledgeV4 = serde_json::from_value(migrate_knowledge_v3_to_v4(legacy).unwrap()).unwrap();
        assert_eq!(restored.knowledge_schema_version, KNOWLEDGE_SCHEMA_VERSION);
        assert_eq!((restored.state.agent_sightings, restored.state.wildlife_by_poi, restored.state.catalog),
            (expected.agent_sightings, expected.wildlife_by_poi, expected.catalog));
    }
}

/// Load the durable session roster.
///
/// `runtime-sessions.json` is the only file this build writes. Older builds
/// kept one checkpoint per session under the sibling `.lanes` directory,
/// and on an upgraded host that directory may be the only copy of a bot's
/// roster entry. Merge both, keeping the newer `last_updated_utc` per
/// session (the roster file wins ties). An unreadable lane file is skipped
/// with a warning rather than failing startup. In-flight execution fields in
/// either source are ignored.
pub fn load_runtime_sessions(path: &Path) -> Result<Vec<PersistedRuntimeSession>, io::Error> {
    let mut records: HashMap<Uuid, PersistedRuntimeSession> = HashMap::new();
    for record in load_legacy(path)? {
        if records.insert(record.id, record).is_some() { return Err(io::Error::other("duplicate session")); }
    }
    let root = path.with_extension("lanes");
    if root.try_exists()? {
        for file in fs::read_dir(&root)? {
            let file = file?.path();
            if file.extension() != Some(std::ffi::OsStr::new("json")) { continue; }
            let record = match fs::read(&file).map_err(io::Error::other)
                .and_then(|b| serde_json::from_slice::<PersistedRuntimeSession>(&b).map_err(io::Error::other))
            {
                Ok(r) => r,
                Err(error) => { warn!(path = %file.display(), %error, "skipping unreadable legacy lane file"); continue; }
            };
            if file.file_stem() != Some(std::ffi::OsStr::new(&record.id.to_string())) {
                warn!(path = %file.display(), id = %record.id, "skipping legacy lane file with mismatched session id");
                continue;
            }
            if !records.get(&record.id).is_some_and(|cur| cur.last_updated_utc >= record.last_updated_utc) {
                records.insert(record.id, record);
            }
        }
    }
    let mut records: Vec<_> = records.into_values().collect();
    records.sort_by_key(|r| (r.created_utc, r.id));
    Ok(records)
}

fn load_legacy(path: &Path) -> io::Result<Vec<PersistedRuntimeSession>> {
    if !path.try_exists()? { return Ok(Vec::new()); }
    let data = fs::read(path)?;
    if data.iter().all(u8::is_ascii_whitespace) { return Ok(Vec::new()); }
    parse_runtime_sessions_value(serde_json::from_slice(&data).map_err(io::Error::other)?)
}

pub fn parse_runtime_sessions_value(value: serde_json::Value) -> Result<Vec<PersistedRuntimeSession>, io::Error> {
    let version = value.get("session_schema_version").and_then(serde_json::Value::as_u64)
        .ok_or_else(|| io::Error::other("missing session_schema_version"))? as u32;
    if version != SESSION_SCHEMA_VERSION {
        return Err(io::Error::other(format!("unsupported session schema version {version}")));
    }
    Ok(serde_json::from_value::<PersistedRuntimeSessionsV1>(value).map_err(io::Error::other)?.sessions)
}

pub struct FileLockGuard { lock_path: PathBuf }
impl Drop for FileLockGuard { fn drop(&mut self) { let _ = fs::remove_file(&self.lock_path); } }

pub fn acquire_file_lock(path: &Path) -> Result<FileLockGuard, io::Error> {
    let lock_path = path.with_extension("lock");
    let started = Instant::now();
    loop {
        match OpenOptions::new().create_new(true).write(true).open(&lock_path) {
            Ok(_) => return Ok(FileLockGuard { lock_path }),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if fs::metadata(&lock_path).and_then(|m| m.modified()).ok()
                    .and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() >= FILE_LOCK_STALE_SECS)
                {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                if started.elapsed() >= Duration::from_millis(FILE_LOCK_TIMEOUT_MS) {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, format!("timed out acquiring lock file {}", lock_path.display())));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn save_knowledge_state(path: &Path, state: &WorldState) -> Result<(), io::Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) { fs::create_dir_all(parent)?; }
    let _guard = acquire_file_lock(path)?;
    let tmp = path.with_extension("tmp");
    {
        let mut writer = io::BufWriter::new(fs::File::create(&tmp)?);
        serde_json::to_writer(&mut writer, &PersistedWorldKnowledgeRef { knowledge_schema_version: KNOWLEDGE_SCHEMA_VERSION, state })
            .map_err(io::Error::other)?;
        io::Write::flush(&mut writer)?;
    }
    fs::rename(tmp, path)
}

fn durable_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let write = || sync_write(path, bytes);
    if tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread) {
        tokio::task::block_in_place(write)
    } else {
        write()
    }
}

fn sync_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if path.file_name().is_some_and(|v| v == "delayed-sync.json") {
        std::thread::sleep(Duration::from_millis(300));
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = fs::File::create(&tmp)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn roster_error(error: impl std::fmt::Display) -> SdkError {
    SdkError::InvalidRuntimeState(format!("session roster write failed: {error}"))
}

pub(super) type SessionMap = Arc<RwLock<HashMap<Uuid, Arc<Mutex<SessionHandle>>>>>;

#[derive(Default)]
pub(super) struct ReceiptCache {
    sequence: u64,
    entries: HashMap<(Uuid, String, String), (u64, serde_json::Value)>,
}

const RECEIPT_CACHE_LIMIT: usize = 50_000;

impl ReceiptCache {
    fn insert(&mut self, key: (Uuid, String, String), value: serde_json::Value) {
        self.sequence += 1;
        self.entries.insert(key, (self.sequence, value));
        if self.entries.len() > RECEIPT_CACHE_LIMIT {
            let mut order: Vec<u64> = self.entries.values().map(|(seq, _)| *seq).collect();
            order.sort_unstable();
            let cutoff = order[RECEIPT_CACHE_LIMIT / 10];
            self.entries.retain(|_, (seq, _)| *seq > cutoff);
        }
    }
}

pub(super) struct SessionStore {
    pub(super) sessions: SessionMap,
    pub(super) session_state_path: PathBuf,
    pub(super) persistence_telemetry: Arc<PersistenceTelemetry>,
    pub(super) roster: ParkingMutex<std::collections::BTreeMap<Uuid, PersistedRuntimeSession>>,
    pub(super) receipts: ParkingMutex<ReceiptCache>,
}

impl SessionStore {
    pub(super) fn new(sessions: SessionMap, session_state_path: PathBuf, persistence_telemetry: Arc<PersistenceTelemetry>) -> Self {
        Self { sessions, session_state_path, persistence_telemetry, roster: Default::default(), receipts: Default::default() }
    }

    async fn records(&self) -> Vec<PersistedRuntimeSession> {
        let entries: Vec<_> = self.sessions.read().iter().map(|(&id, s)| (id, s.clone())).collect();
        let mut out = Vec::with_capacity(entries.len());
        for (id, s) in entries { out.push(Self::record(id, &*s.lock().await)); }
        out
    }

    fn record(id: Uuid, s: &SessionHandle) -> PersistedRuntimeSession {
        PersistedRuntimeSession {
            id, label: s.label.clone(), bot_id: s.bot_id.as_ref().map(ToString::to_string),
            created_utc: s.created_utc, last_updated_utc: s.last_updated_utc,
            current_control_input: s.current_control_input.clone(), status_lines: s.status_lines.clone(),
            spacemolt_account_selector: s.spacemolt_account_selector.clone(),
            spacemolt_base_url: s.spacemolt_base_url.clone(),
        }
    }

    pub(super) fn read<T: serde::de::DeserializeOwned>(&self, id: Uuid, kind: &str, key: &str) -> Option<T> {
        let v = self.receipts.lock().entries.get(&(id, kind.to_owned(), key.to_owned())).map(|(_, v)| v.clone())?;
        serde_json::from_value(v).ok()
    }

    pub(super) fn archive(&self, id: Uuid, kind: &str, key: &str, value: &impl serde::Serialize) {
        match serde_json::to_value(value) {
            Ok(v) => self.receipts.lock().insert((id, kind.to_owned(), key.to_owned()), v),
            Err(error) => warn!(%id, kind, %error, "cannot record receipt"),
        }
    }

    pub(super) fn seed_roster(&self, records: impl IntoIterator<Item = PersistedRuntimeSession>) {
        let mut roster = self.roster.lock();
        for r in records { roster.entry(r.id).or_insert(r); }
    }

    pub(super) fn commit(&self, id: Uuid, session: &SessionHandle) -> Result<(), SdkError> {
        let r = Self::record(id, session);
        let mut roster = self.roster.lock();
        let changed = roster.get(&id).is_none_or(|o| {
            (&o.label, &o.bot_id, o.created_utc, &o.current_control_input, &o.spacemolt_account_selector, &o.spacemolt_base_url)
                != (&r.label, &r.bot_id, r.created_utc, &r.current_control_input, &r.spacemolt_account_selector, &r.spacemolt_base_url)
        });
        roster.insert(id, r);
        if changed { self.write_roster(&roster)?; }
        Ok(())
    }

    pub(super) fn flush(&self) -> Result<(), SdkError> { self.write_roster(&self.roster.lock()) }

    fn write_roster(&self, roster: &std::collections::BTreeMap<Uuid, PersistedRuntimeSession>) -> Result<(), SdkError> {
        let mut sessions: Vec<_> = roster.values().cloned().collect();
        sessions.sort_by_key(|r| (r.created_utc, r.id));
        let bytes = serde_json::to_vec(&PersistedRuntimeSessionsV1 { session_schema_version: SESSION_SCHEMA_VERSION, sessions }).map_err(roster_error)?;
        durable_write(&self.session_state_path, &bytes).map_err(|err| {
            self.persistence_telemetry.save_failures.fetch_add(1, Ordering::Relaxed);
            roster_error(err)
        })
    }

    pub(super) async fn fence(
        &self, id: Uuid, claim: &Option<prayer_scheduler::QueueClaim>,
        operation: &str, arguments: Option<serde_json::Value>, facility: bool,
    ) -> Result<Option<Uuid>, SdkError> {
        let handle = self.sessions.read().get(&id).cloned().ok_or(SdkError::SessionNotFound)?;
        let mut session = handle.lock().await;
        if &session.engine.normal_lane_claim() != claim { return Ok(None); }
        let action = session.engine.scheduler_snapshot().running
            .ok_or_else(|| SdkError::InvalidRuntimeState("no active action".into()))?.envelope;
        if facility && !claim.as_ref().is_some_and(|c| session.engine.begin_facility_dispatch(c)) {
            return Ok(None);
        }
        let request_id = Uuid::new_v4();
        let index = claim.as_ref()
            .and_then(|c| session.engine.action_run(&queue_owner_run_id(&c.owner)))
            .and_then(|r| r.actions.iter().position(|a| a == &action));
        session.dispatch = Some(Dispatch {
            index, request_id, claim: claim.clone(), action,
            base_id: session.actor.observed.location.docked_at.clone(),
            player_id: session.bot_id.as_ref().map(ToString::to_string),
            ship_id: session.spacemolt_account.as_ref().and_then(|a| a.ship()?.id),
            operation: operation.into(), arguments, started: Utc::now(),
        });
        Ok(Some(request_id))
    }

    pub(super) fn track(self: &Arc<Self>, id: Uuid, account: &Account, request: Uuid) -> Account {
        let store = Arc::downgrade(self);
        account.tracked_mutation(request, move |frame| {
            if let Some(store) = store.upgrade() { store.archive(id, "wire", &request.to_string(), frame); }
        })
    }

    pub(super) fn proof(&self, id: Uuid, effect: &Dispatch) -> Option<spacemolt_lib_rs::protocol::RawFrame> {
        let frame: spacemolt_lib_rs::protocol::RawFrame = self.read(id, "wire", &effect.request_id.to_string())?;
        (frame.request_id == Some(effect.request_id.to_string())).then_some(frame)
    }

    pub(super) fn mark_uncertain(&self, id: Uuid, session: &mut SessionHandle) {
        if let Some(effect) = session.dispatch.take() {
            if let Some(claim) = &effect.claim {
                self.archive(id, "uncertain", &queue_owner_run_id(&claim.owner).0, &effect);
            }
        }
    }
}

impl RuntimeService {
    pub(crate) async fn progress(&self, id: Uuid, run: &prayer_actions::RunId, reason: crate::ReceiptReason) -> Result<crate::RunProgress, SdkError> {
        use crate::ReceiptReason;
        let handle = self.get_session(id).await?;
        let session = handle.lock().await;
        let matches = |e: &&Dispatch| e.claim.as_ref().is_some_and(|c| queue_owner_run_id(&c.owner) == *run);
        let confirmed: Option<Dispatch> = self.session_store.read(id, "confirmed", &run.0);
        let refused: Option<Dispatch> = self.session_store.read(id, "refused", &run.0);
        let unknown: Option<Dispatch> = self.session_store.read::<Dispatch>(id, "uncertain", &run.0)
            .filter(|_| confirmed.is_none() && refused.is_none());
        let mut progress = crate::RunProgress::new(reason);
        if progress.reason == ReceiptReason::Rejected && unknown.is_none() {
            use prayer_runtime::execution::{ActionBatchOutcome, LocalBuyStop, PersistedActionRun};
            let saved = session.engine.action_run(run).or_else(|| self.session_store.read::<PersistedActionRun>(id, "action", &run.0));
            if let Some(PersistedActionRun { run_id, actions, local_buy_stop: Some(stop), outcome: Some(ActionBatchOutcome::Failed { action_index, .. }), .. }) = saved {
                if let Some(step) = actions.get(action_index).filter(|a| run_id == *run && matches!(a.action, prayer_actions::Action::Buy(_))) {
                    progress.reason = match stop { LocalBuyStop::EmptyBook => ReceiptReason::EmptyBook, LocalBuyStop::NoMatchingAsk => ReceiptReason::NoMatchingAsk };
                    progress.action_id = Some(step.id.0.clone());
                    progress.action_index = Some(action_index);
                    return Ok(progress);
                }
            }
        }
        let last: Option<Dispatch> = self.session_store.read(id, "last", &run.0);
        let Some(effect) = unknown.as_ref().or(confirmed.as_ref()).or(refused.as_ref())
            .or(session.dispatch.as_ref().filter(matches)).or(last.as_ref()).cloned()
        else { return Ok(progress) };
        let actor = session.bot_id.clone();
        let final_step = effect.index.is_some_and(|idx| {
            session.engine.action_run(run).is_some_and(|r| r.run_id == *run && idx + 1 == r.actions.len())
        });
        drop(session);
        progress.action_id = Some(effect.action.id.0.clone());
        progress.action_index = effect.index;
        progress.operation = Some(effect.operation.clone());
        progress.request_id = Some(effect.request_id);
        if let prayer_actions::Action::Transfer(intent) | prayer_actions::Action::TransferAt { transfer: intent, .. } = &effect.action.action {
            progress.transfer = Some(intent.clone());
        }
        if let Some(frame) = self.session_store.proof(id, &effect) {
            progress.native_success = if effect.action.action.is_shipment() {
                effect.shipment_proof(actor.as_ref(), &frame)
            } else {
                match effect.transfer_proof(&frame) {
                    Some(ok) => Some(ok),
                    None => self.session_store.native_storage_receipt(&effect, actor.as_ref(), &frame).await,
                }
            };
            if effect.action.action.is_shipment() && progress.native_success == Some(true) {
                progress.shipment_details = frame.payload.as_ref().and_then(|p| p.pointer("/result/details")).cloned();
            }
            if let Some(payload) = &frame.payload {
                progress.tick = payload.get("tick").and_then(|v| v.as_u64());
                progress.upstream_code = payload.get("code").and_then(|v| v.as_str()).map(String::from);
            }
        }
        if unknown.is_some() {
            let ns = progress.native_success;
            progress = progress.with_reason(match ns {
                Some(true) if final_step => ReceiptReason::Confirmed,
                Some(true) => ReceiptReason::Rejected,
                Some(false) => ReceiptReason::Refused,
                None => ReceiptReason::UnknownEffect,
            });
        } else if progress.native_success == Some(false) && progress.reason == ReceiptReason::Rejected {
            progress.reason = ReceiptReason::Refused;
        }
        Ok(progress)
    }

    pub async fn persisted_session_records(&self) -> Vec<PersistedRuntimeSession> {
        let mut records = self.session_store.records().await;
        records.sort_by_key(|r| r.created_utc);
        records
    }

    pub(super) async fn persist_required(&self, id: Uuid) -> Result<(), SdkError> {
        let handle = self.get_session(id).await?;
        let session = handle.lock().await;
        self.session_store.commit(id, &session)
    }

    /// Write the full roster, including status lines, in one atomic save.
    pub async fn persist_sessions(&self, context: &'static str) -> Result<(), SdkError> {
        let records = self.session_store.records().await;
        self.session_store.roster.lock().extend(records.into_iter().map(|r| (r.id, r)));
        self.session_store.flush().inspect_err(|err| warn!(%err, context, "session roster write failed"))
    }

    /// Restore the persisted session roster. Every restored bot starts idle.
    pub async fn restore_persisted_sessions_on_startup(self: Arc<Self>) -> Result<(), SdkError> {
        let records = load_runtime_sessions(&self.session_state_path).map_err(|err| {
            let failures = self.persistence_telemetry.load_failures.fetch_add(1, Ordering::Relaxed) + 1;
            warn!(path = %self.session_state_path.display(), failures, error = %err, "failed to load runtime session store");
            SdkError::InvalidRuntimeState(err.to_string())
        })?;
        self.session_store.seed_roster(records.iter().cloned());
        if records.is_empty() {
            info!(path = %self.session_state_path.display(), "startup session hydration: no persisted runtime sessions");
        } else {
            info!(path = %self.session_state_path.display(), count = records.len(), "startup session hydration: loaded persisted runtime sessions");
            for record in records {
                if self.sessions.read().contains_key(&record.id) {
                    info!(id = %record.id, label = %record.label, "startup session hydration: skipping already-loaded session");
                    continue;
                }
                info!(
                    id = %record.id, label = %record.label,
                    has_spacemolt_account_selector = record.spacemolt_account_selector.is_some() && record.spacemolt_base_url.is_some(),
                    has_control_input = record.current_control_input.is_some(),
                    status_lines = record.status_lines.len(),
                    "startup session hydration: hydrating persisted session"
                );
                match self.restore_persisted_session(record).await? {
                    Some(id) => info!(%id, "startup session hydration: restored idle session"),
                    None => info!("startup session hydration: persisted session skipped during restore"),
                }
            }
        }
        if !self.options.local_auth_bypass {
            match Arc::clone(&self).connect_owned_spacemolt_accounts_on_startup().await {
                Ok(()) => Arc::clone(&self).spawn_canonical_data_hydration(),
                Err(err) => {
                    warn!(error = %err, "startup owned account reconciliation failed");
                    let service = Arc::clone(&self);
                    self.spawn_background(async move {
                        for attempt in 1u64.. {
                            if service.is_shutting_down() { break; }
                            let delay = Duration::from_secs(30.min(attempt * 10));
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => {}
                                _ = service.shutdown_requested() => break,
                            }
                            if service.is_shutting_down() { break; }
                            info!(attempt, ?delay, "retrying owned account reconciliation");
                            match Arc::clone(&service).connect_owned_spacemolt_accounts_on_startup().await {
                                Ok(()) => {
                                    info!(attempt, "owned account reconciliation retry succeeded");
                                    Arc::clone(&service).spawn_canonical_data_hydration();
                                    break;
                                }
                                Err(err) => warn!(attempt, error = %err, "owned account reconciliation retry failed"),
                            }
                        }
                    });
                }
            }
        } else {
            Arc::clone(&self).spawn_canonical_data_hydration();
        }
        let _ = self.persist_sessions("after startup account reconciliation").await;
        info!("startup session hydration: complete");
        Ok(())
    }

    pub async fn connect_owned_spacemolt_accounts_on_startup(self: Arc<Self>) -> Result<(), SdkError> {
        let base_url = self.spacemolt_base_url.clone();
        let client = Arc::clone(&self.spacemolt_client);
        let (account_tx, mut account_rx) = tokio::sync::mpsc::unbounded_channel();
        let handles: Vec<_> = self.sessions.read().values().cloned().collect();
        let mut attached_ids = HashSet::new();
        for handle in handles {
            let s = handle.lock().await;
            if s.spacemolt_account.as_ref().is_some_and(Account::ready) {
                if let Some(bot) = &s.bot_id { attached_ids.insert(bot.as_str().to_owned()); }
            }
        }
        let expected = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let selected = expected.clone();
        let connect = client.connect_owned(
            ConnectOwnedOptions::new(move |p| {
                if attached_ids.contains(&p.id) { return false; }
                selected.fetch_add(1, Ordering::Relaxed);
                true
            }).on_connect(move |a| { let _ = account_tx.send(a); }),
        );
        let install = async {
            let (mut created, mut attached, mut hydrated) = (0, 0, false);
            let mut refreshes = tokio::task::JoinSet::new();
            let limit = Arc::new(tokio::sync::Semaphore::new(3));
            let mut queued = HashSet::new();
            while let Some(account) = account_rx.recv().await {
                let (newly, installed) = self.attach_connected_owned_spacemolt_accounts(vec![account], base_url.clone()).await?;
                created += newly;
                attached += installed.len();
                if !hydrated {
                    hydrated = true;
                    Arc::clone(&self).spawn_canonical_data_hydration();
                }
                for id in installed {
                    if !queued.insert(id) { continue; }
                    let (svc, lim) = (Arc::clone(&self), Arc::clone(&limit));
                    refreshes.spawn(async move {
                        let _p = lim.acquire_owned().await.expect("semaphore open");
                        (id, svc.refresh_state(id).await)
                    });
                }
                info!(created, attached, refresh_queued = queued.len(), "startup owned account connect: progress");
            }
            let (total, mut refreshed, mut failed) = (queued.len(), 0, 0);
            while let Some(res) = refreshes.join_next().await {
                match res {
                    Ok((_, Ok(_))) => refreshed += 1,
                    Ok((id, Err(err))) => { failed += 1; warn!(%id, error = %err, "startup owned account connect: state refresh failed"); }
                    Err(err) => { failed += 1; warn!(error = %err, "startup owned account connect: refresh task failed"); }
                }
                info!(attached, refreshed, failed, remaining = total.saturating_sub(refreshed + failed), "startup owned account refresh: progress");
            }
            Ok::<_, SdkError>((created, attached))
        };
        let (connected, installed) = tokio::join!(connect, install);
        let accounts = connected.map_err(SdkError::from)?;
        let (created, attached) = installed?;
        if attached != expected.load(Ordering::Relaxed) || accounts.iter().any(|a| !a.ready()) {
            return Err(SdkError::InvalidRuntimeState("owned account attachment incomplete".into()));
        }
        info!(created, "startup owned account connect: runtime sessions installed");
        Ok(())
    }

    /// Readiness check: the roster loads and its directory is writable.
    pub(crate) fn validate_journals(&self) -> io::Result<()> {
        let path = &self.options.session_state_path;
        if path.try_exists()? && fs::read(path)?.iter().all(u8::is_ascii_whitespace) {
            return Err(io::Error::other("empty session store"));
        }
        load_runtime_sessions(path)?;
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let probe = dir.join(format!(".{}.probe", Uuid::new_v4()));
        fs::File::create_new(&probe)?;
        fs::remove_file(probe)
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
    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(start.elapsed().as_millis() < 220);
    while let Some(t) = tasks.join_next().await { t.unwrap(); }
    fs::remove_dir_all(root).unwrap();
}
