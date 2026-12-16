use prayer_actions::ActionArg;
use serde_json::Value;
use spacemolt_lib_rs::actions::{find_action, ActionDef};
use crate::operation_failure::OperationFailure;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockingRequirement { None, DockableBase }

#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolvedCommandDef {
    pub definition: &'static ActionDef,
    pub docking: DockingRequirement,
}

impl std::ops::Deref for ResolvedCommandDef {
    type Target = ActionDef;
    fn deref(&self) -> &Self::Target { self.definition }
}

pub(crate) fn resolve_command(action: &str) -> Result<ResolvedCommandDef, OperationFailure> {
    let normalized = action.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "go" | "mine" | "find" | "buy" | "sell" | "cancel_buy" | "cancel_sell"
            | "transfer" | "wait" | "set_home" | "dock"
    ) {
        return Err(OperationFailure::InvalidIntent(format!("{action} requires command-engine orchestration")));
    }
    let key = match normalized.as_str() {
        "survey" => "spacemolt/survey_system".into(),
        "buy_ship" => "spacemolt_ship/buy_listed_ship".into(),
        "salvage_wreck" => "spacemolt_salvage/loot".into(),
        "tow_wreck" => "spacemolt_salvage/tow".into(),
        "scrap_wreck" => "spacemolt_salvage/scrap".into(),
        "sell_wreck" => "spacemolt_salvage/sell".into(),
        "release_wreck" => "spacemolt_salvage/release".into(),
        "insure_ship" => "spacemolt_salvage/insure".into(),
        "cancel_craft_job" => "spacemolt/craft".into(),
        "citizenship_apply" => "spacemolt_citizenship/apply".into(),
        "citizenship_withdraw" => "spacemolt_citizenship/withdraw".into(),
        "citizenship_renounce" => "spacemolt_citizenship/renounce".into(),
        "trade_offer" => "spacemolt_transfer/trade_offer".into(),
        "trade_accept" => "spacemolt_transfer/trade_accept".into(),
        "espionage" => "spacemolt_intel/espionage".into(),
        "scan_poi" => "spacemolt_intel/scan_poi".into(),
        "faction_set_role" => "spacemolt_faction_admin/promote".into(),
        "found_station" => "spacemolt_facility/found_station".into(),
        v if v.starts_with("faction_facility_") => format!("spacemolt_facility/faction_{}", v.trim_start_matches("faction_facility_")),
        v if v.starts_with("facility_") => format!("spacemolt_facility/{}", v.trim_start_matches("facility_")),
        v if v.starts_with("faction_") => format!("spacemolt_faction/{}", v.trim_start_matches("faction_")),
        "switch_ship" | "buy_listed_ship" | "commission_ship" | "sell_ship" | "scrap_ship"
        | "list_ship_for_sale" | "rename_ship" | "refit_ship" | "cancel_commission"
        | "supply_commission" | "cancel_ship_listing" | "place_ship_buy_order"
        | "cancel_ship_buy_order" | "sell_ship_to_order" => format!("spacemolt_ship/{normalized}"),
        "cancel_order" | "modify_order" => format!("spacemolt_market/{normalized}"),
        v => format!("spacemolt/{v}"),
    };
    let definition = find_action(&key).ok_or_else(|| OperationFailure::InvalidIntent(action.into()))?;
    Ok(ResolvedCommandDef { definition, docking: docking_requirement(definition.key) })
}

fn docking_requirement(key: &str) -> DockingRequirement {
    match key {
        "spacemolt/accept_mission" | "spacemolt/decline_mission" | "spacemolt/recycle"
        | "spacemolt/load_passenger" | "spacemolt/unload_passenger" | "spacemolt/craft"
        | "spacemolt_facility/build" | "spacemolt_facility/faction_build"
        | "spacemolt_facility/upgrade" | "spacemolt_facility/faction_upgrade"
        | "spacemolt_facility/dismantle" | "spacemolt_facility/faction_dismantle"
        | "spacemolt_facility/repair" | "spacemolt_facility/set_access"
        | "spacemolt_facility/set_output_price" | "spacemolt_facility/set_name"
        | "spacemolt_ship/buy_listed_ship" | "spacemolt_ship/switch_ship"
        | "spacemolt_ship/commission_ship" | "spacemolt_ship/list_ship_for_sale"
        | "spacemolt_market/cancel_order" | "spacemolt_market/modify_order" => DockingRequirement::DockableBase,
        _ => DockingRequirement::None,
    }
}

pub(crate) fn args_to_generated_payload(
    command_name: &str,
    args: &[ActionArg],
    action: &ActionDef,
) -> Result<Value, OperationFailure> {
    if command_name == "pay_bounty" {
        let [empire] = args else { return Err(OperationFailure::InvalidIntent("expected an empire".into())); };
        let id = empire.as_str().filter(|id| !id.trim().is_empty())
            .ok_or_else(|| OperationFailure::InvalidIntent("expected an empire".into()))?;
        return serde_json::to_value(spacemolt_lib_rs::commands::SpacemoltPayBountyParams {
            source: Some("self".into()), id: Some(id.into()),
        }).map_err(|e| OperationFailure::InvalidIntent(e.to_string()));
    }
    if command_name == "refuel" && matches!(args, [ActionArg::Integer(_)]) {
        return Ok(serde_json::json!({"quantity": command_arg_to_json(&args[0])}));
    }
    let fields = command_payload_fields(command_name)
        .ok_or_else(|| OperationFailure::InvalidIntent(command_name.into()))?;
    if args.len() > fields.len() {
        return Err(OperationFailure::InvalidIntent(format!(
            "{} expected at most {} args, got {}", action.action, fields.len(), args.len()
        )));
    }
    let mut map: serde_json::Map<String, Value> = args.iter().zip(fields)
        .map(|(arg, &name)| (name.to_string(), command_arg_to_json(arg)))
        .collect();
    match command_name {
        "cloak" => {
            map.insert("enable".into(), Value::Bool(args.first().is_none_or(|v| v.as_text() != "off")));
            map.remove("mode");
        }
        "found_station" => {
            map.insert("public_access".into(), Value::Bool(args.get(1).is_some_and(|v| v.as_text() == "true")));
        }
        "commission_ship" => {
            map.insert("provide_materials".into(), Value::Bool(args.get(1).is_some_and(|v| v.as_text() == "materials")));
            map.remove("materials");
        }
        _ => {}
    }
    Ok(Value::Object(map))
}

fn command_payload_fields(command_name: &str) -> Option<&'static [&'static str]> {
    Some(match command_name {
        "refit_ship" | "release_wreck" | "insure_ship" | "interact_poi" | "faction_leave"
        | "espionage" | "survey" | "dock" | "undock" | "set_home" | "self_destruct"
        | "scrap_wreck" | "sell_wreck" => &[],
        "cloak" => &["mode"],
        "hunt" | "scan" | "find" | "citizenship_apply" | "citizenship_withdraw" | "citizenship_renounce" => &["target"],
        "prepay_tax" => &["quantity"],
        "faction_prepay_tax" => &["amount"],
        "cancel_craft_job" => &["job_id"],
        "cancel_commission" | "cancel_ship_listing" | "cancel_ship_buy_order"
        | "faction_withdraw_invite" | "faction_cancel_mission" | "faction_invite"
        | "faction_kick" | "faction_accept_invite" => &["id"],
        "place_ship_buy_order" => &["id", "price"],
        "sell_ship_to_order" => &["id", "ship_id"],
        "pay_bounty" => &["empire_id"],
        "trade_accept" => &["trade_id"],
        "scan_poi" => &["poi_id"],
        "supply_commission" => &["id", "item_id", "quantity"],
        "mine" => &["resource"],
        "attack" => &["target_id"],
        "go" | "load_passenger" => &["destination"],
        "accept_mission" | "abandon_mission" | "complete_mission" => &["mission_id"],
        "decline_mission" => &["template_id"],
        "repair" => &["target", "item_id", "quantity"],
        "recycle" => &["id", "quantity"],
        "refuel" => &["target", "quantity"],
        "unload_passenger" => &["id", "target"],
        "sell" => &["item", "quantity", "min_price", "mode"],
        "buy" => &["item", "quantity", "max_price", "mode"],
        "cancel_buy" | "cancel_sell" => &["item"],
        "faction_create" => &["text", "id"],
        "faction_set_role" => &["player_id", "role_id"],
        "found_station" => &["name", "public_access"],
        "facility_build" | "faction_facility_build" => &["facility_type"],
        "facility_upgrade" | "faction_facility_upgrade" => &["facility_id", "facility_type"],
        "facility_dismantle" | "faction_facility_dismantle" | "facility_repair" => &["facility_id"],
        "facility_set_access" => &["facility_id", "access"],
        "facility_set_output_price" => &["facility_id", "item_id", "price"],
        "facility_set_name" => &["facility_id", "custom_name"],
        "use_item" => &["item_id", "quantity"],
        "switch_ship" | "sell_ship" | "scrap_ship" => &["ship_id"],
        "rename_ship" => &["name"],
        "install_mod" | "uninstall_mod" => &["module_id"],
        "buy_ship" | "buy_listed_ship" => &["listing_id"],
        "commission_ship" => &["id", "materials"],
        "list_ship_for_sale" => &["ship_id", "price"],
        "cancel_order" => &["order_id"],
        "modify_order" => &["order_id", "price_each"],
        "craft" => &["recipe_id", "quantity"],
        "salvage_wreck" | "tow_wreck" => &["wreck_id"],
        "distress_signal" => &["distress_type"],
        "say" => &["content", "channel", "target"],
        _ => return None,
    })
}

pub(crate) fn craft_args_to_payload(args: &[ActionArg]) -> Result<Value, OperationFailure> {
    if args.len() < 2 {
        return Err(OperationFailure::InvalidIntent("craft requires a recipe id and quantity".into()));
    }
    let mut map = serde_json::Map::from_iter([
        ("recipe_id".into(), command_arg_to_json(&args[0])),
        ("quantity".into(), command_arg_to_json(&args[1])),
        ("deliver_to".into(), Value::String("storage".into())),
    ]);
    for arg in &args[2..] {
        let text = arg.as_text();
        let (key, value) = text.split_once('=').ok_or_else(|| {
            OperationFailure::InvalidIntent(format!("unsupported craft routing argument '{text}'"))
        })?;
        match key {
            "source" | "deliver_to" | "facility_id" | "preset" => { map.insert(key.into(), Value::String(value.into())); }
            _ => return Err(OperationFailure::InvalidIntent(format!("unsupported craft routing field '{key}'"))),
        }
    }
    Ok(Value::Object(map))
}

fn command_arg_to_json(arg: &ActionArg) -> Value {
    match arg {
        ActionArg::Integer(v) => Value::Number((*v).into()),
        _ => Value::String(arg.as_text()),
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn docking_policy_is_attached_after_alias_resolution() {
        let alias = resolve_command("buy_ship").expect("buy_ship");
        let canonical = resolve_command("buy_listed_ship").expect("buy_listed_ship");
        assert_eq!(alias.definition.key, canonical.definition.key);
        assert_eq!(alias.docking, DockingRequirement::DockableBase);
        assert_eq!(canonical.docking, DockingRequirement::DockableBase);
        assert_eq!(resolve_command("survey").expect("survey").docking, DockingRequirement::None);
    }

    #[test]
    fn added_command_surfaces_resolve_to_generated_mutations() {
        for command in [
            "cloak", "hunt", "prepay_tax", "repair", "facility_repair", "refuel",
            "cancel_craft_job", "refit_ship", "cancel_commission", "supply_commission",
            "cancel_ship_listing", "place_ship_buy_order", "cancel_ship_buy_order",
            "sell_ship_to_order", "release_wreck", "interact_poi", "pay_bounty", "insure_ship",
            "citizenship_apply", "citizenship_withdraw", "citizenship_renounce", "trade_offer",
            "trade_accept", "faction_leave", "faction_withdraw_invite", "faction_prepay_tax",
            "faction_cancel_mission", "espionage", "scan_poi",
        ] {
            let action = resolve_command(command).unwrap_or_else(|e| panic!("{command} has no generated mutation: {e}"));
            assert_eq!(action.kind, spacemolt_lib_rs::actions::ActionKind::Mutation, "{command}");
        }
    }
}

#[cfg(test)]
#[test]
fn retired_actions_cannot_be_dispatched_or_silently_redirected() {
    for name in [
        "repair_module", "faction_propose_ally", "faction_accept_ally", "faction_remove_ally",
        "faction_declare_war", "faction_propose_peace", "faction_accept_peace",
        "faction_set_enemy", "faction_remove_enemy",
    ] {
        assert!(resolve_command(name).is_err(), "{name}");
    }
}
