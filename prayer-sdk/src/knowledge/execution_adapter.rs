//! Focused actor-relative reads over canonical shared world state.

use super::*;

pub fn world_read_state(
    knowledge: &WorldState,
    actor: &BotState,
) -> prayer_runtime::read_context::WorldReadState {
    world_read_state_with_metadata(knowledge, &Default::default(), actor)
}

pub fn world_read_state_with_metadata(
    knowledge: &WorldState,
    metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata,
    actor: &BotState,
) -> prayer_runtime::read_context::WorldReadState {
    let navigation = ActorNavigationRead::new(actor, Arc::clone(&knowledge.galaxy));
    let mut world = prayer_runtime::read_context::WorldReadState {
        catalog: Arc::clone(&knowledge.catalog),
        galaxy: Arc::clone(&knowledge.galaxy),
        nearest_station: nearest_station_poi(&navigation),
        ..prayer_runtime::read_context::WorldReadState::default()
    };
    for player_key in storage_player_keys_for_actor(actor) {
        if let Some(storage) = knowledge.storage_by_player.get(player_key) {
            world.storage = Arc::new(storage.clone());
            break;
        }
    }
    if let Some(faction_key) = faction_storage_key_for_actor(actor) {
        if let Some(storage) = actor.location.poi_id.as_deref().and_then(|poi| {
            knowledge
                .faction_storage_by_faction_poi
                .get(faction_key)
                .and_then(|by_poi| by_poi.get(poi))
        }) {
            world.faction_storage = Some(Arc::new(storage.clone()));
        }
    }
    if let Some(faction_key) = faction_garage_key_for_actor(actor) {
        if let Some(garage) = knowledge.faction_garage_by_faction.get(faction_key) {
            world.faction_garage = garage.clone();
        }
    }

    let mut market = MarketData {
        shipyard_listings: knowledge.shipyard_listing_ids.clone(),
        station_markets: knowledge.station_markets.clone(),
        ..MarketData::default()
    };
    lift_current_station_orders(
        actor.location.docked_at.is_some(),
        actor.location.poi_id.as_deref(),
        &mut market,
    );
    world.market = Arc::new(market);
    if let Some(station_id) = actor.location.poi_id.as_deref() {
        if let Some(station_passengers) = knowledge.station_passengers.get(station_id) {
            world.station_passengers = station_passengers.clone();
        }
    }
    world.system_agents = Arc::new(
        actor
            .effective_system_id()
            .and_then(|system| knowledge.system_agents_by_system.get(system))
            .cloned()
            .unwrap_or_default(),
    );
    world.wildlife_by_poi = Arc::new(knowledge.wildlife_by_poi.clone());
    if let Some(poi_id) = actor.location.poi_id.as_deref() {
        if let Some(snapshot) = knowledge.wildlife_by_poi.get(poi_id) {
            world.nearby_creature_count = Some(snapshot.creature_count);
        }
    }
    world.managed_players = Arc::new(knowledge.managed_players.clone());

    let mut salvage = SalvageData::default();
    for (poi_id, snapshot) in &knowledge.salvage_by_poi {
        if salvage_snapshot_fresh(metadata, poi_id) {
            salvage
                .lootables_by_poi
                .insert(poi_id.clone(), snapshot.visible_lootables.clone());
        }
    }
    if let Some(poi_id) = actor.location.poi_id.as_deref() {
        if let Some(snapshot) = knowledge
            .salvage_by_poi
            .get(poi_id)
            .filter(|_| salvage_snapshot_fresh(metadata, poi_id))
        {
            salvage.visible_lootables = snapshot.visible_lootables.clone();
            salvage.last_seen_poi = snapshot.last_seen_poi.clone();
            salvage.last_seen_system = snapshot.last_seen_system.clone();
            salvage.observed_at_unix = snapshot.observed_at_unix;
        }
    }
    world.salvage = Arc::new(salvage);
    world
}

#[cfg(test)]
pub struct ExecutionTestState {
    pub bot: BotState,
    pub world: prayer_runtime::read_context::WorldReadState,
}

#[cfg(test)]
pub fn execution_state(knowledge: &WorldState, actor: &BotState) -> ExecutionTestState {
    execution_state_with_metadata(knowledge, &Default::default(), actor)
}

#[cfg(test)]
pub fn execution_state_with_metadata(
    knowledge: &WorldState,
    metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata,
    actor: &BotState,
) -> ExecutionTestState {
    ExecutionTestState {
        bot: actor.clone(),
        world: world_read_state_with_metadata(knowledge, metadata, actor),
    }
}

/// Promote the docked station's order book into the market's top-level
/// `buy_orders`/`sell_orders`, which callers read as "the current station's
/// prices". No-op while undocked or when the station has no known snapshot.
pub fn lift_current_station_orders(
    docked: bool,
    current_poi: Option<&str>,
    market: &mut MarketData,
) {
    if !docked {
        return;
    }
    if let Some(snapshot) =
        current_poi.and_then(|station_id| market.station_markets.get(station_id))
    {
        market.buy_orders = snapshot.buy_orders.clone();
        market.sell_orders = snapshot.sell_orders.clone();
    }
}

