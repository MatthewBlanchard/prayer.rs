use prayer_actions::{Action, CraftRequest, RecycleRequest, ServiceTransferRequest, TradeItem, TradeOfferRequest};
use serde_json::{json, Map, Value};
use spacemolt_lib_rs::actions::{find_action, ActionDef};
use crate::operation_failure::OperationFailure;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockingRequirement { None, DockableBase }

#[derive(Debug, Clone)]
pub(crate) struct LoweredPassthrough {
    pub definition: &'static ActionDef,
    pub docking: DockingRequirement,
    pub payload: Option<Value>,
}

fn def(key: &str, name: &str) -> Result<(&'static ActionDef, DockingRequirement), OperationFailure> {
    let definition = find_action(key).ok_or_else(|| OperationFailure::InvalidIntent(name.into()))?;
    Ok((definition, docking_requirement(definition.key)))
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

fn service_payload(r: &ServiceTransferRequest) -> Value {
    let mut map = Map::new();
    if let Some(target) = &r.target { map.insert("target".into(), Value::String(target.clone())); }
    if let Some(item) = &r.item { map.insert("id".into(), Value::String(item.0.clone())); }
    if let Some(qty) = r.quantity { map.insert("quantity".into(), json!(qty)); }
    Value::Object(map)
}

pub(crate) fn craft_payload(r: &CraftRequest) -> Value {
    let mut map = Map::from_iter([
        ("recipe_id".into(), Value::String(r.recipe_id.clone())),
        ("quantity".into(), json!(r.quantity)),
        ("deliver_to".into(), Value::String(r.destination.clone().unwrap_or_else(|| "storage".into()))),
    ]);
    if let Some(v) = &r.source { map.insert("source".into(), Value::String(v.clone())); }
    if let Some(v) = &r.facility_id { map.insert("facility_id".into(), Value::String(v.clone())); }
    if let Some(v) = &r.preset { map.insert("preset".into(), Value::String(v.clone())); }
    Value::Object(map)
}

fn recycle_payload(r: &RecycleRequest) -> Value {
    let mut map = Map::from_iter([
        ("id".into(), Value::String(r.recipe_id.clone())),
        ("quantity".into(), json!(r.quantity)),
        ("deliver_to".into(), Value::String(r.destination.clone().unwrap_or_else(|| "storage".into()))),
    ]);
    if let Some(v) = &r.source { map.insert("source".into(), Value::String(v.clone())); }
    if let Some(v) = &r.facility_id { map.insert("facility_id".into(), Value::String(v.clone())); }
    Value::Object(map)
}

fn trade_offer_payload(req: &TradeOfferRequest) -> Value {
    let items = |vs: &[TradeItem]| -> Vec<Value> {
        vs.iter().map(|v| json!({"item_id": v.item.0, "quantity": v.quantity})).collect()
    };
    json!({
        "target": req.target, "offer_items": items(&req.offer_items),
        "offer_credits": req.offer_credits, "request_items": items(&req.request_items),
        "request_credits": req.request_credits,
    })
}

pub(crate) fn lower_passthrough(action: &Action) -> Result<LoweredPassthrough, OperationFailure> {
    let (key, payload): (&str, Option<Value>) = match action {
        Action::Undock => ("spacemolt/undock", Some(json!({}))),
        Action::Survey => ("spacemolt/survey_system", Some(json!({}))),
        Action::InteractPoi => ("spacemolt/interact_poi", None),
        Action::Cloak { enabled } => ("spacemolt/cloak", Some(json!({"enable": enabled}))),
        Action::Hunt { target } => ("spacemolt/hunt", Some(json!({"target": target}))),
        Action::PrepayTax { quantity } => ("spacemolt/prepay_tax", Some(json!({"quantity": quantity}))),
        Action::AcceptMission { mission_id } => ("spacemolt/accept_mission", Some(json!({"mission_id": mission_id}))),
        Action::AbandonMission { mission_id } => ("spacemolt/abandon_mission", Some(json!({"mission_id": mission_id}))),
        Action::DeclineMission { template_id } => ("spacemolt/decline_mission", Some(json!({"template_id": template_id}))),
        Action::CompleteMission { mission_id } => ("spacemolt/complete_mission", Some(json!({"mission_id": mission_id}))),
        Action::LoadPassenger { destination } => ("spacemolt/load_passenger", Some(json!({"destination": destination}))),
        Action::UnloadPassenger { name, target } => {
            if name.trim().is_empty() {
                return Err(OperationFailure::InvalidIntent("'unload_passenger' is missing a required argument.".into()));
            }
            let mut map = Map::from_iter([("id".into(), Value::String(name.clone()))]);
            if let Some(t) = target { map.insert("target".into(), Value::String(t.clone())); }
            ("spacemolt/unload_passenger", Some(Value::Object(map)))
        }
        Action::FactionCreate { name, tag } => ("spacemolt_faction/create", Some(json!({"text": name, "id": tag}))),
        Action::FactionInvite { player } => ("spacemolt_faction/invite", Some(json!({"id": player}))),
        Action::FactionAcceptInvite { faction } => ("spacemolt_faction/accept_invite", Some(json!({"id": faction}))),
        Action::FactionKick { player } => ("spacemolt_faction/kick", Some(json!({"id": player}))),
        Action::FactionSetRole { player, role } => ("spacemolt_faction_admin/promote", Some(json!({"player_id": player, "role_id": role}))),
        Action::FoundStation { name, public_access } => ("spacemolt_facility/found_station", Some(json!({"name": name, "public_access": public_access}))),
        Action::FacilityBuild { facility_type } => ("spacemolt_facility/build", Some(json!({"facility_type": facility_type}))),
        Action::FactionFacilityBuild { facility_type } => ("spacemolt_facility/faction_build", Some(json!({"facility_type": facility_type}))),
        Action::FacilityUpgrade(r) => ("spacemolt_facility/upgrade", Some(json!({"facility_id": r.facility_id, "facility_type": r.facility_type}))),
        Action::FactionFacilityUpgrade(r) => ("spacemolt_facility/faction_upgrade", Some(json!({"facility_id": r.facility_id, "facility_type": r.facility_type}))),
        Action::FacilityDismantle { facility_id } => ("spacemolt_facility/dismantle", Some(json!({"facility_id": facility_id}))),
        Action::FactionFacilityDismantle { facility_id } => ("spacemolt_facility/faction_dismantle", Some(json!({"facility_id": facility_id}))),
        Action::FacilityRepair { facility_id } => ("spacemolt_facility/repair", Some(json!({"facility_id": facility_id}))),
        Action::FacilitySetAccess(r) => ("spacemolt_facility/set_access", Some(json!({"facility_id": r.facility_id, "access": r.access}))),
        Action::FacilitySetOutputPrice(r) => ("spacemolt_facility/set_output_price", Some(json!({"facility_id": r.facility_id, "item_id": r.item.0, "price": r.price}))),
        Action::FacilitySetName(r) => ("spacemolt_facility/set_name", Some(json!({"facility_id": r.facility_id, "custom_name": r.custom_name}))),
        Action::UseItem { item, quantity } => ("spacemolt/use_item", Some(json!({"item_id": item.0, "quantity": quantity}))),
        Action::Repair(r) => ("spacemolt/repair", Some(service_payload(r))),
        Action::Recycle(r) => ("spacemolt/recycle", Some(recycle_payload(r))),
        Action::Refuel(r) => ("spacemolt/refuel", Some(service_payload(r))),
        Action::SelfDestruct => ("spacemolt/self_destruct", Some(json!({}))),
        Action::SwitchShip { ship } => ("spacemolt_ship/switch_ship", Some(json!({"ship_id": ship}))),
        Action::RenameShip { name } => ("spacemolt_ship/rename_ship", Some(json!({"name": name}))),
        Action::InstallMod { module } => ("spacemolt/install_mod", Some(json!({"module_id": module}))),
        Action::UninstallMod { module } => ("spacemolt/uninstall_mod", Some(json!({"module_id": module}))),
        Action::BuyShip { listing } | Action::BuyListedShip { listing } => ("spacemolt_ship/buy_listed_ship", Some(json!({"listing_id": listing}))),
        Action::CommissionShip(r) => ("spacemolt_ship/commission_ship", Some(json!({"id": r.ship_class, "provide_materials": r.provide_materials}))),
        Action::SellShip { ship } => ("spacemolt_ship/sell_ship", Some(json!({"ship_id": ship}))),
        Action::ScrapShip { ship } => {
            if ship.trim().is_empty() {
                return Err(OperationFailure::InvalidIntent("scrap_ship requires a ship id".into()));
            }
            ("spacemolt_ship/scrap_ship", Some(json!({"ship_id": ship})))
        }
        Action::ListShipForSale { ship, price } => ("spacemolt_ship/list_ship_for_sale", Some(json!({"ship_id": ship, "price": price}))),
        Action::RefitShip => ("spacemolt_ship/refit_ship", Some(json!({}))),
        Action::CancelCommission { commission_id } => ("spacemolt_ship/cancel_commission", Some(json!({"id": commission_id}))),
        Action::SupplyCommission { commission_id, item, quantity } => ("spacemolt_ship/supply_commission", Some(json!({"id": commission_id, "item_id": item.0, "quantity": quantity}))),
        Action::CancelShipListing { listing_id } => ("spacemolt_ship/cancel_ship_listing", Some(json!({"id": listing_id}))),
        Action::PlaceShipBuyOrder { ship_class, price } => ("spacemolt_ship/place_ship_buy_order", Some(json!({"id": ship_class, "price": price}))),
        Action::CancelShipBuyOrder { order_id } => ("spacemolt_ship/cancel_ship_buy_order", Some(json!({"id": order_id}))),
        Action::SellShipToOrder { order_id, ship_id } => ("spacemolt_ship/sell_ship_to_order", Some(json!({"id": order_id, "ship_id": ship_id}))),
        Action::CancelOrder { order_id } => ("spacemolt_market/cancel_order", Some(json!({"order_id": order_id}))),
        Action::ModifyOrder { order_id, price_each } => ("spacemolt_market/modify_order", Some(json!({"order_id": order_id, "price_each": price_each}))),
        Action::Craft(r) => ("spacemolt/craft", Some(craft_payload(r))),
        Action::CancelCraftJob { job_id } => ("spacemolt/craft", Some(json!({"job_id": job_id}))),
        Action::SalvageWreck { wreck_id } => ("spacemolt_salvage/loot", Some(json!({"wreck_id": wreck_id}))),
        Action::TowWreck { wreck_id } => ("spacemolt_salvage/tow", Some(json!({"wreck_id": wreck_id}))),
        Action::ScrapWreck => ("spacemolt_salvage/scrap", Some(json!({}))),
        Action::SellWreck => ("spacemolt_salvage/sell", Some(json!({}))),
        Action::ReleaseWreck => ("spacemolt_salvage/release", Some(json!({}))),
        Action::InsureShip { ticks: None } => ("spacemolt_salvage/insure", None),
        Action::InsureShip { ticks: Some(_) } => {
            return Err(OperationFailure::InvalidIntent("SpaceMolt sets the insurance term. Omit ticks to purchase insurance.".into()));
        }
        Action::PayBounty { empire_id } => {
            if empire_id.trim().is_empty() {
                return Err(OperationFailure::InvalidIntent("expected an empire".into()));
            }
            let payload = serde_json::to_value(spacemolt_lib_rs::commands::SpacemoltPayBountyParams {
                source: Some("self".into()), id: Some(empire_id.clone()),
            }).map_err(|e| OperationFailure::InvalidIntent(e.to_string()))?;
            ("spacemolt/pay_bounty", Some(payload))
        }
        Action::CitizenshipApply { empire_id } => ("spacemolt_citizenship/apply", Some(json!({"target": empire_id}))),
        Action::CitizenshipWithdraw { empire_id } => ("spacemolt_citizenship/withdraw", Some(json!({"target": empire_id}))),
        Action::CitizenshipRenounce { empire_id } => ("spacemolt_citizenship/renounce", Some(json!({"target": empire_id}))),
        Action::TradeOffer(r) => ("spacemolt_transfer/trade_offer", Some(trade_offer_payload(r))),
        Action::TradeAccept { trade_id } => ("spacemolt_transfer/trade_accept", Some(json!({"trade_id": trade_id}))),
        Action::FactionLeave => ("spacemolt_faction/leave", Some(json!({}))),
        Action::FactionWithdrawInvite { player } => ("spacemolt_faction/withdraw_invite", Some(json!({"id": player}))),
        Action::FactionPrepayTax { quantity } => ("spacemolt_faction/prepay_tax", Some(json!({"amount": quantity}))),
        Action::FactionCancelMission { mission_id } => ("spacemolt_faction/cancel_mission", Some(json!({"id": mission_id}))),
        Action::Espionage => ("spacemolt_intel/espionage", Some(json!({}))),
        Action::ScanPoi { poi_id } => ("spacemolt_intel/scan_poi", Some(json!({"poi_id": poi_id}))),
        Action::DistressSignal { distress_type } => {
            let payload = distress_type.as_ref().map(|d| json!({"distress_type": d})).unwrap_or_else(|| json!({}));
            ("spacemolt/distress_signal", Some(payload))
        }
        Action::RepairModule { .. }
        | Action::FactionProposeAlly { .. }
        | Action::FactionAcceptAlly { .. }
        | Action::FactionRemoveAlly { .. }
        | Action::FactionDeclareWar { .. }
        | Action::FactionProposePeace { .. }
        | Action::FactionAcceptPeace { .. }
        | Action::FactionSetEnemy { .. }
        | Action::FactionRemoveEnemy { .. } => {
            return Err(OperationFailure::InvalidIntent(action.action_name().into()));
        }
        other => {
            return Err(OperationFailure::InvalidIntent(format!("{} requires command-engine orchestration", other.action_name())));
        }
    };
    let (definition, docking) = def(key, action.action_name())?;
    Ok(LoweredPassthrough { definition, docking, payload })
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use prayer_actions::{ItemId, TradeOfferRequest};

    #[test]
    fn docking_policy_is_attached_after_alias_resolution() {
        let alias = lower_passthrough(&Action::BuyShip { listing: "l1".into() }).expect("buy_ship");
        let canonical = lower_passthrough(&Action::BuyListedShip { listing: "l1".into() }).expect("buy_listed_ship");
        assert_eq!(alias.definition.key, canonical.definition.key);
        assert_eq!(alias.docking, DockingRequirement::DockableBase);
        assert_eq!(canonical.docking, DockingRequirement::DockableBase);
        assert_eq!(lower_passthrough(&Action::Survey).expect("survey").docking, DockingRequirement::None);
    }

    #[test]
    fn added_command_surfaces_resolve_to_generated_mutations() {
        let empty_svc = || ServiceTransferRequest { target: None, quantity: None, item: None };
        for action in [
            Action::Cloak { enabled: true },
            Action::Hunt { target: "t".into() },
            Action::PrepayTax { quantity: 1 },
            Action::Repair(empty_svc()),
            Action::FacilityRepair { facility_id: "f".into() },
            Action::Refuel(empty_svc()),
            Action::CancelCraftJob { job_id: "j".into() },
            Action::RefitShip,
            Action::CancelCommission { commission_id: "c".into() },
            Action::SupplyCommission { commission_id: "c".into(), item: ItemId("i".into()), quantity: 1 },
            Action::CancelShipListing { listing_id: "l".into() },
            Action::PlaceShipBuyOrder { ship_class: "s".into(), price: 1 },
            Action::CancelShipBuyOrder { order_id: "o".into() },
            Action::SellShipToOrder { order_id: "o".into(), ship_id: "s".into() },
            Action::ReleaseWreck,
            Action::InteractPoi,
            Action::PayBounty { empire_id: "e".into() },
            Action::InsureShip { ticks: None },
            Action::CitizenshipApply { empire_id: "e".into() },
            Action::CitizenshipWithdraw { empire_id: "e".into() },
            Action::CitizenshipRenounce { empire_id: "e".into() },
            Action::TradeOffer(TradeOfferRequest { target: "p".into(), offer_items: vec![], offer_credits: None, request_items: vec![], request_credits: None }),
            Action::TradeAccept { trade_id: "t".into() },
            Action::FactionLeave,
            Action::FactionWithdrawInvite { player: "p".into() },
            Action::FactionPrepayTax { quantity: 1 },
            Action::FactionCancelMission { mission_id: "m".into() },
            Action::Espionage,
            Action::ScanPoi { poi_id: "p".into() },
        ] {
            let lowered = lower_passthrough(&action).unwrap_or_else(|e| panic!("{} has no generated mutation: {e}", action.action_name()));
            assert_eq!(lowered.definition.kind, spacemolt_lib_rs::actions::ActionKind::Mutation, "{}", action.action_name());
        }
    }

    #[test]
    fn retired_actions_cannot_be_dispatched_or_silently_redirected() {
        for action in [
            Action::RepairModule { module: "m".into() },
            Action::FactionProposeAlly { faction: "f".into() },
            Action::FactionAcceptAlly { faction: "f".into() },
            Action::FactionRemoveAlly { faction: "f".into() },
            Action::FactionDeclareWar { faction: "f".into(), reason: None },
            Action::FactionProposePeace { faction: "f".into(), message: None },
            Action::FactionAcceptPeace { faction: "f".into() },
            Action::FactionSetEnemy { faction: "f".into() },
            Action::FactionRemoveEnemy { faction: "f".into() },
        ] {
            assert!(lower_passthrough(&action).is_err(), "{}", action.action_name());
        }
    }
}
