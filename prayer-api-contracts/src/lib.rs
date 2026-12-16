//! Shared HTTP request and response contracts for the Prayer API.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use prayer_runtime::{PersistedExecutionRun, RuntimeEvent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use spacemolt_lib_rs::schema as sm;
use uuid::Uuid;

/// Canonical generated SpaceMolt facility response exposed without transport access.
pub type CanonicalFacilityResponse = sm::FacilityResponse;

macro_rules! camel_dtos {
    ($(pub struct $name:ident { $($(#[$fa:meta])* pub $f:ident : $t:ty),* $(,)? })*) => {$(
        #[derive(Debug, Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fa])* pub $f: $t,)* }
    )*};
}

macro_rules! schema_dtos {
    ($($(#[$sa:meta])* pub struct $name:ident { $($(#[$fa:meta])* pub $f:ident : $t:ty),* $(,)? })*) => {$(
        $(#[$sa])*
        #[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fa])* pub $f: $t,)* }
    )*};
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: Uuid,
}

schema_dtos! {
    /// Runtime host snapshot DTO.
    pub struct RuntimeHostSnapshotDto {
        /// Halt flag.
        pub is_halted: bool,
        /// True when the loaded script ran to natural completion.
        pub is_finished: bool,
        /// Active command flag.
        pub has_active_command: bool,
        /// Latest user-visible command result or halt message, if known.
        pub result_message: Option<String>,
    }
    /// Active script runner ownership.
    pub struct ScriptRunnerDto {
        /// Runner origin, such as startup restore or API execute.
        pub origin: String,
        /// Runner start timestamp.
        pub started_utc: DateTime<Utc>,
    }
}

camel_dtos! {
    pub struct RuntimeSnapshotResponse {
        pub session_id: String,
        pub username: Option<String>,
        pub state_version: u64,
        pub knowledge_version: u64,
        pub snapshot: RuntimeHostSnapshotDto,
        pub execution: prayer_runtime::ExecutionSnapshot,
        pub latest_system: Option<String>,
        pub latest_poi: Option<String>,
        pub home_base: Option<String>,
        pub home_poi: Option<String>,
        pub docked: Option<bool>,
        pub fuel: Option<i64>,
        pub max_fuel: Option<i64>,
        pub fuel_percent: Option<i64>,
        pub fuel_per_jump: Option<i64>,
        pub hull: Option<i64>,
        pub max_hull: Option<i64>,
        pub cargo_used: Option<i64>,
        pub cargo_capacity: Option<i64>,
        pub passenger_berths: Option<i64>,
        pub cargo: HashMap<String, i64>,
        pub credits: Option<i64>,
        pub last_updated_utc: DateTime<Utc>,
        pub script_running: bool,
        pub script_runner: Option<ScriptRunnerDto>,
        pub active_route: Option<ActiveGoRouteDto>,
        pub in_transit: bool,
        pub transit_dest_system: Option<String>,
        pub transit_dest_poi: Option<String>,
        pub in_battle: bool,
        pub combat_stance: Option<String>,
        pub combat_target: Option<String>,
    }
}

schema_dtos! {
    /// Active route DTO.
    pub struct ActiveGoRouteDto {
        /// Original target token.
        pub target: String,
        /// Resolved target system.
        pub target_system: String,
        /// Resolved target POI, when the route targets a POI/base.
        pub target_poi: Option<String>,
        /// Hops.
        pub hops: Vec<String>,
        /// Total jumps.
        pub total_jumps: i32,
        /// Estimated fuel use.
        pub estimated_fuel_use: i32,
        /// Arrival time.
        pub arrival_time: Option<DateTime<Utc>>,
    }
}

camel_dtos! {
    pub struct CommanderStateResponse {
        pub state_version: u64,
        pub knowledge_version: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub world: Option<CommanderWorldStateResponse>,
        pub sessions: Vec<CommanderSessionStateResponse>,
        pub social: SocialResponse,
    }
    pub struct CommanderWorldStateResponse {
        pub galaxy: RuntimeCommanderGalaxyStateDto,
    }
}

schema_dtos! {
    /// Commander/global storage projection.
    pub struct CommanderStorageResponse {
        /// Highest session state version included in this projection.
        pub state_version: u64,
        /// Shared knowledge version used by this projection.
        pub knowledge_version: u64,
        /// Number of sessions with state included in this projection.
        pub sessions_observed: usize,
        /// Number of registered sessions considered for this projection.
        pub sessions_total: usize,
        /// Flat storage/cargo lots ready for commander UI display.
        pub rows: Vec<CommanderStorageRowDto>,
    }
}

camel_dtos! {
    pub struct CommanderFleetResponse {
        pub state_version: u64,
        pub knowledge_version: u64,
        pub sessions_observed: usize,
        pub sessions_total: usize,
        pub owned_ships: Vec<RuntimeOwnedShipProjectionDto>,
        pub faction_garage_ships: Vec<RuntimeFactionGarageShipProjectionDto>,
    }
}

schema_dtos! {
    /// One storage/cargo lot in the commander/global storage projection.
    pub struct CommanderStorageRowDto {
        /// Stable UI key for this lot.
        pub key: String,
        /// Item id.
        pub item_id: String,
        /// Quantity in this lot.
        pub quantity: i64,
        /// Estimated market price per unit, derived from remembered station order books.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub unit_market_price: Option<f64>,
        /// Estimated total market value for this lot.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub total_market_value: Option<f64>,
        /// Median buy price per unit, derived from remembered station order books.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub unit_median_buy_price: Option<f64>,
        /// Median sell price per unit, derived from remembered station order books.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub unit_median_sell_price: Option<f64>,
        /// Estimated total value if sold into median buy-side demand.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub total_median_buy_value: Option<f64>,
        /// Estimated total value if bought from median sell-side supply.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub total_median_sell_value: Option<f64>,
        /// Market aggregate used to derive `unit_market_price`.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub market_price_source: Option<String>,
        /// Source kind: cargo, personal, faction, or financial.
        pub source_kind: String,
        /// Stable owner id when known.
        pub owner_id: Option<String>,
        /// Human-facing owner name.
        pub owner_name: String,
        /// Stable location id.
        pub location_id: String,
        /// Human-facing location name when known.
        pub location_name: Option<String>,
        /// System id when known.
        pub system_id: Option<String>,
        /// Session handles that observed this lot.
        pub observed_by: Vec<String>,
        /// Highest session state version that contributed to this lot.
        pub state_version: u64,
        /// Optional source-specific detail payload for richer UI rendering.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub details: Option<Value>,
    }
    /// One session inside the commander/global state projection.
    pub struct CommanderSessionStateResponse {
        /// Human-facing session handle.
        pub player_name: String,
        /// Monotonic session state version.
        pub state_version: u64,
        /// Shared knowledge version used by this session projection.
        pub knowledge_version: u64,
        /// Runtime state with shared world fields removed, absent until the session
        /// has fetched state at least once.
        pub state: Option<Value>,
        /// Memory strings.
        pub memory: Vec<String>,
        /// Execution status lines.
        pub execution_status_lines: Vec<String>,
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeGameStateDto {
    pub system: String,
    pub current_poi: RuntimePoiInfoDto,
    pub pois: Vec<RuntimePoiInfoDto>,
    pub systems: Vec<String>,
    pub galaxy: RuntimeGalaxyStateDto,
    pub storage_by_poi: HashMap<String, HashMap<String, i64>>,
    pub faction_storage: HashMap<String, i64>,
    pub economy_deals: Vec<RuntimeEconomyDealDto>,
    pub own_buy_orders: Vec<sm::ExchangeOrder>,
    pub own_sell_orders: Vec<sm::ExchangeOrder>,
    pub crafting_queue: Vec<prayer_state::CraftingQueueProjection>,
    pub ship: RuntimePlayerShipProjectionDto,
    pub cargo: HashMap<String, i64>,
    pub credits: i64,
    pub docked: bool,
    pub home_base: String,
    pub home_poi: String,
    pub in_transit: bool,
    pub transit_type: Option<String>,
    pub transit_dest_system: Option<String>,
    pub transit_dest_poi: Option<String>,
    pub location: RuntimeLocationDto,
    pub username: String,
    pub player_id: Option<String>,
    pub empire: String,
    pub clan_tag: Option<String>,
    pub status_message: Option<String>,
    pub primary_color: Option<String>,
    pub secondary_color: Option<String>,
    pub is_cloaked: Option<bool>,
    pub towing_wreck_id: Option<String>,
    pub salvage: RuntimeSalvageStateDto,
    pub standings: std::collections::HashMap<
        String,
        sm::V2GameStatePlayerStandingsValue,
    >,
    pub player_stats: serde_json::Map<String, serde_json::Value>,
    pub faction_id: String,
    pub faction_rank: String,
    pub skills: std::collections::HashMap<String, sm::V2GameStateSkillsValue>,
    pub installed_modules: Vec<String>,
    pub modules: Vec<sm::V2GameStateModulesItem>,
    pub shipyard_showroom: Vec<RuntimeShipyardShowroomEntryDto>,
    pub shipyard_listings: Vec<RuntimeShipyardListingEntryDto>,
    pub in_progress_commissions: Vec<sm::CommissionEntry>,
    pub ship_catalogue: RuntimeCatalogueDto,
    pub owned_ships: Vec<RuntimeOwnedShipProjectionDto>,
    pub faction_garage: RuntimeFactionGarageDto,
    pub passengers: RuntimePassengerStateDto,
    pub available_recipes: Vec<sm::CatalogDumpItemsItem>,
    pub active_missions: Vec<sm::V2GameStateMissionsActiveItem>,
    pub available_missions: Vec<sm::MissionInfo>,
    pub notifications: Vec<RuntimeGameNotificationDto>,
    pub chat_messages: Vec<RuntimeGameChatMessageDto>,
    pub current_market: Option<RuntimeMarketStateDto>,
    pub station: Option<RuntimeStationContextDto>,
}

camel_dtos! {
    pub struct RuntimeItemQuantityProjectionDto {
        pub item_id: String,
        pub quantity: i64,
    }
    pub struct RuntimeSalvageStateDto {
        pub visible_lootables: Vec<RuntimeSpaceLootInfoDto>,
        pub lootables_by_poi: HashMap<String, Vec<RuntimeSpaceLootInfoDto>>,
        pub last_seen_poi: Option<String>,
        pub last_seen_system: Option<String>,
        pub observed_at_unix: Option<i64>,
    }
    pub struct RuntimeSpaceLootInfoDto {
        pub id: String,
        pub kind: String,
        pub poi_id: String,
        pub system_id: String,
        pub cargo: Vec<spacemolt_lib_rs::data::WreckCargoItem>,
        pub modules: Vec<spacemolt_lib_rs::data::WreckModule>,
        pub salvage_value: Option<i64>,
        pub created_at: Option<String>,
        pub expires_at: Option<String>,
        pub expire_tick: Option<i64>,
        pub ship_class: Option<String>,
        pub ship_name: Option<String>,
        pub victim_name: Option<String>,
        pub killer_name: Option<String>,
    }
}

schema_dtos! {
    /// POI resource DTO.
    pub struct RuntimePoiResourceInfoDto {
        /// Resource id.
        pub resource_id: String,
        /// Name.
        pub name: String,
        /// Richness text.
        pub richness_text: String,
        /// Richness numeric score.
        pub richness: Option<i64>,
        /// Remaining amount.
        pub remaining: Option<i64>,
        /// Remaining display text.
        pub remaining_display: String,
    }
}

camel_dtos! {
    pub struct RuntimePoiInfoDto {
        pub id: String,
        pub system_id: String,
        pub name: String,
        pub r#type: String,
        pub class_name: String,
        pub description: String,
        pub hidden: bool,
        pub x: Option<f64>,
        pub y: Option<f64>,
        pub has_base: bool,
        pub base_id: Option<String>,
        pub base_name: Option<String>,
        pub online: i64,
        pub fuel_reserve: Option<i64>,
        pub fuel_capacity: Option<i64>,
        pub fuel_price: Option<i64>,
        pub faction_fuel_reserve: Option<i64>,
        pub faction_fuel_capacity: Option<i64>,
        pub resources: Vec<RuntimePoiResourceInfoDto>,
    }
    pub struct RuntimeLocationDto {
        pub spacemolt: sm::V2GameStateLocation,
        pub nearby_creature_count: Option<i64>,
        pub nearby_creatures: Vec<RuntimeWildlifeCreatureDto>,
    }
    pub struct RuntimeGalaxyStateDto {
        pub map: RuntimeGalaxyMapSnapshotDto,
        pub market: RuntimeGalaxyMarketDto,
        pub catalog: RuntimeGalaxyCatalogDto,
        pub resources: RuntimeGalaxyResourcesDto,
        pub wildlife: RuntimeGalaxyWildlifeDto,
        pub updated_at_utc: DateTime<Utc>,
    }
    pub struct RuntimeCommanderGalaxyStateDto {
        pub map: RuntimeGalaxyMapSnapshotDto,
        pub catalog: RuntimeGalaxyCatalogDto,
        pub resources: RuntimeGalaxyResourcesDto,
        pub wildlife: RuntimeGalaxyWildlifeDto,
        pub updated_at_utc: DateTime<Utc>,
    }
}

schema_dtos! {
    /// Runtime wildlife knowledge DTO.
    pub struct RuntimeGalaxyWildlifeDto {
        pub systems: Vec<RuntimeWildlifeSystemDto>,
        pub pois: Vec<RuntimeWildlifePoiDto>,
    }
    /// Wildlife observed in one system.
    pub struct RuntimeWildlifeSystemDto {
        pub system_id: String,
        pub creature_count: i64,
        pub species: Vec<RuntimeWildlifeSpeciesDto>,
        pub pois: Vec<String>,
        pub observed_at_unix: i64,
    }
    /// Wildlife species summary within one system.
    pub struct RuntimeWildlifeSpeciesDto {
        pub species: String,
        pub name: String,
        pub role: String,
        pub count: i64,
    }
    /// Wildlife observed at one POI.
    pub struct RuntimeWildlifePoiDto {
        pub system_id: String,
        pub poi_id: String,
        pub creature_count: i64,
        pub observed_at_unix: i64,
        pub creatures: Vec<RuntimeWildlifeCreatureDto>,
    }
    /// Visible wildlife creature.
    pub struct RuntimeWildlifeCreatureDto {
        pub creature_id: String,
        pub species: String,
        pub name: String,
        pub role: String,
        pub hull: i64,
        pub max_hull: i64,
        pub in_combat: bool,
        pub system_id: String,
        pub poi_id: String,
        pub observed_at_unix: i64,
    }
    /// Lightweight fleet observation.
    pub struct FleetFuelReading {
        pub bot_id: String,
        pub connected: bool,
        pub fuel_pct: i64,
    }
    /// Galaxy map snapshot DTO.
    pub struct RuntimeGalaxyMapSnapshotDto {
        /// Systems.
        pub systems: Vec<RuntimeGalaxySystemInfoDto>,
        /// Known POIs.
        pub known_pois: Vec<RuntimeGalaxyKnownPoiInfoDto>,
    }
    /// Galaxy system info DTO.
    pub struct RuntimeGalaxySystemInfoDto {
        /// System id.
        pub id: String,
        /// Last observed display name.
        pub name: Option<String>,
        /// Empire.
        pub empire: String,
        /// True when the map API marks this system as an empire stronghold.
        pub is_stronghold: bool,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
        /// Connections.
        pub connections: Vec<String>,
        pub poi_count: Option<usize>,
        pub pois_complete: bool,
        pub first_entered_unix: Option<i64>,
        pub last_entered_unix: Option<i64>,
        pub last_scanned_unix: Option<i64>,
        pub last_surveyed_unix: Option<i64>,
        pub bloom_status: Option<String>,
        pub bloom_intensity: Option<f64>,
        /// Unresolved signatures reported by the latest system survey.
        pub faint_signatures: Vec<serde_json::Value>,
        /// Wildlife summary reported by the latest system survey.
        pub wildlife: Vec<serde_json::Value>,
        /// System POIs.
        pub pois: Vec<RuntimeGalaxyPoiInfoDto>,
    }
    /// Galaxy POI info DTO.
    pub struct RuntimeGalaxyPoiInfoDto {
        /// POI id.
        pub id: String,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
    }
    /// Known POI DTO.
    pub struct RuntimeGalaxyKnownPoiInfoDto {
        /// Destination system ID observed on this entrance, if known.
        pub wormhole_destination_id: Option<String>,
        /// POI id.
        pub id: String,
        /// System id.
        pub system_id: String,
        /// Name.
        pub name: String,
        /// Type.
        pub r#type: String,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
        /// Base flag.
        pub has_base: bool,
        /// Base id.
        pub base_id: Option<String>,
        /// Base name.
        pub base_name: Option<String>,
        pub resources: Vec<RuntimePoiResourceInfoDto>,
        pub first_discovered_unix: Option<i64>,
        pub last_observed_unix: Option<i64>,
        pub first_visited_unix: Option<i64>,
        pub last_visited_unix: Option<i64>,
        /// Latest public pump quote from a direct station read. Absent means unknown.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub station_fuel: Option<RuntimeStationFuelDto>,
    }
    /// Public station pump quote. Check `observed_at_unix` before relying on it.
    pub struct RuntimeStationFuelDto {
        /// Base that sells the fuel.
        pub base_id: String,
        /// Base price per unit before tax.
        pub price: Option<i64>,
        /// Price per unit including tax. Never add tax again.
        pub price_all_in: Option<i64>,
        /// Tax per unit included in `price_all_in`.
        pub tax_per_unit: Option<i64>,
        /// Public pump fuel at observation time. Excludes faction bunkers.
        pub reserve: Option<i64>,
        /// Public pump capacity.
        pub capacity: Option<i64>,
        /// Whether the station listed a refuel service.
        pub refuel_service: bool,
        /// Observation time in Unix seconds.
        pub observed_at_unix: i64,
    }
}

camel_dtos! {
    pub struct GalaxyPricesResponse {
        pub global_median_buy_prices: HashMap<String, f64>,
        pub global_median_sell_prices: HashMap<String, f64>,
        pub global_weighted_mid_prices: HashMap<String, f64>,
    }
    pub struct RuntimeGalaxyMarketDto {
        pub markets_by_station: HashMap<String, RuntimeMarketStateDto>,
        pub global_median_buy_prices: HashMap<String, f64>,
        pub global_median_sell_prices: HashMap<String, f64>,
        pub global_weighted_mid_prices: HashMap<String, f64>,
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeMarketQueryRequest {
    #[serde(alias = "item_id", alias = "item", alias = "q")]
    pub item_id: Option<String>,
    #[serde(alias = "station_id")]
    pub station: Option<String>,
    #[serde(alias = "system_id")]
    pub system: Option<String>,
    pub side: Option<String>,
    #[serde(alias = "min_price")]
    pub min_price: Option<f64>,
    #[serde(alias = "max_price")]
    pub max_price: Option<f64>,
    #[serde(alias = "min_quantity")]
    pub min_quantity: Option<i64>,
    #[serde(alias = "own_only")]
    pub own_only: Option<bool>,
    pub sort: Option<String>,
    pub limit: Option<usize>,
}

camel_dtos! {
    pub struct RuntimeMarketQueryResponse {
        pub orders: Vec<RuntimeMarketQueryOrderProjectionDto>,
        pub total_matches: usize,
        pub returned: usize,
        pub truncated: bool,
    }
    pub struct RuntimeMarketQueryOrderProjectionDto {
        pub station_id: String,
        pub station_name: Option<String>,
        pub system_id: Option<String>,
        pub jumps: Option<i32>,
        pub item_id: String,
        pub item_name: Option<String>,
        pub side: String,
        pub price_each: f64,
        pub quantity: i64,
        pub observed_at_unix: Option<i64>,
        pub current_tick: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub source: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub my_quantity: Option<i64>,
    }
}

schema_dtos! {
    /// Runtime galaxy catalog DTO.
    pub struct RuntimeGalaxyCatalogDto {
        /// Items by id.
        pub items_by_id: HashMap<String, sm::CatalogDumpItemsItem>,
        /// Ships by id.
        pub ships_by_id: HashMap<String, sm::CatalogShip>,
        /// Recipes by id.
        pub recipes_by_id: HashMap<String, sm::CatalogRecipe>,
        /// Facility types by id.
        pub facilities_by_id: HashMap<String, sm::FacilityDefinition>,
        /// Skills by id.
        pub skills_by_id: HashMap<String, sm::SkillDefinition>,
    }
    /// Galaxy resources DTO.
    pub struct RuntimeGalaxyResourcesDto {
        /// Systems by resource.
        pub systems_by_resource: HashMap<String, Vec<String>>,
        /// POIs by resource.
        pub pois_by_resource: HashMap<String, Vec<String>>,
    }
}

camel_dtos! {
    pub struct RuntimeResourceSourcesResponse {
        pub resource_id: String,
        pub sources: Vec<RuntimeResourceSourcePoiDto>,
        pub destinations: Vec<RuntimeResourceDestinationPoiDto>,
    }
    pub struct RuntimeResourceSourcePoiDto {
        pub poi_id: String,
        pub system_id: String,
        pub name: String,
        pub r#type: String,
        pub has_base: bool,
        pub jumps: Option<i32>,
        pub depleted: bool,
        pub resource: Option<RuntimePoiResourceInfoDto>,
    }
    pub struct RuntimeResourceDestinationPoiDto {
        pub poi_id: String,
        pub system_id: String,
        pub name: String,
        pub r#type: String,
        pub has_base: bool,
        pub jumps: Option<i32>,
    }
    pub struct SocialResponse {
        pub bots: Vec<SocialBotDto>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub chat: Option<GameChatResponse>,
    }
    pub struct GameChatResponse {
        pub messages: Vec<GameChatMessageDto>,
        pub channels: Vec<GameChatChannelSummaryDto>,
        pub total_count: usize,
        pub has_more: bool,
    }
    pub struct GameChatChannelSummaryDto {
        pub channel: String,
        pub message_count: usize,
        pub total_count: Option<usize>,
        pub has_more: bool,
        pub error: Option<String>,
    }
    pub struct GameChatMessageDto {
        pub id: String,
        pub channel: String,
        pub sender_id: Option<String>,
        pub sender: String,
        pub content: String,
        pub timestamp_utc: Option<DateTime<Utc>>,
        pub system_id: Option<String>,
        pub poi_id: Option<String>,
        pub faction_id: Option<String>,
        pub target_id: Option<String>,
        pub target_name: Option<String>,
        pub empire_official: bool,
    }
    pub struct SocialBotDto {
        pub actor_kind: String,
        pub synthetic: bool,
        pub player_id: Option<String>,
        pub username: String,
        pub faction_id: Option<String>,
        pub faction_tag: Option<String>,
        pub clan_tag: Option<String>,
        pub ship_class: Option<String>,
        pub ship_name: Option<String>,
        pub status_message: Option<String>,
        pub primary_color: Option<String>,
        pub secondary_color: Option<String>,
        pub in_combat: bool,
        pub offline: bool,
        pub last_seen_system: String,
        pub first_seen_utc: DateTime<Utc>,
        pub last_seen_utc: DateTime<Utc>,
        pub times_seen: i64,
    }
    pub struct RuntimeMarketStateDto {
        pub station_id: String,
        pub poi_id: Option<String>,
        pub station_name: Option<String>,
        pub sell_orders: HashMap<String, Vec<spacemolt_lib_rs::data::MarketOrder>>,
        pub buy_orders: HashMap<String, Vec<spacemolt_lib_rs::data::MarketOrder>>,
        pub observed_at_unix: Option<i64>,
        pub current_tick: Option<i64>,
    }
}

/// Craft job lifecycle state.
pub type RuntimeCraftJobStatusDto = prayer_state::CraftJobStatus;

schema_dtos! {
    /// Merged SpaceMolt/API crafting queue response.
    pub struct RuntimeCraftingQueueResponse {
        pub crafting_queue: Vec<prayer_state::CraftingQueueProjection>,
    }
    /// Logistics endpoint descriptor.
    pub struct RuntimeLogisticsEndpointDto {
        /// Endpoint kind: "market" or "personal_storage".
        pub kind: String,
        /// Stable inventory/depth claim key for atomic movement reservation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub claim_key: Option<String>,
    }
    /// Scored logistics item DTO.
    pub struct RuntimeLogisticsItemDto {
        /// Item id.
        pub item_id: String,
        /// Planned quantity.
        pub quantity: i64,
        /// Cargo volume one unit occupies.
        pub item_size: i64,
        /// Source-side planning price.
        pub source_price: f64,
        /// Destination-side planning price.
        pub destination_price: f64,
        /// Where the bot obtains this item.
        pub source: RuntimeLogisticsEndpointDto,
        /// Where the bot sends this item.
        pub destination: RuntimeLogisticsEndpointDto,
        /// Priority multiplier used for scoring.
        pub priority: f64,
        /// Route value per unit.
        pub value_per_unit: f64,
        /// Route value for the planned quantity.
        pub route_value: f64,
        /// Item score.
        pub score: f64,
    }
    /// One executable logistics haul.
    pub struct RuntimeLogisticsPackageDto {
        /// Source station.
        pub source_station_id: String,
        /// Source system.
        pub source_system_id: String,
        /// Destination station.
        pub destination_station_id: String,
        /// Destination system.
        pub destination_system_id: String,
        /// Package items.
        pub items: Vec<RuntimeLogisticsItemDto>,
        /// Cargo volume used by the package.
        pub cargo_used: i64,
        /// Cargo volume budget used while building the package.
        pub cargo_capacity: i64,
        /// Jumps from current system/origin to source station.
        pub jumps_to_source: i64,
        /// Jumps from source station to destination station.
        pub jumps_source_to_destination: i64,
        /// Scoring jump denominator.
        pub total_jumps: i64,
        /// Package score.
        pub score: f64,
    }
    /// Economy deal DTO.
    pub struct RuntimeEconomyDealDto {
        /// Item id.
        pub item_id: String,
        /// Buy station id.
        pub buy_station_id: String,
        /// Buy price.
        pub buy_price: f64,
        /// Sell station id.
        pub sell_station_id: String,
        /// Sell price.
        pub sell_price: f64,
        /// Profit per unit.
        pub profit_per_unit: f64,
    }
    /// Scored single-source-station craft-profit deal DTO.
    pub struct RuntimeCraftProfitDealDto {
        /// Recipe id.
        pub recipe_id: String,
        /// Recipe display name.
        pub recipe_name: String,
        /// Station where all recipe inputs can be bought.
        pub buy_station_id: String,
        /// System of the input-buy station.
        pub buy_system_id: String,
        /// Station where crafted outputs can be sold.
        pub sell_station_id: String,
        /// System of the output-sell station.
        pub sell_system_id: String,
        /// Number of recipe crafts priced through current order-book depth.
        pub crafts: i64,
        /// Total cost to buy all inputs for `crafts` at `buyStationId`.
        pub input_cost: i64,
        /// Total revenue from selling crafted outputs at `sellStationId`.
        pub output_revenue: i64,
        /// Output revenue minus input cost.
        pub total_profit: i64,
        /// Average profit per craft.
        pub profit_per_craft: f64,
        /// Cargo volume produced per craft, used with maxUnits/cargo-capacity caps.
        pub output_volume_per_craft: i64,
        /// Jumps from the current system/origin to the input-buy station.
        pub jumps_to_buy: i64,
        /// Jumps from the input-buy station to the output-sell station.
        pub jumps_buy_to_sell: i64,
        /// Cargo-constrained profit per jump.
        pub score: f64,
    }
    /// How an arbitrage deal obtains cargo.
    pub struct RuntimeArbitrageAcquireFromDto {
        /// Source kind: "market" or "personal_storage".
        pub kind: String,
        /// Stable physical/depth claim key for movement reservation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub claim_key: Option<String>,
    }
    /// How an arbitrage deal disposes of cargo.
    pub struct RuntimeArbitrageDisposeToDto {
        /// Target kind: "market".
        pub kind: String,
    }
    /// Scored arbitrage deal DTO.
    pub struct RuntimeArbitrageDealDto {
        /// Item id.
        pub item_id: String,
        /// Station to buy from.
        pub buy_station_id: String,
        /// System of the buy station.
        pub buy_system_id: String,
        /// Where the bot obtains this item.
        pub acquire_from: RuntimeArbitrageAcquireFromDto,
        /// Average buy price per unit over the matched volume.
        pub buy_price: f64,
        /// Station to sell at.
        pub sell_station_id: String,
        /// System of the sell station.
        pub sell_system_id: String,
        /// Where the bot sends this item.
        pub dispose_to: RuntimeArbitrageDisposeToDto,
        /// Average sell price per unit over the matched volume.
        pub sell_price: f64,
        /// Average profit per unit.
        pub profit_per_unit: f64,
        /// Cargo volume one unit of this item occupies (catalog `size`, ≥1).
        pub item_size: i64,
        /// Units that can be flipped profitably, capped so `quantity * itemSize`
        /// fits the cargo-volume budget.
        pub quantity: i64,
        /// Total profit over the matched volume.
        pub total_profit: i64,
        /// Credits required to buy the matched volume.
        pub capital_required: i64,
        /// Return on invested credits: `totalProfit / capitalRequired`.
        pub roi: f64,
        /// Profit as a share of sell-side revenue; the sell-price drop cushion
        /// before break-even.
        pub gross_margin: f64,
        /// Destination buy-order depth at or above buyPrice divided by planned
        /// sell quantity.
        pub break_even_cover: f64,
        /// Coarse margin-of-safety band: low, medium, high, or thin.
        pub risk_band: String,
        /// Jumps from the current system to the buy station. Zero in global
        /// arbitrage scope, where only buy-to-sell travel is scored.
        pub jumps_to_buy: i64,
        /// Jumps from the buy station to the sell station.
        pub jumps_buy_to_sell: i64,
        /// Age of the deal's stalest market snapshot in seconds; null when a
        /// leg predates snapshot timestamps.
        pub data_age_seconds: Option<i64>,
        /// Cargo-constrained profit per jump, exponentially discounted by data age.
        /// Current scope divides by current-to-buy plus buy-to-sell jumps; global
        /// scope divides by buy-to-sell jumps only. `totalProfit` already reflects
        /// what fits in the cargo budget, so this is profit-per-haul per jump.
        /// Unknown-age data scores zero.
        pub raw_score: f64,
        /// Risk-adjusted score: `rawScore` times softened margin and depth
        /// multipliers, so thin-spread flips are discounted without erasing large
        /// absolute profit.
        pub score: f64,
    }
    /// Passenger berth usage/capacity by class.
    pub struct RuntimePassengerBerthUsageDto {
        /// Economy berths.
        pub economy: i64,
        /// Business berths.
        pub business: i64,
        /// First-class berths.
        pub first: i64,
    }
    /// Scored passenger fare DTO.
    pub struct RuntimePassengerFareDealDto {
        /// Stable citizen id.
        pub citizen_id: String,
        /// Passenger display name.
        pub name: String,
        /// Requested berth class.
        pub class_name: String,
        /// Boarding station.
        pub origin_station_id: String,
        /// Destination station/base.
        pub destination_station_id: String,
        /// Destination system.
        pub destination_system_id: Option<String>,
        /// Estimated fare on successful delivery.
        pub estimated_fare: i64,
        /// Base fare when known.
        pub base_fare: Option<i64>,
        /// Speed bonus when known.
        pub speed_bonus: Option<i64>,
        /// Berth units consumed in the requested class.
        pub berth_units: i64,
        /// Route jumps from origin to destination.
        pub total_jumps: i64,
        /// Estimated fare divided by route jumps.
        pub fare_per_jump: f64,
        /// Fare score.
        pub score: f64,
        /// Risk band, currently always "passenger".
        pub risk_band: String,
    }
}

/// First-class arbitrage package member DTO.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeArbitradePackageMemberDto {
    /// Market/logistics item deal.
    ItemDeal { deal: RuntimeArbitrageDealDto },
    /// Passenger fare.
    PassengerFare { fare: RuntimePassengerFareDealDto },
}

schema_dtos! {
    /// Optimized one-hop arbitrage package DTO.
    pub struct RuntimeArbitradePackageDto {
        /// Station to buy all package items from.
        pub buy_station_id: String,
        /// System of the buy station.
        pub buy_system_id: String,
        /// Station to sell all package items at.
        pub sell_station_id: String,
        /// System of the sell station.
        pub sell_system_id: String,
        /// Package item deals.
        pub deals: Vec<RuntimeArbitrageDealDto>,
        /// First-class package members.
        pub members: Vec<RuntimeArbitradePackageMemberDto>,
        /// Passenger fares in this package.
        pub passenger_fares: Vec<RuntimePassengerFareDealDto>,
        /// Cargo volume used by the package.
        pub cargo_used: i64,
        /// Cargo volume budget used while building the package.
        pub cargo_capacity: i64,
        /// Credits required to buy the package.
        pub capital_required: i64,
        /// Total package profit.
        pub total_profit: i64,
        /// Portion of total profit expected from passenger fares.
        pub passenger_revenue: i64,
        /// Passenger berths consumed by class.
        pub berth_used: RuntimePassengerBerthUsageDto,
        /// Total passenger berth capacity by class.
        pub berth_capacity: RuntimePassengerBerthUsageDto,
        /// Return on invested credits.
        pub roi: f64,
        /// Profit as a share of sell-side revenue.
        pub gross_margin: f64,
        /// Capital-weighted destination buy-order depth at or above each deal's
        /// buyPrice divided by planned capital required.
        pub break_even_cover: f64,
        /// Coarse margin-of-safety band: low, medium, high, or thin.
        pub risk_band: String,
        /// Jumps from current system/origin to buy station.
        pub jumps_to_buy: i64,
        /// Jumps from buy station to sell station.
        pub jumps_buy_to_sell: i64,
        /// Age of the package's stalest market snapshot in seconds.
        pub data_age_seconds: Option<i64>,
        /// Cargo-constrained package profit per jump, discounted by data age.
        pub raw_score: f64,
        /// Risk-adjusted package score.
        pub score: f64,
        /// Anchor kind: "item_deal" or "passenger_fare".
        pub anchor_kind: String,
    }
}

camel_dtos! {
    pub struct RuntimePlayerShipProjectionDto {
        pub name: String,
        pub class_id: String,
        pub system_id: String,
        pub armor: i64,
        pub speed: i64,
        pub cpu_used: i64,
        pub cpu_capacity: i64,
        pub power_used: i64,
        pub power_capacity: i64,
        pub module_count: i64,
        pub fuel: i64,
        pub max_fuel: i64,
        pub fuel_percent: i64,
        pub hull: i64,
        pub max_hull: i64,
        pub shield: i64,
        pub max_shield: i64,
        pub cargo_used: i64,
        pub cargo_capacity: i64,
    }
    pub struct RuntimeOwnedShipProjectionDto {
        pub owner_handle: String,
        pub owner_kind: String,
        pub owner_id: String,
        pub owner_name: String,
        pub faction_id: String,
        pub faction_tag: String,
        pub ship: sm::OwnedShipInfo,
    }
    pub struct RuntimeFactionGarageDto {
        pub used: Option<i64>,
        pub capacity: Option<i64>,
        pub ships: Vec<RuntimeFactionGarageShipProjectionDto>,
    }
    pub struct RuntimeFactionGarageShipProjectionDto {
        pub owner_handle: String,
        pub base_id: String,
        pub base_name: String,
        pub system_name: String,
        pub faction_id: String,
        pub faction_tag: String,
        pub ship: sm::GaragedShipEntry,
    }
    pub struct RuntimePassengerStateDto {
        pub aboard_count: Option<i64>,
        pub economy_berths: RuntimePassengerBerthViewDto,
        pub business_berths: RuntimePassengerBerthViewDto,
        pub first_berths: RuntimePassengerBerthViewDto,
        pub aboard: Vec<sm::PassengerView>,
        pub station: String,
        pub waiting_count: Option<i64>,
        pub waiting: Vec<sm::WaitingPassengerView>,
    }
    pub struct RuntimePassengerBerthViewDto {
        pub current: i64,
        pub max: i64,
    }
    pub struct RuntimeShipyardShowroomEntryDto {
        pub ship_class_id: String,
        pub ship_id: Option<String>,
        pub name: String,
        pub category: String,
        pub tier: Option<i64>,
        pub scale: Option<i64>,
        pub hull: Option<i64>,
        pub shield: Option<i64>,
        pub cargo: Option<i64>,
        pub speed: Option<i64>,
        pub price: Option<f64>,
    }
    pub struct RuntimeShipyardListingEntryDto {
        pub listing_id: String,
        pub name: String,
        pub class_id: String,
        pub price: Option<f64>,
    }
    pub struct RuntimeCatalogueDto {
        #[serde(rename = "type")]
        pub r#type: String,
        pub category: Option<String>,
        pub id: Option<String>,
        pub page: Option<i64>,
        #[serde(rename = "page_size")]
        pub page_size: Option<i64>,
        #[serde(rename = "total_pages")]
        pub total_pages: Option<i64>,
        #[serde(rename = "total_items")]
        pub total_items: Option<i64>,
        pub total: Option<i64>,
        pub message: String,
        pub items: Vec<sm::CatalogDumpItemsItem>,
        pub entries: Vec<sm::CatalogDumpItemsItem>,
        pub ships: Vec<sm::CatalogDumpItemsItem>,
    }
    pub struct RuntimeGameNotificationDto {
        pub r#type: String,
        pub summary: String,
        pub payload_json: String,
    }
    pub struct RuntimeGameChatMessageDto {
        pub message_id: String,
        pub channel: String,
        pub sender: String,
        pub content: String,
        pub seen_tick: i64,
    }
    pub struct RuntimeStationContextDto {
        pub station_id: String,
        pub station_name: String,
        pub market: Option<RuntimeMarketStateDto>,
        pub shipyard_showroom: Vec<RuntimeShipyardShowroomEntryDto>,
        pub shipyard_listings: Vec<RuntimeShipyardListingEntryDto>,
        pub craftable: Vec<String>,
        pub crafting_queue: Vec<prayer_state::CraftingQueueProjection>,
    }
    pub struct StationStorageResponse {
        pub storage_credits: i64,
        pub storage_items: HashMap<String, RuntimeItemQuantityProjectionDto>,
    }
    pub struct StationShipyardResponse {
        pub owned_ships: Vec<RuntimeOwnedShipProjectionDto>,
        pub installed_modules: Vec<String>,
        pub faction_garage: RuntimeFactionGarageDto,
        pub shipyard_showroom: Vec<RuntimeShipyardShowroomEntryDto>,
        pub shipyard_listings: Vec<RuntimeShipyardListingEntryDto>,
        pub in_progress_commissions: Vec<sm::CommissionEntry>,
    }
    pub struct FacilitiesSnapshotResponse {
        pub session_id: String,
        pub state_version: Option<u64>,
        pub username: Option<String>,
        pub latest_system: Option<String>,
        pub latest_poi: Option<String>,
        pub docked: Option<bool>,
        pub current_cached: bool,
        pub current_observed_at_unix: Option<i64>,
        pub current: Option<sm::FacilityResponse>,
        pub owned: Option<sm::FacilityResponse>,
        pub faction_current: Option<sm::FacilityResponse>,
        pub faction_owned: Option<sm::FacilityResponse>,
        pub faction_id: Option<String>,
        pub faction_rent_per_cycle: Option<i64>,
        pub faction_arrears_owed: Option<i64>,
        pub types: Vec<sm::FacilityDefinition>,
        pub errors: Vec<String>,
    }
    pub struct SessionSummary {
        pub id: String,
        pub label: String,
        pub created_utc: DateTime<Utc>,
        pub last_updated_utc: DateTime<Utc>,
        pub is_halted: bool,
        pub has_active_command: bool,
        pub latest_system: Option<String>,
        pub latest_poi: Option<String>,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RestoreCheckpointRequest {
    pub checkpoint: PersistedExecutionRun,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReasonRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepResponse {
    pub executed: bool,
    pub command_action: Option<String>,
    pub command_args: Option<Vec<String>>,
    pub result_message: Option<String>,
    pub halted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventsResponse {
    pub events: Vec<RuntimeEvent>,
}
