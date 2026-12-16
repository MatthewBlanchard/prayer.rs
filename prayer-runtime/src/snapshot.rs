//! Snapshot observation contracts.

use std::{collections::HashMap, sync::Arc, time::Duration};
use crate::engine::{AgentSightingData, CatalogData, FactionGarageInfo, GalaxyData, MarketData, SalvageData};
use crate::state::{BotState, PassengerState, WildlifePoiSnapshotData};

pub const WRECKS_REFRESH_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default)]
pub struct BotObservation { pub state: BotState }

#[derive(Debug, Clone, Default)]
pub struct WorldObservation {
    pub catalog: Arc<CatalogData>,
    pub galaxy: Arc<GalaxyData>,
    pub market: Arc<MarketData>,
    pub storage: Arc<HashMap<String, HashMap<String, i64>>>,
    pub faction_storage: Arc<HashMap<String, i64>>,
    pub faction_garage: FactionGarageInfo,
    pub passengers: PassengerState,
    pub salvage: Arc<SalvageData>,
}

#[derive(Debug, Clone, Default)]
pub struct StateObservation {
    pub bot: BotObservation,
    pub world: WorldObservation,
    pub status_system: Option<String>,
    pub status_poi: Option<String>,
    pub system_fetched: bool,
    pub poi_fetched: bool,
    pub map_fetched: bool,
    pub catalog: Option<CatalogData>,
    pub agents: Option<AgentsObservation>,
    pub agents_fetched: bool,
    pub wildlife: Option<WildlifeObservation>,
    pub nearby_fetched: bool,
    pub wrecks_fetched: bool,
    pub missions_fetched: bool,
    pub ships_fetched: bool,
    pub commission_status_fetched: bool,
    pub docked_missions_fetched: bool,
    pub docked_storage_fetched: bool,
    pub docked_faction_storage_fetched: bool,
    pub docked_crafting_queue_fetched: bool,
    pub passengers_fetched: bool,
    pub docked_passengers_fetched: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AgentsObservation {
    pub system_id: String,
    pub observed_at_unix: i64,
    pub agents: Vec<AgentSightingData>,
}

#[derive(Debug, Clone, Default)]
pub struct WildlifeObservation { pub snapshot: WildlifePoiSnapshotData }
