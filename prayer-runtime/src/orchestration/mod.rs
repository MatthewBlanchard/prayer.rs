//! Runtime-owned command planning state machine.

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
use prayer_actions::{Action, TransferEndpoint, TransferRequest, TransferSubject};
use serde_json::Value;
use tracing::debug;

use crate::engine::{ActiveCommandState, MineState, WaitState};
use crate::navigation::nearest_mining_poi;
use crate::operation_failure::OperationFailure;
use crate::read_context::{PlanningState, RuntimeReadContext};

use self::command_map::{lower_passthrough, DockingRequirement};
use self::context::Phase;
use self::responses::{
    complete, completed_with_api_message, completed_with_message, error_code,
    extract_crossing_order_ids, extract_result_message, halted_with_message, has_error_payload,
    incomplete_with_api_message, incomplete_with_message, is_mine_depleted,
};
use self::transfer::continue_storage_batch;

/// Plans the operations of one command tick.
pub struct CommandPlanner {
    command: Action,
    continuation: Option<ActiveCommandState>,
    mining_blacklist: HashSet<String>,
    phase: Phase,
}

impl CommandPlanner {
    pub fn new(
        command: Action,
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
        let context = RuntimeReadContext::for_command(state, &self.command);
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
        if matches!(self.command, Action::Halt) {
            return Ok(complete(halted_with_message("Script halted.")));
        }
        let redirect = state.transit_type.as_deref() == Some("pathfinder")
            && matches!(&self.command, Action::Jump { system } if system.trim().starts_with("bearing:"));
        if state.in_transit && !redirect && !command_can_run_in_transit(&self.command) {
            return Ok(RuntimeOperation::WaitTick { message: transit_wait_message(state), resume_after: TICK_PAUSE });
        }

        let command = self.command.clone();
        match &command {
            Action::AcceptShipment(_) | Action::DeliverShipment(_) => {
                command.validate().map_err(OperationFailure::InvalidIntent)?;
                let (key, payload) = shipment_call(&command)
                    .ok_or_else(|| OperationFailure::InvalidIntent("invalid shipment".into()))?;
                Ok(self.final_call(key, Some(payload)))
            }
            Action::FacilityJobAdd(req) => {
                command.validate().map_err(OperationFailure::InvalidIntent)?;
                Ok(RuntimeOperation::FacilityJobAdd(req.clone()))
            }
            Action::Wait { ticks } => Ok(self.start_wait(*ticks)),
            Action::Travel { poi } => self.start_travel(state, poi),
            Action::Jump { system } => self.start_jump(state, system),
            Action::JumpWormhole { poi } => self.start_jump_wormhole(state, poi),
            Action::Refuel(r) if r.target.is_none() && r.quantity.is_none() && r.item.is_none() => self.start_refuel(state),
            Action::Mine { resource } => self.start_mine(state, resource.as_ref().map(|r| r.0.as_str())),
            Action::Transfer(req) => self.start_transfer(state, req),
            Action::Buy(_) => self.start_buy(state),
            Action::Sell(_) => self.start_sell(state),
            Action::CancelBuy { item } => self.start_cancel_orders(state, OrderSide::Buy, &item.0),
            Action::CancelSell { item } => self.start_cancel_orders(state, OrderSide::Sell, &item.0),
            Action::Dock => self.start_dock(state),
            Action::SetHome => self.start_set_home(state),
            Action::Say(req) => self.start_say(req),
            Action::Attack { target_id } => {
                if target_id.trim().is_empty() {
                    return Err(OperationFailure::InvalidIntent("attack requires a resolved target id".into()));
                }
                Ok(self.final_call("spacemolt/attack", Some(serde_json::json!({ "target_id": target_id }))))
            }
            Action::Scan { target } => {
                let payload = target.as_ref()
                    .map(|t| serde_json::json!({ "id": t }))
                    .unwrap_or_else(|| serde_json::json!({}));
                Ok(self.final_call("spacemolt/scan", Some(payload)))
            }
            Action::UnloadPassenger { name, .. } => self.start_unload_passenger(state, name),
            _ => self.start_passthrough(state),
        }
    }

    fn start_wait(&mut self, ticks: u64) -> RuntimeOperation {
        let mut wait = match self.continuation.take() {
            Some(ActiveCommandState::Wait(w)) => w,
            _ => {
                let clamped = ticks.min(30);
                WaitState { total_ticks: clamped, remaining_ticks: clamped, origin: None }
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
            p.info.has_base || p.info.base_id.is_some() || p.info.poi_type.eq_ignore_ascii_case("station")
        })
        .map(|p| p.id.clone())
        .collect();
    if let Some(cur) = state.current_poi.as_deref() {
        if candidates.iter().any(|c| c == cur) { return Some(cur.to_string()); }
    }
    candidates.into_iter().next()
}

fn command_can_run_in_transit(command: &Action) -> bool {
    matches!(
        command,
        Action::ScrapShip { .. }
            | Action::Transfer(TransferRequest {
                subject: TransferSubject::Ship { .. },
                to: TransferEndpoint::Player(_),
                ..
            })
    )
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

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
