//! Engine-owned planning for high-level commands.

mod battle;
pub(crate) mod command_map;
mod context;
mod docking;
mod market;
mod mining;
mod navigation;
mod operation;
mod passthrough;
pub(crate) mod responses;
mod social;
mod transfer;

pub use operation::{ApiOutcome, RuntimeOperation, TICK_PAUSE};

use std::collections::{HashMap, HashSet};
use prayer_actions::{Action, ActionArg, ResolvedAction};
use serde_json::Value;
use tracing::debug;

use crate::engine::{ActiveCommandState, EngineExecutionResult, GoState, MineState, RefuelState, WaitState};
use crate::navigation::{
    nearest_find_navigation_target, nearest_mining_poi, nearest_refuel_station,
    ordered_find_target_systems, resolve_go_target,
};
use crate::operation_failure::OperationFailure;
use crate::read_context::{PlanningState, RuntimeReadContext};

use self::command_map::{args_to_generated_payload, craft_args_to_payload, resolve_command, DockingRequirement};
use self::context::Phase;
use self::responses::{
    complete, completed_with_api_message, completed_with_message, error_code,
    extract_crossing_order_ids, extract_result_message, halted_with_message, has_error_payload,
    incomplete_with_api_message, incomplete_with_message, is_mine_depleted,
};
use self::transfer::continue_storage_batch;

/// Plans the operations of one command tick.
pub struct CommandPlanner {
    command: ResolvedAction,
    continuation: Option<ActiveCommandState>,
    mining_blacklist: HashSet<String>,
    phase: Phase,
}

impl CommandPlanner {
    pub fn from_action(
        action: Action,
        continuation: Option<ActiveCommandState>,
        mining_blacklist: HashSet<String>,
    ) -> Result<Self, crate::action_resolution::ActionBridgeError> {
        Ok(Self::new(crate::action_resolution::resolve_action(action)?, continuation, mining_blacklist))
    }

    pub fn new(
        command: ResolvedAction,
        continuation: Option<ActiveCommandState>,
        mining_blacklist: HashSet<String>,
    ) -> Self {
        Self { command, continuation, mining_blacklist, phase: Phase::Start }
    }

    pub(super) fn final_call(&mut self, action: impl Into<String>, payload: Option<Value>) -> RuntimeOperation {
        self.phase = Phase::AwaitFinalCall;
        RuntimeOperation::SpaceMoltAction { action: action.into(), payload }
    }

    #[cfg(test)]
    pub(crate) fn next(&mut self, state: &PlanningState, last: Option<ApiOutcome>) -> Result<RuntimeOperation, OperationFailure> {
        let context = RuntimeReadContext::for_command(state, &self.command.action);
        self.next_with_context(&context, last)
    }

    pub fn next_with_context(
        &mut self,
        context: &RuntimeReadContext,
        last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let state = context.planning_state();
        match std::mem::replace(&mut self.phase, Phase::Finished) {
            Phase::Start => self.start(context),
            Phase::AwaitPositioning { message } => { require_success(last)?; Ok(complete(incomplete_with_message(message))) }
            Phase::AwaitFinalCall => Ok(complete(completed_with_api_message(&require_success(last)?))),
            Phase::TransferSpaceJettisonLoop { targets, issued_idx } => self.continue_transfer_space_jettison(targets, issued_idx, last),
            Phase::SpaceLootLoop { targets, issued_idx } => self.continue_space_loot(targets, issued_idx, last),
            Phase::AwaitTransitCall { destination, message } => self.continue_transit_call(destination, message, last),
            Phase::AwaitTransitConfirm { destination, message, original_error } => {
                continue_transit_confirm(state, &destination, message, original_error, last)
            }
            Phase::AwaitSurveyThenExplore { targets } => self.find_explore(state, targets),
            Phase::AwaitMineStrike { target_poi } => self.continue_mine(target_poi, last),
            Phase::AwaitStorageBatch { count, all_cargo, allow_no_space_success } => {
                continue_storage_batch(count, all_cargo, allow_no_space_success, last)
            }
            Phase::AwaitBuyOrder { item_id, quantity, price_each } => self.continue_buy_order(state, item_id, quantity, price_each, last),
            Phase::CancelThenRetryBuy { order_ids, issued_idx, item_id, quantity, price_each } => {
                self.continue_cancel_then_retry_buy(order_ids, issued_idx, item_id, quantity, price_each, last)
            }
            Phase::AwaitCrossingBuyRefresh { item_id, quantity, price_each } => {
                self.continue_crossing_buy_refresh(state, item_id, quantity, price_each, last)
            }
            Phase::AwaitCrossingBuyWithdraw { item_id, remaining_quantity, price_each, withdrawn_quantity } => {
                self.continue_crossing_buy_withdraw(item_id, remaining_quantity, price_each, withdrawn_quantity, last)
            }
            Phase::SellLoop { targets, issued_idx } => self.continue_sell(targets, issued_idx, last),
            Phase::CancelOrdersLoop { order_ids, issued_idx, item_id, canceled, errors } => {
                self.continue_cancel_orders(order_ids, issued_idx, item_id, canceled, errors, last)
            }
            Phase::Finished => Err(OperationFailure::Policy("command tick already finished".into())),
        }
    }

    /// Continuation state to persist back into the engine after this tick.
    pub fn continuation(&self) -> Option<ActiveCommandState> { self.continuation.clone() }

    fn start(&mut self, context: &RuntimeReadContext) -> Result<RuntimeOperation, OperationFailure> {
        let state = context.planning_state();
        let action = self.command.action.to_ascii_lowercase();
        if action == "halt" {
            return Ok(complete(halted_with_message("Script halted.")));
        }
        if state.in_transit && !command_can_run_in_transit(&self.command) {
            return Ok(RuntimeOperation::WaitTick { message: transit_wait_message(state), resume_after: TICK_PAUSE });
        }

        match action.as_str() {
            "accept_shipment" | "deliver_shipment" => {
                let req = required_text_arg(&self.command, 0, &action)?;
                let intent = serde_json::from_str(req).map_err(|e| OperationFailure::InvalidIntent(e.to_string()))?;
                let (key, payload) = shipment_call(&intent)
                    .ok_or_else(|| OperationFailure::InvalidIntent("invalid shipment".into()))?;
                Ok(self.final_call(key, Some(payload)))
            }
            "facility_job_add" => {
                let req = required_text_arg(&self.command, 0, "facility_job_add")?;
                serde_json::from_str(req).map(RuntimeOperation::FacilityJobAdd)
                    .map_err(|e| OperationFailure::InvalidIntent(e.to_string()))
            }
            "wait" => Ok(self.start_wait()),
            "direct_go" => self.direct_go(state),
            "mine_at" => {
                let poi = required_text_arg(&self.command, 1, "mine_at")?;
                let resource = required_text_arg(&self.command, 0, "mine_at")?;
                if state.current_poi.as_deref() != Some(poi)
                    || state.docked
                    || !state.galaxy.poi_records.get(poi).is_some_and(|p| {
                        Some(p.system_id.as_str()) == state.system.as_deref()
                            && p.resources.iter().any(|r| r.resource_id == resource)
                    })
                {
                    return Err(OperationFailure::InvalidIntent("approved mining POI or resource changed".into()));
                }
                if state.cargo_pct >= 100 {
                    return Ok(complete(completed_with_message("Cargo is full.")));
                }
                self.phase = Phase::AwaitMineStrike { target_poi: poi.to_owned() };
                Ok(RuntimeOperation::SpaceMoltAction { action: "spacemolt/mine".into(), payload: None })
            }
            "transfer_at" => {
                let Some(ActionArg::PoiId(poi)) = self.command.args.pop() else {
                    return Err(OperationFailure::InvalidIntent("missing transfer POI".into()));
                };
                if !state.docked || state.current_poi.as_ref() != Some(&poi) || !matches!(plan_ensure_docked(state, false), DockPlan::Ready) {
                    return Err(OperationFailure::InvalidIntent("wrong transfer dock".into()));
                }
                self.start_transfer(state)
            }
            "go" => self.start_go(state),
            "refuel" if self.command.args.is_empty() => self.start_refuel(state),
            "refuel" => self.start_passthrough(state),
            "find" => self.start_find(state),
            "mine" => self.start_mine(state),
            "transfer" => self.start_transfer(state),
            "buy" => self.start_buy(state),
            "sell" => self.start_sell(state),
            "cancel_buy" => self.start_cancel_orders(state, OrderSide::Buy),
            "cancel_sell" => self.start_cancel_orders(state, OrderSide::Sell),
            "dock" => Ok(self.start_dock(state)),
            "set_home" => self.start_set_home(state),
            "say" => self.start_say(),
            "flee" => Ok(self.issue_battle_stance("flee")),
            "fight" => Ok(self.issue_battle_stance("fire")),
            "stance" => self.start_battle_stance(),
            "target" => self.start_battle_target(),
            "advance" | "retreat" => Ok(self.issue_simple_battle_action(&action)),
            "reload" => self.start_battle_reload(),
            "attack" => self.start_attack(),
            "scan" => Ok(self.start_scan()),
            "unload_passenger" => self.start_unload_passenger(state),
            _ => self.start_passthrough(state),
        }
    }

    fn start_wait(&mut self) -> RuntimeOperation {
        let mut wait = match self.continuation.take() {
            Some(ActiveCommandState::Wait(w)) => w,
            _ => {
                let ticks = parse_wait_ticks(&self.command);
                WaitState { total_ticks: ticks, remaining_ticks: ticks, origin: None }
            }
        };
        if wait.remaining_ticks == 0 {
            let total = wait.total_ticks;
            self.continuation = Some(ActiveCommandState::Wait(wait));
            return complete(completed_with_message(format!("Waited {total} tick(s).")));
        }
        wait.remaining_ticks -= 1;
        let message = format!("Waiting ({} tick(s) remaining)...", wait.remaining_ticks + 1);
        self.continuation = Some(ActiveCommandState::Wait(wait));
        RuntimeOperation::WaitTick { message, resume_after: TICK_PAUSE }
    }
}

fn continue_transit_confirm(
    state: &PlanningState,
    destination: &str,
    message: String,
    original_error: OperationFailure,
    last: Option<ApiOutcome>,
) -> Result<RuntimeOperation, OperationFailure> {
    if matches!(last, Some(ApiOutcome::Success(_)))
        && state.in_transit
        && (state.transit_dest_system.as_deref() == Some(destination)
            || state.transit_dest_poi.as_deref() == Some(destination))
    {
        debug!(destination, error = %original_error, "transit request failed but state confirms transit started");
        return Ok(complete(incomplete_with_message(message)));
    }
    Err(original_error)
}

#[derive(Debug, Clone, Copy)]
enum OrderSide { Buy, Sell }

/// Derive the mutation payload from the original intent for dispatch and receipt matching.
pub fn shipment_call(intent: &Action) -> Option<(&'static str, Value)> {
    use spacemolt_lib_rs::commands::{SpacemoltShippingAcceptParams, SpacemoltShippingDeliverParams};
    match intent {
        Action::AcceptShipment(r) => Some(("spacemolt_shipping/accept", serde_json::json!(SpacemoltShippingAcceptParams {
            shipment_id: r.shipment_id.clone(), carrier: Some("player".into()),
        }))),
        Action::DeliverShipment(r) => Some(("spacemolt_shipping/deliver", serde_json::json!(SpacemoltShippingDeliverParams {
            shipment_id: Some(r.shipment_id.clone()), package_id: None,
        }))),
        _ => None,
    }
}

fn arg_as_i64(command: &ResolvedAction, idx: usize) -> Option<i64> {
    command.args.get(idx).and_then(|arg| match arg {
        ActionArg::Integer(v) => Some(*v),
        other => other.as_str()?.parse::<i64>().ok(),
    })
}

fn parse_positive_i64(command: &ResolvedAction, idx: usize, default: i64) -> i64 {
    arg_as_i64(command, idx).unwrap_or(default).max(1)
}

fn optional_positive_i64(command: &ResolvedAction, idx: usize) -> Option<i64> {
    arg_as_i64(command, idx).filter(|v| *v > 0)
}

fn explicit_sell_order_mode(command: &ResolvedAction) -> Result<bool, OperationFailure> {
    explicit_order_mode(command, 3, "sell")
}

fn explicit_order_mode(command: &ResolvedAction, idx: usize, verb: &str) -> Result<bool, OperationFailure> {
    let Some(mode) = command.args.get(idx).and_then(ActionArg::as_str) else { return Ok(false); };
    if matches!(mode, "order" | "rest" | "resting") {
        Ok(true)
    } else {
        Err(OperationFailure::InvalidIntent(format!("unsupported {verb} mode '{mode}'")))
    }
}

fn cargo_fittable_units(state: &PlanningState, item_id: &str, free: i64) -> i64 {
    free / state.item_cargo_size(item_id).max(1)
}

fn collect_sell_targets(state: &PlanningState, item: Option<&str>, require_market: bool) -> Vec<(String, i64)> {
    let available = sellable_inventory(state);
    let ok = |id: &str| !require_market || is_sellable(state, id);
    if let Some(id) = item {
        let qty = available.get(id).copied().unwrap_or(0);
        return if qty > 0 && ok(id) { vec![(id.to_string(), qty)] } else { Vec::new() };
    }
    available.into_iter().filter(|(id, qty)| *qty > 0 && ok(id)).collect()
}

fn sell_targets(state: &PlanningState, item: Option<&str>) -> Vec<(String, i64)> { collect_sell_targets(state, item, true) }
fn sell_order_targets(state: &PlanningState, item: Option<&str>) -> Vec<(String, i64)> { collect_sell_targets(state, item, false) }

fn sellable_inventory(state: &PlanningState) -> HashMap<String, i64> {
    let mut available = state.cargo.as_ref().clone();
    if let Some(storage) = state.storage_at_current_location() {
        for (item_id, qty) in storage { *available.entry(item_id.clone()).or_insert(0) += qty; }
    }
    available
}

fn available_quantity_from_insufficient_items(message: &str) -> Option<i64> {
    message.strip_prefix("You have ")?.split_whitespace().next()?.parse().ok()
}

fn is_sellable(state: &PlanningState, item_id: &str) -> bool {
    state.market.buy_orders.get(item_id).is_some_and(|o| !o.is_empty())
        || state.market.sell_orders.get(item_id).is_some_and(|o| !o.is_empty())
}

fn find_exhausted_result(targets: &[String]) -> EngineExecutionResult {
    halted_with_message(if targets.is_empty() {
        "No unvisited systems or locations found anywhere in the galaxy!".to_string()
    } else {
        format!("Can't find {} anywhere in the known galaxy.", targets.join(", "))
    })
}

enum DockPlan {
    Ready,
    NoTarget,
    Issue { action: &'static str, payload: Option<Value>, message: String },
}

fn plan_ensure_docked(state: &PlanningState, requires_station: bool) -> DockPlan {
    let Some(target_poi) = dock_target_in_current_system(state, requires_station) else {
        return DockPlan::NoTarget;
    };
    if state.current_poi.as_deref() != Some(target_poi.as_str()) {
        if state.docked {
            return DockPlan::Issue { action: "undock", payload: None, message: format!("Undocking to reach {target_poi}...") };
        }
        return DockPlan::Issue {
            action: "travel",
            payload: Some(serde_json::json!(spacemolt_lib_rs::commands::SpacemoltTravelParams { id: target_poi.clone() })),
            message: format!("Traveling to {target_poi}..."),
        };
    }
    if !state.docked {
        return DockPlan::Issue { action: "dock", payload: None, message: format!("Docking at {target_poi}...") };
    }
    DockPlan::Ready
}

fn dock_target_in_current_system(state: &PlanningState, requires_station: bool) -> Option<String> {
    let sys = state.system.as_deref()?;
    let candidates: Vec<String> = state.galaxy.poi_records.values()
        .filter(|p| p.system_id == sys && if requires_station {
            p.info.poi_type.eq_ignore_ascii_case("station")
        } else {
            p.info.has_base || p.info.base_id.is_some()
        })
        .map(|p| p.id.clone())
        .collect();
    if let Some(cur) = state.current_poi.as_deref() {
        if candidates.iter().any(|c| c == cur) { return Some(cur.to_string()); }
    }
    candidates.into_iter().next()
}

pub(crate) fn parse_wait_ticks(command: &ResolvedAction) -> u64 {
    command.args.first().and_then(|arg| match arg {
        ActionArg::Integer(v) => u64::try_from(*v).ok(),
        other => other.as_str()?.parse::<u64>().ok(),
    }).unwrap_or(1).min(30)
}

fn command_can_run_in_transit(command: &ResolvedAction) -> bool {
    command.action.eq_ignore_ascii_case("scrap_ship")
        || (command.action.eq_ignore_ascii_case("transfer")
            && command.args.first().and_then(ActionArg::as_str) == Some("ship")
            && command.args.get(3).and_then(ActionArg::as_str).is_some_and(|e| e.starts_with("player:")))
}

pub(crate) fn transit_wait_message(state: &PlanningState) -> String {
    let dest = state.transit_dest_poi.as_deref().or(state.transit_dest_system.as_deref()).unwrap_or("destination");
    let kind = state.transit_type.as_deref().unwrap_or("transit");
    format!("In {kind} to {dest}; waiting...")
}

fn require_success(last: Option<ApiOutcome>) -> Result<Value, OperationFailure> {
    match last {
        Some(ApiOutcome::Success(v)) => Ok(v),
        Some(ApiOutcome::Failure(e)) => Err(e),
        None => Err(OperationFailure::Policy("planner expected an API response".into())),
    }
}

enum BuyOrderOutcome { Placed(Value), Crossing(Value) }

fn buy_order_outcome(last: Option<ApiOutcome>) -> Result<BuyOrderOutcome, OperationFailure> {
    match last {
        Some(ApiOutcome::Success(v)) if error_code(&v).as_deref() == Some("crossing_order") => Ok(BuyOrderOutcome::Crossing(v)),
        Some(ApiOutcome::Success(v)) => Ok(BuyOrderOutcome::Placed(v)),
        Some(ApiOutcome::Failure(e)) => {
            if e.server_code() == Some("crossing_order") {
                if let Some(v) = e.structured_error_payload() { return Ok(BuyOrderOutcome::Crossing(v)); }
            }
            Err(e)
        }
        None => Err(OperationFailure::Policy("planner expected an API response".into())),
    }
}

fn is_mine_cargo_full_payload(v: &Value) -> bool {
    error_code(v).is_some_and(|c| matches!(c.to_ascii_lowercase().as_str(), "cargo_full" | "no_cargo_space" | "no_space"))
        || extract_result_message(v).is_some_and(|m| is_mine_cargo_full_message(&m))
}

fn is_mine_cargo_full_message(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    ["cargo_full", "no_space", "cargo hold is full", "cargo is full", "cargo full", "no cargo space", "not enough cargo space"]
        .iter().any(|needle| m.contains(needle))
}

fn is_mine_depleted_message(message: &str) -> bool { message.to_ascii_lowercase().contains("depleted") }
fn passenger_manifest_observed_empty(state: &PlanningState) -> bool { state.passengers.aboard_count == Some(0) }

fn known_find_target(state: &PlanningState, targets: &[String]) -> Option<String> {
    for target in targets {
        if let Some((res, pois)) = known_resource_locations(state, target) {
            return Some(format!("Found resource `{res}` at {}.", pois.join(", ")));
        }
        if let Some((poi, sys)) = known_poi_location(state, target) {
            return Some(format!("Found POI `{poi}` in `{sys}`."));
        }
    }
    None
}

fn unknown_find_target_message(state: &PlanningState, targets: &[String]) -> Option<String> {
    if targets.is_empty() || state.catalog.items.is_empty() { return None; }
    let resources: Vec<&str> = state.galaxy.poi_records.values()
        .flat_map(|p| p.resources.iter().map(|r| r.resource_id.as_str())).collect();
    let items: Vec<&str> = state.catalog.items.keys().map(String::as_str).collect();
    let parts: Vec<String> = targets.iter().filter_map(|target| {
        let lc = target.to_ascii_lowercase();
        let known = resources.iter().any(|id| id.eq_ignore_ascii_case(&lc))
            || items.iter().any(|id| id.eq_ignore_ascii_case(&lc))
            || state.galaxy.poi_records.values().any(|p| {
                p.id.eq_ignore_ascii_case(&lc) || p.info.base_id.as_deref().is_some_and(|b| b.eq_ignore_ascii_case(&lc))
            });
        if known { return None; }
        let suggestion = items.iter().chain(resources.iter()).find(|id| {
            let id_lc = id.to_ascii_lowercase();
            id_lc.contains(&lc) || lc.contains(&id_lc)
        }).copied();
        Some(match suggestion {
            Some(s) => format!("Unknown target `{target}`. Did you mean `{s}`?"),
            None => format!("Unknown target `{target}`."),
        })
    }).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn known_resource_locations(state: &PlanningState, target: &str) -> Option<(String, Vec<String>)> {
    let resource_id = state.galaxy.poi_records.values()
        .flat_map(|p| &p.resources)
        .find(|r| r.resource_id.eq_ignore_ascii_case(target))?
        .resource_id.clone();
    let mut pois: Vec<String> = state.galaxy.poi_records.values()
        .filter(|p| p.resources.iter().any(|r| r.resource_id.eq_ignore_ascii_case(&resource_id)))
        .map(|p| p.id.clone()).collect();
    pois.sort();
    Some((resource_id, pois))
}

fn known_poi_location(state: &PlanningState, target: &str) -> Option<(String, String)> {
    let poi = state.galaxy.poi_records.values().find(|p| p.id.eq_ignore_ascii_case(target))
        .or_else(|| state.galaxy.poi_records.values().find(|p| {
            p.info.base_id.as_deref().is_some_and(|b| b.eq_ignore_ascii_case(target))
        }))?;
    Some((poi.id.clone(), poi.system_id.clone()))
}

fn required_text_arg<'a>(command: &'a ResolvedAction, idx: usize, action: &str) -> Result<&'a str, OperationFailure> {
    command.args.get(idx).and_then(ActionArg::as_str)
        .ok_or_else(|| OperationFailure::InvalidIntent(format!("'{action}' is missing a required argument.")))
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
