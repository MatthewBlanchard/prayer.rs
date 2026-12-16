//! Battle stance, targeting, reload, attack, and scan planning.

use super::*;

impl CommandPlanner {
    pub(super) fn issue_battle_stance(&mut self, stance: &str) -> RuntimeOperation {
        self.final_call("spacemolt_battle/stance", Some(serde_json::json!({ "stance": stance })))
    }

    pub(super) fn start_battle_stance(&mut self) -> Result<RuntimeOperation, OperationFailure> {
        let stance = self.command.args.first().map(ActionArg::as_text).ok_or_else(|| {
            OperationFailure::InvalidIntent("stance requires fire, evade, brace, or flee".into())
        })?;
        if !matches!(stance.as_str(), "fire" | "evade" | "brace" | "flee") {
            return Err(OperationFailure::InvalidIntent(format!(
                "unknown stance '{stance}'; expected fire, evade, brace, or flee"
            )));
        }
        Ok(self.issue_battle_stance(&stance))
    }

    pub(super) fn start_battle_target(&mut self) -> Result<RuntimeOperation, OperationFailure> {
        let target = self.command.args.first().map(ActionArg::as_text).ok_or_else(|| {
            OperationFailure::InvalidIntent("target requires a target id or username".into())
        })?;
        Ok(self.final_call("spacemolt_battle/target", Some(serde_json::json!({ "target_id": target }))))
    }

    pub(super) fn issue_simple_battle_action(&mut self, action: &str) -> RuntimeOperation {
        self.final_call(format!("spacemolt_battle/{action}"), Some(serde_json::json!({})))
    }

    pub(super) fn start_battle_reload(&mut self) -> Result<RuntimeOperation, OperationFailure> {
        let err = || OperationFailure::InvalidIntent("reload requires a weapon instance id and ammo item id".into());
        let weapon = self.command.args.first().map(ActionArg::as_text).ok_or_else(err)?;
        let ammo = self.command.args.get(1).map(ActionArg::as_text).ok_or_else(err)?;
        Ok(self.final_call("spacemolt_battle/reload", Some(serde_json::json!({
            "weapon_instance_id": weapon, "ammo_item_id": ammo,
        }))))
    }

    pub(super) fn start_attack(&mut self) -> Result<RuntimeOperation, OperationFailure> {
        let target = self.command.args.first().map(ActionArg::as_text).ok_or_else(|| {
            OperationFailure::InvalidIntent("attack requires a resolved target id".into())
        })?;
        Ok(self.final_call("spacemolt/attack", Some(serde_json::json!({ "target_id": target }))))
    }

    pub(super) fn start_scan(&mut self) -> RuntimeOperation {
        let payload = self.command.args.first()
            .map(|t| serde_json::json!({ "id": t.as_text() }))
            .unwrap_or_else(|| serde_json::json!({}));
        self.final_call("spacemolt/scan", Some(payload))
    }
}
