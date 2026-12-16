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

use prayer_actions::{TransferEndpoint, TransferRequest, TransferSubject};

fn endpoint_text(endpoint: &TransferEndpoint) -> String {
    match endpoint {
        TransferEndpoint::Cargo => "cargo".into(),
        TransferEndpoint::Storage => "storage".into(),
        TransferEndpoint::Ship(id) => format!("ship:{id}"),
        TransferEndpoint::Faction => "faction".into(),
        TransferEndpoint::FactionTag(tag) => format!("faction:{tag}"),
        TransferEndpoint::Player(name) => format!("player:{name}"),
        TransferEndpoint::Space(Some(id)) => format!("space:{id}"),
        TransferEndpoint::Space(None) => "space".into(),
        TransferEndpoint::Commission(id) => format!("commission:{id}"),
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

    pub(super) fn start_transfer(&mut self, state: &PlanningState, req: &TransferRequest) -> Result<RuntimeOperation, OperationFailure> {
        let from = req.from.clone();
        let to = req.to.clone();
        match &req.subject {
            TransferSubject::Items { items } => {
                if items.is_empty() {
                    return Err(OperationFailure::InvalidIntent("transfer items count must be positive".into()));
                }
                let mut requests = Vec::with_capacity(items.len());
                for item in items {
                    let qty = i64::try_from(item.quantity).ok().filter(|&q| q > 0)
                        .ok_or_else(|| OperationFailure::InvalidIntent("transfer item quantity must be positive".into()))?;
                    requests.push(TransferItemRequest { item_id: Some(item.id.0.clone()), quantity: Some(qty) });
                }
                self.start_transfer_item_requests(state, requests, from, to)
            }
            TransferSubject::AllCargo => {
                self.start_transfer_item_requests(state, vec![TransferItemRequest { item_id: None, quantity: None }], from, to)
            }
            TransferSubject::Item { id, quantity } => {
                let qty = quantity.map(|q| i64::try_from(q).unwrap_or(i64::MAX));
                self.start_transfer_item_requests(state, vec![TransferItemRequest { item_id: Some(id.0.clone()), quantity: qty }], from, to)
            }
            TransferSubject::Credits { quantity } => {
                let qty = i64::try_from(*quantity).unwrap_or(i64::MAX);
                self.start_transfer_credits(state, qty, from, to)
            }
            TransferSubject::Ship { id } => self.start_transfer_ship(state, id.clone(), from, to),
            TransferSubject::Module { id } => {
                let (TransferEndpoint::Space(Some(wreck_id)), TransferEndpoint::Cargo) = (&from, &to) else {
                    return Err(OperationFailure::InvalidIntent("module transfers require 'from space <wreck_id> to cargo'".into()));
                };
                Ok(self.final_call("spacemolt_storage/loot", Some(serde_json::json!({"wreck_id": wreck_id, "module_id": id}))))
            }
        }
    }

    fn start_transfer_item_requests(
        &mut self, state: &PlanningState, requests: Vec<TransferItemRequest>,
        from: TransferEndpoint, to: TransferEndpoint,
    ) -> Result<RuntimeOperation, OperationFailure> {
        info!(from = %endpoint_text(&from), to = %endpoint_text(&to), request_count = requests.len(), "transfer: planning item transfer");
        if let TransferEndpoint::Commission(commission_id) = &to {
            if from != TransferEndpoint::Cargo {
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
        if let TransferEndpoint::Space(id) = from {
            if to != TransferEndpoint::Cargo {
                return Err(OperationFailure::InvalidIntent(format!("cannot transfer from space to {}", endpoint_text(&to))));
            }
            let req = single_optional_item_request(&requests)?;
            info!(space_id = id.as_deref().unwrap_or("(any)"), item_id = req.item_id.as_deref().unwrap_or("(all)"), quantity = ?req.quantity, visible_lootables = state.salvage.visible_lootables.len(), "transfer: planning space-to-cargo loot");
            return Ok(self.start_transfer_from_space(state, id, req.item_id.clone(), req.quantity));
        }

        let all_items = matches!(requests.as_slice(), [TransferItemRequest { item_id: None, quantity: None }]);
        let mut targets = transfer_source_targets(state, &from, &requests);
        if let TransferEndpoint::Space(pile) = &to {
            if pile.is_some() {
                return Err(OperationFailure::InvalidIntent("cannot transfer to a specific space pile".into()));
            }
            if from != TransferEndpoint::Cargo {
                return Err(OperationFailure::InvalidIntent(format!("cannot transfer items from {}", endpoint_text(&from))));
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

        let all_cargo = all_items && from == TransferEndpoint::Cargo;
        if to == TransferEndpoint::Cargo {
            targets = size_targets_to_cargo(state, targets);
            if targets.is_empty() { return Ok(complete(completed_with_message("Cargo full."))); }
            let store = store_token(&from).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer items from {}", endpoint_text(&from))))?;
            return Ok(self.issue_storage("withdraw", serde_json::json!({ "target": store }), targets, all_cargo, all_items));
        }
        let target = store_token(&to).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer from {} to {}", endpoint_text(&from), endpoint_text(&to))))?;
        let source = deposit_source_token(&from).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer items from {}", endpoint_text(&from))))?;
        Ok(self.issue_storage("deposit", serde_json::json!({ "source": source, "target": target }), targets, all_cargo, false))
    }

    fn start_transfer_credits(
        &mut self, state: &PlanningState, quantity: i64, from: TransferEndpoint, to: TransferEndpoint,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if quantity <= 0 {
            return Err(OperationFailure::InvalidIntent("transfer credits requires a positive quantity".into()));
        }
        if let Some(op) = self.ensure_docked_step(state, false) { return Ok(op); }
        let (action, payload) = match (&from, &to) {
            (TransferEndpoint::Faction, TransferEndpoint::Cargo) => (
                "withdraw", serde_json::json!({ "target": "faction", "item_id": "credits", "quantity": quantity }),
            ),
            (TransferEndpoint::Cargo, _) => {
                let target = store_token(&to).ok_or_else(|| OperationFailure::InvalidIntent(format!("cannot transfer credits to {}", endpoint_text(&to))))?;
                ("deposit", serde_json::json!({ "source": "cargo", "target": target, "item_id": "credits", "quantity": quantity }))
            }
            _ => return Err(OperationFailure::InvalidIntent(format!("cannot transfer credits from {} to {}", endpoint_text(&from), endpoint_text(&to)))),
        };
        self.phase = Phase::AwaitStorageBatch { count: 1, all_cargo: false, allow_no_space_success: false };
        Ok(RuntimeOperation::SpaceMoltAction { action: format!("spacemolt_storage/{action}"), payload: Some(payload) })
    }

    fn start_transfer_ship(
        &mut self, _state: &PlanningState, ship_id: String, from: TransferEndpoint, to: TransferEndpoint,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if !matches!(from, TransferEndpoint::Cargo | TransferEndpoint::Storage) {
            return Err(OperationFailure::InvalidIntent(format!("cannot transfer ship from {}", endpoint_text(&from))));
        }
        let (target, is_faction) = match to {
            TransferEndpoint::Player(player) => (player, false),
            TransferEndpoint::Faction => ("faction".into(), true),
            _ => return Err(OperationFailure::InvalidIntent(format!("cannot transfer ship to {}", endpoint_text(&to)))),
        };
        let mut payload = serde_json::json!({ "target": target, "item_id": ship_id });
        if matches!(from, TransferEndpoint::Storage) && !is_faction {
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

fn source_map<'a>(state: &'a PlanningState, from: &TransferEndpoint) -> Option<&'a HashMap<String, i64>> {
    match from {
        TransferEndpoint::Cargo => Some(&state.cargo),
        TransferEndpoint::Storage => state.current_poi.as_ref().and_then(|p| state.storage.get(p)),
        TransferEndpoint::Faction => Some(&state.faction_storage),
        _ => None,
    }
}

fn source_quantity(state: &PlanningState, from: &TransferEndpoint, item_id: &str) -> i64 {
    source_map(state, from).and_then(|m| m.get(item_id)).copied().unwrap_or(0)
}

fn transfer_source_targets(state: &PlanningState, from: &TransferEndpoint, requests: &[TransferItemRequest]) -> Vec<(String, i64)> {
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

fn store_token(endpoint: &TransferEndpoint) -> Option<String> {
    match endpoint {
        TransferEndpoint::Storage => Some("self".into()),
        TransferEndpoint::Faction => Some("faction".into()),
        TransferEndpoint::FactionTag(tag) => Some(format!("faction:{tag}")),
        TransferEndpoint::Player(name) => Some(name.clone()),
        _ => None,
    }
}

fn deposit_source_token(endpoint: &TransferEndpoint) -> Option<String> {
    match endpoint {
        TransferEndpoint::Cargo => Some("cargo".into()),
        TransferEndpoint::Storage => Some("storage".into()),
        TransferEndpoint::Faction => Some("faction".into()),
        _ => None,
    }
}

fn ensure_explicit_quantities_available(
    state: &PlanningState, from: &TransferEndpoint, requests: &[TransferItemRequest],
) -> Result<(), OperationFailure> {
    if !matches!(from, TransferEndpoint::Cargo | TransferEndpoint::Storage | TransferEndpoint::Faction) {
        return Ok(());
    }
    for req in requests {
        let (Some(item_id), Some(qty)) = (req.item_id.as_deref(), req.quantity) else { continue; };
        let avail = source_quantity(state, from, item_id);
        if avail < qty {
            return Err(OperationFailure::Policy(format!(
                "Cannot transfer {qty} {item_id} from {}; only {avail} available.", endpoint_text(from)
            )));
        }
    }
    Ok(())
}

fn empty_transfer_message(from: &TransferEndpoint, requests: &[TransferItemRequest], all_items: bool) -> String {
    if all_items {
        return match from {
            TransferEndpoint::Cargo => "No cargo to transfer.".into(),
            _ => format!("No items in {}.", endpoint_text(from)),
        };
    }
    let requested: Vec<_> = requests.iter().filter_map(|r| r.item_id.as_deref()).collect();
    match requested.as_slice() {
        [item_id] => format!("No {item_id} in {}.", endpoint_text(from)),
        [] => "Nothing to transfer.".into(),
        _ => format!("None of the specified items are in {}.", endpoint_text(from)),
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
