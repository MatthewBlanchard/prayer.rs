//! Shared runtime game-state models.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Deserializer, Serialize};

use crate::graph::RouteTable;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CraftJobStatus {
    Optimistic,
    Active,
    Completed,
    Cancelled,
    Failed,
    Lost,
}

/// Canonical cached chat record independent of the upstream transport schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatMessageData {
    pub id: String,
    pub channel: String,
    pub sender_id: String,
    pub sender: String,
    pub content: String,
    pub timestamp_utc: String,
    pub system_id: Option<String>,
    pub poi_id: Option<String>,
    pub faction_id: Option<String>,
    pub target_id: Option<String>,
    pub target_name: Option<String>,
    pub empire_official: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FactionMemberData {
    pub player_id: String,
    pub username: String,
    pub role: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FactionRoleData {
    pub name: String,
    pub priority: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FactionSnapshotData {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub leader_id: String,
    pub leader_username: String,
    pub member_count: i64,
    pub treasury: Option<i64>,
    pub is_member: bool,
    pub description: String,
    pub primary_color: String,
    pub secondary_color: String,
    pub members: Vec<FactionMemberData>,
    pub roles: Vec<FactionRoleData>,
}

/// Lazily built all-pairs routing table for one `GalaxyData` instance.
#[derive(Default)]
pub struct RouteCache(Arc<OnceLock<RouteTable>>);

impl Clone for RouteCache {
    fn clone(&self) -> Self { Self(Arc::clone(&self.0)) }
}
impl PartialEq for RouteCache {
    fn eq(&self, _: &Self) -> bool { true }
}
impl std::fmt::Debug for RouteCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.get().is_some() { "RouteCache(built)" } else { "RouteCache(empty)" })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoiResourceData {
    pub resource_id: String,
    pub name: String,
    pub richness_text: String,
    pub richness: Option<i64>,
    pub remaining: Option<i64>,
    pub remaining_display: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PoiInfoData {
    pub id: String,
    pub name: String,
    pub system_id: String,
    pub poi_type: String,
    pub class_name: String,
    pub description: String,
    pub hidden: bool,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub has_base: bool,
    pub base_id: Option<String>,
    pub base_name: Option<String>,
    pub online: Option<i64>,
    pub fuel_reserve: Option<i64>,
    pub fuel_capacity: Option<i64>,
    pub fuel_price: Option<i64>,
    pub faction_fuel_reserve: Option<i64>,
    pub faction_fuel_capacity: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogData {
    pub version: Option<String>,
    pub items: HashMap<String, spacemolt_lib_rs::schema::CatalogDumpItemsItem>,
    pub ships: HashMap<String, spacemolt_lib_rs::schema::CatalogShip>,
    pub recipes: HashMap<String, spacemolt_lib_rs::schema::CatalogRecipe>,
    pub facilities: HashMap<String, spacemolt_lib_rs::schema::FacilityDefinition>,
    pub skills: HashMap<String, spacemolt_lib_rs::schema::SkillDefinition>,
}

impl CatalogData {
    pub fn item_ids(&self) -> impl Iterator<Item = &str> { self.items.keys().map(String::as_str) }
    pub fn ship_ids(&self) -> impl Iterator<Item = &str> { self.ships.keys().map(String::as_str) }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemKnowledge {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<(f64, f64)>,
    #[serde(default)]
    pub connections: Vec<String>,
    #[serde(default)]
    pub connections_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empire: Option<String>,
    #[serde(default)]
    pub is_stronghold: bool,
    #[serde(default)]
    pub stronghold_observed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poi_count: Option<usize>,
    #[serde(default)]
    pub pois_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_entered_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_entered_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_scanned_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_surveyed_unix: Option<i64>,
    #[serde(default)]
    pub faint_signatures: Vec<serde_json::Value>,
    #[serde(default)]
    pub wildlife: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bloom_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bloom_intensity: Option<f64>,
    #[serde(default)]
    pub survey_complete: bool,
    #[serde(default)]
    pub observed_at_unix: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PoiKnowledge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wormhole_destination_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wormhole_inspected_unix: Option<i64>,
    pub id: String,
    pub system_id: String,
    #[serde(default)]
    pub info: PoiInfoData,
    #[serde(default)]
    pub info_complete: bool,
    #[serde(default)]
    pub resources: Vec<PoiResourceData>,
    #[serde(default)]
    pub resources_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_discovered_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_observed_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_visited_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_visited_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_fuel: Option<StationFuelQuote>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StationFuelQuote {
    pub base_id: String,
    pub price: Option<i64>,
    pub price_all_in: Option<i64>,
    pub tax_per_unit: Option<i64>,
    pub reserve: Option<i64>,
    pub capacity: Option<i64>,
    pub refuel_service: bool,
    pub observed_at_unix: i64,
}

impl PoiKnowledge {
    pub fn is_wormhole(&self) -> bool {
        matches!(self.info.poi_type.as_str(), "wormhole_entrance" | "wormhole_exit" | "wormhole_collapsed")
    }

    pub fn is_routable_entrance(&self) -> bool {
        self.info.poi_type == "wormhole_entrance"
            && !self.id.trim().is_empty()
            && !self.system_id.trim().is_empty()
            && self.wormhole_destination_id.as_deref()
                .is_some_and(|id| !id.is_empty() && id.trim() == id && id != self.system_id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GalaxyData {
    #[serde(default)]
    pub system_records: HashMap<String, SystemKnowledge>,
    #[serde(default)]
    pub poi_records: HashMap<String, PoiKnowledge>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub facilities_by_poi: HashMap<String, PoiFacilitiesSnapshot>,
    #[serde(skip)]
    pub routes: RouteCache,
}

impl GalaxyData {
    /// Treat the lifetime as an observation freshness bound, not a prediction
    /// of when the game will collapse the passage.
    pub fn current_poi(&self, poi: &PoiKnowledge, now: i64) -> bool {
        if !poi.is_wormhole() { return true; }
        let Some(seen) = poi.last_observed_unix else { return false };
        now.saturating_sub(seen) < 86_400 && self.system_records.get(&poi.system_id)
            .is_none_or(|s| s.last_surveyed_unix.max(s.last_scanned_unix) <= Some(seen))
    }

    pub fn visible_poi(&self, poi: &PoiKnowledge, now: i64) -> bool {
        poi.info.poi_type != "wormhole_collapsed" && self.current_poi(poi, now)
    }

    pub fn poi_id_for_base(&self, base_id: &str) -> Option<&str> {
        self.poi_records.values()
            .find(|poi| poi.info.base_id.as_deref() == Some(base_id))
            .map(|poi| poi.id.as_str())
    }

    pub fn base_id_for_poi(&self, poi_id: &str) -> Option<&str> {
        self.poi_records.get(poi_id)?.info.base_id.as_deref()
    }

    pub fn is_station_poi(&self, poi_id: &str) -> bool {
        self.poi_records.get(poi_id).is_some_and(|poi| poi.info.poi_type.eq_ignore_ascii_case("station"))
    }

    fn route_table(&self) -> &RouteTable {
        self.routes.0.get_or_init(|| {
            let connections: HashMap<_, _> = self.system_records.iter()
                .map(|(id, s)| (id.clone(), s.connections.clone())).collect();
            let strongholds: HashSet<_> = self.system_records.iter()
                .filter_map(|(id, s)| s.is_stronghold.then_some(id.clone())).collect();
            let penalized = RouteTable::systems_within_hops(&connections, &strongholds, 3);
            RouteTable::build_with_penalties(&connections, &penalized)
        })
    }

    pub fn precompute_routes(&self) { self.route_table(); }
    pub fn invalidate_routes(&mut self) { self.routes = RouteCache::default(); }
    pub fn shortest_path_hops(&self, start: &str, target: &str) -> Option<Vec<String>> {
        self.route_table().path_hops(start, target)
    }
    pub fn route_hops(&self, start: &str, target: &str, safe: bool) -> Option<Vec<String>> {
        if safe { self.route_table().path_hops(start, target) } else { self.route_table().naked_path_hops(start, target) }
    }
    pub fn next_hop_toward(&self, start: &str, target: &str) -> Option<String> {
        self.route_table().next_hop_toward(start, target)
    }
    pub fn hop_distance(&self, start: &str, target: &str) -> Option<usize> {
        self.route_table().hop_distance(start, target)
    }
    pub fn path_cost(&self, start: &str, target: &str) -> Option<usize> {
        self.route_table().path_cost(start, target)
    }
}

/// Cached facility instances observed at one POI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PoiFacilitiesSnapshot {
    /// Unix timestamp of the upstream observation.
    #[serde(default)]
    pub observed_at_unix: i64,
    /// Personal, station, and public facilities returned for this POI.
    #[serde(default)]
    pub current: Option<spacemolt_lib_rs::schema::FacilityResponse>,
    /// Faction facilities returned for this POI.
    #[serde(default)]
    pub faction_current: Option<spacemolt_lib_rs::schema::FacilityResponse>,
}

/// Accumulation metadata around one canonical `get_system_agents` contact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSightingData {
    /// Canonical contact facts returned by `get_system_agents`.
    pub contact: spacemolt_lib_rs::schema::NearbyPlayer,
    /// System the player was last seen in.
    pub last_seen_system: String,
    /// Unix seconds of the first recorded sighting.
    pub first_seen_unix: i64,
    /// Unix seconds of the most recent sighting.
    pub last_seen_unix: i64,
    /// Number of recorded sightings (distinct merge events, not raw polls).
    pub times_seen: i64,
}

impl AgentSightingData {
    pub fn sighting_key(&self) -> &str {
        if self.contact.player_id.is_empty() { &self.contact.username } else { &self.contact.player_id }
    }
}

impl Default for AgentSightingData {
    fn default() -> Self {
        Self {
            contact: spacemolt_lib_rs::schema::NearbyPlayer {
                clan_tag: None, docked: None, faction_id: None, faction_tag: None,
                in_combat: false, offline: None, player_id: String::new(), primary_color: None,
                secondary_color: None, ship_class: None, ship_name: None, status_message: None,
                username: String::new(),
            },
            last_seen_system: String::new(),
            first_seen_unix: 0,
            last_seen_unix: 0,
            times_seen: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WildlifeCreatureData {
    pub creature: spacemolt_lib_rs::schema::CreatureInfo,
    pub system_id: String,
    pub poi_id: String,
    pub observed_at_unix: i64,
}

impl Default for WildlifeCreatureData {
    fn default() -> Self {
        Self {
            creature: spacemolt_lib_rs::schema::CreatureInfo {
                brand_faction: None, brand_ranch: None, branded: None, creature_id: String::new(),
                hull: 0, in_combat: false, max_hull: 0, name: String::new(), role: String::new(),
                species: String::new(),
            },
            system_id: String::new(),
            poi_id: String::new(),
            observed_at_unix: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WildlifePoiSnapshotData {
    pub system_id: String,
    pub poi_id: String,
    pub creature_count: i64,
    pub observed_at_unix: i64,
    pub creatures: Vec<WildlifeCreatureData>,
}

pub type MarketOrder = spacemolt_lib_rs::data::MarketOrder;

/// Last observed market order books for a single station.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StationMarketData {
    /// Buy orders by item id.
    pub buy_orders: HashMap<String, Vec<MarketOrder>>,
    /// Sell orders by item id.
    pub sell_orders: HashMap<String, Vec<MarketOrder>>,
    /// Unix seconds when this snapshot was observed; `None` on data
    /// recorded before timestamps existed.
    #[serde(default)]
    pub observed_at_unix: Option<i64>,
    /// SpaceMolt market cursor from the last successful `view_market`
    /// response for this station.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tick: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MarketData {
    pub shipyard_listings: Vec<String>,
    pub buy_orders: HashMap<String, Vec<MarketOrder>>,
    pub sell_orders: HashMap<String, Vec<MarketOrder>>,
    #[serde(default)]
    pub station_markets: Arc<HashMap<String, Arc<StationMarketData>>>,
}

/// One visible lootable object at a POI: wreck, pirate wreck, jettison
/// container, or any future floating inventory shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SpaceLootInfo {
    /// Lootable id.
    pub id: String,
    /// API object type.
    pub kind: String,
    /// POI where the lootable is anchored.
    pub poi_id: String,
    /// System containing the POI.
    pub system_id: String,
    /// Visible cargo stacks.
    pub cargo: Vec<spacemolt_lib_rs::data::WreckCargoItem>,
    /// Visible modules.
    pub modules: Vec<spacemolt_lib_rs::data::WreckModule>,
    /// Salvage value, when provided.
    pub salvage_value: Option<i64>,
    /// Creation timestamp, when provided.
    pub created_at: Option<String>,
    /// Expiry timestamp, when provided.
    pub expires_at: Option<String>,
    /// Expiry tick, when provided.
    pub expire_tick: Option<i64>,
    /// Ship class, for wreck-like objects.
    pub ship_class: Option<String>,
    /// Ship name, for wreck-like objects.
    pub ship_name: Option<String>,
    /// Victim/player display fields, when provided.
    pub victim_name: Option<String>,
    /// Killer display fields, when provided.
    pub killer_name: Option<String>,
}

/// Current and remembered salvage knowledge.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SalvageData {
    /// Lootables visible at the current/last observed POI.
    pub visible_lootables: Vec<SpaceLootInfo>,
    /// Last observed lootables by POI id.
    #[serde(default)]
    pub lootables_by_poi: HashMap<String, Vec<SpaceLootInfo>>,
    /// POI covered by `visible_lootables`.
    pub last_seen_poi: Option<String>,
    /// System covered by `visible_lootables`.
    pub last_seen_system: Option<String>,
    /// Unix seconds when this salvage snapshot was observed.
    pub observed_at_unix: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalPriceAggregates {
    pub median_buy_prices: HashMap<String, f64>,
    pub median_sell_prices: HashMap<String, f64>,
    pub weighted_mid_prices: HashMap<String, f64>,
}

impl MarketData {
    pub fn global_price_aggregates(&self) -> GlobalPriceAggregates {
        let mut best_bids: HashMap<&str, Vec<f64>> = HashMap::new();
        let mut best_asks: HashMap<&str, Vec<f64>> = HashMap::new();
        let mut ask_depth: HashMap<&str, Vec<(f64, i64)>> = HashMap::new();

        let mut stations: Vec<_> = self.station_markets.iter().collect();
        stations.sort_by(|a, b| a.0.cmp(b.0));

        for (_, snap) in stations {
            let mut items: Vec<&str> = snap.buy_orders.keys()
                .chain(snap.sell_orders.keys()).map(String::as_str).collect();
            items.sort_unstable();
            items.dedup();
            for item in items {
                fn live<'a>(m: &'a HashMap<String, Vec<MarketOrder>>, item: &str) -> impl Iterator<Item = &'a MarketOrder> {
                    m.get(item).into_iter().flatten().filter(|o| o.quantity > 0)
                }
                if let Some(bid) = live(&snap.buy_orders, item).map(|o| o.price_each).max() {
                    best_bids.entry(item).or_default().push(bid as f64);
                }
                if let Some(ask) = live(&snap.sell_orders, item).map(|o| o.price_each).min() {
                    best_asks.entry(item).or_default().push(ask as f64);
                }
                for ask in live(&snap.sell_orders, item).filter(|a| a.price_each > 0) {
                    ask_depth.entry(item).or_default().push((ask.price_each as f64, ask.quantity));
                }
            }
        }

        let by_median = |m: HashMap<&str, Vec<f64>>| -> HashMap<String, f64> {
            m.into_iter().map(|(k, mut vs)| (k.to_string(), median(&mut vs))).collect()
        };
        GlobalPriceAggregates {
            median_buy_prices: by_median(best_bids),
            median_sell_prices: by_median(best_asks),
            weighted_mid_prices: ask_depth.into_iter()
                .filter_map(|(k, mut vs)| weighted_median(&mut vs).map(|m| (k.to_string(), m)))
                .collect(),
        }
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 }
}

fn weighted_median(values: &mut [(f64, i64)]) -> Option<f64> {
    values.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let total: i64 = values.iter().filter(|(_, w)| *w > 0).map(|(_, w)| *w).sum();
    if total <= 0 { return None; }
    let at_rank = |rank: i64| -> Option<f64> {
        let mut cum = 0_i64;
        values.iter().filter(|(_, w)| *w > 0).find_map(|&(v, w)| {
            cum = cum.saturating_add(w);
            (cum >= rank).then_some(v)
        })
    };
    Some((at_rank((total + 1) / 2)? + at_rank((total + 2) / 2)?) / 2.0)
}

/// Snapshot of mission entities used for analyzer identity resolution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MissionData {
    /// Active mission ids.
    pub active: Vec<String>,
    /// Available mission ids.
    pub available: Vec<String>,
    /// Active mission details keyed in-list order.
    pub active_details: Vec<spacemolt_lib_rs::schema::V2GameStateMissionsActiveItem>,
    /// Available mission details keyed in-list order.
    pub available_details: Vec<spacemolt_lib_rs::schema::MissionInfo>,
}

pub type ShipState = spacemolt_lib_rs::schema::V2GameStateShip;
pub type ActiveCommissionInfo = spacemolt_lib_rs::schema::CommissionEntry;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactionGarageShipObservation {
    pub base_id: String,
    pub base_name: String,
    pub system_name: String,
    pub ship: spacemolt_lib_rs::schema::GaragedShipEntry,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactionGarageInfo {
    pub used: Option<i64>,
    pub capacity: Option<i64>,
    #[serde(default, skip_serializing_if = "arc_vec_is_empty")]
    pub ships: Arc<Vec<FactionGarageShipObservation>>,
}

/// Derived current/maximum occupancy view parsed from SpaceMolt's berth text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct PassengerBerthView {
    /// Occupied berths.
    pub current: i64,
    /// Total berths.
    pub max: i64,
}

impl std::str::FromStr for PassengerBerthView {
    type Err = std::convert::Infallible;
    fn from_str(value: &str) -> Result<Self, Self::Err> { Ok(parse_passenger_berth_count(value)) }
}

impl<'de> Deserialize<'de> for PassengerBerthView {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Str(String),
            Map { #[serde(default)] current: i64, #[serde(default)] max: i64 },
        }
        Ok(match Option::<Wire>::deserialize(deserializer)? {
            None => Self::default(),
            Some(Wire::Str(s)) => parse_passenger_berth_count(&s),
            Some(Wire::Map { current, max }) => Self { current, max },
        })
    }
}

fn parse_passenger_berth_count(value: &str) -> PassengerBerthView {
    let value = value.trim();
    if let Some(total) = value.strip_suffix("total").map(str::trim).and_then(|t| t.parse::<i64>().ok()) {
        return PassengerBerthView { current: 0, max: total.max(0) };
    }
    let (cur, max) = value.split_once('/').map(|(c, m)| (c.trim(), m.trim())).unwrap_or(("", value));
    PassengerBerthView {
        current: cur.parse::<i64>().unwrap_or_default().max(0),
        max: max.parse::<i64>().unwrap_or_default().max(0),
    }
}

/// Passenger berth capacity and current/waiting passenger snapshots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PassengerState {
    /// Count of passengers currently aboard, when observed.
    pub aboard_count: Option<i64>,
    /// Economy berth occupancy from `list_passengers`.
    pub economy_berths: PassengerBerthView,
    /// Unchanged SpaceMolt berth field.
    pub economy_berths_raw: String,
    /// Business berth occupancy from `list_passengers`.
    pub business_berths: PassengerBerthView,
    /// Unchanged SpaceMolt berth field.
    pub business_berths_raw: String,
    /// First-class berth occupancy from `list_passengers`.
    pub first_berths: PassengerBerthView,
    /// Unchanged SpaceMolt berth field.
    pub first_berths_raw: String,
    /// Passengers currently aboard.
    #[serde(default, skip_serializing_if = "arc_vec_is_empty")]
    pub aboard: Arc<Vec<spacemolt_lib_rs::schema::PassengerView>>,
    /// Station id for the waiting-passenger board.
    pub station: String,
    /// Count of waiting passengers at `station`, when observed.
    pub waiting_count: Option<i64>,
    /// Passengers waiting at `station`.
    #[serde(default, skip_serializing_if = "arc_vec_is_empty")]
    pub waiting: Arc<Vec<spacemolt_lib_rs::schema::WaitingPassengerView>>,
}

/// Stable, transport-neutral identity for one fleet bot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct BotId(String);

impl BotId {
    pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }
    pub fn as_str(&self) -> &str { &self.0 }
}
impl std::fmt::Display for BotId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl From<String> for BotId { fn from(v: String) -> Self { Self(v) } }
impl From<&str> for BotId { fn from(v: &str) -> Self { Self(v.to_owned()) } }

/// Connection status attached to a cached bot snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum BotConnectionState {
    Connected,
    #[default]
    Disconnected,
}

/// Actor-owned passenger facts. Station passenger boards are world state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ActorPassengerState {
    pub aboard_count: Option<i64>,
    pub economy_berths: PassengerBerthView,
    pub economy_berths_raw: String,
    pub business_berths: PassengerBerthView,
    pub business_berths_raw: String,
    pub first_berths: PassengerBerthView,
    pub first_berths_raw: String,
    pub aboard: Arc<Vec<spacemolt_lib_rs::schema::PassengerView>>,
}

impl From<&PassengerState> for ActorPassengerState {
    fn from(p: &PassengerState) -> Self {
        Self {
            aboard_count: p.aboard_count,
            economy_berths: p.economy_berths,
            economy_berths_raw: p.economy_berths_raw.clone(),
            business_berths: p.business_berths,
            business_berths_raw: p.business_berths_raw.clone(),
            first_berths: p.first_berths,
            first_berths_raw: p.first_berths_raw.clone(),
            aboard: Arc::clone(&p.aboard),
        }
    }
}

impl ActorPassengerState {
    pub fn to_passenger_state(&self) -> PassengerState {
        PassengerState {
            aboard_count: self.aboard_count,
            economy_berths: self.economy_berths,
            economy_berths_raw: self.economy_berths_raw.clone(),
            business_berths: self.business_berths,
            business_berths_raw: self.business_berths_raw.clone(),
            first_berths: self.first_berths,
            first_berths_raw: self.first_berths_raw.clone(),
            aboard: Arc::clone(&self.aboard),
            ..PassengerState::default()
        }
    }
}

/// Canonical facts unique to one SpaceMolt player.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CraftingQueueProjection {
    pub job_id: Option<String>,
    pub reservation_id: Option<String>,
    pub raw_text: Option<String>,
    pub source: Option<String>,
    pub item_id: Option<String>,
    pub quantity: Option<i64>,
    pub recipe_id: Option<String>,
    pub crafts: Option<i64>,
    pub order_id: Option<String>,
    pub station_id: Option<String>,
    pub status: Option<CraftJobStatus>,
    pub facility_id: Option<String>,
    pub preset: Option<String>,
}

/// Canonical facts unique to one SpaceMolt player.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BotState {
    pub fuel_pct: i64,
    pub fuel: i64,
    pub max_fuel: i64,
    pub cargo_pct: i64,
    pub cargo_used: i64,
    pub cargo_capacity: i64,
    /// Normalized quantity index derived from `cargo_items` for planners.
    pub cargo: Arc<HashMap<String, i64>>,
    /// Complete generated cargo facts from the v2 game-state response.
    pub cargo_items: Arc<Vec<spacemolt_lib_rs::schema::V2GameStateCargoItem>>,
    pub mission_complete: Arc<HashMap<String, bool>>,
    pub missions: Arc<MissionData>,
    pub owned_ship_details: Arc<Vec<spacemolt_lib_rs::schema::OwnedShipInfo>>,
    pub active_commissions: Arc<Vec<ActiveCommissionInfo>>,
    pub installed_modules: Arc<Vec<String>>,
    pub own_buy_orders: Arc<Vec<spacemolt_lib_rs::schema::ExchangeOrder>>,
    pub own_sell_orders: Arc<Vec<spacemolt_lib_rs::schema::ExchangeOrder>>,
    /// Prayer compatibility projection for optimistic craft enqueue state.
    pub crafting_queue: Arc<Vec<CraftingQueueProjection>>,
    pub last_mined: Arc<HashMap<String, i64>>,
    pub last_stored: Arc<HashMap<String, i64>>,
    /// Complete generated player facts from the v2 game-state response.
    pub player: spacemolt_lib_rs::schema::V2GameStatePlayer,
    pub ship: ShipState,
    /// Complete generated location facts from the v2 game-state response.
    pub location: spacemolt_lib_rs::schema::V2GameStateLocation,
    /// Typed observation-subscription contacts layered over status location.
    pub observation_nearby: Arc<HashMap<String, spacemolt_lib_rs::state::ObservedPlayer>>,
    pub in_battle: bool,
    pub combat_stance: Option<String>,
    pub combat_target: Option<String>,
    pub skills: Arc<HashMap<String, spacemolt_lib_rs::schema::V2GameStateSkillsValue>>,
    pub modules: Arc<Vec<spacemolt_lib_rs::schema::V2GameStateModulesItem>>,
    pub passengers: ActorPassengerState,
}

impl BotState {
    pub fn owned_ship_ids(&self) -> impl Iterator<Item = &str> {
        self.owned_ship_details.iter().map(|ship| ship.ship_id.as_str())
    }
    pub fn owns_ship(&self, ship_id: &str) -> bool {
        self.owned_ship_ids().any(|owned| owned == ship_id)
    }
    pub fn effective_system_id(&self) -> Option<&str> {
        self.location.system_id.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }
    pub fn effective_poi_id(&self) -> Option<&str> {
        self.location.poi_id.as_deref().map(str::trim).filter(|v| !v.is_empty())
            .or_else(|| self.effective_system_id())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SectionObservation {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub tick: Option<u64>,
    pub observed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub dirty_since: Option<chrono::DateTime<chrono::Utc>>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Projection {
    pub revision: u64,
    pub tick: Option<u64>,
    pub sections: std::collections::BTreeMap<String, SectionObservation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FleetEntry {
    #[serde(default)]
    pub projection: Projection,
    pub id: BotId,
    /// Stable display username, falling back to Prayer's durable bot label
    /// when the latest observed player payload is incomplete.
    #[serde(default)]
    pub username: Option<String>,
    pub state: Arc<BotState>,
    pub version: u64,
    pub observed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub connection: BotConnectionState,
    /// Canonical active navigation route projected by the owning runtime service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<FleetActiveRoute>")]
    pub active_route: Option<serde_json::Value>,
    #[serde(default)]
    pub in_transit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit_dest_system: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit_dest_poi: Option<String>,
}

/// Public wire shape for the active route projection stored in a fleet entry.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetActiveRoute {
    pub target: String,
    pub target_system: String,
    pub target_poi: Option<String>,
    pub hops: Vec<String>,
    pub total_jumps: usize,
    pub estimated_fuel_use: i64,
}

#[derive(Debug, Clone, Default)]
pub struct FleetState {
    pub bots: HashMap<BotId, Arc<BotState>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FleetSnapshot {
    pub bots: HashMap<BotId, FleetEntry>,
}

fn arc_vec_is_empty<T>(value: &Arc<Vec<T>>) -> bool { value.is_empty() }

#[cfg(test)]
mod tests {
    use super::*;

    fn station(buys: &[(i64, i64)], sells: &[(i64, i64)]) -> StationMarketData {
        let mk = |xs: &[(i64, i64)]| {
            let orders: Vec<_> = xs.iter().map(|&(price_each, quantity)| MarketOrder {
                price_each, quantity, source: None, my_quantity: None,
            }).collect();
            if orders.is_empty() { HashMap::new() } else { HashMap::from([("iron".into(), orders)]) }
        };
        StationMarketData { buy_orders: mk(buys), sell_orders: mk(sells), ..Default::default() }
    }

    fn agg(stations: &[(&str, &[(i64, i64)], &[(i64, i64)])]) -> GlobalPriceAggregates {
        MarketData {
            station_markets: Arc::new(stations.iter().map(|&(id, b, s)| (id.into(), Arc::new(station(b, s)))).collect()),
            ..Default::default()
        }.global_price_aggregates()
    }

    #[test]
    fn effective_poi_falls_back_to_system() {
        let state = BotState {
            location: spacemolt_lib_rs::schema::V2GameStateLocation {
                system_id: Some("sol".into()), ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(state.effective_poi_id(), Some("sol"));
    }

    #[test]
    fn passenger_berth_count_accepts_total_display_string() {
        let count: PassengerBerthView = serde_json::from_value(serde_json::json!("3 total")).unwrap();
        assert_eq!(count, PassengerBerthView { current: 0, max: 3 });
    }

    #[test]
    fn aggregates_take_best_of_book_then_median_across_stations() {
        let a = agg(&[
            ("a", &[(10, 5), (1, 999)], &[(14, 5), (200, 1)]),
            ("b", &[(12, 5)], &[(13, 5)]),
            ("c", &[(40, 5)], &[(41, 5)]),
        ]);
        assert_eq!(a.median_buy_prices["iron"], 12.0);
        assert_eq!(a.median_sell_prices["iron"], 14.0);
    }

    #[test]
    fn median_averages_middle_pair_for_even_station_count() {
        let a = agg(&[("a", &[(10, 5)], &[]), ("b", &[(13, 5)], &[])]);
        assert_eq!(a.median_buy_prices["iron"], 11.5);
        assert!(a.median_sell_prices.is_empty());
    }

    #[test]
    fn global_price_uses_ask_depth_midpoint() {
        assert_eq!(agg(&[("a", &[(1, 20)], &[(10, 1), (20, 3)])]).weighted_mid_prices["iron"], 20.0);
    }

    #[test]
    fn global_price_uses_ask_depth_midpoint_to_resist_thin_outliers() {
        let a = agg(&[
            ("a", &[(10, 20)], &[(1, 1)]),
            ("b", &[(11, 10)], &[(14, 10)]),
            ("c", &[(12, 10)], &[(15, 10)]),
        ]);
        assert_eq!(a.weighted_mid_prices["iron"], 14.0);
    }

    #[test]
    fn global_price_falls_back_to_ask_only_books_without_two_sided_signal() {
        let a = agg(&[("a", &[], &[(20, 10)]), ("b", &[], &[(22, 10)]), ("c", &[], &[(200, 1)])]);
        assert_eq!(a.weighted_mid_prices["iron"], 22.0);
    }

    #[test]
    fn global_price_does_not_use_buy_only_books_as_replacement_cost() {
        let a = agg(&[("a", &[(10, 5)], &[]), ("b", &[(13, 5)], &[])]);
        assert_eq!(a.median_buy_prices["iron"], 11.5);
        assert!(!a.weighted_mid_prices.contains_key("iron"));
    }

    #[test]
    fn aggregates_ignore_orders_without_stock() {
        let a = agg(&[("a", &[(10, 0)], &[(99, 5), (14, 0)])]);
        assert!(a.median_buy_prices.is_empty());
        assert_eq!(a.median_sell_prices["iron"], 99.0);
        assert_eq!(a.weighted_mid_prices["iron"], 99.0);
    }
}
