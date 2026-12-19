use std::collections::HashMap;
use std::sync::Arc;
use crate::engine::{AgentSightingData, StationMarketData};
use crate::snapshot::WRECKS_REFRESH_TTL;
use crate::WildlifePoiSnapshotData;
use super::{WorldRuntimeMetadata, WorldState};

const AGENT_SIGHTING_RESTAMP_SECS: i64 = 300;

fn map_eq<V>(a: &HashMap<String, V>, b: &HashMap<String, V>, eq: impl Fn(&V, &V) -> bool) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|o| eq(v, o)))
}

pub fn merge_agent_sighting(sightings: &mut HashMap<String, AgentSightingData>, fresh: &AgentSightingData) {
    let key = fresh.sighting_key().to_string();
    let Some(existing) = sightings.get_mut(&key) else { sightings.insert(key, fresh.clone()); return; };
    let mut updated = fresh.clone();
    updated.first_seen_unix = existing.first_seen_unix.min(fresh.first_seen_unix);
    updated.times_seen = existing.times_seen.saturating_add(1);
    if updated.contact.player_id.is_empty() { updated.contact.player_id = existing.contact.player_id.clone(); }
    if updated.contact.username.is_empty() { updated.contact.username = existing.contact.username.clone(); }
    let mut probe = updated.clone();
    (probe.first_seen_unix, probe.last_seen_unix, probe.times_seen) =
        (existing.first_seen_unix, existing.last_seen_unix, existing.times_seen);
    if probe != *existing || fresh.last_seen_unix.saturating_sub(existing.last_seen_unix) >= AGENT_SIGHTING_RESTAMP_SECS {
        *existing = updated;
    }
}

pub fn world_knowledge_runtime_eq(a: &WorldState, b: &WorldState) -> bool {
    world_knowledge_persisted_eq(a, b)
        && station_market_snapshots_eq(&a.station_markets, &b.station_markets)
        && a.chat_messages_by_session == b.chat_messages_by_session
}

pub fn station_market_snapshots_eq(a: &HashMap<String, Arc<StationMarketData>>, b: &HashMap<String, Arc<StationMarketData>>) -> bool {
    map_eq(a, b, |l, r| Arc::ptr_eq(l, r) || station_market_snapshot_eq(l, r))
}

pub fn station_market_snapshot_eq(l: &StationMarketData, r: &StationMarketData) -> bool {
    l.buy_orders == r.buy_orders && l.sell_orders == r.sell_orders && l.current_tick == r.current_tick
}

pub fn world_knowledge_persisted_eq(a: &WorldState, b: &WorldState) -> bool {
    a.galaxy == b.galaxy
        && a.shipyard_listing_ids == b.shipyard_listing_ids
        && a.storage_by_player == b.storage_by_player
        && a.faction_storage_by_faction_poi == b.faction_storage_by_faction_poi
        && a.facilities_by_poi == b.facilities_by_poi
        && a.owned_facilities_by_player == b.owned_facilities_by_player
        && a.owned_facilities_by_faction == b.owned_facilities_by_faction
        && a.faction_by_session == b.faction_by_session
        && a.agent_sightings == b.agent_sightings
        && system_agents_snapshots_eq(&a.system_agents_by_system, &b.system_agents_by_system)
        && wildlife_snapshots_eq(&a.wildlife_by_poi, &b.wildlife_by_poi)
}

pub fn system_agents_snapshots_eq(a: &HashMap<String, Vec<AgentSightingData>>, b: &HashMap<String, Vec<AgentSightingData>>) -> bool {
    map_eq(a, b, |l, r| l.len() == r.len() && l.iter().zip(r).all(|(x, y)| agent_current_snapshot_eq(x, y)))
}

pub fn agent_current_snapshot_eq(a: &AgentSightingData, b: &AgentSightingData) -> bool {
    let (ac, bc) = (&a.contact, &b.contact);
    ac.player_id == bc.player_id && ac.username == bc.username && ac.faction_id == bc.faction_id
        && ac.faction_tag == bc.faction_tag && ac.clan_tag == bc.clan_tag
        && ac.ship_class == bc.ship_class && ac.ship_name == bc.ship_name
        && ac.status_message == bc.status_message && ac.primary_color == bc.primary_color
        && ac.secondary_color == bc.secondary_color && ac.in_combat == bc.in_combat
        && ac.offline == bc.offline && a.last_seen_system == b.last_seen_system
}

pub fn wildlife_snapshots_eq(a: &HashMap<String, WildlifePoiSnapshotData>, b: &HashMap<String, WildlifePoiSnapshotData>) -> bool {
    map_eq(a, b, wildlife_snapshot_eq)
}

pub fn wildlife_snapshot_eq(l: &WildlifePoiSnapshotData, r: &WildlifePoiSnapshotData) -> bool {
    l.system_id == r.system_id && l.poi_id == r.poi_id && l.creature_count == r.creature_count
        && l.creatures.len() == r.creatures.len()
        && l.creatures.iter().zip(&r.creatures).all(|(a, b)| a.creature == b.creature && a.system_id == b.system_id && a.poi_id == b.poi_id)
}

pub fn salvage_snapshot_fresh(metadata: &WorldRuntimeMetadata, poi_id: &str) -> bool {
    metadata.wrecks_fetched_at_by_poi.get(poi_id).is_some_and(|t| t.elapsed() < WRECKS_REFRESH_TTL)
}
