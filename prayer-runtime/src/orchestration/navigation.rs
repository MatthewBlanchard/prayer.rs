//! Single-step navigation and docked refueling command planning.

use super::*;

impl CommandPlanner {
    /// Single-step in-system POI transit only. Fails fast if docked or if the
    /// target POI is known to belong to another system.
    pub(super) fn start_travel(&mut self, state: &PlanningState, poi: &str) -> Result<RuntimeOperation, OperationFailure> {
        let poi = poi.trim().to_string();
        if poi.is_empty() {
            return Err(OperationFailure::InvalidIntent("Travel requires a non-empty POI id.".into()));
        }
        if state.docked {
            return Err(OperationFailure::InvalidIntent("Cannot travel while docked; undock first.".into()));
        }
        let current_poi_matches = state.current_poi.as_deref() == Some(poi.as_str())
            || state.current_poi.as_deref()
                .and_then(|cur| state.galaxy.poi_records.get(cur))
                .is_some_and(|record| record.info.base_id.as_deref() == Some(poi.as_str()));
        if current_poi_matches {
            return Ok(complete(completed_with_message(format!("Already at {poi}."))));
        }
        if let Some(current_system) = state.system.as_deref() {
            let known_record = state.galaxy.poi_records.get(poi.as_str()).or_else(|| {
                state.galaxy.poi_records.values().find(|r| r.info.base_id.as_deref() == Some(poi.as_str()))
            });
            if let Some(record) = known_record {
                if !record.system_id.is_empty() && record.system_id != current_system {
                    return Err(OperationFailure::InvalidIntent(format!(
                        "Cannot travel to '{poi}': POI is in system '{}', not current system '{current_system}'.",
                        record.system_id
                    )));
                }
            }
        }
        Ok(self.transit_call("travel", &poi, format!("Traveling to {poi}...")))
    }

    /// Single adjacent gate hop only. Fails fast if docked, not adjacent, or
    /// lacking fuel for the jump. No silent rerouting or mid-route refueling.
    pub(super) fn start_jump(&mut self, state: &PlanningState, system: &str) -> Result<RuntimeOperation, OperationFailure> {
        let system = system.trim().to_string();
        if system.is_empty() {
            return Err(OperationFailure::InvalidIntent("Jump requires a non-empty system id.".into()));
        }
        if state.system.as_deref() == Some(system.as_str()) {
            return Ok(complete(completed_with_message(format!("Already in {system}."))));
        }
        if state.docked {
            return Err(OperationFailure::InvalidIntent("Cannot jump while docked; undock first.".into()));
        }
        // Bearings start an open-ended drift. Complete on acknowledgement so a
        // subsequent command can redirect without waiting for system arrival.
        if let Some(value) = system.strip_prefix("bearing:") {
            let bearing = value.parse::<u16>().ok().filter(|n| *n < 360)
                .ok_or_else(|| OperationFailure::InvalidIntent("Expected bearing:0 through bearing:359".into()))?;
            if !state.pathfinder {
                return Err(OperationFailure::InvalidIntent("Pathfinder Drive required".into()));
            }
            let burn = state.jump_burn.filter(|b| *b > 0)
                .ok_or_else(|| OperationFailure::InvalidIntent("Unknown Pathfinder fuel cost".into()))?;
            let reserve = burn.saturating_mul(if state.in_transit { 5 } else { 10 });
            if state.tank < reserve {
                return Err(OperationFailure::InvalidIntent(format!("Need {reserve} fuel for Pathfinder maneuver including return reserve")));
            }
            self.phase = Phase::AwaitFinalCall;
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/jump".into(),
                payload: Some(serde_json::json!(spacemolt_lib_rs::commands::SpacemoltJumpParams { id: bearing.to_string() })),
            });
        }
        let Some(current) = state.system.as_deref() else {
            return Err(OperationFailure::InvalidIntent("Cannot jump: current system is unknown.".into()));
        };
        let adjacent = (!state.in_transit && state.local_connections.contains(&system))
            || state.galaxy.system_records.get(current)
            .is_some_and(|record| record.connections.iter().any(|c| c == &system));
        if !adjacent {
            return Err(OperationFailure::InvalidIntent(format!("Cannot jump to '{system}': not adjacent to '{current}'.")));
        }
        if let Some(burn) = state.jump_burn.filter(|b| *b > 0) {
            if state.tank < burn {
                return Err(OperationFailure::InvalidIntent(format!(
                    "Insufficient fuel to jump to '{system}': have {}, need at least {burn}.",
                    state.tank
                )));
            }
        } else if state.tank_capacity > 0 && state.tank <= 0 {
            return Err(OperationFailure::InvalidIntent(format!("Insufficient fuel to jump to '{system}': tank is empty.")));
        }
        Ok(self.transit_call("jump", &system, format!("Jumping to {system}...")))
    }

    /// Single wormhole crossing from an explicit local wormhole entrance POI.
    pub(super) fn start_jump_wormhole(&mut self, state: &PlanningState, poi: &str) -> Result<RuntimeOperation, OperationFailure> {
        let id = poi.trim().to_string();
        let local = !id.is_empty()
            && state.current_poi.as_deref() == Some(id.as_str())
            && state.galaxy.poi_records.get(id.as_str()).is_some_and(|poi| {
                poi.info.poi_type == "wormhole_entrance"
                    && !poi.system_id.is_empty()
                    && state.system.as_deref() == Some(poi.system_id.as_str())
            });
        if !local || state.in_transit || state.docked {
            return Err(OperationFailure::InvalidIntent("Crossing requires an undocked ship at the specified entrance".into()));
        }
        self.phase = Phase::AwaitFinalCall;
        Ok(RuntimeOperation::SpaceMoltAction {
            action: "spacemolt/jump".into(),
            payload: Some(serde_json::json!(spacemolt_lib_rs::commands::SpacemoltJumpParams { id })),
        })
    }

    /// Refuel at the current dock only. Fails fast if undocked.
    pub(super) fn start_refuel(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        if !state.docked {
            return Err(OperationFailure::InvalidIntent("Cannot refuel while undocked; dock at a station first.".into()));
        }
        if state.fuel_pct >= 100 {
            return Ok(complete(completed_with_message("Fuel already full.")));
        }
        self.phase = Phase::AwaitFinalCall;
        Ok(RuntimeOperation::SpaceMoltAction { action: "spacemolt/refuel".into(), payload: Some(serde_json::json!({})) })
    }

    /// Plan one movement toward a mining target: undock, in-system travel, or next hop.
    pub(super) fn step_toward_target(
        &mut self, state: &PlanningState, target_label: &str, target_system: &str, target_poi: Option<&str>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if state.docked {
            self.phase = Phase::AwaitPositioning { message: "Undocking...".into() };
            return Ok(RuntimeOperation::SpaceMoltAction { action: "spacemolt/undock".into(), payload: None });
        }
        if state.system.as_deref() == Some(target_system) {
            if let Some(poi_id) = target_poi {
                return Ok(self.transit_call("travel", poi_id, format!("Traveling to {target_label}...")));
            }
            return Ok(complete(completed_with_message(format!("Arrived at {target_label}."))));
        }
        let Some(next_hop) = state.system.as_deref().and_then(|s| state.galaxy.next_hop_toward(s, target_system)) else {
            return Err(OperationFailure::InvalidIntent(format!(
                "Can't reach {target_label} — no known route from current system."
            )));
        };
        Ok(self.transit_call("jump", &next_hop, format!("Jumping toward {target_label}...")))
    }

    pub(super) fn transit_call(&mut self, api_action: &str, destination: &str, message: String) -> RuntimeOperation {
        self.phase = Phase::AwaitTransitCall { destination: destination.into(), message };
        RuntimeOperation::SpaceMoltAction {
            action: format!("spacemolt/{api_action}"),
            payload: Some(match api_action {
                "jump" => serde_json::json!(spacemolt_lib_rs::commands::SpacemoltJumpParams { id: destination.into() }),
                "travel" => serde_json::json!(spacemolt_lib_rs::commands::SpacemoltTravelParams { id: destination.into() }),
                _ => unreachable!("only jump and travel are transit actions"),
            }),
        }
    }

    pub(super) fn continue_transit_call(
        &mut self, destination: String, message: String, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        match last {
            Some(ApiOutcome::Success(_)) => Ok(complete(incomplete_with_message(message))),
            Some(ApiOutcome::Failure(error)) if error.is_network() || error.is_transient() => {
                self.phase = Phase::AwaitTransitConfirm { destination, message, original_error: error };
                Ok(RuntimeOperation::RefreshState)
            }
            Some(ApiOutcome::Failure(error)) => Err(error),
            None => Err(OperationFailure::Policy("planner expected an API response".into())),
        }
    }
}
