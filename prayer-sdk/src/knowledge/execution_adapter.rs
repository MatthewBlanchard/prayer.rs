//! Focused actor-relative reads over canonical shared world state.

use super::*;

pub fn world_read_state(knowledge: &WorldState, actor: &BotState) -> prayer_runtime::read_context::WorldReadState {
    world_read_state_with_metadata(knowledge, &Default::default(), actor)
}

pub fn world_read_state_with_metadata(
    knowledge: &WorldState,
    metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata,
    actor: &BotState,
) -> prayer_runtime::read_context::WorldReadState {
    let nav = ActorNavigationRead::new(actor, Arc::clone(&knowledge.galaxy));
    let mut world = prayer_runtime::read_context::WorldReadState {
        catalog: Arc::clone(&knowledge.catalog), galaxy: Arc::clone(&knowledge.galaxy),
        nearest_station: nearest_station_poi(&nav), ..Default::default()
    };
    if let Some(s) = storage_player_keys_for_actor(actor).into_iter().find_map(|k| knowledge.storage_by_player.get(k)) {
        world.storage = Arc::new(s.clone());
    }
    if let (Some(fk), Some(poi)) = (faction_storage_key_for_actor(actor), actor.location.poi_id.as_deref()) {
        if let Some(s) = knowledge.faction_storage_by_faction_poi.get(fk).and_then(|b| b.get(poi)) {
            world.faction_storage = Some(Arc::new(s.clone()));
        }
    }
    if let Some(g) = faction_garage_key_for_actor(actor).and_then(|fk| knowledge.faction_garage_by_faction.get(fk)) {
        world.faction_garage = g.clone();
    }
    let mut market = MarketData { shipyard_listings: knowledge.shipyard_listing_ids.clone(), station_markets: Arc::clone(&knowledge.station_markets), ..Default::default() };
    lift_current_station_orders(actor.location.docked_at.is_some(), actor.location.poi_id.as_deref(), &mut market);
    world.market = Arc::new(market);
    if let Some(poi) = actor.location.poi_id.as_deref() {
        if let Some(p) = knowledge.station_passengers.get(poi) { world.station_passengers = p.clone(); }
        if let Some(w) = knowledge.wildlife_by_poi.get(poi) { world.nearby_creature_count = Some(w.creature_count); }
    }
    world.system_agents = Arc::new(actor.effective_system_id().and_then(|s| knowledge.system_agents_by_system.get(s)).cloned().unwrap_or_default());
    world.wildlife_by_poi = Arc::new(knowledge.wildlife_by_poi.clone());
    world.managed_players = Arc::new(knowledge.managed_players.clone());

    let mut salvage = SalvageData::default();
    for (poi, snap) in &knowledge.salvage_by_poi {
        if salvage_snapshot_fresh(metadata, poi) { salvage.lootables_by_poi.insert(poi.clone(), snap.visible_lootables.clone()); }
    }
    if let Some(snap) = actor.location.poi_id.as_deref().and_then(|p| knowledge.salvage_by_poi.get(p).filter(|_| salvage_snapshot_fresh(metadata, p))) {
        salvage.visible_lootables = snap.visible_lootables.clone();
        salvage.last_seen_poi = snap.last_seen_poi.clone();
        salvage.last_seen_system = snap.last_seen_system.clone();
        salvage.observed_at_unix = snap.observed_at_unix;
    }
    world.salvage = Arc::new(salvage);
    world
}

#[cfg(test)]
pub struct ExecutionTestState { pub bot: BotState, pub world: prayer_runtime::read_context::WorldReadState }
#[cfg(test)]
pub fn execution_state(knowledge: &WorldState, actor: &BotState) -> ExecutionTestState {
    execution_state_with_metadata(knowledge, &Default::default(), actor)
}
#[cfg(test)]
pub fn execution_state_with_metadata(knowledge: &WorldState, metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata, actor: &BotState) -> ExecutionTestState {
    ExecutionTestState { bot: actor.clone(), world: world_read_state_with_metadata(knowledge, metadata, actor) }
}

pub fn lift_current_station_orders(docked: bool, current_poi: Option<&str>, market: &mut MarketData) {
    if !docked { return; }
    if let Some(snap) = current_poi.and_then(|id| market.station_markets.get(id)) {
        market.buy_orders = snap.buy_orders.clone();
        market.sell_orders = snap.sell_orders.clone();
    }
}
