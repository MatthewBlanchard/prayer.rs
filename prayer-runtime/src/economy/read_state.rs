//! Focused immutable inputs for economy and logistics planning.

use std::{collections::HashMap, sync::Arc};
use crate::{
    read_context::{merge_passengers, ExecutionReadContext},
    ActiveCommissionInfo, CatalogData, CraftingQueueProjection, GalaxyData, MarketData,
    PassengerState,
};

#[derive(Debug, Clone, Default)]
pub struct EconomyReadState {
    pub system: Option<String>,
    pub current_poi: Option<String>,
    pub cargo_used: i64,
    pub cargo_capacity: i64,
    pub credits: i64,
    pub catalog: Arc<CatalogData>,
    pub galaxy: Arc<GalaxyData>,
    pub market: Arc<MarketData>,
    pub faction_storage: Arc<HashMap<String, i64>>,
    pub passengers: PassengerState,
    pub username: Option<String>,
    pub player_id: Option<String>,
    pub faction_id: Option<String>,
    pub clan_tag: Option<String>,
    pub active_commissions: Arc<Vec<ActiveCommissionInfo>>,
    pub crafting_queue: Arc<Vec<CraftingQueueProjection>>,
}

impl EconomyReadState {
    pub fn effective_system_id(&self) -> Option<&str> {
        self.system.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }

    pub fn effective_poi_system_id(&self, poi_id: &str) -> Option<&str> {
        self.galaxy.poi_records.get(poi_id).map(|p| p.system_id.as_str()).or_else(|| {
            (self.current_poi.as_deref() == Some(poi_id)).then(|| self.effective_system_id()).flatten()
        })
    }

    pub fn item_cargo_size(&self, item_id: &str) -> i64 {
        self.catalog.items.get(item_id).and_then(spacemolt_lib_rs::schema::CatalogDumpItemsItem::cargo_size).filter(|s| *s > 0).unwrap_or(1)
    }
}

impl From<ExecutionReadContext<'_>> for EconomyReadState {
    fn from(s: ExecutionReadContext<'_>) -> Self {
        Self {
            system: s.bot.location.system_id.clone(),
            current_poi: s.bot.location.poi_id.clone(),
            cargo_used: s.bot.cargo_used,
            cargo_capacity: s.bot.cargo_capacity,
            credits: s.bot.player.credits.unwrap_or_default(),
            catalog: Arc::clone(&s.world.catalog),
            galaxy: Arc::clone(&s.world.galaxy),
            market: Arc::clone(&s.world.market),
            faction_storage: s.world.faction_storage.clone().unwrap_or_default(),
            passengers: merge_passengers(&s.bot.passengers, &s.world.station_passengers),
            username: s.bot.player.username.clone(),
            player_id: s.bot.player.id.clone(),
            faction_id: s.bot.player.faction_id.clone(),
            clan_tag: s.bot.player.clan_tag.clone(),
            active_commissions: Arc::clone(&s.bot.active_commissions),
            crafting_queue: Arc::clone(&s.bot.crafting_queue),
        }
    }
}
