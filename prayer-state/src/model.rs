use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AgentSightingData, CatalogData, ChatMessageData, FactionGarageInfo, FactionSnapshotData,
    GalaxyData, PassengerState, PoiFacilitiesSnapshot, SalvageData, StationMarketData,
    WildlifePoiSnapshotData,
};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactionTreasuryInfo {
    #[serde(default)]
    pub faction_name: String,
    #[serde(default)]
    pub treasury: i64,
}

/// Canonical shared state for the fleet.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldState {
    #[serde(default)]
    pub knowledge_version: u64,
    #[serde(default)]
    pub catalog: Arc<CatalogData>,
    pub galaxy: Arc<GalaxyData>,
    pub shipyard_listing_ids: Vec<String>,
    #[serde(skip, default)]
    pub station_markets: Arc<HashMap<String, Arc<StationMarketData>>>,
    #[serde(skip, default)]
    pub station_passengers: HashMap<String, PassengerState>,
    #[serde(skip, default)]
    pub salvage_by_poi: HashMap<String, SalvageData>,
    #[serde(default)]
    pub storage_by_player: HashMap<String, HashMap<String, HashMap<String, i64>>>,
    #[serde(default)]
    pub faction_storage_by_faction_poi: HashMap<String, HashMap<String, HashMap<String, i64>>>,
    #[serde(default)]
    pub faction_garage_by_faction: HashMap<String, FactionGarageInfo>,
    #[serde(skip, default)]
    pub faction_treasury_by_faction: HashMap<String, FactionTreasuryInfo>,
    #[serde(default)]
    pub facilities_by_poi: Arc<HashMap<String, Arc<PoiFacilitiesSnapshot>>>,
    #[serde(default)]
    pub owned_facilities_by_player: HashMap<String, spacemolt_lib_rs::schema::FacilityResponse>,
    #[serde(default)]
    pub owned_facilities_by_faction: HashMap<String, spacemolt_lib_rs::schema::FacilityResponse>,
    #[serde(default)]
    pub agent_sightings: HashMap<String, AgentSightingData>,
    #[serde(skip, default)]
    pub chat_messages_by_session: Arc<HashMap<String, Arc<Vec<ChatMessageData>>>>,
    #[serde(default)]
    pub faction_by_session: Arc<HashMap<String, Arc<FactionSnapshotData>>>,
    #[serde(default)]
    pub system_agents_by_system: HashMap<String, Vec<AgentSightingData>>,
    #[serde(default)]
    pub wildlife_by_poi: HashMap<String, WildlifePoiSnapshotData>,
    #[serde(skip, default)]
    pub managed_players: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct WorldSnapshot {
    pub state: Arc<WorldState>,
    pub version: u64,
}

#[derive(Debug, Clone)]
pub struct StateSnapshot {
    pub fleet: crate::FleetSnapshot,
    pub world: WorldSnapshot,
    pub version: u64,
}

/// Borrowed read lens over one canonical shared-world snapshot.
pub struct WorldLens<'a> {
    knowledge: &'a WorldState,
}

impl<'a> WorldLens<'a> {
    pub fn new(knowledge: &'a WorldState) -> Self { Self { knowledge } }
    pub fn galaxy(&self) -> &'a GalaxyData { &self.knowledge.galaxy }
    pub fn catalog(&self) -> &'a CatalogData { &self.knowledge.catalog }
    pub fn knowledge(&self) -> &'a WorldState { self.knowledge }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_state_skips_ephemeral_fields_when_serialized() {
        let value = serde_json::to_value(WorldState::default()).expect("serialize knowledge");
        for key in ["craft_jobs", "station_markets", "map_fetched_at"] {
            assert!(value.get(key).is_none(), "unexpected field {key}");
        }
    }
}
