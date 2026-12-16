//! Docking and home-base command planning.

use super::*;

impl CommandPlanner {
    fn issue_dock_plan(&mut self, action: &'static str, payload: Option<Value>, message: String) -> RuntimeOperation {
        self.phase = Phase::AwaitPositioning { message };
        RuntimeOperation::SpaceMoltAction { action: format!("spacemolt/{action}"), payload }
    }

    pub(super) fn ensure_docked_step(&mut self, state: &PlanningState, requires_station: bool) -> Option<RuntimeOperation> {
        match plan_ensure_docked(state, requires_station) {
            DockPlan::Ready => None,
            DockPlan::NoTarget => Some(complete(halted_with_message("No dockable base available in the current system."))),
            DockPlan::Issue { action, payload, message } => Some(self.issue_dock_plan(action, payload, message)),
        }
    }

    pub(super) fn start_dock(&mut self, state: &PlanningState) -> RuntimeOperation {
        match plan_ensure_docked(state, false) {
            DockPlan::Ready => complete(completed_with_message("Docked.")),
            DockPlan::NoTarget => complete(completed_with_message("No dockable base available in the current system.")),
            DockPlan::Issue { action, payload, message } => self.issue_dock_plan(action, payload, message),
        }
    }

    pub(super) fn start_set_home(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        match plan_ensure_docked(state, false) {
            DockPlan::NoTarget => Ok(complete(completed_with_message("No dockable base available in the current system."))),
            DockPlan::Issue { action, payload, message } => Ok(self.issue_dock_plan(action, payload, message)),
            DockPlan::Ready => {
                let base_id = state.current_poi.as_deref().ok_or_else(|| {
                    OperationFailure::InvalidIntent("Can't set home base: current location is unknown.".into())
                })?;
                Ok(self.final_call("spacemolt/set_home_base", Some(serde_json::json!({ "base_id": base_id }))))
            }
        }
    }
}
