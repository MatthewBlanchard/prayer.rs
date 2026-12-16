//! Planning for `transfer` commands.

use super::*;
use tracing::info;

#[derive(Debug, Clone)]
pub(super) struct SpaceLootTarget {
    pub(super) lootable_id: String,
    pub(super) item_id: Option<String>,
    pub(super) quantity: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransferItemRequest { item_id: Option<String>, quantity: Option<i64> }

#[derive(Debug, Clone, PartialEq, Eq)]
enum SpaceLootOutcome {
    Success(Option<String>),
    CargoFull(Option<String>),
    MissingLoot(Option<String>),
    OtherError(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TransferEndpointArg {
    Cargo, Storage, Faction, FactionTag(String), Player(String), Space(Option<String>), Commission(String),
}

impl TransferEndpointArg {
    fn as_text(&self) -> String {
        match self {
            Self::Cargo => "cargo".into(),
            Self::Storage => "storage".into(),
            Self::Faction => "faction".into(),
            Self::FactionTag(tag) => format!("faction:{tag}"),
            Self::Player(name) => format!("player:{name}"),
            Self::Space(Some(id)) => format!("space:{id}"),
            Self::Space(None) => "space".into(),
            Self::Commission(id) => format!("commission:{id}"),
        }
    }
}

impl CommandPlanner {
    fn issue_storage(
        &mut self, action: &'static str, mut base: Value, targets: Vec<(String, i64)>,
        all_cargo: bool, allow_no_space_success: bool,
    ) -> RuntimeOperation {
        if targets.is_empty() {
            return complete(completed_with_message(if all_cargo { "No cargo to deposit." } else { "Nothing to transfer." }));
        }
        let count = targets.len();
        match targets.as_slice() {
            [(item_id, qty)] => {
                base["item_id"] = Value::String(item_id.clone());
                base["quantity"] = Value::Number((*qty).into());
            }
            _ => base["items"] = Value::Array(targets.into_iter().map(|(id, q)| serde_json::json!({ "item_id": id, "quantity": q })).collect()),
        }
        self.phase = Phase::AwaitStorageBatch { count, all_cargo, allow_no_space_success };
        RuntimeOperation::SpaceMoltAction { action: format!("spacemolt_storage/{action}"), payload: Some(base) }
    }

    pub(super) fn start_transfer(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        let kind = self.command.args.first().and_then(ActionArg::as_str)
            .ok_or_else(|| OperationFailure::InvalidIntent("transfer requires an encoded subject".into()))?;
        match kind {
            "items" => {
                let Some(ActionArg::Integer(count)) = self.command.args.get(1) else {
                    return Err(OperationFailure::InvalidIntent("transfer items requires an item count".into()));
                };
                let count = usize::try_from(*count)
                    .map_err(|_| OperationFailure::InvalidIntent("transfer items count must be positive".into()))?;
                let (requests, from_idx) = transfer_items_arg(&self.command, count)?;
                let (from, to) = (transfer_endpoint_arg(&self.command, from_idx)?, transfer_endpoint_arg(&self.command, from_idx + 1)?);
                self.start_transfer_item_requests(state, requests, from, to)
            }
            "all" => {
                let (from, to) = (transfer_endpoint_arg(&self.command, 1)?, transfer_endpoint_arg(&self.command, 2)?);
                self.start_transfer_item_requests(state, vec![TransferItemRequest { item_id: None, quantity: None }], from, to)
            }
            "item" => {
                let item_id = self.command.args.get(1).and_then(ActionArg::as_str)
                    .ok_or_else(|| OperationFailure::InvalidIntent("transfer item requires an item id".into()))?;
                let qty = transfer_quantity_arg(&self.command, 2);
                let (from, to) = (transfer_endpoint_arg(&self.command, 3)?, transfer_endpoint_arg(&self.command, 4)?);
                self.start_transfer_item_requests(state, vec![TransferItemRequest { item_id: Some(item_id.into()), quantity: qty }], from, to)
            }
            "credits" => {
                let Some(ActionArg::Integer(quantity)) = self.command.args.get(1) else {
                    return Err(OperationFailure::InvalidIntent("transfer credits requires a quantity".into()));
                };
                let (from, to) = (transfer_endpoint_arg(&self.command, 2)?, transfer_endpoint_arg(&self.command, 3)?);
                self.start_transfer_credits(state, *quantity, from, to)
            }
            "ship" => {
                let ship_id = self.command.args.get(1).and_then(ActionArg::as_str)
                    .ok_or_else(|| OperationFailure::InvalidIntent("transfer ship requires a ship id".into()))?;
                let (from, to) = (transfer_endpoint_arg(&self.command, 2)?, transfer_endpoint_arg(&self.command, 3)?);
                self.start_transfer_ship(state, ship_id.into(), from, to)
            }
            "module" => {
                let module_id = required_text_arg(&self.command, 1, "transfer module")?;
                let (TransferEndpointArg::Space(Some(wreck_id)), TransferEndpointArg::Cargo) =
                    (transfer_endpoint_arg(&self.command, 2)?, transfer_endpoint_arg(&self.command, 3)?)
                else {
                    return Err(OperationFailure::InvalidIntent("module transfers require 'from space <wreck_id> to cargo'".into()));
                };
                Ok(self.final_call("spacemolt_storage/loot", Some(serde_json::json!({"wreck_id": wreck_id, "module_id": module_id}))))
            }
            other => Err(OperationFailure::InvalidIntent(format!("unknown transfer subject '{other}'"))),
        }
    }

    fn start_transfer_item_requests(
        &mut self, state: &PlanningState, requests: Vec<TransferItemRequest>,
        from: TransferEndpointArg, to: TransferEndpointArg,
    ) -> Result<RuntimeOperation, OperationFailure> {
        info!(from = %from.as_text(), to = %to.as_text(), request_count = requests.len(), "transfer: planning item transfer");
        if let TransferEndpointArg::Commission(commission_id) = &to {
            if from != TransferEndpointArg::Cargo {
                return Err(OperationFailure::InvalidIntent("commission materials must come from cargo".into()));
            }
            let req = single_optional_item_request(&requests)?;
            let item_id = req.item_id.clone().ok_or_else(|| OperationFailure::InvalidIntent("commission transfer requires an item id".into()))?;
            let qty = req.quantity.filter(|v| *v > 0)
                .ok_or_else(|| OperationFailure::InvalidIntent("commission transfer requires an explicit positive quantity".into()))?;
            return Ok(self.final_call(
                "spacemolt_ship/supply_commission",
                Some(serde_json::json!({"id": commission_id, "item_id": item_id, "quantity": qty})),
            ));
        }
        if let TransferEndpointArg::Space(id) = from {
            if to != TransferEndpointArg::Cargo {
                return Err(OperationFailure::InvalidIntent(format!("cannot transfer from space to {}", to.as_text())));
            }
            let req = single_optional_item_request(&requests)?;
            info!(space_id = id.as_deref().unwrap_or("(any)"), item_id = req.item_id.as_deref().unwrap_or("(all)"), quantity = ?req.quantity, visible_lootables = state.salvage.visible_lootables.len(), "transfer: planning space-to-cargo loot");
            return Ok(self.start_transfer_from_space(state, id, req.item_id.clone(), req.quantity));
        }

        let all_items = matches!(requests.as_slice(), [TransferItemRequest { item_id: None, quantity: None }]);
        let mut targets = transfer_source_targets(state, &from, &requests);
        if let TransferEndpointArg::Space(pile) = &to {
            if pile.is_some() {
                return Err(OperationFailure::InvalidIntent("cannot transfer to a specific space pile".into()));
            }
            if from != TransferEndpointArg::Cargo {
                return Err(OperationFailure::InvalidIntent(format!("cannot transfer items from {}", from.as_text())));
            }
            ensure_explicit_quantities_available(state, &from, &requests)?;
            if targets.is_empty() {
                return Ok(complete(completed_with_message(if all_items { "No cargo to jettison." } else { "None of the specified items are in cargo." })));
            }
            info!(target_count = targets.len(), "transfer: planning cargo-to-space jettison");
            return Ok(self.issue_transfer_space_jettison(targets, 0));
        }

        ensure_explicit_quantities_available(state, &from, &requests)?;
        if targets.is_empty() {
            return Ok(complete(completed_with_message(empty_transfer_message(&from, &requests, all_items))));
        }
        if let Some(op) = self.ensure_docked_step(state, false) { return Ok(op); }

        let all_cargo = all_items && from == TransferEndpointArg::Cargo;
        if to == TransferEndpointArg::Cargo {
            targets = size_targets_to_cargo(state, targets);
            if targets.is_empty() { return Ok(complete(completed_with_message("Cargo full."))); }
            let store = store_token(&from).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer items from {}", from.as_text())))?;
            return Ok(self.issue_storage("withdraw", serde_json::json!({ "target": store }), targets, all_cargo, all_items));
        }
        let target = store_token(&to).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer from {} to {}", from.as_text(), to.as_text())))?;
        let source = deposit_source_token(&from).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer items from {}", from.as_text())))?;
        Ok(self.issue_storage("deposit", serde_json::json!({ "source": source, "target": target }), targets, all_cargo, false))
    }

    fn start_transfer_credits(
        &mut self, state: &PlanningState, quantity: i64, from: TransferEndpointArg, to: TransferEndpointArg,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if quantity <= 0 {
            return Err(OperationFailure::InvalidIntent("transfer credits requires a positive quantity".into()));
        }
        if let Some(op) = self.ensure_docked_step(state, false) { return Ok(op); }
        let (action, payload) = match (&from, &to) {
            (TransferEndpointArg::Faction, TransferEndpointArg::Cargo) => (
                "withdraw", serde_json::json!({ "target": "faction", "item_id": "credits", "quantity": quantity }),
            ),
            (TransferEndpointArg::Cargo, _) => {
                let target = store_token(&to).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer credits to {}", to.as_text())))?;
                ("deposit", serde_json::json!({ "source": "cargo", "target": target, "item_id": "credits", "quantity": quantity }))
            }
            _ => return Err(OperationFailure::InvalidIntent(format!("cannot transfer credits from {} to {}", from.as_text(), to.as_text()))),
        };
        self.phase = Phase::AwaitStorageBatch { count: 1, all_cargo: false, allow_no_space_success: false };
        Ok(RuntimeOperation::SpaceMoltAction { action: format!("spacemolt_storage/{action}"), payload: Some(payload) })
    }

    fn start_transfer_ship(
        &mut self, _state: &PlanningState, ship_id: String, from: TransferEndpointArg, to: TransferEndpointArg,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if !matches!(from, TransferEndpointArg::Cargo | TransferEndpointArg::Storage) {
            return Err(OperationFailure::InvalidIntent(format!("cannot transfer ship from {}", from.as_text())));
        }
        let (target, is_faction) = match to {
            TransferEndpointArg::Player(player) => (player, false),
            TransferEndpointArg::Faction => ("faction".into(), true),
            _ => return Err(OperationFailure::InvalidIntent(format!("cannot transfer ship to {}", to.as_text()))),
        };
        let mut payload = serde_json::json!({ "target": target, "item_id": ship_id });
        if matches!(from, TransferEndpointArg::Storage) && !is_faction {
            payload["source"] = Value::String("storage".into());
        }
        self.phase = Phase::AwaitStorageBatch { count: 1, all_cargo: false, allow_no_space_success: false };
        Ok(RuntimeOperation::SpaceMoltAction { action: "spacemolt_storage/deposit".into(), payload: Some(payload) })
    }

    fn issue_transfer_space_jettison(&mut self, targets: Vec<(String, i64)>, idx: usize) -> RuntimeOperation {
        let (item_id, qty) = &targets[idx];
        let payload = serde_json::json!({ "item_id": item_id, "quantity": qty });
        info!(issued_idx = idx, target_count = targets.len(), item_id, quantity = qty, action = "spacemolt_storage/jettison", "transfer: issuing cargo-to-space storage jettison");
        self.phase = Phase::TransferSpaceJettisonLoop { targets, issued_idx: idx };
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_storage/jettison".into(), payload: Some(payload) }
    }

    pub(super) fn continue_transfer_space_jettison(
        &mut self, targets: Vec<(String, i64)>, issued_idx: usize, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        info!(issued_idx, target_count = targets.len(), outcome = %api_outcome_label(last.as_ref()), "transfer: continuing cargo-to-space jettison");
        let value = require_success(last)?;
        let last_msg = extract_result_message(&value);
        if has_error_payload(&value) {
            let (item_id, _) = &targets[issued_idx];
            info!(issued_idx, item_id, message = last_msg.as_deref().unwrap_or("(none)"), "transfer: cargo-to-space jettison error payload");
            return Ok(complete(completed_with_message(format!(
                "Jettison stopped on {item_id}: {}", last_msg.unwrap_or_else(|| "unknown upstream error".into())
            ))));
        }
        if issued_idx + 1 < targets.len() {
            return Ok(self.issue_transfer_space_jettison(targets, issued_idx + 1));
        }
        let count = targets.len();
        info!(target_count = count, message = last_msg.as_deref().unwrap_or("(fallback)"), "transfer: cargo-to-space jettison complete");
        Ok(complete(completed_with_message(last_msg.unwrap_or_else(|| format!("Jettisoned all cargo stacks ({count} item types).")))))
    }

    fn start_transfer_from_space(
        &mut self, state: &PlanningState, space_id: Option<String>, item_id: Option<String>, qty: Option<i64>,
    ) -> RuntimeOperation {
        info!(space_id = space_id.as_deref().unwrap_or("(any)"), item_id = item_id.as_deref().unwrap_or("(all)"), quantity = ?qty, visible_lootables = state.salvage.visible_lootables.len(), "transfer: resolving space loot targets");
        if state.cargo_capacity <= state.cargo_used {
            info!("transfer: space-to-cargo loot skipped because cargo is full");
            return complete(completed_with_message("Cargo full."));
        }
        let targets = space_loot_targets(state, space_id, item_id.as_deref(), qty);
        info!(target_count = targets.len(), "transfer: resolved space loot targets");
        if targets.is_empty() {
            let message = item_id.map_or_else(|| "No visible space loot; waiting...".into(), |id| format!("No {id} visible in space; waiting..."));
            info!(message = %message, "transfer: no space loot targets, waiting");
            return RuntimeOperation::CompleteAfterWait { message, resume_after: TICK_PAUSE };
        }
        self.issue_space_loot(targets, 0)
    }

    fn issue_space_loot(&mut self, targets: Vec<SpaceLootTarget>, idx: usize) -> RuntimeOperation {
        let target = &targets[idx];
        let mut payload = serde_json::json!({ "wreck_id": target.lootable_id });
        if let Some(item_id) = &target.item_id { payload["item_id"] = Value::String(item_id.clone()); }
        if let Some(quantity) = target.quantity { payload["quantity"] = Value::Number(quantity.into()); }
        info!(issued_idx = idx, target_count = targets.len(), wreck_id = %target.lootable_id, item_id = target.item_id.as_deref().unwrap_or("(all)"), quantity = ?target.quantity, action = "spacemolt_storage/loot", "transfer: issuing space-to-cargo storage loot");
        self.phase = Phase::SpaceLootLoop { targets, issued_idx: idx };
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_storage/loot".into(), payload: Some(payload) }
    }

    pub(super) fn continue_space_loot(
        &mut self, targets: Vec<SpaceLootTarget>, issued_idx: usize, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        info!(issued_idx, target_count = targets.len(), outcome = %api_outcome_label(last.as_ref()), "transfer: continuing space-to-cargo loot");
        match space_loot_outcome(last)? {
            SpaceLootOutcome::CargoFull(msg) => {
                info!(issued_idx, message = msg.as_deref().unwrap_or("(fallback)"), "transfer: space-to-cargo loot classified cargo-full");
                Ok(complete(completed_with_message(msg.unwrap_or_else(|| "Cargo full.".into()))))
            }
            SpaceLootOutcome::MissingLoot(msg) => {
                let wreck = &targets[issued_idx].lootable_id;
                info!(issued_idx, wreck_id = %wreck, message = msg.as_deref().unwrap_or("(fallback)"), "transfer: space-to-cargo loot classified missing, waiting");
                Ok(RuntimeOperation::WaitTick {
                    message: msg.unwrap_or_else(|| format!("Space loot target {wreck} is not available; waiting...")),
                    resume_after: TICK_PAUSE,
                })
            }
            SpaceLootOutcome::OtherError(msg) => {
                let wreck = &targets[issued_idx].lootable_id;
                info!(issued_idx, wreck_id = %wreck, message = msg.as_deref().unwrap_or("(fallback)"), "transfer: space-to-cargo loot classified other error");
                Ok(complete(completed_with_message(format!(
                    "Space transfer stopped on {wreck}: {}", msg.unwrap_or_else(|| "unknown error".into())
                ))))
            }
            SpaceLootOutcome::Success(last_msg) => {
                if issued_idx + 1 < targets.len() {
                    info!(issued_idx, next_idx = issued_idx + 1, target_count = targets.len(), message = last_msg.as_deref().unwrap_or("(none)"), "transfer: space-to-cargo loot advancing to next target");
                    return Ok(self.issue_space_loot(targets, issued_idx + 1));
                }
                info!(issued_idx, target_count = targets.len(), message = last_msg.as_deref().unwrap_or("(fallback)"), "transfer: space-to-cargo loot complete");
                Ok(complete(completed_with_message(last_msg.unwrap_or_else(|| "Transferred visible space loot.".into()))))
            }
        }
    }
}

fn api_outcome_label(outcome: Option<&ApiOutcome>) -> &'static str {
    match outcome {
        Some(ApiOutcome::Success(_)) => "success",
        Some(ApiOutcome::Failure(e)) if e.is_network() && e.is_transient() => "network-transient-failure",
        Some(ApiOutcome::Failure(e)) if e.is_network() => "network-failure",
        Some(ApiOutcome::Failure(e)) if e.is_transient() => "transient-failure",
        Some(ApiOutcome::Failure(_)) => "failure",
        None => "none",
    }
}

fn space_loot_outcome(last: Option<ApiOutcome>) -> Result<SpaceLootOutcome, OperationFailure> {
    match last {
        Some(ApiOutcome::Success(v)) => {
            let msg = extract_result_message(&v);
            if !has_error_payload(&v) { return Ok(SpaceLootOutcome::Success(msg)); }
            let code = error_code(&v).unwrap_or_default();
            if matches!(code.to_ascii_lowercase().as_str(), "no_cargo_space" | "cargo_full" | "no_space") {
                return Ok(SpaceLootOutcome::CargoFull(msg));
            }
            if is_missing_space_loot(&code, msg.as_deref()) { return Ok(SpaceLootOutcome::MissingLoot(msg)); }
            Ok(SpaceLootOutcome::OtherError(msg))
        }
        Some(ApiOutcome::Failure(e)) if is_missing_space_loot(e.server_code().unwrap_or_default(), e.upstream_message()) => {
            Ok(SpaceLootOutcome::MissingLoot(None))
        }
        Some(ApiOutcome::Failure(e)) if e.upstream_message().is_some_and(is_no_space_storage_message) => {
            Ok(SpaceLootOutcome::CargoFull(None))
        }
        Some(ApiOutcome::Failure(e)) => Err(e),
        None => Err(OperationFailure::Policy("planner expected an API response".into())),
    }
}

fn transfer_endpoint_arg(command: &ResolvedAction, idx: usize) -> Result<TransferEndpointArg, OperationFailure> {
    let raw = command.args.get(idx).and_then(ActionArg::as_str)
        .ok_or_else(|| OperationFailure::InvalidIntent("transfer endpoint is missing".into()))?;
    if let Some(tag) = raw.strip_prefix("faction:") { return Ok(TransferEndpointArg::FactionTag(tag.into())); }
    if let Some(name) = raw.strip_prefix("player:") { return Ok(TransferEndpointArg::Player(name.into())); }
    if let Some(id) = raw.strip_prefix("space:") { return Ok(TransferEndpointArg::Space(Some(id.into()))); }
    if let Some(id) = raw.strip_prefix("commission:") { return Ok(TransferEndpointArg::Commission(id.into())); }
    match raw {
        "cargo" => Ok(TransferEndpointArg::Cargo),
        "storage" => Ok(TransferEndpointArg::Storage),
        "faction" => Ok(TransferEndpointArg::Faction),
        "space" => Ok(TransferEndpointArg::Space(None)),
        _ => Err(OperationFailure::InvalidIntent(format!("unknown transfer endpoint '{raw}'"))),
    }
}

fn transfer_quantity_arg(command: &ResolvedAction, idx: usize) -> Option<i64> {
    match command.args.get(idx) {
        Some(ActionArg::Integer(q)) => Some(*q),
        Some(a) if a.as_str() == Some("all") => None,
        Some(a) => a.as_str()?.parse().ok(),
        None => None,
    }
}

fn transfer_items_arg(command: &ResolvedAction, count: usize) -> Result<(Vec<TransferItemRequest>, usize), OperationFailure> {
    if count == 0 { return Err(OperationFailure::InvalidIntent("transfer items count must be positive".into())); }
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let idx = 2 + i * 2;
        let item_id = command.args.get(idx).and_then(ActionArg::as_str)
            .ok_or_else(|| OperationFailure::InvalidIntent("transfer items requires an item id".into()))?;
        let Some(ActionArg::Integer(quantity)) = command.args.get(idx + 1) else {
            return Err(OperationFailure::InvalidIntent("transfer items requires an item quantity".into()));
        };
        if *quantity <= 0 {
            return Err(OperationFailure::InvalidIntent("transfer item quantity must be positive".into()));
        }
        items.push(TransferItemRequest { item_id: Some(item_id.into()), quantity: Some(*quantity) });
    }
    Ok((items, 2 + count * 2))
}

fn source_map<'a>(state: &'a PlanningState, from: &TransferEndpointArg) -> Option<&'a HashMap<String, i64>> {
    match from {
        TransferEndpointArg::Cargo => Some(&state.cargo),
        TransferEndpointArg::Storage => state.current_poi.as_ref().and_then(|p| state.storage.get(p)),
        TransferEndpointArg::Faction => Some(&state.faction_storage),
        _ => None,
    }
}

fn source_quantity(state: &PlanningState, from: &TransferEndpointArg, item_id: &str) -> i64 {
    source_map(state, from).and_then(|m| m.get(item_id)).copied().unwrap_or(0)
}

fn transfer_source_targets(state: &PlanningState, from: &TransferEndpointArg, requests: &[TransferItemRequest]) -> Vec<(String, i64)> {
    let mut targets = Vec::new();
    for req in requests {
        match req.item_id.as_deref() {
            None => {
                let mut all: Vec<_> = source_map(state, from).into_iter().flatten()
                    .filter(|(_, &q)| q > 0).map(|(id, &q)| (id.clone(), q)).collect();
                all.sort_by(|a, b| a.0.cmp(&b.0));
                targets.extend(all);
            }
            Some(item_id) => {
                let avail = source_quantity(state, from, item_id);
                let qty = req.quantity.unwrap_or(avail).min(avail).max(0);
                if qty > 0 { targets.push((item_id.to_string(), qty)); }
            }
        }
    }
    targets
}

fn size_targets_to_cargo(state: &PlanningState, targets: Vec<(String, i64)>) -> Vec<(String, i64)> {
    let mut free = (state.cargo_capacity - state.cargo_used).max(0);
    targets.into_iter().filter_map(|(id, qty)| {
        let sz = state.item_cargo_size(&id).max(1);
        let units = (free / sz).min(qty);
        (units > 0).then(|| { free -= units * sz; (id, units) })
    }).collect()
}

fn store_token(endpoint: &TransferEndpointArg) -> Option<String> {
    match endpoint {
        TransferEndpointArg::Storage => Some("self".into()),
        TransferEndpointArg::Faction => Some("faction".into()),
        TransferEndpointArg::FactionTag(tag) => Some(format!("faction:{tag}")),
        TransferEndpointArg::Player(name) => Some(name.clone()),
        _ => None,
    }
}

fn deposit_source_token(endpoint: &TransferEndpointArg) -> Option<String> {
    match endpoint {
        TransferEndpointArg::Cargo => Some("cargo".into()),
        TransferEndpointArg::Storage => Some("storage".into()),
        TransferEndpointArg::Faction => Some("faction".into()),
        _ => None,
    }
}

fn ensure_explicit_quantities_available(
    state: &PlanningState, from: &TransferEndpointArg, requests: &[TransferItemRequest],
) -> Result<(), OperationFailure> {
    if !matches!(from, TransferEndpointArg::Cargo | TransferEndpointArg::Storage | TransferEndpointArg::Faction) {
        return Ok(());
    }
    for req in requests {
        let (Some(item_id), Some(qty)) = (req.item_id.as_deref(), req.quantity) else { continue; };
        let avail = source_quantity(state, from, item_id);
        if avail < qty {
            return Err(OperationFailure::Policy(format!(
                "Cannot transfer {qty} {item_id} from {}; only {avail} available.", from.as_text()
            )));
        }
    }
    Ok(())
}

fn empty_transfer_message(from: &TransferEndpointArg, requests: &[TransferItemRequest], all_items: bool) -> String {
    if all_items {
        return match from {
            TransferEndpointArg::Cargo => "No cargo to transfer.".into(),
            _ => format!("No items in {}.", from.as_text()),
        };
    }
    let requested: Vec<_> = requests.iter().filter_map(|r| r.item_id.as_deref()).collect();
    match requested.as_slice() {
        [item_id] => format!("No {item_id} in {}.", from.as_text()),
        [] => "Nothing to transfer.".into(),
        _ => format!("None of the specified items are in {}.", from.as_text()),
    }
}

fn single_optional_item_request(requests: &[TransferItemRequest]) -> Result<&TransferItemRequest, OperationFailure> {
    match requests {
        [req] => Ok(req),
        _ => Err(OperationFailure::InvalidIntent("this transfer source only supports one item request".into())),
    }
}

fn space_loot_targets(
    state: &PlanningState, space_id: Option<String>, item_id: Option<&str>, qty: Option<i64>,
) -> Vec<SpaceLootTarget> {
    let mut remaining = qty.unwrap_or(i64::MAX).max(0);
    let mut free = (state.cargo_capacity - state.cargo_used).max(0);
    let mut targets = Vec::new();
    for lootable in &state.salvage.visible_lootables {
        if space_id.as_deref().is_some_and(|id| lootable.id != id) { continue; }
        if let Some(item_id) = item_id {
            if remaining <= 0 || free <= 0 { break; }
            let avail: i64 = lootable.cargo.iter().filter(|i| i.item_id == item_id).map(|i| i.quantity.max(0)).sum();
            let q = avail.min(remaining).min(cargo_fittable_units(state, item_id, free));
            if q <= 0 { continue; }
            remaining -= q;
            free -= q * state.item_cargo_size(item_id).max(1);
            targets.push(SpaceLootTarget { lootable_id: lootable.id.clone(), item_id: Some(item_id.into()), quantity: Some(q) });
        } else {
            for item in lootable.cargo.iter().filter(|i| i.quantity > 0) {
                if free <= 0 { break; }
                let q = item.quantity.min(cargo_fittable_units(state, &item.item_id, free));
                if q <= 0 { continue; }
                free -= q * state.item_cargo_size(&item.item_id).max(1);
                targets.push(SpaceLootTarget { lootable_id: lootable.id.clone(), item_id: Some(item.item_id.clone()), quantity: Some(q) });
            }
        }
    }
    targets
}

fn is_missing_space_loot(code: &str, message: Option<&str>) -> bool {
    code.to_ascii_lowercase().contains("not_found")
        || message.is_some_and(|m| { let m = m.to_ascii_lowercase(); m.contains("not_found") || m.contains("item not in wreck") })
}

pub(super) fn continue_storage_batch(
    count: usize, all_cargo: bool, allow_no_space_success: bool, last: Option<ApiOutcome>,
) -> Result<RuntimeOperation, OperationFailure> {
    let value = match last {
        Some(ApiOutcome::Success(v)) => v,
        Some(ApiOutcome::Failure(e)) if allow_no_space_success && e.upstream_message().is_some_and(is_no_space_storage_message) => {
            return Ok(complete(completed_with_message("Cargo full.")));
        }
        Some(ApiOutcome::Failure(e)) => return Err(e),
        None => return Err(OperationFailure::Policy("planner expected an API response".into())),
    };
    if has_error_payload(&value) {
        if allow_no_space_success && (error_code(&value).as_deref().is_some_and(is_no_space_storage_message)
            || extract_result_message(&value).as_deref().is_some_and(is_no_space_storage_message))
        {
            return Ok(complete(completed_with_message("Cargo full.")));
        }
        return Ok(complete(completed_with_message(format!(
            "Storage transfer failed: {}", extract_result_message(&value).unwrap_or_else(|| "unknown upstream error".into())
        ))));
    }
    let fallback = if all_cargo {
        format!("Transferred all cargo stacks ({count} item types).")
    } else {
        format!("Transferred {count} item type(s).")
    };
    Ok(complete(completed_with_message(extract_result_message(&value).unwrap_or(fallback))))
}

fn is_no_space_storage_message(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    ["no_space", "no cargo space", "not enough cargo space", "cargo full"].iter().any(|n| m.contains(n))
}
