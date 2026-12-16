//! Materialization between kernel actions and executor-ready typed actions.

use prayer_actions::{
    Action, ActionArg, BuyRequest, GoTarget, ResolvedAction, SellRequest,
    TransferEndpoint, TransferItem, TransferRequest, TransferSubject,
};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ActionBridgeError {
    #[error("invalid typed action: {0}")]
    Invalid(String),
}

pub fn resolve_action(action: Action) -> Result<ResolvedAction, ActionBridgeError> {
    let (name, args) = match action {
        Action::Halt => plain("halt"),
        Action::Wait { ticks } => typed_one("wait", integer(ticks)?),
        Action::Go { destination } => typed_one("go", ActionArg::GoTarget(match destination {
            GoTarget::Identifier(v) | GoTarget::System(v) | GoTarget::Poi(v) => v,
            GoTarget::Coordinate { x, y } => format!("{x},{y}"),
        })),
        Action::DirectGo { poi, systems, reserve, round_trip, dock } => {
            if poi.trim().is_empty() || systems.is_empty() || systems.iter().any(|s| s.trim().is_empty())
                || systems.iter().collect::<std::collections::HashSet<_>>().len() != systems.len()
            {
                return Err(ActionBridgeError::Invalid("expected a nonempty simple route".into()));
            }
            let mut args = vec![ActionArg::PoiId(poi), integer(reserve)?, ActionArg::Integer(i64::from(round_trip)), ActionArg::Integer(i64::from(dock))];
            args.extend(systems.into_iter().map(ActionArg::SystemId));
            ("direct_go".into(), args)
        }
        Action::MineAt { poi, resource } => ("mine_at".into(), vec![ActionArg::ItemId(resource.0), ActionArg::PoiId(poi)]),
        Action::TransferAt { poi, transfer } => {
            let mut args = transfer_args(transfer)?;
            args.push(ActionArg::PoiId(poi));
            ("transfer_at".into(), args)
        }
        Action::Dock => plain("dock"),
        Action::Undock => plain("undock"),
        Action::Mine { resource } => ("mine".into(), resource.map(|id| vec![ActionArg::ItemId(id.0)]).unwrap_or_default()),
        Action::Transfer(r) => ("transfer".into(), transfer_args(r)?),
        Action::SetHome => plain("set_home"),
        Action::Find(r) => ("find".into(), any_args(r.targets)),
        Action::Survey => plain("survey"),
        Action::Attack { target_id } => one("attack", target_id),
        Action::Scan { target } => ("scan".into(), target.map(|v| vec![ActionArg::Any(v)]).unwrap_or_default()),
        Action::Cloak { enabled } => one("cloak", if enabled { "on" } else { "off" }.into()),
        Action::Hunt { target } => one("hunt", target),
        Action::PrepayTax { quantity } => typed_one("prepay_tax", integer(quantity)?),
        Action::AcceptMission { mission_id } => typed_one("accept_mission", ActionArg::MissionId(mission_id)),
        Action::AbandonMission { mission_id } => typed_one("abandon_mission", ActionArg::MissionId(mission_id)),
        Action::DeclineMission { template_id } => typed_one("decline_mission", ActionArg::MissionId(template_id)),
        Action::CompleteMission { mission_id } => typed_one("complete_mission", ActionArg::MissionId(mission_id)),
        Action::LoadPassenger { destination } => typed_one("load_passenger", ActionArg::PoiId(destination)),
        Action::UnloadPassenger { name, target } => one_plus_opt("unload_passenger", name, target),
        Action::Buy(r) => ("buy".into(), buy_args(r)?),
        Action::Sell(r) => ("sell".into(), sell_args(r)?),
        Action::CancelBuy { item } => typed_one("cancel_buy", ActionArg::ItemId(item.0)),
        Action::CancelSell { item } => typed_one("cancel_sell", ActionArg::ItemId(item.0)),
        Action::FactionCreate { name, tag } => ("faction_create".into(), any_args(vec![name, tag])),
        Action::FactionInvite { player } => one("faction_invite", player),
        Action::FactionAcceptInvite { faction } => one("faction_accept_invite", faction),
        Action::FactionKick { player } => one("faction_kick", player),
        Action::FactionSetRole { player, role } => ("faction_set_role".into(), any_args(vec![player, role])),
        Action::FoundStation { name, public_access } => ("found_station".into(), any_args(vec![name, public_access.to_string()])),
        Action::FacilityBuild { facility_type } => one("facility_build", facility_type),
        Action::FactionFacilityBuild { facility_type } => one("faction_facility_build", facility_type),
        Action::FacilityUpgrade(r) => ("facility_upgrade".into(), any_args(vec![r.facility_id, r.facility_type])),
        Action::FactionFacilityUpgrade(r) => ("faction_facility_upgrade".into(), any_args(vec![r.facility_id, r.facility_type])),
        Action::FacilityDismantle { facility_id } => one("facility_dismantle", facility_id),
        Action::FactionFacilityDismantle { facility_id } => one("faction_facility_dismantle", facility_id),
        Action::FacilityRepair { facility_id } => one("facility_repair", facility_id),
        Action::FacilitySetAccess(r) => ("facility_set_access".into(), any_args(vec![r.facility_id, r.access])),
        Action::FacilitySetOutputPrice(r) => ("facility_set_output_price".into(), vec![ActionArg::Any(r.facility_id), ActionArg::ItemId(r.item.0), integer(r.price)?]),
        ref intent @ (Action::AcceptShipment(_) | Action::DeliverShipment(_)) => {
            let valid = |id: &str| !id.is_empty() && id.trim() == id;
            let name = match intent {
                Action::AcceptShipment(r) if valid(&r.shipment_id) && valid(&r.package_id)
                    && valid(&r.origin_base_id) && valid(&r.destination_base_id)
                    && valid(&r.shipper_id) && matches!(r.shipper_kind.as_str(), "player" | "faction" | "station")
                    && r.base_reward >= 0 && r.failure_debt >= 0 && r.minimum_deadline_ticks > 0 => "accept_shipment",
                Action::DeliverShipment(r) if valid(&r.shipment_id) && valid(&r.package_id) => "deliver_shipment",
                _ => return Err(ActionBridgeError::Invalid("invalid shipment terms".into())),
            };
            one(name, serde_json::to_string(intent).map_err(|e| ActionBridgeError::Invalid(e.to_string()))?)
        }
        Action::FacilityJobAdd(r) => {
            if r.facility_id.trim().is_empty() || r.recipe_id.trim().is_empty()
                || matches!(r.recipe_id.trim(), "pack_package" | "unpack_package")
                || [&r.source, &r.deliver_to].into_iter().flatten().any(|s| s.trim().is_empty())
            {
                return Err(ActionBridgeError::Invalid("facility_job_add requires a facility ID, ordinary recipe ID and nonblank routes".into()));
            }
            one("facility_job_add", serde_json::to_string(&r).map_err(|e| ActionBridgeError::Invalid(e.to_string()))?)
        }
        Action::FacilitySetName(r) => ("facility_set_name".into(), any_args(vec![r.facility_id, r.custom_name])),
        Action::UseItem { item, quantity } => ("use_item".into(), vec![ActionArg::ItemId(item.0), integer(quantity)?]),
        Action::Repair(r) => ("repair".into(), service_args(r)?),
        Action::RepairModule { module } => typed_one("repair_module", ActionArg::ModuleId(module)),
        Action::Recycle(r) => ("recycle".into(), routed_job_args(r.recipe_id, r.quantity, r.source, r.destination, r.facility_id, None)?),
        Action::Refuel(r) => ("refuel".into(), service_args(r)?),
        Action::SelfDestruct => plain("self_destruct"),
        Action::SwitchShip { ship } => typed_one("switch_ship", ActionArg::ShipId(ship)),
        Action::RenameShip { name } => one("rename_ship", name),
        Action::InstallMod { module } => typed_one("install_mod", ActionArg::ModuleId(module)),
        Action::UninstallMod { module } => typed_one("uninstall_mod", ActionArg::ModuleId(module)),
        Action::BuyShip { listing } => typed_one("buy_ship", ActionArg::ListingId(listing)),
        Action::BuyListedShip { listing } => typed_one("buy_listed_ship", ActionArg::ListingId(listing)),
        Action::CommissionShip(r) => one_plus_opt("commission_ship", r.ship_class, r.provide_materials.then(|| "materials".into())),
        Action::SellShip { ship } => typed_one("sell_ship", ActionArg::ShipId(ship)),
        Action::ScrapShip { ship } => typed_one("scrap_ship", ActionArg::ShipId(ship)),
        Action::ListShipForSale { ship, price } => ("list_ship_for_sale".into(), vec![ActionArg::ShipId(ship), integer(price)?]),
        Action::RefitShip => plain("refit_ship"),
        Action::CancelCommission { commission_id } => one("cancel_commission", commission_id),
        Action::SupplyCommission { commission_id, item, quantity } => ("supply_commission".into(), vec![ActionArg::Any(commission_id), ActionArg::ItemId(item.0), integer(quantity)?]),
        Action::CancelShipListing { listing_id } => one("cancel_ship_listing", listing_id),
        Action::PlaceShipBuyOrder { ship_class, price } => ("place_ship_buy_order".into(), vec![ActionArg::Any(ship_class), integer(price)?]),
        Action::CancelShipBuyOrder { order_id } => one("cancel_ship_buy_order", order_id),
        Action::SellShipToOrder { order_id, ship_id } => ("sell_ship_to_order".into(), vec![ActionArg::Any(order_id), ActionArg::ShipId(ship_id)]),
        Action::CancelOrder { order_id } => one("cancel_order", order_id),
        Action::ModifyOrder { order_id, price_each } => ("modify_order".into(), vec![ActionArg::Any(order_id), integer(price_each)?]),
        Action::Craft(r) => ("craft".into(), routed_job_args(r.recipe_id, r.quantity, r.source, r.destination, r.facility_id, r.preset)?),
        Action::CancelCraftJob { job_id } => one("cancel_craft_job", job_id),
        Action::SalvageWreck { wreck_id } => one("salvage_wreck", wreck_id),
        Action::TowWreck { wreck_id } => one("tow_wreck", wreck_id),
        Action::ScrapWreck => plain("scrap_wreck"),
        Action::SellWreck => plain("sell_wreck"),
        Action::ReleaseWreck => plain("release_wreck"),
        Action::InsureShip { ticks: None } => plain("insure_ship"),
        Action::InsureShip { .. } => return Err(ActionBridgeError::Invalid("SpaceMolt sets the insurance term. Omit ticks to purchase insurance.".into())),
        Action::PayBounty { empire_id } => one("pay_bounty", empire_id),
        Action::InteractPoi => plain("interact_poi"),
        Action::CitizenshipApply { empire_id } => one("citizenship_apply", empire_id),
        Action::CitizenshipWithdraw { empire_id } => one("citizenship_withdraw", empire_id),
        Action::CitizenshipRenounce { empire_id } => one("citizenship_renounce", empire_id),
        Action::TradeOffer(r) => one("trade_offer", serde_json::to_string(&r).map_err(|e| ActionBridgeError::Invalid(e.to_string()))?),
        Action::TradeAccept { trade_id } => one("trade_accept", trade_id),
        Action::FactionLeave => plain("faction_leave"),
        Action::FactionWithdrawInvite { player } => one("faction_withdraw_invite", player),
        Action::FactionProposeAlly { faction } => one("faction_propose_ally", faction),
        Action::FactionAcceptAlly { faction } => one("faction_accept_ally", faction),
        Action::FactionRemoveAlly { faction } => one("faction_remove_ally", faction),
        Action::FactionDeclareWar { faction, reason } => one_plus_opt("faction_declare_war", faction, reason),
        Action::FactionProposePeace { faction, message } => one_plus_opt("faction_propose_peace", faction, message),
        Action::FactionAcceptPeace { faction } => one("faction_accept_peace", faction),
        Action::FactionSetEnemy { faction } => one("faction_set_enemy", faction),
        Action::FactionRemoveEnemy { faction } => one("faction_remove_enemy", faction),
        Action::FactionPrepayTax { quantity } => typed_one("faction_prepay_tax", integer(quantity)?),
        Action::FactionCancelMission { mission_id } => one("faction_cancel_mission", mission_id),
        Action::Espionage => plain("espionage"),
        Action::ScanPoi { poi_id } => one("scan_poi", poi_id),
        Action::DistressSignal { distress_type } => ("distress_signal".into(), distress_type.map(|v| vec![ActionArg::Any(v)]).unwrap_or_default()),
        Action::Say(r) => {
            let mut args = any_args(vec![r.content, r.channel]);
            if let Some(target) = r.target { args.push(ActionArg::Any(target)); }
            ("say".into(), args)
        }
    };
    Ok(ResolvedAction { action: name, args, source_line: None })
}

fn plain(name: &str) -> (String, Vec<ActionArg>) { (name.into(), vec![]) }
fn one(name: &str, value: String) -> (String, Vec<ActionArg>) { typed_one(name, ActionArg::Any(value)) }
fn typed_one(name: &str, value: ActionArg) -> (String, Vec<ActionArg>) { (name.into(), vec![value]) }
fn any_args(values: Vec<String>) -> Vec<ActionArg> { values.into_iter().map(ActionArg::Any).collect() }
fn one_plus_opt(name: &str, first: String, second: Option<String>) -> (String, Vec<ActionArg>) {
    (name.into(), std::iter::once(ActionArg::Any(first)).chain(second.map(ActionArg::Any)).collect())
}

fn integer(value: u64) -> Result<ActionArg, ActionBridgeError> {
    i64::try_from(value).map(ActionArg::Integer)
        .map_err(|_| ActionBridgeError::Invalid(format!("integer {value} exceeds runtime range")))
}

fn service_args(r: prayer_actions::ServiceTransferRequest) -> Result<Vec<ActionArg>, ActionBridgeError> {
    let mut args = Vec::new();
    if let Some(target) = r.target { args.push(ActionArg::Any(target)); }
    if let Some(item) = r.item { args.push(ActionArg::ItemId(item.0)); }
    if let Some(qty) = r.quantity { args.push(integer(qty)?); }
    Ok(args)
}

fn buy_args(r: BuyRequest) -> Result<Vec<ActionArg>, ActionBridgeError> {
    let mut args = vec![ActionArg::ItemId(r.item.0), integer(r.quantity)?];
    if let Some(price) = r.max_price { args.push(integer(price)?); }
    if r.place_order { args.push(ActionArg::Any("order".into())); }
    if let Some(dest) = r.deliver_to { args.push(ActionArg::Any(format!("deliver_to={dest}"))); }
    Ok(args)
}

fn sell_args(r: SellRequest) -> Result<Vec<ActionArg>, ActionBridgeError> {
    let mut args = Vec::new();
    if let Some(item) = r.item { args.push(ActionArg::ItemId(item.0)); }
    if let Some(qty) = r.quantity { args.push(integer(qty)?); }
    if let Some(price) = r.min_price { args.push(integer(price)?); }
    if r.place_order { args.push(ActionArg::Any("order".into())); }
    Ok(args)
}

fn routed_job_args(
    recipe_id: String, quantity: u64, source: Option<String>,
    destination: Option<String>, facility_id: Option<String>, preset: Option<String>,
) -> Result<Vec<ActionArg>, ActionBridgeError> {
    let mut args = vec![ActionArg::RecipeId(recipe_id), integer(quantity)?];
    for (k, v) in [("deliver_to", destination), ("source", source), ("facility_id", facility_id), ("preset", preset)] {
        if let Some(val) = v { args.push(ActionArg::Any(format!("{k}={val}"))); }
    }
    Ok(args)
}

fn transfer_args(r: TransferRequest) -> Result<Vec<ActionArg>, ActionBridgeError> {
    let mut args = match r.subject {
        TransferSubject::AllCargo => vec![ActionArg::Any("all".into())],
        TransferSubject::Credits { quantity } => vec![ActionArg::Any("credits".into()), integer(quantity)?],
        TransferSubject::Item { id, quantity } => vec![
            ActionArg::Any("item".into()),
            ActionArg::ItemId(id.0),
            quantity.map(integer).transpose()?.unwrap_or_else(|| ActionArg::Any("all".into())),
        ],
        TransferSubject::Ship { id } => vec![ActionArg::Any("ship".into()), ActionArg::ShipId(id)],
        TransferSubject::Module { id } => vec![ActionArg::Any("module".into()), ActionArg::ModuleId(id)],
        TransferSubject::Items { items } => {
            let mut vals = vec![ActionArg::Any("items".into()), integer(items.len() as u64)?];
            for TransferItem { id, quantity } in items {
                vals.push(ActionArg::ItemId(id.0));
                vals.push(integer(quantity)?);
            }
            vals
        }
    };
    args.push(ActionArg::Any(endpoint_text(r.from)));
    args.push(ActionArg::Any(endpoint_text(r.to)));
    Ok(args)
}

fn endpoint_text(endpoint: TransferEndpoint) -> String {
    match endpoint {
        TransferEndpoint::Cargo => "cargo".into(),
        TransferEndpoint::Storage => "storage".into(),
        TransferEndpoint::Ship(id) => format!("ship:{id}"),
        TransferEndpoint::Faction => "faction".into(),
        TransferEndpoint::FactionTag(tag) => format!("faction:{tag}"),
        TransferEndpoint::Player(name) => format!("player:{name}"),
        TransferEndpoint::Space(Some(id)) => format!("space:{id}"),
        TransferEndpoint::Space(None) => "space".into(),
        TransferEndpoint::Commission(id) => format!("commission:{id}"),
    }
}

#[test]
fn typed_navigation_and_service_actions_roundtrip() {
    for value in [
        serde_json::json!({"type":"direct_go","request":{"poi":"home","systems":["east"],"reserve":5,"round_trip":true,"dock":true}}),
        serde_json::json!({"type":"interact_poi"}),
        serde_json::json!({"type":"pay_bounty","request":{"empire_id":"example"}}),
        serde_json::json!({"type":"insure_ship","request":{}}),
    ] {
        let action: Action = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), value);
        assert!(resolve_action(action).is_ok());
    }
}
