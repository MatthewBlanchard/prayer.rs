//! Passenger unload and typed passthrough command planning.

use super::*;

impl CommandPlanner {
    pub(super) fn start_unload_passenger(
        &mut self, state: &PlanningState, name: &str,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if name.eq_ignore_ascii_case("all") && passenger_manifest_observed_empty(state) {
            return Ok(complete(completed_with_message("No passengers aboard; unload_passenger all already complete.")));
        }
        if let Some(op) = self.ensure_docked_step(state, false) { return Ok(op); }
        self.start_passthrough(state)
    }

    pub(super) fn start_passthrough(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        let lowered = lower_passthrough(&self.command)?;
        if lowered.docking == DockingRequirement::DockableBase {
            if let Some(op) = self.ensure_docked_step(state, false) { return Ok(op); }
        }
        Ok(self.final_call(lowered.definition.key, lowered.payload))
    }
}
