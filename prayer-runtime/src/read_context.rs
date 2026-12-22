//! Explicit read capabilities supplied to one runtime command step.

use std::{collections::{BTreeSet, HashMap}, sync::{Arc, LazyLock}};
use crate::{BotState, CatalogData, FactionGarageInfo, GalaxyData, MarketData, PassengerState, SalvageData};

#[derive(Debug, Clone, Default)]
pub struct WorldReadState {
    pub nearest_station: Option<String>,
    pub storage: Arc<HashMap<String, HashMap<String, i64>>>,
    pub faction_storage: Option<Arc<HashMap<String, i64>>>,
    pub faction_garage: FactionGarageInfo,
    pub catalog: Arc<CatalogData>,
    pub galaxy: Arc<GalaxyData>,
    pub market: Arc<MarketData>,
    pub salvage: Arc<SalvageData>,
    pub station_passengers: PassengerState,
    pub nearby_creature_count: Option<i64>,
    pub wildlife_by_poi: Arc<HashMap<String, crate::WildlifePoiSnapshotData>>,
    pub system_agents: Arc<Vec<crate::AgentSightingData>>,
    pub managed_players: Arc<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct ExecutionRuntimeState {}

#[derive(Clone, Copy)]
pub struct ExecutionReadContext<'a> {
    pub bot: &'a BotState,
    pub world: &'a WorldReadState,
    pub runtime: &'a ExecutionRuntimeState,
}

impl Default for ExecutionReadContext<'static> {
    fn default() -> Self {
        static BOT: LazyLock<BotState> = LazyLock::new(BotState::default);
        static WORLD: LazyLock<WorldReadState> = LazyLock::new(WorldReadState::default);
        static RUNTIME: LazyLock<ExecutionRuntimeState> = LazyLock::new(ExecutionRuntimeState::default);
        Self { bot: &BOT, world: &WORLD, runtime: &RUNTIME }
    }
}

pub(crate) fn merge_passengers(bot: &crate::state::ActorPassengerState, station: &PassengerState) -> PassengerState {
    PassengerState {
        aboard_count: bot.aboard_count,
        economy_berths: bot.economy_berths,
        economy_berths_raw: bot.economy_berths_raw.clone(),
        business_berths: bot.business_berths,
        business_berths_raw: bot.business_berths_raw.clone(),
        first_berths: bot.first_berths,
        first_berths_raw: bot.first_berths_raw.clone(),
        aboard: Arc::clone(&bot.aboard),
        station: station.station.clone(),
        waiting_count: station.waiting_count,
        waiting: Arc::clone(&station.waiting),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeCapability { Actor, Navigation, Inventory, Market, Nearby, Facility }

pub struct RuntimeReadContext {
    state: PlanningState,
    capabilities: BTreeSet<RuntimeCapability>,
}

#[derive(Clone, Default)]
pub(crate) struct PlanningState {
    pub local_connections: Vec<String>,
    pub system: Option<String>,
    pub current_poi: Option<String>,
    pub nearest_station: Option<String>,
    pub home_poi: Option<String>,
    pub home_base: Option<String>,
    pub docked: bool,
    pub in_transit: bool,
    pub pathfinder: bool,
    pub transit_type: Option<String>,
    pub transit_dest_system: Option<String>,
    pub transit_dest_poi: Option<String>,
    pub tank_capacity: i64,
    pub tank: i64,
    pub jump_burn: Option<i64>,
    pub fuel_pct: i64,
    pub cargo_pct: i64,
    pub cargo_used: i64,
    pub cargo_capacity: i64,
    pub cargo: Arc<HashMap<String, i64>>,
    pub storage: Arc<HashMap<String, HashMap<String, i64>>>,
    pub faction_storage: Arc<HashMap<String, i64>>,
    pub catalog: Arc<CatalogData>,
    pub galaxy: Arc<GalaxyData>,
    pub market: Arc<MarketData>,
    pub own_buy_orders: Arc<Vec<spacemolt_lib_rs::schema::ExchangeOrder>>,
    pub own_sell_orders: Arc<Vec<spacemolt_lib_rs::schema::ExchangeOrder>>,
    pub passengers: PassengerState,
    pub salvage: Arc<SalvageData>,
}

impl PlanningState {
    pub(crate) fn from_context(c: ExecutionReadContext<'_>) -> Self {
        Self {
            system: c.bot.location.system_id.clone(),
            local_connections: c.bot.location.connections.clone(),
            current_poi: c.bot.location.poi_id.clone(),
            nearest_station: c.world.nearest_station.clone(),
            home_poi: c.bot.player.home_poi.clone(),
            home_base: c.bot.player.home_base.clone(),
            docked: c.bot.location.docked_at.is_some(),
            in_transit: c.bot.location.in_transit.unwrap_or(false),
            pathfinder: c.bot.installed_modules.iter().any(|m| m == "pathfinder_drive"),
            transit_type: c.bot.location.transit_type.clone(),
            transit_dest_system: c.bot.location.transit_dest_system_id.clone(),
            transit_dest_poi: c.bot.location.transit_dest_poi_id.clone(),
            tank_capacity: c.bot.max_fuel,
            tank: c.bot.fuel,
            jump_burn: crate::navigation::fuel::estimated_burn(c.bot, &c.world.catalog),
            fuel_pct: c.bot.fuel_pct,
            cargo_pct: c.bot.cargo_pct,
            cargo_used: c.bot.cargo_used,
            cargo_capacity: c.bot.cargo_capacity,
            cargo: Arc::clone(&c.bot.cargo),
            storage: Arc::clone(&c.world.storage),
            faction_storage: c.world.faction_storage.clone().unwrap_or_default(),
            catalog: Arc::clone(&c.world.catalog),
            galaxy: Arc::clone(&c.world.galaxy),
            market: Arc::clone(&c.world.market),
            own_buy_orders: Arc::clone(&c.bot.own_buy_orders),
            own_sell_orders: Arc::clone(&c.bot.own_sell_orders),
            passengers: merge_passengers(&c.bot.passengers, &c.world.station_passengers),
            salvage: Arc::clone(&c.world.salvage),
        }
    }

    pub(crate) fn item_cargo_size(&self, item_id: &str) -> i64 {
        self.catalog.items.get(item_id).and_then(spacemolt_lib_rs::schema::CatalogDumpItemsItem::cargo_size).filter(|s| *s > 0).unwrap_or(1)
    }

    pub(crate) fn storage_at_current_location(&self) -> Option<&HashMap<String, i64>> {
        self.current_poi.as_deref().and_then(|poi| self.storage.get(poi))
    }
}

impl RuntimeReadContext {
    pub fn from_execution(context: ExecutionReadContext<'_>, action: &prayer_actions::Action) -> Self {
        Self { state: PlanningState::from_context(context), capabilities: capabilities_for_action(action).into_iter().collect() }
    }

    #[cfg(test)]
    pub(crate) fn for_command(state: &PlanningState, action: &prayer_actions::Action) -> Self {
        Self { state: state.clone(), capabilities: capabilities_for_action(action).into_iter().collect() }
    }

    pub fn capabilities(&self) -> &BTreeSet<RuntimeCapability> { &self.capabilities }
    pub(crate) fn planning_state(&self) -> &PlanningState { &self.state }
}

pub fn capabilities_for_action(action: &prayer_actions::Action) -> Vec<RuntimeCapability> {
    use prayer_actions::Action;
    use RuntimeCapability::*;
    match action {
        Action::Travel { .. } | Action::Jump { .. } | Action::JumpWormhole { .. }
        | Action::Refuel(_) | Action::Dock | Action::SetHome => vec![Actor, Navigation],
        Action::Buy(_) | Action::Sell(_) | Action::CancelBuy { .. } | Action::CancelSell { .. } => vec![Actor, Inventory, Market],
        Action::Transfer(_) | Action::Mine { .. } => vec![Actor, Navigation, Inventory],
        Action::Say(_) => vec![Actor, Nearby],
        Action::Craft(_) | Action::CommissionShip(_) => vec![Actor, Inventory, Facility],
        _ => vec![Actor],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prayer_actions::{Action, BuyRequest, ItemId};

    #[test]
    fn commands_declare_focused_capabilities() {
        let buy = Action::Buy(BuyRequest { item: ItemId("iron".into()), quantity: 1, max_price: None, place_order: false, deliver_to: None });
        assert_eq!(capabilities_for_action(&buy), vec![RuntimeCapability::Actor, RuntimeCapability::Inventory, RuntimeCapability::Market]);
        assert_eq!(capabilities_for_action(&Action::Travel { poi: "p".into() }), vec![RuntimeCapability::Actor, RuntimeCapability::Navigation]);
    }
}
