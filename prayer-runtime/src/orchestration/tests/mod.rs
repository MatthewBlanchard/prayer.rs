use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::engine::{GalaxyData, MarketData, MarketOrder, SalvageData, SpaceLootInfo};
use crate::state::{PoiInfoData, PoiKnowledge, PoiResourceData, SystemKnowledge};
use prayer_actions::{Action, ActionArg, BuyRequest, CraftRequest, FacilityAccessRequest, FacilityNameRequest, FacilityOutputPriceRequest, FacilityUpgradeRequest, ItemId};
use serde_json::json;
use spacemolt_lib_rs::{data::WreckCargoItem, schema::ExchangeOrder, ClientError, SpacemoltError};

fn a(s: &str) -> ActionArg { ActionArg::Any(s.into()) }
fn it(s: &str) -> ActionArg { ActionArg::ItemId(s.into()) }
fn n(v: i64) -> ActionArg { ActionArg::Integer(v) }
fn gt(s: &str) -> ActionArg { ActionArg::GoTarget(s.into()) }
fn sh(s: &str) -> ActionArg { ActionArg::ShipId(s.into()) }

fn command(action: &str, args: Vec<ActionArg>) -> ResolvedAction {
    ResolvedAction { action: action.into(), args, source_line: None }
}
fn planner(action: &str, args: Vec<ActionArg>) -> CommandPlanner {
    CommandPlanner::new(command(action, args), None, HashSet::new())
}
fn from_act(action: Action) -> CommandPlanner {
    CommandPlanner::from_action(action, None, HashSet::new()).expect("typed planner")
}
fn from_json(v: Value) -> CommandPlanner {
    from_act(serde_json::from_value(v).expect("valid action json"))
}
fn ok(v: Value) -> Option<ApiOutcome> { Some(ApiOutcome::Success(v)) }
fn ok_msg(m: &str) -> Option<ApiOutcome> { ok(json!({"result": {"message": m}})) }
fn api_failure(message: impl Into<String>) -> ApiOutcome { ApiOutcome::Failure(OperationFailure::Policy(message.into())) }
fn srv_fail(code: &str, msg: &str, details: Option<Value>) -> ApiOutcome {
    let mut e = SpacemoltError::new(code, msg);
    e.details = details;
    ApiOutcome::Failure(OperationFailure::Client(ClientError::Server(e)))
}

fn open_order(order_id: &str, item_id: &str, side: &str, price_each: i64, quantity: i64) -> ExchangeOrder {
    ExchangeOrder {
        created_at: String::new(), created_by: None, faction_order: None, filled_quantity: 0,
        item_id: item_id.into(), item_name: None, listing_fee: 0, order_id: order_id.into(),
        order_type: side.into(), price_each, quantity, remaining: quantity, side: side.into(),
    }
}
fn ord(price_each: i64, quantity: i64) -> MarketOrder {
    MarketOrder { price_each, quantity, source: None, my_quantity: None }
}
fn sys(id: &str, conns: &[&str], empire: Option<&str>) -> (String, SystemKnowledge) {
    (id.into(), SystemKnowledge { id: id.into(), connections: conns.iter().map(|s| (*s).into()).collect(), empire: empire.map(Into::into), ..Default::default() })
}
fn poi_rec(id: &str, system_id: &str, poi_type: &str, base: Option<&str>) -> (String, PoiKnowledge) {
    (id.into(), PoiKnowledge { id: id.into(), system_id: system_id.into(), info: PoiInfoData { poi_type: poi_type.into(), base_id: base.map(Into::into), ..Default::default() }, ..Default::default() })
}
fn docked_state(system: &str, poi: &str) -> PlanningState {
    PlanningState {
        system: Some(system.into()), current_poi: Some(poi.into()), docked: true,
        galaxy: Arc::new(GalaxyData { poi_records: HashMap::from([poi_rec(poi, system, "station", Some(poi))]), ..GalaxyData::default() }),
        ..PlanningState::default()
    }
}
fn nav_state() -> PlanningState {
    PlanningState {
        system: Some("sol".into()), current_poi: Some("poi_home".into()),
        galaxy: Arc::new(GalaxyData {
            system_records: HashMap::from([sys("sol", &["alpha"], None), sys("alpha", &["sol", "beta"], None), sys("beta", &["alpha"], None)]),
            poi_records: HashMap::from([poi_rec("poi_home", "sol", "", None), poi_rec("poi_mine", "sol", "", None), poi_rec("poi_far", "beta", "", None)]),
            ..GalaxyData::default()
        }),
        ..PlanningState::default()
    }
}
fn mining_state() -> PlanningState {
    let mut s = nav_state();
    Arc::make_mut(&mut s.galaxy).poi_records.get_mut("poi_mine").unwrap().resources = vec![PoiResourceData { resource_id: "iron".into(), ..Default::default() }];
    s.cargo_capacity = 100;
    s
}
fn station_market_state() -> PlanningState {
    let mut s = nav_state();
    let home = &mut Arc::make_mut(&mut s.galaxy).poi_records.get_mut("poi_home").unwrap().info;
    home.poi_type = "station".into();
    home.base_id = Some("poi_home".into());
    s.docked = true;
    s.cargo_capacity = 100;
    s
}
fn add_item(s: &mut PlanningState, id: &str, size: i64) {
    Arc::make_mut(&mut s.catalog).items.insert(id.into(), serde_json::from_value(json!({
        "base_value": 1, "category": "ore", "description": id, "id": id, "name": id, "size": size, "stackable": true, "tradeable": true
    })).expect("catalog item"));
}
fn set_cargo(s: &mut PlanningState, items: &[(&str, i64)]) {
    s.cargo = Arc::new(items.iter().map(|(k, v)| ((*k).into(), *v)).collect());
}
fn set_storage(s: &mut PlanningState, poi: &str, items: &[(&str, i64)]) {
    s.storage = Arc::new(HashMap::from([(poi.into(), items.iter().map(|(k, v)| ((*k).into(), *v)).collect())]));
}
fn set_salvage(s: &mut PlanningState, id: &str, items: &[(&str, i64)]) {
    s.salvage = Arc::new(SalvageData {
        visible_lootables: vec![SpaceLootInfo {
            id: id.into(),
            cargo: items.iter().map(|(k, q)| WreckCargoItem { item_id: (*k).into(), quantity: *q, name: None, size: None }).collect(),
            ..Default::default()
        }],
        ..Default::default()
    });
}
fn set_sell(s: &mut PlanningState, item: &str, orders: Vec<MarketOrder>) {
    Arc::make_mut(&mut s.market).sell_orders.insert(item.into(), orders);
}
fn set_buy(s: &mut PlanningState, item: &str, orders: Vec<MarketOrder>) {
    Arc::make_mut(&mut s.market).buy_orders.insert(item.into(), orders);
}

fn expect_complete(op: RuntimeOperation) -> EngineExecutionResult {
    match op { RuntimeOperation::Complete { result } => result, _ => panic!("expected Complete operation") }
}
fn expect_api_call(op: RuntimeOperation) -> (String, Option<Value>) {
    match op { RuntimeOperation::SpaceMoltAction { action, payload } => (action, payload), _ => panic!("expected SpaceMoltAction operation") }
}
fn expect_wait_tick(op: RuntimeOperation) -> (String, Duration) {
    match op { RuntimeOperation::WaitTick { message, resume_after } => (message, resume_after), _ => panic!("expected WaitTick operation") }
}
fn expect_complete_after_wait(op: RuntimeOperation) -> (String, Duration) {
    match op { RuntimeOperation::CompleteAfterWait { message, resume_after } => (message, resume_after), _ => panic!("expected CompleteAfterWait operation") }
}
fn step_api(p: &mut CommandPlanner, s: &PlanningState, out: Option<ApiOutcome>) -> (String, Value) {
    let (a, payload) = expect_api_call(p.next(s, out).expect("plan"));
    (a, payload.expect("payload"))
}
fn step_done(p: &mut CommandPlanner, s: &PlanningState, out: Option<ApiOutcome>) -> EngineExecutionResult {
    expect_complete(p.next(s, out).expect("plan"))
}

#[test]
fn api_outcome_preserves_structured_transient_error() {
    let error = require_success(Some(srv_fail("rate_limited", "Too many requests", Some(json!({ "retry_after": 4 })))))
        .expect_err("expected failure");
    assert_eq!(error.server_code(), Some("rate_limited"));
    assert!(error.is_transient());
    assert_eq!(error.retry_after(), Some(Duration::from_secs(4)));
}

#[test]
fn unload_passenger_all_completes_when_manifest_observed_empty() {
    let mut s = PlanningState::default();
    s.passengers.aboard_count = Some(0);
    let r = step_done(&mut planner("unload_passenger", vec![a("all")]), &s, None);
    assert!(r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("No passengers aboard; unload_passenger all already complete."));
}

#[test]
fn unload_passenger_all_still_calls_api_when_manifest_unknown() {
    let (action, payload) = step_api(&mut planner("unload_passenger", vec![a("all")]), &docked_state("sol", "station_1"), None);
    assert_eq!(action, "spacemolt/unload_passenger");
    assert_eq!(payload, json!({ "id": "all" }));
}

#[test]
fn wait_spends_paced_ticks_then_completes() {
    let state = PlanningState::default();
    let mut continuation = None;
    for remaining in (1..=2u64).rev() {
        let mut p = CommandPlanner::new(command("wait", vec![n(2)]), continuation.take(), HashSet::new());
        let (msg, resume_after) = expect_wait_tick(p.next(&state, None).expect("plan"));
        assert_eq!(msg, format!("Waiting ({remaining} tick(s) remaining)..."));
        assert_eq!(resume_after, TICK_PAUSE);
        continuation = p.continuation();
    }
    let mut p = CommandPlanner::new(command("wait", vec![n(2)]), continuation, HashSet::new());
    let r = step_done(&mut p, &state, None);
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Waited 2 tick(s)."));
}

#[test]
fn wait_resumes_from_restored_continuation() {
    let cont = Some(ActiveCommandState::Wait(WaitState { total_ticks: 5, remaining_ticks: 1, origin: None }));
    let mut p = CommandPlanner::new(command("wait", vec![]), cont, HashSet::new());
    let (msg, _) = expect_wait_tick(p.next(&PlanningState::default(), None).expect("plan"));
    assert_eq!(msg, "Waiting (1 tick(s) remaining)...");
    assert_eq!(p.continuation(), Some(ActiveCommandState::Wait(WaitState { total_ticks: 5, remaining_ticks: 0, origin: None })));
}

#[test]
fn wait_in_transit_does_not_consume_ticks() {
    let state = PlanningState { in_transit: true, ..PlanningState::default() };
    let cont = Some(ActiveCommandState::Wait(WaitState { total_ticks: 3, remaining_ticks: 3, origin: None }));
    let mut p = CommandPlanner::new(command("wait", vec![]), cont.clone(), HashSet::new());
    let (msg, _) = expect_wait_tick(p.next(&state, None).expect("plan"));
    assert!(msg.contains("In transit to destination"));
    assert_eq!(p.continuation(), cont);
}

#[test]
fn wait_ticks_are_clamped_to_30() {
    assert_eq!(parse_wait_ticks(&command("wait", vec![n(99)])), 30);
    assert_eq!(parse_wait_ticks(&command("wait", vec![])), 1);
}

#[test]
fn halt_completes_without_api_calls() {
    let r = step_done(&mut planner("halt", vec![]), &PlanningState::default(), None);
    assert!(r.halt_script && r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Script halted."));
}

#[test]
fn typed_action_uses_the_existing_planner_path() {
    assert!(step_done(&mut from_act(Action::Halt), &PlanningState::default(), None).halt_script);
}

#[test]
fn craft_with_facility_id_still_uses_craft() {
    let mut p = from_act(Action::Craft(CraftRequest {
        recipe_id: "r".into(), quantity: 7, facility_id: Some("f".into()), source: None, destination: None, preset: None,
    }));
    let (action, payload) = step_api(&mut p, &docked_state("s", "p"), None);
    assert_eq!(action, "spacemolt/craft");
    assert_eq!(payload["facility_id"], "f");
    assert_eq!(payload["quantity"], 7);
}

#[test]
fn targetless_scan_uses_area_scan_mutation() {
    let (action, payload) = step_api(&mut planner("scan", vec![]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt/scan");
    assert_eq!(payload, json!({}));
}

#[test]
fn module_transfer_loots_named_wreck_module() {
    let mut p = planner("transfer", vec![a("module"), ActionArg::ModuleId("module-7".into()), a("space:wreck-3"), a("cargo")]);
    let (action, payload) = step_api(&mut p, &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!(payload, json!({"wreck_id": "wreck-3", "module_id": "module-7"}));
}

#[test]
fn commission_transfer_supplies_materials() {
    let mut p = planner("transfer", vec![a("item"), it("steel"), n(12), a("cargo"), a("commission:commission-2")]);
    let (action, payload) = step_api(&mut p, &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_ship/supply_commission");
    assert_eq!(payload, json!({"id": "commission-2", "item_id": "steel", "quantity": 12}));
}

#[test]
fn buy_order_can_route_delivery_to_storage() {
    let mut p = planner("buy", vec![it("iron"), n(4), n(10), a("order"), a("deliver_to=storage")]);
    let (action, payload) = step_api(&mut p, &station_market_state(), None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!(payload["deliver_to"], "storage");
}

#[test]
fn ported_command_in_transit_yields_paced_wait_tick() {
    let state = PlanningState { in_transit: true, transit_type: Some("travel".into()), transit_dest_poi: Some("jovian_extraction_zone".into()), ..Default::default() };
    let (msg, resume_after) = expect_wait_tick(planner("dock", vec![]).next(&state, None).expect("plan"));
    assert_eq!(msg, "In travel to jovian_extraction_zone; waiting...");
    assert_eq!(resume_after, TICK_PAUSE);
}

#[test]
fn transit_wait_message_prefers_destination_poi() {
    let state = PlanningState {
        system: Some("sol".into()), current_poi: Some("sol".into()), in_transit: true,
        transit_type: Some("travel".into()), transit_dest_poi: Some("jovian_extraction_zone".into()), ..Default::default()
    };
    assert_eq!(transit_wait_message(&state), "In travel to jovian_extraction_zone; waiting...");
}

#[test]
fn dock_when_already_docked_completes() {
    let r = step_done(&mut planner("dock", vec![]), &docked_state("sol", "station_1"), None);
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Docked."));
}

#[test]
fn say_system_calls_social_chat() {
    let (action, p) = step_api(&mut planner("say", vec![a("hello there"), a("system")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_social/chat");
    assert_eq!(p["target"], "system");
    assert_eq!(p["content"], "hello there");
}

#[test]
fn say_private_requires_and_sends_target() {
    let (action, p) = step_api(&mut planner("say", vec![a("ping"), a("private"), a("Rowan Pike")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_social/chat");
    assert_eq!(p["target"], "private");
    assert_eq!(p["target_id"], "Rowan Pike");
}

#[test]
fn say_emergency_is_rejected() {
    let err = planner("say", vec![a("help"), a("emergency")]).next(&PlanningState::default(), None).expect_err("emergency is read-only");
    assert!(err.to_string().contains("emergency chat is read-only"));
}

#[test]
fn battle_stance_uses_v2_payload_key() {
    let (action, p) = step_api(&mut planner("stance", vec![a("evade")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_battle/stance");
    assert_eq!(p, json!({ "stance": "evade" }));
}

#[test]
fn battle_target_uses_v2_payload_key() {
    let (action, p) = step_api(&mut planner("target", vec![a("SomePlayer")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_battle/target");
    assert_eq!(p, json!({ "target_id": "SomePlayer" }));
}

#[test]
fn battle_reload_uses_v2_payload_keys() {
    let (action, p) = step_api(&mut planner("reload", vec![a("weapon_1"), a("standard_rounds_box")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_battle/reload");
    assert_eq!(p, json!({ "weapon_instance_id": "weapon_1", "ammo_item_id": "standard_rounds_box" }));
}

#[test]
fn attack_uses_v2_target_id_payload_key() {
    let (action, p) = step_api(&mut planner("attack", vec![a("pirate_1")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt/attack");
    assert_eq!(p, json!({ "target_id": "pirate_1" }));
}

#[test]
fn dock_without_candidates_completes_with_notice() {
    let s = PlanningState { system: Some("sol".into()), ..Default::default() };
    let r = step_done(&mut planner("dock", vec![]), &s, None);
    assert_eq!(r.result_message.as_deref(), Some("No dockable base available in the current system."));
}

#[test]
fn dock_when_undocked_at_target_issues_dock_then_incomplete() {
    let mut s = docked_state("sol", "station_1");
    s.docked = false;
    let mut p = planner("dock", vec![]);
    let (action, payload) = expect_api_call(p.next(&s, None).expect("plan"));
    assert_eq!(action, "spacemolt/dock");
    assert!(payload.is_none());
    let r = step_done(&mut p, &s, ok(json!({})));
    assert!(!r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Docking at station_1..."));
}

#[test]
fn set_home_when_docked_calls_set_home_base() {
    let s = docked_state("sol", "station_1");
    let mut p = planner("set_home", vec![]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt/set_home_base");
    assert_eq!(payload["base_id"], "station_1");
    let r = step_done(&mut p, &s, ok_msg("Home set."));
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Home set."));
}

#[test]
fn passthrough_command_maps_to_api_action() {
    let (action, payload) = step_api(&mut planner("survey", vec![]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt/survey_system");
    assert_eq!(payload, Value::Object(Default::default()));
}

#[test]
fn faction_invite_maps_quoted_username_to_api_action() {
    let mut p = from_act(Action::FactionInvite { player: "Pike Market Bot 4".into() });
    let (action, payload) = step_api(&mut p, &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_faction/invite");
    assert_eq!(payload["id"], "Pike Market Bot 4");
}

#[test]
fn faction_set_role_maps_to_promote_payload_keys() {
    let mut p = from_act(Action::FactionSetRole { player: "Joshua Aldrac".into(), role: "officer".into() });
    let (action, payload) = step_api(&mut p, &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_faction_admin/promote");
    assert_eq!(payload["player_id"], "Joshua Aldrac");
    assert_eq!(payload["role_id"], "officer");
    assert!(payload.get("id").is_none() && payload.get("text").is_none());
}

#[test]
fn faction_facility_build_maps_to_facility_api() {
    let mut p = from_act(Action::FactionFacilityBuild { facility_type: "faction_storage".into() });
    let (action, payload) = step_api(&mut p, &docked_state("sol", "station_1"), None);
    assert_eq!(action, "spacemolt_facility/faction_build");
    assert_eq!(payload["facility_type"], "faction_storage");
}

#[test]
fn found_station_maps_to_facility_api_without_docking_requirement() {
    let mut p = from_act(Action::FoundStation { name: "Freeport Alpha".into(), public_access: false });
    let (action, payload) = step_api(&mut p, &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_facility/found_station");
    assert_eq!(payload["name"], "Freeport Alpha");
    assert_eq!(payload["public_access"], false);
}

#[test]
fn facility_upgrade_maps_ids_and_type_to_facility_api() {
    let mut p = from_act(Action::FacilityUpgrade(FacilityUpgradeRequest { facility_id: "facility 12".into(), facility_type: "advanced_workshop".into() }));
    let (action, payload) = step_api(&mut p, &docked_state("sol", "station_1"), None);
    assert_eq!(action, "spacemolt_facility/upgrade");
    assert_eq!(payload["facility_id"], "facility 12");
    assert_eq!(payload["facility_type"], "advanced_workshop");
}

#[test]
fn facility_config_commands_map_to_facility_api() {
    let s = docked_state("sol", "station_1");
    let (action, p) = step_api(&mut from_act(Action::FacilitySetAccess(FacilityAccessRequest { facility_id: "facility 12".into(), access: "public".into() })), &s, None);
    assert_eq!(action, "spacemolt_facility/set_access");
    assert_eq!((&p["facility_id"], &p["access"]), (&json!("facility 12"), &json!("public")));

    let (action, p) = step_api(&mut from_act(Action::FacilitySetOutputPrice(FacilityOutputPriceRequest { facility_id: "facility 12".into(), item: ItemId("steel_plate".into()), price: 150 })), &s, None);
    assert_eq!(action, "spacemolt_facility/set_output_price");
    assert_eq!((&p["facility_id"], &p["item_id"], &p["price"]), (&json!("facility 12"), &json!("steel_plate"), &json!(150)));

    let (action, p) = step_api(&mut from_act(Action::FacilitySetName(FacilityNameRequest { facility_id: "facility 12".into(), custom_name: "North Mill".into() })), &s, None);
    assert_eq!(action, "spacemolt_facility/set_name");
    assert_eq!((&p["facility_id"], &p["custom_name"]), (&json!("facility 12"), &json!("North Mill")));
}

#[test]
fn scrap_ship_requires_ship_id() {
    let err = planner("scrap_ship", vec![]).next(&PlanningState::default(), None).expect_err("scrap_ship without id should be rejected");
    assert_eq!(err.to_string(), "unsupported command 'scrap_ship requires a ship id'");
}

#[test]
fn scrap_ship_maps_to_ship_api() {
    let (action, p) = step_api(&mut planner("scrap_ship", vec![sh("ship_abc123")]), &PlanningState::default(), None);
    assert_eq!(action, "spacemolt_ship/scrap_ship");
    assert_eq!(p["ship_id"], "ship_abc123");
}

#[test]
fn scrap_ship_can_run_in_transit() {
    let state = PlanningState { in_transit: true, transit_dest_system: Some("alpha".into()), ..Default::default() };
    assert_eq!(step_api(&mut planner("scrap_ship", vec![sh("ship_abc123")]), &state, None).0, "spacemolt_ship/scrap_ship");
}

#[test]
fn unknown_command_errors_like_transport() {
    let err = planner("warp_drive", vec![]).next(&PlanningState::default(), None).expect_err("expected error");
    assert_eq!(err.to_string(), "unsupported command 'warp_drive'");
}

#[test]
fn every_high_level_command_plans_a_first_operation() {
    for action in ["wait", "mine", "go", "find", "refuel", "dock", "set_home", "transfer", "buy", "sell", "cancel_buy", "cancel_sell", "halt"] {
        let _ = planner(action, vec![a("x")]).next(&PlanningState::default(), None);
    }
}

#[test]
fn go_when_already_at_target_completes() {
    let r = step_done(&mut planner("go", vec![gt("poi_home")]), &nav_state(), None);
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Already at poi_home."));
}

#[test]
fn go_travels_within_system_and_records_continuation() {
    let s = nav_state();
    let mut p = planner("go", vec![gt("poi_mine")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt/travel");
    assert_eq!(payload["id"], "poi_mine");
    let r = step_done(&mut p, &s, ok(json!({})));
    assert!(!r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Traveling to poi_mine..."));
    let Some(ActiveCommandState::Go(go)) = p.continuation() else { unreachable!("go continuation expected") };
    assert_eq!((go.resolved_system.as_deref(), go.resolved_poi.as_deref(), go.did_move), (Some("sol"), Some("poi_mine"), true));
}

#[test]
fn go_jumps_along_next_hop_toward_remote_system() {
    let (action, payload) = step_api(&mut planner("go", vec![gt("beta")]), &nav_state(), None);
    assert_eq!(action, "spacemolt/jump");
    assert_eq!(payload["id"], "alpha");
}

#[test]
fn go_starts_fresh_when_continuation_target_changes() {
    let cont = Some(ActiveCommandState::Go(GoState { target: "beta".into(), resolved_system: Some("beta".into()), did_move: true, ..Default::default() }));
    let mut p = CommandPlanner::new(command("go", vec![gt("poi_mine")]), cont, HashSet::new());
    let (action, payload) = step_api(&mut p, &nav_state(), None);
    assert_eq!(action, "spacemolt/travel");
    assert_eq!(payload["id"], "poi_mine");
    let Some(ActiveCommandState::Go(go)) = p.continuation() else { unreachable!("go continuation expected") };
    assert_eq!((go.target.as_str(), go.resolved_system.as_deref(), go.resolved_poi.as_deref()), ("poi_mine", Some("sol"), Some("poi_mine")));
}

#[test]
fn go_undocks_first_when_docked() {
    let mut s = nav_state();
    s.docked = true;
    let mut p = planner("go", vec![gt("poi_mine")]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("plan")).0, "spacemolt/undock");
    let r = step_done(&mut p, &s, ok(json!({})));
    assert!(!r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Undocking..."));
}

#[test]
fn transit_network_failure_confirms_against_fresh_state() {
    let s = nav_state();
    let mut p = planner("go", vec![gt("poi_mine")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let op = p.next(&s, Some(ApiOutcome::Failure(OperationFailure::Client(ClientError::Timeout("timeout".into()))))).expect("plan");
    assert!(matches!(op, RuntimeOperation::RefreshState));
    let mut fresh = nav_state();
    fresh.in_transit = true;
    fresh.transit_dest_poi = Some("poi_mine".into());
    let r = step_done(&mut p, &fresh, ok(Value::Null));
    assert!(!r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Traveling to poi_mine..."));
}

#[test]
fn transit_network_failure_without_transit_surfaces_original_error() {
    let s = nav_state();
    let mut p = planner("go", vec![gt("poi_mine")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let op = p.next(&s, Some(ApiOutcome::Failure(OperationFailure::Client(ClientError::Timeout("timeout".into()))))).expect("plan");
    assert!(matches!(op, RuntimeOperation::RefreshState));
    assert_eq!(p.next(&s, ok(Value::Null)).expect_err("expected error").to_string(), "timeout: timeout");
}

#[test]
fn refuel_completes_when_fuel_full() {
    let mut s = nav_state();
    s.fuel_pct = 100;
    assert_eq!(step_done(&mut planner("refuel", vec![]), &s, None).result_message.as_deref(), Some("Fuel already full."));
}

#[test]
fn refuel_uses_cargo_without_known_station() {
    let s = nav_state();
    let mut p = planner("refuel", vec![]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt/refuel");
    assert_eq!(payload, json!({}));
    let r = step_done(&mut p, &s, ok_msg("Used cargo fuel cells."));
    assert!(r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("Used cargo fuel cells."));
}

#[test]
fn refuel_keeps_its_original_station_when_nearest_station_changes() {
    let galaxy = Arc::new(GalaxyData {
        system_records: HashMap::from([sys("alpha", &["beta"], Some("solarian")), sys("beta", &["alpha", "gamma"], Some("solarian")), sys("gamma", &["beta"], Some("solarian"))]),
        poi_records: HashMap::from([poi_rec("alpha_station", "alpha", "station", Some("alpha_station")), poi_rec("gamma_station", "gamma", "station", Some("gamma_station"))]),
        ..Default::default()
    });
    let initial = PlanningState { system: Some("alpha".into()), current_poi: Some("alpha_field".into()), galaxy: Arc::clone(&galaxy), ..Default::default() };
    let mut first = planner("refuel", vec![]);
    let _ = first.next(&initial, None).expect("select initial station");
    let cont = first.continuation();
    let Some(ActiveCommandState::Refuel(sel)) = cont.as_ref() else { panic!("refuel continuation expected") };
    assert_eq!(sel.target_poi.as_deref(), Some("alpha_station"));

    let moved = PlanningState { system: Some("gamma".into()), current_poi: Some("gamma_field".into()), galaxy, ..Default::default() };
    let mut resumed = CommandPlanner::new(command("refuel", vec![]), cont, HashSet::new());
    let _ = resumed.next(&moved, None).expect("resume refuel");
    let Some(ActiveCommandState::Refuel(sel)) = resumed.continuation() else { panic!("refuel continuation expected") };
    assert_eq!((sel.target_system.as_deref(), sel.target_poi.as_deref()), (Some("alpha"), Some("alpha_station")));
}

#[test]
fn find_with_unknown_target_halts_with_suggestion() {
    let mut s = nav_state();
    add_item(&mut s, "iron_ore", 1);
    let r = step_done(&mut planner("find", vec![a("iron_or")]), &s, None);
    assert!(r.halt_script);
    let msg = r.result_message.expect("message");
    assert!(msg.contains("Unknown target `iron_or`") && msg.contains("Did you mean `iron_ore`?"));
}

#[test]
fn mine_at_target_strikes_and_continues() {
    let mut s = mining_state();
    s.current_poi = Some("poi_mine".into());
    let mut p = planner("mine", vec![it("iron")]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("plan")).0, "spacemolt/mine");
    let r = step_done(&mut p, &s, ok_msg("Mined 3 iron."));
    assert!(!r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Mined 3 iron."));
    let Some(ActiveCommandState::Mine(mine)) = p.continuation() else { unreachable!("mine continuation expected") };
    assert_eq!(mine.target_poi.as_deref(), Some("poi_mine"));
}

#[test]
fn mine_depleted_response_retries_without_extra_wait() {
    let mut s = mining_state();
    s.current_poi = Some("poi_mine".into());
    let mut p = planner("mine", vec![it("iron")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, ok(json!({"error": {"code": "depleted"}, "result": {"message": "Node depleted."}})));
    assert!(!r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("Node depleted."));
}

#[test]
fn mine_depleted_api_failure_retries_without_failure() {
    let mut s = mining_state();
    s.current_poi = Some("poi_mine".into());
    let mut p = planner("mine", vec![it("iron")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, Some(api_failure("api failure (400): {\"error\":{\"code\":\"depleted\",\"message\":\"Node depleted.\"}}")));
    assert!(!r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("`poi_mine` is depleted; retrying..."));
}

#[test]
fn mine_cargo_full_api_failure_completes_successfully() {
    let mut s = mining_state();
    s.current_poi = Some("poi_mine".into());
    let mut p = planner("mine", vec![it("iron")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, Some(api_failure("api failure (400): {\"error\":{\"code\":\"cargo_full\",\"message\":\"Cargo hold is full\"}}")));
    assert!(r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("Cargo is full."));
}

#[test]
fn mine_cargo_full_error_payload_completes_successfully() {
    let mut s = mining_state();
    s.current_poi = Some("poi_mine".into());
    let mut p = planner("mine", vec![it("iron")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, ok(json!({"error": {"code": "cargo_full", "message": "Cargo hold is full"}})));
    assert!(r.completed && !r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("Cargo is full."));
}

#[test]
fn mine_targets_known_poi_without_library_blacklist() {
    let mut p = CommandPlanner::new(command("mine", vec![it("iron")]), None, HashSet::new());
    let (action, payload) = step_api(&mut p, &mining_state(), None);
    assert_eq!(action, "spacemolt/travel");
    assert_eq!(payload["id"], "poi_mine");
}

#[test]
fn mine_skips_library_blacklisted_poi() {
    let mut p = CommandPlanner::new(command("mine", vec![it("iron")]), None, HashSet::from(["poi_mine".into()]));
    let r = step_done(&mut p, &mining_state(), None);
    assert!(r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("No known minable locations for iron anywhere in the galaxy!"));
}

#[test]
fn mine_travels_toward_selected_target() {
    let (action, payload) = step_api(&mut planner("mine", vec![it("iron")]), &mining_state(), None);
    assert_eq!(action, "spacemolt/travel");
    assert_eq!(payload["id"], "poi_mine");
}

#[test]
fn transfer_item_to_faction_deposits_requested_quantity() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("item"), it("iron"), n(3), a("cargo"), a("faction")]), &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["source"], &p["target"], &p["item_id"], &p["quantity"]), (&json!("cargo"), &json!("faction"), &json!("iron"), &json!(3)));
    assert!(p.get("items").is_none());
}

#[test]
fn transfer_item_to_player_uses_single_item_storage_shape() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("mining_laser_ii", 5)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("item"), it("mining_laser_ii"), n(1), a("cargo"), a("player:Pike Mining Bot 1")]), &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["source"], &p["target"], &p["item_id"], &p["quantity"]), (&json!("cargo"), &json!("Pike Mining Bot 1"), &json!("mining_laser_ii"), &json!(1)));
    assert!(p.get("items").is_none());
}

#[test]
fn transfer_missing_item_reports_source() {
    let err = planner("transfer", vec![a("item"), it("mining_laser_ii"), n(1), a("cargo"), a("player:Pike Mining Bot 1")])
        .next(&station_market_state(), None).expect_err("missing item should fail");
    assert_eq!(err.to_string(), "Cannot transfer 1 mining_laser_ii from cargo; only 0 available.");
}

#[test]
fn transfer_explicit_quantity_fails_when_source_has_less() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("mining_laser_ii", 3)]);
    let err = planner("transfer", vec![a("item"), it("mining_laser_ii"), n(5), a("cargo"), a("player:Pike Mining Bot 1")])
        .next(&s, None).expect_err("underfilled explicit quantity should fail");
    assert_eq!(err.to_string(), "Cannot transfer 5 mining_laser_ii from cargo; only 3 available.");
}

#[test]
fn transfer_omitted_quantity_missing_item_stays_noop() {
    let r = step_done(&mut planner("transfer", vec![a("item"), it("mining_laser_ii"), a("all"), a("cargo"), a("player:Pike Mining Bot 1")]), &station_market_state(), None);
    assert_eq!(r.result_message.as_deref(), Some("No mining_laser_ii in cargo."));
}

#[test]
fn transfer_block_batches_items_in_one_storage_call() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5), ("copper", 9)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("items"), n(2), it("iron"), n(3), it("copper"), n(7), a("cargo"), a("faction")]), &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["source"], &p["target"]), (&json!("cargo"), &json!("faction")));
    assert_eq!(p["items"], json!([{ "item_id": "iron", "quantity": 3 }, { "item_id": "copper", "quantity": 7 }]));
}

#[test]
fn transfer_block_fails_when_explicit_quantity_is_short() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5), ("copper", 2)]);
    let err = planner("transfer", vec![a("items"), n(2), it("iron"), n(3), it("copper"), n(7), a("cargo"), a("faction")])
        .next(&s, None).expect_err("underfilled block item should fail");
    assert_eq!(err.to_string(), "Cannot transfer 7 copper from cargo; only 2 available.");
}

#[test]
fn transfer_item_to_space_jettisons_requested_quantity() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("item"), it("iron"), n(3), a("cargo"), a("space")]), &s, None);
    assert_eq!(action, "spacemolt_storage/jettison");
    assert_eq!((&p["item_id"], &p["quantity"]), (&json!("iron"), &json!(3)));
}

#[test]
fn transfer_item_to_space_fails_when_explicit_quantity_is_short() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 2)]);
    let err = planner("transfer", vec![a("item"), it("iron"), n(3), a("cargo"), a("space")])
        .next(&s, None).expect_err("underfilled jettison should fail");
    assert_eq!(err.to_string(), "Cannot transfer 3 iron from cargo; only 2 available.");
}

#[test]
fn transfer_item_from_space_loots_visible_wreck_cargo() {
    let mut s = station_market_state();
    set_salvage(&mut s, "wreck_1", &[("iron", 8)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("item"), it("iron"), n(3), a("space"), a("cargo")]), &s, None);
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!((&p["wreck_id"], &p["item_id"], &p["quantity"]), (&json!("wreck_1"), &json!("iron"), &json!(3)));
}

#[test]
fn transfer_item_from_space_caps_to_free_cargo() {
    let mut s = station_market_state();
    s.cargo_used = 96;
    set_salvage(&mut s, "wreck_1", &[("copper_ore", 9)]);
    let (action, p) = step_api(&mut planner("transfer", vec![a("item"), it("copper_ore"), n(9), a("space"), a("cargo")]), &s, None);
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!((&p["wreck_id"], &p["item_id"], &p["quantity"]), (&json!("wreck_1"), &json!("copper_ore"), &json!(4)));
}

#[test]
fn transfer_all_from_space_sweeps_visible_cargo_stacks() {
    let mut s = station_market_state();
    set_salvage(&mut s, "container_1", &[("iron", 8), ("copper", 4)]);
    let mut p = planner("transfer", vec![a("all"), a("space"), a("cargo")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!((&payload["wreck_id"], &payload["item_id"], &payload["quantity"]), (&json!("container_1"), &json!("iron"), &json!(8)));
    let (action, payload) = step_api(&mut p, &s, ok_msg("Looted iron."));
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!((&payload["wreck_id"], &payload["item_id"], &payload["quantity"]), (&json!("container_1"), &json!("copper"), &json!(4)));
}

#[test]
fn transfer_all_from_space_caps_each_loot_call_to_free_cargo() {
    let mut s = station_market_state();
    s.cargo_used = 94;
    add_item(&mut s, "iron", 2);
    set_salvage(&mut s, "container_1", &[("iron", 4), ("copper", 4)]);
    let mut p = planner("transfer", vec![a("all"), a("space"), a("cargo")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_storage/loot");
    assert_eq!(payload, json!({"wreck_id": "container_1", "item_id": "iron", "quantity": 3}));
    assert!(step_done(&mut p, &s, ok_msg("Looted iron.")).completed);
}

#[test]
fn transfer_from_space_waits_and_completes_when_no_visible_loot() {
    let (msg, resume_after) = expect_complete_after_wait(planner("transfer", vec![a("all"), a("space"), a("cargo")]).next(&station_market_state(), None).expect("plan"));
    assert_eq!(msg, "No visible space loot; waiting...");
    assert_eq!(resume_after, TICK_PAUSE);
}

#[test]
fn transfer_from_space_completes_when_cargo_is_already_full() {
    let mut s = station_market_state();
    s.cargo_used = s.cargo_capacity;
    set_salvage(&mut s, "container_1", &[("iron", 8)]);
    assert_eq!(step_done(&mut planner("transfer", vec![a("all"), a("space"), a("cargo")]), &s, None).result_message.as_deref(), Some("Cargo full."));
}

#[test]
fn transfer_from_space_waits_when_visible_loot_is_stale() {
    let mut s = station_market_state();
    set_salvage(&mut s, "container_1", &[("iron", 8)]);
    let mut p = planner("transfer", vec![a("all"), a("space"), a("cargo")]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("first")).0, "spacemolt_storage/loot");
    let (msg, resume_after) = expect_wait_tick(p.next(&s, ok(json!({"error": "not_found: Item not in wreck"}))).expect("second"));
    assert_eq!(msg, "Space loot target container_1 is not available; waiting...");
    assert_eq!(resume_after, TICK_PAUSE);
}

#[test]
fn transfer_from_space_waits_when_api_reports_item_not_in_wreck() {
    let mut s = station_market_state();
    set_salvage(&mut s, "container_1", &[("iron", 8)]);
    let mut p = planner("transfer", vec![a("all"), a("space"), a("cargo")]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("first")).0, "spacemolt_storage/loot");
    let (msg, resume_after) = expect_wait_tick(p.next(&s, Some(api_failure("api failure (404): not_found: Item not in wreck"))).expect("second"));
    assert_eq!(msg, "Space loot target container_1 is not available; waiting...");
    assert_eq!(resume_after, TICK_PAUSE);
}

#[test]
fn transfer_from_space_succeeds_when_cargo_is_full() {
    let mut s = station_market_state();
    set_salvage(&mut s, "container_1", &[("iron", 8)]);
    let mut p = planner("transfer", vec![a("all"), a("space"), a("cargo")]);
    let _ = expect_api_call(p.next(&s, None).expect("first"));
    let r = step_done(&mut p, &s, Some(api_failure("api failure (400): {\"error\":{\"code\":\"no_space\",\"message\":\"no_space: Not enough cargo space for 42 x titanium_ore.\"}}")));
    assert_eq!(r.result_message.as_deref(), Some("Cargo full."));
}

#[test]
fn transfer_faction_to_storage_bypasses_cargo_halving() {
    let mut s = station_market_state();
    s.faction_storage = Arc::new(HashMap::from([("iron".into(), 40i64)]));
    let mut p = planner("transfer", vec![a("item"), it("iron"), a("all"), a("faction"), a("storage")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&payload["source"], &payload["target"]), (&json!("faction"), &json!("self")));
    assert!(step_done(&mut p, &s, ok(json!({"error": {"code": "no_cargo_space"}}))).completed);
}

#[test]
fn transfer_from_faction_fails_when_explicit_quantity_is_short() {
    let mut s = station_market_state();
    s.faction_storage = Arc::new(HashMap::from([("iron".into(), 3i64)]));
    let err = planner("transfer", vec![a("item"), it("iron"), n(5), a("faction"), a("storage")]).next(&s, None).expect_err("underfilled faction transfer should fail");
    assert_eq!(err.to_string(), "Cannot transfer 5 iron from faction; only 3 available.");
}

#[test]
fn transfer_named_item_from_storage_fails_when_cargo_is_full() {
    let mut s = station_market_state();
    set_storage(&mut s, "poi_home", &[("iron", 40)]);
    let mut p = planner("transfer", vec![a("item"), it("iron"), a("all"), a("storage"), a("cargo")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let err = p.next(&s, Some(api_failure("api failure (400): {\"error\":{\"code\":\"no_space\",\"message\":\"no_space: Not enough cargo space for 42 x titanium_ore.\"}}"))).expect_err("named item cargo-full transfer should fail");
    assert!(err.to_string().contains("no_space"));
}

#[test]
fn transfer_all_from_storage_succeeds_when_cargo_is_full() {
    let mut s = station_market_state();
    set_storage(&mut s, "poi_home", &[("iron", 40)]);
    let mut p = planner("transfer", vec![a("all"), a("storage"), a("cargo")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, Some(api_failure("api failure (400): {\"error\":{\"code\":\"no_space\",\"message\":\"no_space: Not enough cargo space for 42 x titanium_ore.\"}}")));
    assert_eq!(r.result_message.as_deref(), Some("Cargo full."));
}

#[test]
fn transfer_from_storage_fails_when_explicit_quantity_is_short() {
    let mut s = station_market_state();
    set_storage(&mut s, "poi_home", &[("iron", 3)]);
    let err = planner("transfer", vec![a("item"), it("iron"), n(5), a("storage"), a("faction")]).next(&s, None).expect_err("underfilled storage transfer should fail");
    assert_eq!(err.to_string(), "Cannot transfer 5 iron from storage; only 3 available.");
}

#[test]
fn transfer_all_storage_to_faction_batches_with_unified_storage() {
    let mut s = station_market_state();
    set_storage(&mut s, "poi_home", &[("iron", 40), ("copper", 7), ("empty", 0)]);
    let (action, payload) = step_api(&mut planner("transfer", vec![a("all"), a("storage"), a("faction")]), &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!(payload, json!({"source": "storage", "target": "faction", "items": [{"item_id": "copper", "quantity": 7}, {"item_id": "iron", "quantity": 40}]}));
}

#[test]
fn transfer_faction_to_cargo_uses_item_size_without_retry() {
    let mut s = station_market_state();
    s.cargo_used = 96;
    s.faction_storage = Arc::new(HashMap::from([("iron".into(), 40i64)]));
    add_item(&mut s, "iron", 2);
    let mut p = planner("transfer", vec![a("item"), it("iron"), a("all"), a("faction"), a("cargo")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_storage/withdraw");
    assert_eq!((&payload["target"], &payload["item_id"], &payload["quantity"]), (&json!("faction"), &json!("iron"), &json!(2)));
    assert!(payload.get("source").is_none() && payload.get("items").is_none());
    assert!(step_done(&mut p, &s, ok(json!({"error": {"code": "no_cargo_space"}}))).completed);
}

#[test]
fn transfer_deposits_all_cargo_in_one_call() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5), ("water", 2)]);
    let mut p = planner("transfer", vec![a("all"), a("cargo"), a("storage")]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&payload["source"], &payload["target"]), (&json!("cargo"), &json!("self")));
    assert_eq!(payload["items"].as_array().expect("items array").len(), 2);
    assert_eq!(step_done(&mut p, &s, ok(json!({}))).result_message.as_deref(), Some("Transferred all cargo stacks (2 item types)."));
}

#[test]
fn transfer_reports_storage_errors() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5)]);
    let mut p = planner("transfer", vec![a("item"), it("iron"), a("all"), a("cargo"), a("storage")]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let r = step_done(&mut p, &s, ok(json!({"error": "denied", "result": {"message": "Storage full."}})));
    assert_eq!(r.result_message.as_deref(), Some("Storage transfer failed: Storage full."));
}

#[test]
fn transfer_credits_to_faction_deposits_from_cargo() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("credits"), n(100), a("cargo"), a("faction")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["source"], &p["target"], &p["item_id"], &p["quantity"]), (&json!("cargo"), &json!("faction"), &json!("credits"), &json!(100)));
}

#[test]
fn transfer_credits_to_player_gifts_from_cargo() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("credits"), n(100), a("cargo"), a("player:Rowan Pike")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["source"], &p["target"], &p["item_id"], &p["quantity"]), (&json!("cargo"), &json!("Rowan Pike"), &json!("credits"), &json!(100)));
}

#[test]
fn transfer_credits_halts_without_dockable_base() {
    let s = PlanningState { system: Some("empty".into()), ..Default::default() };
    let r = step_done(&mut planner("transfer", vec![a("credits"), n(100), a("cargo"), a("player:Rowan Pike")]), &s, None);
    assert!(r.completed && r.halt_script);
    assert_eq!(r.result_message.as_deref(), Some("No dockable base available in the current system."));
}

#[test]
fn transfer_credits_autodocks_when_undocked() {
    let mut s = docked_state("sol", "station_1");
    s.docked = false;
    assert_eq!(expect_api_call(planner("transfer", vec![a("credits"), n(100), a("cargo"), a("faction")]).next(&s, None).expect("plan")).0, "spacemolt/dock");
}

#[test]
fn transfer_credits_from_faction_withdraws_to_cargo() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("credits"), n(50), a("faction"), a("cargo")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/withdraw");
    assert_eq!((&p["target"], &p["item_id"], &p["quantity"]), (&json!("faction"), &json!("credits"), &json!(50)));
    assert!(p.get("source").is_none());
}

#[test]
fn transfer_ship_to_player_uses_storage_gift_deposit() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("ship"), sh("ship_abc123"), a("cargo"), a("player:Rowan Pike")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["target"], &p["item_id"]), (&json!("Rowan Pike"), &json!("ship_abc123")));
    assert!(p.get("quantity").is_none() && p.get("source").is_none() && p.get("items").is_none());
}

#[test]
fn transfer_ship_from_storage_uses_storage_gift_deposit() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("ship"), sh("ship_abc123"), a("storage"), a("player:Rowan Pike")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["item_id"], &p["source"]), (&json!("ship_abc123"), &json!("storage")));
    assert!(p.get("quantity").is_none());
}

#[test]
fn transfer_ship_to_faction_uses_faction_garage_deposit() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("ship"), sh("ship_abc123"), a("cargo"), a("faction")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["target"], &p["item_id"]), (&json!("faction"), &json!("ship_abc123")));
    assert!(p.get("source").is_none() && p.get("quantity").is_none());
}

#[test]
fn transfer_ship_from_storage_to_faction_uses_faction_garage_deposit() {
    let (action, p) = step_api(&mut planner("transfer", vec![a("ship"), sh("ship_abc123"), a("storage"), a("faction")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_storage/deposit");
    assert_eq!((&p["target"], &p["item_id"]), (&json!("faction"), &json!("ship_abc123")));
    assert!(p.get("source").is_none() && p.get("quantity").is_none());
}

#[test]
fn transfer_ship_to_player_does_not_autodock_when_undocked() {
    let mut s = docked_state("sol", "station_1");
    s.docked = false;
    assert_eq!(expect_api_call(planner("transfer", vec![a("ship"), sh("ship_abc123"), a("cargo"), a("player:Rowan Pike")]).next(&s, None).expect("plan")).0, "spacemolt_storage/deposit");
}

#[test]
fn transfer_ship_to_player_can_run_in_transit() {
    let mut s = docked_state("sol", "station_1");
    s.in_transit = true;
    assert_eq!(expect_api_call(planner("transfer", vec![a("ship"), sh("ship_abc123"), a("cargo"), a("player:Rowan Pike")]).next(&s, None).expect("plan")).0, "spacemolt_storage/deposit");
}

#[test]
fn buy_cancels_crossing_orders_then_retries() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(10, 50)]);
    let mut p = planner("buy", vec![it("iron"), n(5)]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("plan")).0, "spacemolt_market/create_buy_order");
    let (action, payload) = step_api(&mut p, &s, ok(json!({"error": {"code": "crossing_order", "order_id": "ord_1"}})));
    assert_eq!((action.as_str(), &payload["order_id"]), ("spacemolt_market/cancel_order", &json!("ord_1")));
    assert!(matches!(p.next(&s, ok(json!({}))).expect("plan"), RuntimeOperation::RefreshState));
    assert_eq!(expect_api_call(p.next(&s, ok(Value::Null)).expect("plan")).0, "spacemolt_market/create_buy_order");
    let r = step_done(&mut p, &s, ok_msg("Order placed."));
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Order placed."));
}

#[test]
fn buy_crossing_failure_withdraws_returned_storage_before_rebuying_remainder() {
    let mut s = station_market_state();
    s.own_sell_orders = Arc::new(vec![open_order("ord_1", "iron", "sell", 10, 3)]);
    set_sell(&mut s, "iron", vec![ord(10, 50)]);
    let mut p = planner("buy", vec![it("iron"), n(5)]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("plan")).0, "spacemolt_market/create_buy_order");
    let fail = srv_fail("crossing_order", "crossing_order: cancel ord_1 first", Some(json!({"order_ids": ["ord_1"]})));
    let (action, payload) = step_api(&mut p, &s, Some(fail));
    assert_eq!((action.as_str(), &payload["order_id"]), ("spacemolt_market/cancel_order", &json!("ord_1")));
    assert!(matches!(p.next(&s, ok(json!({}))).expect("plan"), RuntimeOperation::RefreshState));
    let mut fresh = s.clone();
    set_storage(&mut fresh, "poi_home", &[("iron", 3)]);
    let (action, payload) = step_api(&mut p, &fresh, ok(Value::Null));
    assert_eq!(action, "spacemolt_storage/withdraw");
    assert_eq!((&payload["target"], &payload["item_id"], &payload["quantity"]), (&json!("self"), &json!("iron"), &json!(3)));
    let (action, payload) = step_api(&mut p, &fresh, ok_msg("Withdrew 3 iron."));
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&payload["item_id"], &payload["quantity"], &payload["price_each"]), (&json!("iron"), &json!(2), &json!(10)));
}

#[test]
fn buy_crossing_with_returned_storage_can_satisfy_entire_cargo_buy() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(10, 50)]);
    let mut p = planner("buy", vec![it("iron"), n(5)]);
    let _ = expect_api_call(p.next(&s, None).expect("plan"));
    let _ = expect_api_call(p.next(&s, ok(json!({"error": {"code": "crossing_order", "order_id": "ord_1"}}))).expect("plan"));
    assert!(matches!(p.next(&s, ok(json!({}))).expect("plan"), RuntimeOperation::RefreshState));
    let mut fresh = s.clone();
    set_storage(&mut fresh, "poi_home", &[("iron", 5)]);
    let (action, payload) = step_api(&mut p, &fresh, ok(Value::Null));
    assert_eq!(action, "spacemolt_storage/withdraw");
    assert_eq!((&payload["target"], &payload["quantity"]), (&json!("self"), &json!(5)));
    let r = step_done(&mut p, &fresh, ok_msg("Withdrew 5 iron."));
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Withdrew 5 iron."));
}

#[test]
fn sell_sweeps_priced_cargo_stacks() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 3), ("junk", 9)]);
    set_buy(&mut s, "iron", vec![ord(10, 3)]);
    let mut p = planner("sell", vec![]);
    let (action, payload) = step_api(&mut p, &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&payload["item_id"], &payload["price_each"]), (&json!("iron"), &json!(10)));
    let r = step_done(&mut p, &s, ok(json!({})));
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("Finished selling cargo/storage (1 item types)."));
}

#[test]
fn buy_order_quantity_is_not_limited_by_cargo_space() {
    let mut s = station_market_state();
    s.cargo_used = s.cargo_capacity;
    set_sell(&mut s, "carbon_ore", vec![ord(1, 100_000)]);
    let (action, p) = step_api(&mut planner("buy", vec![it("carbon_ore"), n(100_000), n(1)]), &s, None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("carbon_ore"), &json!(100_000), &json!(1)));
}

#[test]
fn buy_with_max_price_caps_price_and_trims_quantity() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(7, 8), ord(44, 50)]);
    let (action, p) = step_api(&mut planner("buy", vec![it("iron"), n(58), n(10)]), &s, None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&p["quantity"], &p["price_each"]), (&json!(8), &json!(10)));
}

#[test]
fn buy_prefers_lowest_ask_over_best_bid() {
    let mut s = station_market_state();
    set_buy(&mut s, "targeting_computer", vec![ord(25, 1200)]);
    set_sell(&mut s, "targeting_computer", vec![ord(37, 9)]);
    let (action, p) = step_api(&mut planner("buy", vec![it("targeting_computer"), n(9)]), &s, None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("targeting_computer"), &json!(9), &json!(37)));
}

#[test]
fn buy_with_max_price_below_all_asks_buys_nothing() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(44, 50)]);
    let r = step_done(&mut planner("buy", vec![it("iron"), n(58), n(10)]), &s, None);
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("No iron sell orders at or below 10/unit."));
}

#[test]
fn buy_order_mode_places_full_quantity_below_all_asks() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(44, 50)]);
    let (action, p) = step_api(&mut planner("buy", vec![it("iron"), n(58), n(10), a("order")]), &s, None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(58), &json!(10)));
}

#[test]
fn buy_order_mode_does_not_require_market_data() {
    let (action, p) = step_api(&mut planner("buy", vec![it("iron"), n(58), n(10), a("order")]), &station_market_state(), None);
    assert_eq!(action, "spacemolt_market/create_buy_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(58), &json!(10)));
}

#[test]
fn sell_with_min_price_floors_price_and_trims_quantity() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 10)]);
    set_buy(&mut s, "iron", vec![ord(50, 3), ord(20, 5)]);
    let (action, p) = step_api(&mut planner("sell", vec![it("iron"), n(10), n(40)]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(3), &json!(40)));
}

#[test]
fn sell_order_mode_places_full_quantity_above_available_bids() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 10)]);
    set_buy(&mut s, "iron", vec![ord(50, 3)]);
    let (action, p) = step_api(&mut planner("sell", vec![it("iron"), n(10), n(40), a("order")]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(10), &json!(40)));
}

#[test]
fn sell_order_mode_does_not_require_market_data() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 10)]);
    let (action, p) = step_api(&mut planner("sell", vec![it("iron"), n(10), n(40), a("resting")]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(10), &json!(40)));
}

#[test]
fn sell_with_quantity_cap_limits_single_item_sale() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 10)]);
    set_buy(&mut s, "iron", vec![ord(50, 10)]);
    let (action, p) = step_api(&mut planner("sell", vec![it("iron"), n(4)]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(4), &json!(50)));
}

#[test]
fn sell_retries_at_authoritative_available_quantity() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("shield_emitter", 63)]);
    set_storage(&mut s, "poi_home", &[("shield_emitter", 1)]);
    set_buy(&mut s, "shield_emitter", vec![ord(7_238, 100)]);
    let mut p = planner("sell", vec![it("shield_emitter"), n(68), n(7_238)]);
    assert_eq!(step_api(&mut p, &s, None).1["quantity"], 64);
    let fail = srv_fail("insufficient_items", "You have 63 x Shield Emitter available (63 cargo, 0 storage). Need 64.", None);
    let (action, retry) = step_api(&mut p, &s, Some(fail));
    assert_eq!((action.as_str(), &retry["quantity"]), ("spacemolt_market/create_sell_order", &json!(63)));
}

#[test]
fn sell_with_arg_includes_current_storage_quantity() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 3)]);
    set_storage(&mut s, "poi_home", &[("iron", 7)]);
    set_buy(&mut s, "iron", vec![ord(50, 10)]);
    let (action, p) = step_api(&mut planner("sell", vec![it("iron")]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(10), &json!(50)));
}

#[test]
fn sell_without_arg_sweeps_storage_only_items() {
    let mut s = station_market_state();
    set_storage(&mut s, "poi_home", &[("iron", 7), ("junk", 4)]);
    set_buy(&mut s, "iron", vec![ord(50, 7)]);
    let (action, p) = step_api(&mut planner("sell", vec![]), &s, None);
    assert_eq!(action, "spacemolt_market/create_sell_order");
    assert_eq!((&p["item_id"], &p["quantity"], &p["price_each"]), (&json!("iron"), &json!(7), &json!(50)));
}

#[test]
fn sell_with_min_price_no_qualifying_bid_sells_nothing() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 10)]);
    set_buy(&mut s, "iron", vec![ord(20, 5)]);
    let r = step_done(&mut planner("sell", vec![it("iron"), n(10), n(40)]), &s, None);
    assert!(r.completed);
    assert_eq!(r.result_message.as_deref(), Some("No cargo with buy orders at or above 40/unit."));
}

#[test]
fn cancel_buy_sweeps_open_orders_and_reports_errors() {
    let mut s = station_market_state();
    s.own_buy_orders = Arc::new(vec![open_order("ord_1", "iron", "buy", 1, 1), open_order("ord_2", "iron", "buy", 1, 1)]);
    let mut p = planner("cancel_buy", vec![it("iron")]);
    assert_eq!(expect_api_call(p.next(&s, None).expect("plan")).0, "spacemolt_market/cancel_order");
    assert_eq!(expect_api_call(p.next(&s, ok(json!({"error": "denied", "result": {"message": "Too late."}}))).expect("plan")).0, "spacemolt_market/cancel_order");
    assert_eq!(step_done(&mut p, &s, ok(json!({}))).result_message.as_deref(), Some("Canceled 1/2 order(s) for iron. Errors: Too late."));
}

#[test]
fn market_command_undocked_positions_first() {
    let mut s = station_market_state();
    s.docked = false;
    assert_eq!(expect_api_call(planner("buy", vec![it("iron")]).next(&s, None).expect("plan")).0, "spacemolt/dock");
}

#[test]
fn dock_required_passthrough_commands_dock_before_dispatch() {
    let mut s = docked_state("sol", "station_1");
    s.docked = false;
    for action in [
        "accept_mission", "decline_mission", "recycle", "load_passenger", "unload_passenger", "craft",
        "facility_build", "faction_facility_build", "facility_upgrade", "faction_facility_upgrade",
        "buy_ship", "buy_listed_ship", "switch_ship", "commission_ship", "list_ship_for_sale",
        "cancel_order", "modify_order", "facility_dismantle", "faction_facility_dismantle",
        "facility_repair", "facility_set_access", "facility_set_output_price", "facility_set_name",
    ] {
        let (lowered, payload) = expect_api_call(planner(action, vec![]).next(&s, None).expect(action));
        assert_eq!((lowered.as_str(), payload), ("spacemolt/dock", None), "{action}");
    }
}

#[test]
fn sell_targets_without_arg_include_all_positive_cargo_and_storage() {
    let mut s = PlanningState { current_poi: Some("station".into()), ..Default::default() };
    set_cargo(&mut s, &[("iron", 3), ("water", 0), ("fuel", 2)]);
    set_storage(&mut s, "station", &[("iron", 4), ("copper", 6)]);
    s.market = Arc::new(MarketData {
        buy_orders: HashMap::from([("iron".into(), vec![ord(10, 3)]), ("fuel".into(), vec![ord(5, 2)]), ("copper".into(), vec![ord(8, 6)])]),
        ..Default::default()
    });
    let targets = sell_targets(&s, None);
    assert_eq!(targets.len(), 3);
    assert!(targets.contains(&("iron".into(), 7)) && targets.contains(&("fuel".into(), 2)) && targets.contains(&("copper".into(), 6)));
}

#[test]
fn sell_targets_with_arg_use_single_stack_quantity() {
    let mut s = PlanningState::default();
    set_cargo(&mut s, &[("iron", 7)]);
    set_buy(&mut s, "iron", vec![ord(10, 7)]);
    assert_eq!(sell_targets(&s, Some("iron")), vec![("iron".into(), 7)]);
}

#[test]
fn bound_no_fuel_stop_or_diversion() {
    let mut s = nav_state();
    (s.tank_capacity, s.jump_burn, s.tank) = (30, Some(3), 8);
    let route = || from_json(json!({"type":"direct_go","request":{"poi":"poi_far","systems":["sol","alpha","beta"],"reserve":2,"round_trip":false,"dock":true}}));
    assert!(route().next(&s, None).is_err());
    s.tank = 11;
    let (action, payload) = step_api(&mut route(), &s, None);
    assert_eq!((action.as_str(), &payload["id"]), ("spacemolt/jump", &json!("alpha")));
    (s.system, s.tank) = (Some("alpha".into()), 7);
    assert!(route().next(&s, None).is_err());
    s.tank = 15;
    Arc::make_mut(&mut s.galaxy).system_records.get_mut("alpha").unwrap().connections.clear();
    assert!(route().next(&s, None).is_err());
}

#[test]
fn bound_mine_only_at_pinned_resource() {
    let mut s = mining_state();
    let mine = || from_json(json!({"type":"mine_at","request":{"resource":"iron","poi":"poi_mine"}}));
    assert!(mine().next(&s, None).is_err());
    s.current_poi = Some("poi_mine".into());
    assert_eq!(expect_api_call(mine().next(&s, None).unwrap()).0, "spacemolt/mine");
    let g = Arc::make_mut(&mut s.galaxy);
    let res = std::mem::take(&mut g.poi_records.get_mut("poi_mine").unwrap().resources);
    g.poi_records.get_mut("poi_home").unwrap().resources = res;
    assert!(mine().next(&s, None).is_err());
}

#[test]
fn bound_transfer_cannot_reposition() {
    let mut s = station_market_state();
    set_cargo(&mut s, &[("iron", 5)]);
    let deposit = || from_json(json!({"type":"transfer_at","request":{"poi":"poi_home","transfer":{"from":{"kind":"cargo"},"to":{"kind":"faction"},"subject":{"kind":"item","id":"iron","quantity":3}}}}));
    assert_eq!(expect_api_call(deposit().next(&s, None).unwrap()).0, "spacemolt_storage/deposit");
    s.current_poi = Some("poi_mine".into());
    assert!(deposit().next(&s, None).is_err());
}

#[test]
fn bound_reserves_return_and_docks_only_at_destination() {
    let mut s = nav_state();
    (s.tank_capacity, s.jump_burn) = (20, Some(2));
    let direct = |round_trip| from_act(Action::DirectGo { poi: "poi_mine".into(), systems: vec!["sol".into()], reserve: 3, round_trip, dock: !round_trip });
    s.tank = 6;
    assert!(direct(true).next(&s, None).is_err());
    s.tank = 7;
    let (action, payload) = step_api(&mut direct(true), &s, None);
    assert_eq!((action.as_str(), &payload["id"]), ("spacemolt/travel", &json!("poi_mine")));
    s.current_poi = Some("poi_mine".into());
    assert_eq!(expect_api_call(direct(false).next(&s, None).unwrap()).0, "spacemolt/dock");
}

#[test]
fn rescue_is_one_direct_funded_leg_only() {
    let mut s = nav_state();
    (s.tank_capacity, s.tank, s.jump_burn) = (95, 23, Some(1));
    let go = |id: &str| planner("go", vec![gt(id)]);
    let hop = "rescue:sol:alpha";
    for bad in ["explore:alpha", "rescue:sol:beta", "rescue:beta:alpha", "rescue:sol:poi_mine"] {
        assert!(go(bad).next(&s, None).is_err());
    }
    s.docked = true;
    assert_eq!(expect_api_call(go(hop).next(&s, None).unwrap()).0, "spacemolt/undock");
    s.docked = false;
    let (action, payload) = step_api(&mut go(hop), &s, None);
    assert_eq!((action.as_str(), &payload["id"]), ("spacemolt/jump", &json!("alpha")));
    s.system = Some("alpha".into());
    assert!(step_done(&mut go(hop), &s, None).completed);
    s.system = Some("sol".into());
    Arc::make_mut(&mut s.galaxy).poi_records.get_mut("poi_mine").unwrap().info.poi_type = "wormhole_entrance".into();
    assert_eq!(expect_api_call(go("rescue:sol:poi_mine").next(&s, None).unwrap()).0, "spacemolt/travel");
    s.tank = 4;
    assert!(go(hop).next(&s, None).is_err());
    s.tank = 5;
    assert!(go(hop).next(&s, None).is_ok());
}

#[test]
fn isolated_exploration_can_scout_with_fuel_in_reserve() {
    let mut s = nav_state();
    (s.tank_capacity, s.tank, s.jump_burn) = (100, 90, Some(2));
    let go = |id: &str| planner("go", vec![gt(id)]);
    assert_eq!(expect_api_call(go("explore:poi_mine").next(&s, None).unwrap()).0, "spacemolt/travel");
    assert_eq!(expect_api_call(go("explore:alpha").next(&s, None).unwrap()).0, "spacemolt/jump");
    s.tank = 26;
    assert!(go("explore:alpha").next(&s, None).is_err());
}

#[test]
fn account_services_use_only_the_generated_arguments() {
    let s = docked_state("sol", "home");
    for (action, key, params) in [
        (Action::InteractPoi, "spacemolt/interact_poi", None),
        (Action::InsureShip { ticks: None }, "spacemolt_salvage/insure", None),
        (Action::PayBounty { empire_id: "solar".into() }, "spacemolt/pay_bounty", Some(json!({"id": "solar", "source": "self"}))),
    ] {
        let (command, payload) = expect_api_call(from_act(action).next(&s, None).unwrap());
        assert_eq!((command.as_str(), payload), (key, params));
    }
    assert!(crate::resolve_action(Action::InsureShip { ticks: Some(2) }).is_err());
}

#[test]
fn crossing_is_bound_to_the_current_entrance() {
    let mut s = nav_state();
    let cross = |s: &PlanningState| planner("go", vec![gt("wormhole:poi_home")]).next(s, None);
    assert!(cross(&s).is_err());
    Arc::make_mut(&mut s.galaxy).poi_records.get_mut("poi_home").unwrap().info.poi_type = "wormhole_entrance".into();
    let (action, body) = expect_api_call(cross(&s).unwrap());
    assert_eq!((action.as_str(), body.unwrap()), ("spacemolt/jump", json!({"id": "poi_home"})));
    s.in_transit = true;
    assert!(matches!(cross(&s), Ok(RuntimeOperation::WaitTick { .. })));
    (s.in_transit, s.docked) = (false, true);
    assert!(cross(&s).is_err());
    (s.docked, s.system) = (false, Some("alpha".into()));
    assert!(cross(&s).is_err());
    (s.system, s.current_poi) = (Some("sol".into()), None);
    assert!(cross(&s).is_err());
}

fn routed_buy(max_price: Option<u64>, place_order: bool, dest: &str) -> CommandPlanner {
    from_act(Action::Buy(BuyRequest { item: ItemId("iron".into()), quantity: 5, max_price, place_order, deliver_to: Some(dest.into()) }))
}

#[test]
fn routed_buy_respects_mode_depth_and_destination() {
    let mut s = station_market_state();
    set_sell(&mut s, "iron", vec![ord(7, 3), ord(11, 9)]);
    for dest in ["cargo", "storage"] {
        for (cap, rest, quantity, price) in [(Some(9), false, 3, 9), (None, false, 3, 7), (Some(4), true, 5, 4)] {
            let (action, payload) = step_api(&mut routed_buy(cap, rest, dest), &s, None);
            assert_eq!(action, "spacemolt_market/create_buy_order");
            assert_eq!(payload, json!({"item_id": "iron", "quantity": quantity, "price_each": price, "deliver_to": dest}));
        }
        expect_complete(routed_buy(Some(6), false, dest).next(&s, None).unwrap());
    }
}

#[test]
fn routed_buy_rejects_invalid_options() {
    let s = station_market_state();
    for mut p in [routed_buy(None, true, "cargo"), routed_buy(Some(5), false, "unknown"), routed_buy(Some(0), false, "storage")] {
        assert!(matches!(p.next(&s, None), Err(OperationFailure::InvalidIntent(_))));
    }
    for option in ["deliver_to=storage", "order", "other"] {
        let mut p = routed_buy(Some(5), false, "cargo");
        p.command.args.push(a(option));
        assert!(matches!(p.next(&s, None), Err(OperationFailure::InvalidIntent(_))));
    }
}

#[test]
fn routed_buy_keeps_storage_delivery_after_crossing() {
    let mut s = station_market_state();
    let mut p = routed_buy(Some(9), true, "storage");
    expect_api_call(p.next(&s, None).unwrap());
    assert_eq!(expect_api_call(p.next(&s, ok(json!({"error": {"code": "crossing_order", "order_id": "ord_1"}}))).unwrap()).0, "spacemolt_market/cancel_order");
    assert!(matches!(p.next(&s, ok(json!({}))).unwrap(), RuntimeOperation::RefreshState));
    set_storage(&mut s, "poi_home", &[("iron", 3)]);
    let (action, payload) = step_api(&mut p, &s, ok(Value::Null));
    assert_eq!((action.as_str(), &payload["deliver_to"]), ("spacemolt_market/create_buy_order", &json!("storage")));
}
