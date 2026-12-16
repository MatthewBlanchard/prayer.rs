use prayer_actions::ActionArg;
use serde_json::Value;
use spacemolt_lib_rs::actions::{find_action, ActionDef};

use crate::operation_failure::OperationFailure;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockingRequirement {
    None,
    DockableBase,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolvedCommandDef {
    pub definition: &'static ActionDef,
    pub docking: DockingRequirement,
}

impl std::ops::Deref for ResolvedCommandDef {
    type Target = ActionDef;

    fn deref(&self) -> &Self::Target {
        self.definition
    }
}

/// Resolve the small set of Prayer DSL naming conventions into the generated
/// SpaceMolt action catalog and attach Prayer's execution policy. The generated
/// catalog remains the source of request fields.
pub(crate) fn resolve_command(action: &str) -> Result<ResolvedCommandDef, OperationFailure> {
    let normalized = action.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "go" | "mine"
            | "find"
            | "buy"
            | "sell"
            | "cancel_buy"
            | "cancel_sell"
            | "transfer"
            | "wait"
            | "set_home"
            | "dock"
    ) {
        return Err(OperationFailure::InvalidIntent(format!(
            "{action} requires command-engine orchestration"
        )));
    }
    let key = match normalized.as_str() {
        // Genuine Prayer aliases.
        "survey" => "spacemolt/survey_system".to_string(),
        "buy_ship" => "spacemolt_ship/buy_listed_ship".to_string(),
        "salvage_wreck" => "spacemolt_salvage/loot".to_string(),
        "tow_wreck" => "spacemolt_salvage/tow".to_string(),
        "scrap_wreck" => "spacemolt_salvage/scrap".to_string(),
        "sell_wreck" => "spacemolt_salvage/sell".to_string(),
        "release_wreck" => "spacemolt_salvage/release".to_string(),
        "insure_ship" => "spacemolt_salvage/insure".to_string(),
        "cancel_craft_job" => "spacemolt/craft".to_string(),
        "citizenship_apply" => "spacemolt_citizenship/apply".to_string(),
        "citizenship_withdraw" => "spacemolt_citizenship/withdraw".to_string(),
        "citizenship_renounce" => "spacemolt_citizenship/renounce".to_string(),
        "trade_offer" => "spacemolt_transfer/trade_offer".to_string(),
        "trade_accept" => "spacemolt_transfer/trade_accept".to_string(),
        "espionage" => "spacemolt_intel/espionage".to_string(),
        "scan_poi" => "spacemolt_intel/scan_poi".to_string(),
        "faction_set_role" => "spacemolt_faction_admin/promote".to_string(),
        "found_station" => "spacemolt_facility/found_station".to_string(),
        // DSL namespaces are naming conventions, not endpoint registries.
        value if value.starts_with("faction_facility_") => format!(
            "spacemolt_facility/faction_{}",
            value.trim_start_matches("faction_facility_")
        ),
        value if value.starts_with("facility_") => format!(
            "spacemolt_facility/{}",
            value.trim_start_matches("facility_")
        ),
        value if value.starts_with("faction_") => {
            format!("spacemolt_faction/{}", value.trim_start_matches("faction_"))
        }
        // Actions whose tool differs from the default SpaceMolt tool.
        "switch_ship"
        | "buy_listed_ship"
        | "commission_ship"
        | "sell_ship"
        | "scrap_ship"
        | "list_ship_for_sale"
        | "rename_ship"
        | "refit_ship"
        | "cancel_commission"
        | "supply_commission"
        | "cancel_ship_listing"
        | "place_ship_buy_order"
        | "cancel_ship_buy_order"
        | "sell_ship_to_order" => {
            format!("spacemolt_ship/{value}", value = normalized)
        }
        "cancel_order" | "modify_order" => format!("spacemolt_market/{value}", value = normalized),
        value => format!("spacemolt/{value}"),
    };

    let definition =
        find_action(&key).ok_or_else(|| OperationFailure::InvalidIntent(action.to_string()))?;
    Ok(ResolvedCommandDef {
        definition,
        docking: docking_requirement(definition.key),
    })
}

fn docking_requirement(key: &str) -> DockingRequirement {
    match key {
        "spacemolt/accept_mission"
        | "spacemolt/decline_mission"
        | "spacemolt/recycle"
        | "spacemolt/load_passenger"
        | "spacemolt/unload_passenger"
        | "spacemolt/craft"
        | "spacemolt_facility/build"
        | "spacemolt_facility/faction_build"
        | "spacemolt_facility/upgrade"
        | "spacemolt_facility/faction_upgrade"
        | "spacemolt_facility/dismantle"
        | "spacemolt_facility/faction_dismantle"
        | "spacemolt_facility/repair"
        | "spacemolt_facility/set_access"
        | "spacemolt_facility/set_output_price"
        | "spacemolt_facility/set_name"
        | "spacemolt_ship/buy_listed_ship"
        | "spacemolt_ship/switch_ship"
        | "spacemolt_ship/commission_ship"
        | "spacemolt_ship/list_ship_for_sale"
        | "spacemolt_market/cancel_order"
        | "spacemolt_market/modify_order" => DockingRequirement::DockableBase,
        _ => DockingRequirement::None,
    }
}

pub(crate) fn args_to_generated_payload(
    command_name: &str,
    args: &[ActionArg],
    action: &ActionDef,
) -> Result<Value, OperationFailure> {
    if command_name == "pay_bounty" {
        let [empire] = args else {
            return Err(OperationFailure::InvalidIntent("expected an empire".into()));
        };
        let id = empire.as_str().filter(|id| !id.trim().is_empty()).ok_or_else(||
            OperationFailure::InvalidIntent("expected an empire".into()))?;
        return serde_json::to_value(spacemolt_lib_rs::commands::SpacemoltPayBountyParams {
            source: Some("self".into()),
            id: Some(id.into()),
        }).map_err(|e| OperationFailure::InvalidIntent(e.to_string()));
    }
    if command_name == "refuel" && matches!(args, [ActionArg::Integer(_)]) {
        return Ok(serde_json::json!({"quantity": command_arg_to_json(&args[0])}));
    }
    let arg_names = command_arg_names(command_name)
        .ok_or_else(|| OperationFailure::InvalidIntent(command_name.to_string()))?;
    if args.len() > arg_names.len() {
        return Err(OperationFailure::InvalidIntent(format!(
            "{} expected at most {} args, got {}",
            action.action,
            arg_names.len(),
            args.len()
        )));
    }

    let mut map = serde_json::Map::new();
    for (index, (arg, arg_name)) in args.iter().zip(arg_names).enumerate() {
        let name = payload_name(command_name, index, arg_name);
        map.insert(name.to_string(), command_arg_to_json(arg));
    }
    if command_name == "cloak" {
        let enabled = args
            .first()
            .map(ActionArg::as_text)
            .map(|v| v != "off")
            .unwrap_or(true);
        map.insert("enable".into(), Value::Bool(enabled));
        map.remove("mode");
    }
    if command_name == "found_station" {
        let public_access = args.get(1).is_some_and(|value| value.as_text() == "true");
        map.insert("public_access".into(), Value::Bool(public_access));
    }
    if command_name == "commission_ship" {
        map.insert(
            "provide_materials".into(),
            Value::Bool(args.get(1).is_some_and(|v| v.as_text() == "materials")),
        );
        map.remove("materials");
    }
    Ok(Value::Object(map))
}


fn command_arg_names(command_name: &str) -> Option<&'static [&'static str]> {
    Some(match command_name {
        "cloak" => &["mode"],
        "hunt" => &["target"],
        "prepay_tax" => &["quantity"],
        "cancel_craft_job" => &["job_id"],
        "refit_ship" => &[],
        "cancel_commission" => &["commission_id"],
        "cancel_ship_listing" => &["listing_id"],
        "place_ship_buy_order" => &["ship_class", "price"],
        "cancel_ship_buy_order" => &["order_id"],
        "sell_ship_to_order" => &["order_id", "ship_id"],
        "release_wreck" => &[],
        "insure_ship" => &[],
        "interact_poi" => &[],
        "pay_bounty" => &["empire_id"],
        "citizenship_apply" | "citizenship_withdraw" | "citizenship_renounce" => &["empire_id"],
        "trade_accept" => &["trade_id"],
        "faction_leave" => &[],
        "faction_withdraw_invite" => &["player"],
        "faction_prepay_tax" => &["quantity"],
        "faction_cancel_mission" => &["mission_id"],
        "espionage" => &[],
        "scan_poi" => &["poi_id"],
        "supply_commission" => &["commission_id", "item", "quantity"],
        "mine" => &["resource"],
        "survey" => &[],
        "attack" => &["target_id"],
        "scan" => &["target"],
        "find" => &["target"],
        "go" => &["destination"],
        "accept_mission" | "abandon_mission" | "complete_mission" => &["mission_id"],
        "decline_mission" => &["template_id"],
        "dock" | "undock" | "set_home" | "self_destruct" => &[],
        "repair" => &["target", "item", "quantity"],
        "recycle" => &["recipe", "quantity"],
        "refuel" => &["target", "quantity"],
        "load_passenger" => &["destination"],
        "unload_passenger" => &["name", "target"],
        "sell" => &["item", "quantity", "min_price", "mode"],
        "buy" => &["item", "quantity", "max_price", "mode"],
        "cancel_buy" | "cancel_sell" => &["item"],
        "faction_create" => &["name", "tag"],
        "faction_invite" | "faction_kick" => &["player"],
        "faction_accept_invite" => &["faction"],
        "faction_set_role" => &["player", "role"],
        "found_station" => &["name", "public_access"],
        "facility_build" | "faction_facility_build" => &["facility_type"],
        "facility_upgrade" | "faction_facility_upgrade" => &["facility_id", "facility_type"],
        "facility_dismantle" | "faction_facility_dismantle" | "facility_repair" => &["facility_id"],
        "facility_set_access" => &["facility_id", "access"],
        "facility_set_output_price" => &["facility_id", "item_id", "price"],
        "facility_set_name" => &["facility_id", "custom_name"],
        "use_item" => &["item_id", "quantity"],
        "switch_ship" | "sell_ship" | "scrap_ship" => &["ship"],
        "rename_ship" => &["name"],
        "install_mod" | "uninstall_mod" => &["mod"],
        "buy_ship" | "buy_listed_ship" => &["listing"],
        "commission_ship" => &["ship_class", "materials"],
        "list_ship_for_sale" => &["ship", "price"],
        "cancel_order" => &["order_id"],
        "modify_order" => &["order_id", "price_each"],
        "craft" => &["recipe_id", "count"],
        "salvage_wreck" | "tow_wreck" => &["wreck_id"],
        "scrap_wreck" | "sell_wreck" => &[],
        "distress_signal" => &["distress_type"],
        "say" => &["content", "channel", "target"],
        _ => return None,
    })
}

fn payload_name<'a>(command: &str, index: usize, dsl_name: &'a str) -> &'a str {
    match (command, index) {
        ("switch_ship" | "sell_ship" | "scrap_ship" | "list_ship_for_sale", 0) => "ship_id",
        ("unload_passenger", 0) => "id",
        ("repair", 1) => "item_id",
        ("cancel_craft_job", 0) => "job_id",
        ("cancel_commission" | "supply_commission", 0) => "id",
        ("supply_commission", 1) => "item_id",
        ("cancel_ship_listing" | "place_ship_buy_order" | "cancel_ship_buy_order", 0) => "id",
        ("sell_ship_to_order", 0) => "id",
        ("sell_ship_to_order", 1) => "ship_id",
        ("citizenship_apply" | "citizenship_withdraw" | "citizenship_renounce", 0) => "target",
        ("trade_accept", 0) => "trade_id",
        ("scan_poi", 0) => "poi_id",
        ("faction_withdraw_invite" | "faction_cancel_mission", 0) => "id",
        ("faction_prepay_tax", 0) => "amount",
        ("install_mod" | "uninstall_mod", 0) => "module_id",
        ("recycle", 0) => "id",
        ("buy_ship" | "buy_listed_ship", 0) => "listing_id",
        ("commission_ship", 0) => "id",
        ("craft", 1) => "quantity",
        ("faction_create", 0) => "text",
        ("faction_create", 1) => "id",
        ("faction_invite" | "faction_kick", 0) => "id",
        ("faction_accept_invite", 0) => "id",
        ("faction_set_role", 0) => "player_id",
        ("faction_set_role", 1) => "role_id",
        _ => dsl_name,
    }
}

pub(crate) fn craft_args_to_payload(args: &[ActionArg]) -> Result<Value, OperationFailure> {
    if args.len() < 2 {
        return Err(OperationFailure::InvalidIntent(
            "craft requires a recipe id and quantity".to_string(),
        ));
    }
    let mut map = serde_json::Map::new();
    map.insert("recipe_id".to_string(), command_arg_to_json(&args[0]));
    map.insert("quantity".to_string(), command_arg_to_json(&args[1]));
    map.insert(
        "deliver_to".to_string(),
        Value::String("storage".to_string()),
    );
    for arg in &args[2..] {
        let text = arg.as_text();
        let Some((key, value)) = text.split_once('=') else {
            return Err(OperationFailure::InvalidIntent(format!(
                "unsupported craft routing argument '{text}'"
            )));
        };
        match key {
            "source" | "deliver_to" | "facility_id" | "preset" => {
                map.insert(key.to_string(), Value::String(value.to_string()));
            }
            _ => {
                return Err(OperationFailure::InvalidIntent(format!(
                    "unsupported craft routing field '{key}'"
                )))
            }
        }
    }
    Ok(Value::Object(map))
}

fn command_arg_to_json(arg: &ActionArg) -> Value {
    match arg {
        ActionArg::Integer(value) => Value::Number((*value).into()),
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

        let survey = resolve_command("survey").expect("survey");
        assert_eq!(survey.docking, DockingRequirement::None);
    }

    #[test]
    fn added_command_surfaces_resolve_to_generated_mutations() {
        let commands = [
            "cloak",
            "hunt",
            "prepay_tax",
            "repair",
            "facility_repair",
            "refuel",
            "cancel_craft_job",
            "refit_ship",
            "cancel_commission",
            "supply_commission",
            "cancel_ship_listing",
            "place_ship_buy_order",
            "cancel_ship_buy_order",
            "sell_ship_to_order",
            "release_wreck",
            "interact_poi",
            "pay_bounty",
            "insure_ship",
            "citizenship_apply",
            "citizenship_withdraw",
            "citizenship_renounce",
            "trade_offer",
            "trade_accept",
            "faction_leave",
            "faction_withdraw_invite",
            "faction_prepay_tax",
            "faction_cancel_mission",
            "espionage",
            "scan_poi",
        ];
        for command in commands {
            let action = resolve_command(command)
                .unwrap_or_else(|error| panic!("{command} has no generated mutation: {error}"));
            assert_eq!(
                action.kind,
                spacemolt_lib_rs::actions::ActionKind::Mutation,
                "{command}"
            );
        }
    }
}

#[cfg(test)]
#[test]
fn retired_actions_cannot_be_dispatched_or_silently_redirected() {
    for name in [
        "repair_module",
        "faction_propose_ally",
        "faction_accept_ally",
        "faction_remove_ally",
        "faction_declare_war",
        "faction_propose_peace",
        "faction_accept_peace",
        "faction_set_enemy",
        "faction_remove_enemy",
    ] {
        assert!(resolve_command(name).is_err(), "{name}");
    }
}
