use std::collections::HashMap;
use std::sync::Arc;

use prayer_runtime::engine::{
    FactionGarageInfo, FactionGarageShipObservation, GalaxyData, MarketOrder, PoiInfoData,
    PoiResourceData, StationMarketData,
};
use prayer_runtime::snapshot::{BotObservation, StateObservation, WorldObservation};
use prayer_state::{BotState, PassengerBerthView, PoiKnowledge, StationFuelQuote, SystemKnowledge};
use serde_json::Value;

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k)?.as_str() }
fn jstr_ne<'a>(v: &'a Value, k: &str) -> Option<&'a str> { jstr(v, k).filter(|s| !s.trim().is_empty()) }
fn ji64(v: &Value, k: &str) -> Option<i64> { v.get(k)?.as_i64() }
fn jbool(v: &Value, k: &str) -> Option<bool> { v.get(k)?.as_bool() }
fn jarr(v: &Value, k: &str) -> Vec<Value> { v.get(k).and_then(Value::as_array).cloned().unwrap_or_default() }

/// Prayer-side command envelope. Keeping the protocol result alive here lets
/// observation projection see typed query content and mutation details before
/// Callers receive the historical flattened JSON payload.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutedSpacemoltCommand {
    pub tool: String,
    pub action: String,
    pub result: spacemolt_lib_rs::CommandResult,
}

impl ExecutedSpacemoltCommand {
    pub fn runtime_value(self) -> Value { self.result.into_value() }

    fn observation_value(&self) -> &Value {
        match &self.result {
            spacemolt_lib_rs::CommandResult::Query(r) => r.structured_content.as_ref().unwrap_or(&r.result),
            spacemolt_lib_rs::CommandResult::Mutation(r) => &r.delta,
        }
    }
}

/// The single command-observation adapter facade. Action dispatch remains in
/// one place and each projector validates against the generated response DTO
/// before translating it into Prayer's observation model.
pub fn project_executed_command(command: &ExecutedSpacemoltCommand) -> Result<Vec<StateObservation>, serde_json::Error> {
    if command.tool != "spacemolt" { return Ok(Vec::new()); }
    let value = command.observation_value();
    let galaxy = match command.action.as_str() {
        "get_system" => project_get_system_galaxy(serde_json::from_value(value.clone())?),
        "get_map" => project_get_map_galaxy(serde_json::from_value(value.clone())?),
        "get_poi" => project_get_poi_galaxy(serde_json::from_value(value.clone())?),
        "survey_system" => project_survey_system_galaxy(serde_json::from_value(value.get("details").unwrap_or(value).clone())?),
        _ => None,
    };
    Ok(galaxy.map(|g| StateObservation {
        world: WorldObservation { galaxy: Arc::new(g), ..Default::default() },
        ..Default::default()
    }).into_iter().collect())
}

// Location snapshots can reveal outbound gates absent from the map. They
// are partial evidence: never erase other lanes or infer a reverse edge.
fn observe_gates<'a>(galaxy: &mut GalaxyData, origin: &str, connections: impl Iterator<Item = &'a str>) {
    for id in connections.map(str::trim).filter(|id| !id.is_empty() && *id != origin) {
        let Some(system) = galaxy.system_records.get_mut(origin) else { return };
        if !system.connections.iter().any(|c| c == id) { system.connections.push(id.into()); }
        galaxy.system_records.entry(id.to_owned()).or_insert_with(|| SystemKnowledge { id: id.into(), ..Default::default() });
    }
}

/// Project location-bearing status snapshots and subscription updates through
/// the same observation shape used by command results.
pub fn project_location_update(value: &Value, observed_at_unix: i64) -> Option<StateObservation> {
    let loc = value.get("location").unwrap_or(value);
    let system_id = jstr(loc, "system_id")?;
    let poi_id = jstr(loc, "poi_id");
    let mut galaxy = GalaxyData::default();
    galaxy.system_records.insert(system_id.to_string(), SystemKnowledge {
        id: system_id.to_string(),
        first_entered_unix: Some(observed_at_unix), last_entered_unix: Some(observed_at_unix),
        observed_at_unix, ..Default::default()
    });
    if !jbool(loc, "in_transit").unwrap_or(false) {
        observe_gates(&mut galaxy, system_id, jarr(loc, "connections").iter().filter_map(Value::as_str));
    }
    if let Some(poi_id) = poi_id.filter(|_| !jbool(loc, "in_transit").unwrap_or(false)) {
        galaxy.poi_records.insert(poi_id.to_string(), PoiKnowledge {
            id: poi_id.to_string(), system_id: system_id.to_string(),
            info: PoiInfoData { id: poi_id.to_string(), system_id: system_id.to_string(), ..Default::default() },
            resources: resources_from_json(loc.get("resources")),
            first_discovered_unix: Some(observed_at_unix), last_observed_unix: Some(observed_at_unix),
            first_visited_unix: Some(observed_at_unix), last_visited_unix: Some(observed_at_unix),
            ..Default::default()
        });
    }
    Some(StateObservation {
        status_system: Some(system_id.to_string()),
        status_poi: poi_id.map(str::to_string),
        world: WorldObservation { galaxy: Arc::new(galaxy), ..Default::default() },
        ..Default::default()
    })
}

#[derive(Debug, Clone, Default)]
pub struct ProjectedState {
    pub bot: BotState,
    pub world: WorldObservation,
    pub market_base_id: Option<String>,
}

impl ProjectedState {
    pub fn into_observation(self) -> StateObservation {
        StateObservation {
            status_system: self.bot.location.system_id.clone(),
            status_poi: self.bot.location.poi_id.clone(),
            bot: BotObservation { state: self.bot },
            world: self.world,
            ..Default::default()
        }
    }
}

pub fn project_account_state(state: &spacemolt_lib_rs::state::StateCache) -> ProjectedState {
    let player = state.player().ok().flatten().unwrap_or_default();
    let ship = state.ship().ok().flatten().unwrap_or_default();
    let location = state.location().ok().flatten().unwrap_or_default();
    let cargo_items = state.shared_cargo().ok().flatten().unwrap_or_default();
    let skills = state.shared_skills().ok().flatten().unwrap_or_default();
    let modules = state.shared_modules().ok().flatten().unwrap_or_default();
    let installed_modules = modules.iter().filter_map(|m| m.type_id.clone()).collect();
    let missions = state.missions().ok().flatten().unwrap_or_default();

    let (fuel, max_fuel) = (ship.fuel.unwrap_or_default(), ship.max_fuel.unwrap_or(100).max(1));
    let (cargo_used, cargo_capacity) = (ship.cargo_used.unwrap_or_default(), ship.cargo_capacity.unwrap_or(100).max(1));
    let cargo: HashMap<_, _> = if cargo_used > 0 {
        cargo_items.iter().filter_map(|i| Some((i.item_id.clone()?, i.quantity?))).collect()
    } else { HashMap::new() };
    let market_base_id = location.docked_at.clone().or_else(|| {
        location.poi_type.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("station"))
            .then(|| location.poi_id.clone()).flatten()
    });
    let mut projected = ProjectedState {
        bot: BotState {
            fuel, max_fuel, fuel_pct: ((fuel * 100) / max_fuel).clamp(0, 100),
            cargo_used, cargo_capacity, cargo_pct: ((cargo_used * 100) / cargo_capacity).clamp(0, 100),
            cargo: Arc::new(cargo), cargo_items,
            player, ship, location, skills,
            modules, installed_modules: Arc::new(installed_modules),
            missions: Arc::new(prayer_state::MissionData {
                active: missions.active.iter().filter_map(|m| m.mission_id.clone()).collect(),
                active_details: missions.active,
                ..Default::default()
            }),
            ..Default::default()
        },
        market_base_id,
        ..Default::default()
    };
    project_current_location_into_galaxy(&mut projected);
    projected
}

/// Project the durable galaxy facts returned by `spacemolt/get_system`.
/// Query results are not game-state sections, so callers must merge this
/// observation when the response arrives rather than waiting for StateCache.
pub fn project_get_system_galaxy(response: spacemolt_lib_rs::schema::GetSystemResponse) -> Option<GalaxyData> {
    project_get_system_json(&serde_json::to_value(response).ok()?)
}

fn project_get_system_json(value: &Value) -> Option<GalaxyData> {
    let sys = value.get("result").unwrap_or(value).get("system")?;
    let system_id = jstr(sys, "id")?.trim();
    if system_id.is_empty() { return None; }
    let observed_at = observation_unix();
    let connections: Vec<String> = jarr(sys, "connections").iter()
        .filter_map(|r| jstr(r, "system_id").map(str::to_string)).collect();
    let poi_values = jarr(sys, "pois");
    let mut galaxy = GalaxyData::default();
    galaxy.system_records.insert(system_id.to_string(), SystemKnowledge {
        id: system_id.to_string(),
        name: jstr(sys, "name").map(str::to_string),
        connections: connections.clone(), connections_complete: true,
        empire: jstr(sys, "empire").filter(|v| !v.is_empty()).map(str::to_string),
        is_stronghold: jbool(sys, "is_stronghold").unwrap_or(false),
        stronghold_observed: sys.get("is_stronghold").is_some(),
        poi_count: Some(poi_values.len()), pois_complete: true,
        last_scanned_unix: Some(observed_at), observed_at_unix: observed_at,
        ..Default::default()
    });
    for neighbor in connections {
        galaxy.system_records.entry(neighbor.clone()).or_insert_with(|| SystemKnowledge { id: neighbor, ..Default::default() });
    }
    for poi in &poi_values {
        if let Some(rec) = poi_record_from_json(system_id, poi, observed_at, false) {
            galaxy.poi_records.insert(rec.id.clone(), rec);
        }
    }
    Some(galaxy)
}

pub fn project_get_map_galaxy(response: spacemolt_lib_rs::schema::GetMapResponse) -> Option<GalaxyData> {
    let observed_at = observation_unix();
    let mut galaxy = GalaxyData::default();
    for s in response.systems {
        let id = s.system_id.trim();
        if id.is_empty() { continue; }
        galaxy.system_records.insert(id.to_string(), SystemKnowledge {
            id: id.to_string(), name: Some(s.name),
            coordinates: Some((s.position.x, s.position.y)),
            connections: s.connections, connections_complete: true,
            empire: s.empire.filter(|v| !v.is_empty()),
            is_stronghold: s.is_stronghold.unwrap_or(false),
            stronghold_observed: s.is_stronghold.is_some(),
            poi_count: usize::try_from(s.poi_count).ok(),
            first_entered_unix: s.visited.then_some(observed_at),
            last_entered_unix: s.visited.then_some(observed_at),
            observed_at_unix: observed_at, ..Default::default()
        });
    }
    Some(galaxy)
}

pub fn project_get_poi_galaxy(response: spacemolt_lib_rs::schema::GetPoiResponse) -> Option<GalaxyData> {
    project_inspected_poi(&serde_json::to_value(&response).ok()?, response.wormhole_destination_id.as_deref())
}

pub(crate) fn project_get_poi_json(value: &Value) -> Option<GalaxyData> {
    let payload = value.get("result").unwrap_or(value);
    project_inspected_poi(payload, jstr(payload, "wormhole_destination_id"))
}

fn project_inspected_poi(payload: &Value, destination: Option<&str>) -> Option<GalaxyData> {
    let poi = payload.get("poi").unwrap_or(payload);
    let system_id = jstr(poi, "system_id").or_else(|| jstr(payload, "system_id"))?;
    let observed_at = observation_unix();
    let mut rec = poi_record_from_json(system_id, poi, observed_at, false)?;
    if rec.info.poi_type == "wormhole_entrance" {
        rec.wormhole_inspected_unix = Some(observed_at);
        rec.wormhole_destination_id = destination.map(str::trim).filter(|id| !id.is_empty() && *id != system_id).map(str::to_owned);
    }
    if let Some(base) = payload.get("base").filter(|b| b.is_object()) {
        if let Some(base_id) = jstr_ne(base, "id") {
            rec.info.has_base = true;
            rec.info.base_id = Some(base_id.to_string());
        }
        if let Some(base_name) = jstr_ne(base, "name") {
            rec.info.base_name = Some(base_name.to_string());
            if rec.info.name.trim().is_empty() || rec.info.name == rec.id { rec.info.name = base_name.to_string(); }
        }
    }
    rec.station_fuel = station_fuel_quote(payload, observed_at);
    rec.resources = resources_from_json(payload.get("resources").or_else(|| poi.get("resources")));
    rec.resources_complete = true;
    let mut galaxy = GalaxyData::default();
    galaxy.system_records.insert(system_id.to_string(), SystemKnowledge {
        id: system_id.to_string(), observed_at_unix: observed_at, ..Default::default()
    });
    galaxy.poi_records.insert(rec.id.clone(), rec);
    Some(galaxy)
}

/// Public pump quote from a `get_poi` payload. Prices and services are
/// top-level fields; the public reserve is the base's `fuel`. Faction bunker
/// fields are never read here.
fn station_fuel_quote(payload: &Value, observed_at: i64) -> Option<StationFuelQuote> {
    let base = payload.get("base").filter(|b| b.is_object())?;
    let base_id = jstr(base, "id").map(str::trim).filter(|id| !id.is_empty())?;
    let (price, tax_per_unit) = (ji64(payload, "fuel_price"), ji64(payload, "fuel_tax_per_unit"));
    let price_all_in = ji64(payload, "fuel_price_all_in").or(match (price, tax_per_unit) {
        (Some(p), Some(t)) => p.checked_add(t),
        (Some(p), None) => Some(p),
        _ => None,
    });
    let refuel_service = payload.get("services").and_then(Value::as_array)
        .is_some_and(|svcs| svcs.iter().any(|s| s.as_str() == Some("refuel")));
    Some(StationFuelQuote {
        base_id: base_id.to_string(), price, price_all_in, tax_per_unit,
        reserve: ji64(base, "fuel"), capacity: ji64(base, "max_fuel"),
        refuel_service, observed_at_unix: observed_at,
    })
}

pub fn project_survey_system_galaxy(response: spacemolt_lib_rs::schema::SurveySystemResponse) -> Option<GalaxyData> {
    let details = serde_json::to_value(response).ok()?;
    let system_id = jstr(&details, "system_id")?;
    let observed_at = observation_unix();
    let mut galaxy = GalaxyData::default();
    galaxy.system_records.insert(system_id.to_string(), SystemKnowledge {
        id: system_id.to_string(),
        name: jstr(&details, "system_name").map(str::to_string),
        last_surveyed_unix: Some(observed_at),
        bloom_status: jstr(&details, "bloom_status").map(str::to_string),
        bloom_intensity: details.get("bloom_intensity").and_then(Value::as_f64),
        faint_signatures: jarr(&details, "faint_signatures"),
        wildlife: jarr(&details, "wildlife"),
        survey_complete: true, observed_at_unix: observed_at, ..Default::default()
    });
    for key in ["deposits", "newly_revealed", "already_revealed"] {
        for poi in jarr(&details, key) {
            if let Some(mut rec) = poi_record_from_json(system_id, &poi, observed_at, false) {
                rec.resources = resources_from_json(poi.get("resources"));
                rec.resources_complete = poi.get("resources").is_some_and(Value::is_array);
                galaxy.poi_records.insert(rec.id.clone(), rec);
            }
        }
    }
    Some(galaxy)
}

pub(crate) fn observation_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

fn resources_from_json(resources: Option<&Value>) -> Vec<PoiResourceData> {
    resources.and_then(Value::as_array).into_iter().flatten().filter_map(|r| {
        Some(PoiResourceData {
            resource_id: jstr(r, "resource_id").or_else(|| jstr(r, "item_id"))?.to_string(),
            name: jstr(r, "name").or_else(|| jstr(r, "item_name")).unwrap_or_default().to_string(),
            richness_text: jstr(r, "richness").unwrap_or_default().to_string(),
            richness: ji64(r, "richness"),
            remaining: ji64(r, "remaining"),
            remaining_display: jstr(r, "remaining_display").unwrap_or_default().to_string(),
        })
    }).collect()
}

fn poi_record_from_json(system_id: &str, poi: &Value, observed_at: i64, visited: bool) -> Option<PoiKnowledge> {
    let id = jstr(poi, "id")?.trim();
    if id.is_empty() { return None; }
    let pos = poi.get("position");
    let base_id = jstr(poi, "base_id").filter(|v| !v.is_empty()).map(str::to_string);
    let info = PoiInfoData {
        id: id.to_string(), system_id: system_id.to_string(),
        name: jstr(poi, "name").unwrap_or(id).to_string(),
        poi_type: jstr(poi, "type").unwrap_or_default().to_string(),
        class_name: jstr(poi, "class").unwrap_or_default().to_string(),
        description: jstr(poi, "description").unwrap_or_default().to_string(),
        hidden: jbool(poi, "hidden").unwrap_or(false),
        x: pos.and_then(|p| p.get("x")).and_then(Value::as_f64),
        y: pos.and_then(|p| p.get("y")).and_then(Value::as_f64),
        has_base: jbool(poi, "has_base").unwrap_or(base_id.is_some()),
        base_id, base_name: jstr(poi, "base_name").map(str::to_string),
        online: ji64(poi, "online"), fuel_reserve: ji64(poi, "fuel_reserve"),
        fuel_capacity: ji64(poi, "fuel_capacity"), fuel_price: ji64(poi, "fuel_price"),
        faction_fuel_reserve: ji64(poi, "faction_fuel_reserve"),
        faction_fuel_capacity: ji64(poi, "faction_fuel_capacity"),
    };
    Some(PoiKnowledge {
        id: id.to_string(), system_id: system_id.to_string(), info, info_complete: true,
        resources: resources_from_json(poi.get("resources")),
        first_discovered_unix: Some(observed_at), last_observed_unix: Some(observed_at),
        first_visited_unix: visited.then_some(observed_at), last_visited_unix: visited.then_some(observed_at),
        ..Default::default()
    })
}

fn project_current_location_into_galaxy(state: &mut ProjectedState) {
    let Some(system_id) = state.bot.location.system_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) else { return };
    let observed_at = observation_unix();
    let min_opt = |cur: Option<i64>| Some(cur.unwrap_or(observed_at).min(observed_at));
    let max_opt = |cur: Option<i64>| Some(cur.unwrap_or(observed_at).max(observed_at));
    let mut galaxy = state.world.galaxy.as_ref().clone();
    let sys = galaxy.system_records.entry(system_id.to_string()).or_default();
    if sys.id.is_empty() { sys.id = system_id.to_string(); }
    sys.first_entered_unix = min_opt(sys.first_entered_unix);
    sys.last_entered_unix = max_opt(sys.last_entered_unix);
    sys.observed_at_unix = sys.observed_at_unix.max(observed_at);
    if !state.bot.location.in_transit.unwrap_or(false) {
        observe_gates(&mut galaxy, system_id, state.bot.location.connections.iter().map(String::as_str));
        if let Some(poi_id) = state.bot.location.poi_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let poi = galaxy.poi_records.entry(poi_id.to_string()).or_default();
            if poi.id.is_empty() {
                poi.id = poi_id.to_string(); poi.system_id = system_id.to_string();
                poi.info.id = poi_id.to_string(); poi.info.system_id = system_id.to_string();
            }
            if !state.bot.location.resources.is_empty() {
                poi.resources = state.bot.location.resources.iter().map(|r| PoiResourceData {
                    resource_id: r.item_id.clone(),
                    name: r.item_name.clone(),
                    richness: Some(r.richness),
                    remaining: Some(r.remaining),
                    ..Default::default()
                }).collect();
            }
            poi.first_discovered_unix = min_opt(poi.first_discovered_unix);
            poi.last_observed_unix = max_opt(poi.last_observed_unix);
            poi.first_visited_unix = min_opt(poi.first_visited_unix);
            poi.last_visited_unix = max_opt(poi.last_visited_unix);
            if let Some(base_id) = state.bot.location.docked_at.as_deref().filter(|v| !v.is_empty()) {
                poi.info.has_base = true;
                poi.info.base_id = Some(base_id.to_string());
                if poi.info.poi_type.is_empty() { poi.info.poi_type = "station".to_string(); }
            }
        }
    }
    galaxy.invalidate_routes();
    state.world.galaxy = Arc::new(galaxy);
}

pub fn project_aboard_passengers(state: &mut ProjectedState, response: spacemolt_lib_rs::commands::ListPassengersResponse) {
    state.bot.passengers.aboard_count = Some(response.count);
    let fmt = |b: &spacemolt_lib_rs::schema::BerthCount| {
        let raw = format!("{}/{}", b.total.saturating_sub(b.free), b.total);
        let parsed: PassengerBerthView = raw.parse().unwrap_or_default();
        (raw, parsed)
    };
    if let Some(b) = &response.berths {
        let p = &mut state.bot.passengers;
        (p.economy_berths_raw, p.economy_berths) = fmt(&b.economy);
        (p.business_berths_raw, p.business_berths) = fmt(&b.business);
        (p.first_berths_raw, p.first_berths) = fmt(&b.first);
    }
    state.bot.passengers.aboard = Arc::new(response.passengers);
}

pub fn project_station_passengers(state: &mut ProjectedState, response: spacemolt_lib_rs::commands::StationPassengersResponse) {
    state.world.passengers.station = response.station;
    state.world.passengers.waiting_count = Some(response.count);
    state.world.passengers.waiting = Arc::new(response.waiting);
}

pub fn project_faction_garages(response: spacemolt_lib_rs::commands::FactionGaragesResponse) -> FactionGarageInfo {
    let mut capacity = 0i64;
    let mut ships = Vec::new();
    for st in response.stations {
        capacity = capacity.saturating_add(st.capacity);
        let (base_name, system_name) = (st.base_name.unwrap_or_default(), st.system_name.unwrap_or_default());
        for ship in st.ships {
            ships.push(FactionGarageShipObservation {
                base_id: st.base_id.clone(), base_name: base_name.clone(), system_name: system_name.clone(), ship,
            });
        }
    }
    ships.sort_by(|a, b| {
        (&a.base_id, &a.ship.class_name, &a.ship.class_id, &a.ship.ship_id)
            .cmp(&(&b.base_id, &b.ship.class_name, &b.ship.class_id, &b.ship.ship_id))
    });
    FactionGarageInfo { used: Some(response.total_ships), capacity: Some(capacity), ships: Arc::new(ships) }
}

pub fn project_market_book_from_client(state: &mut ProjectedState, book: &spacemolt_lib_rs::state::MarketBook) {
    if book.base_id.trim().is_empty() { return; }
    let station = project_station_book(book);
    let station_key = state.bot.location.poi_id.clone().unwrap_or_else(|| book.base_id.clone());
    let mut market = state.world.market.as_ref().clone();
    Arc::make_mut(&mut market.station_markets).insert(station_key, Arc::new(station.clone()));
    if state.market_base_id.as_deref() == Some(book.base_id.as_str()) {
        market.buy_orders = station.buy_orders;
        market.sell_orders = station.sell_orders;
    }
    state.world.market = Arc::new(market);
}

pub(crate) fn project_station_book(book: &spacemolt_lib_rs::state::MarketBook) -> StationMarketData {
    let mut station = StationMarketData {
        observed_at_unix: Some(chrono::Utc::now().timestamp()),
        current_tick: Some(book.tick), ..Default::default()
    };
    for item in book.items.values() { project_market_item(&mut station, item); }
    station
}

fn project_market_item(station: &mut StationMarketData, item: &spacemolt_lib_rs::state::MarketItem) {
    use spacemolt_lib_rs::state::MarketItem;
    macro_rules! conv {
        ($orders:expr) => {
            $orders.iter().map(|o| MarketOrder {
                price_each: o.price_each, quantity: o.quantity, source: o.source.clone(), my_quantity: None,
            }).collect::<Vec<_>>()
        };
    }
    let (id, buy, sell) = match item {
        MarketItem::Snapshot(i) => (&i.item_id, conv!(i.buy_orders), conv!(i.sell_orders)),
        MarketItem::Update(i) => (&i.item_id, conv!(i.buy_orders), conv!(i.sell_orders)),
    };
    if !buy.is_empty() { station.buy_orders.insert(id.clone(), buy); }
    if !sell.is_empty() { station.sell_orders.insert(id.clone(), sell); }
}

pub fn project_observation_view_from_client(state: &mut ProjectedState, view: &spacemolt_lib_rs::state::ObservationView) {
    if let Some(poi_id) = view.poi_id.as_deref().filter(|v| !v.trim().is_empty()) {
        state.bot.location.poi_id = Some(poi_id.to_string());
    }
    state.bot.observation_nearby = Arc::new(view.nearby.clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use spacemolt_lib_rs::state::{MarketBook, ObservationView, StateCache};

    fn seed_project(v: Value) -> ProjectedState {
        let mut c = StateCache::default();
        c.seed(&v);
        project_account_state(&c)
    }

    fn query_fixture(action: &str, text: &str) -> ExecutedSpacemoltCommand {
        ExecutedSpacemoltCommand {
            tool: "spacemolt".into(), action: action.into(),
            result: spacemolt_lib_rs::CommandResult::Query(spacemolt_lib_rs::protocol::QueryResult {
                result: Value::Null, structured_content: Some(serde_json::from_str(text).expect("fixture")),
            }),
        }
    }

    #[test]
    fn projects_core_status_from_account_sections() {
        let state = seed_project(json!({
            "player": { "id": "player_1", "username": "Scout", "credits": 1234, "home_base": "earth_station" },
            "ship": { "id": "ship_1", "fuel": 80, "max_fuel": 100, "cargo_used": 4, "cargo_capacity": 20 },
            "location": {
                "system_id": "sol", "poi_id": "earth_station", "docked_at": "earth_station", "poi_type": "station",
                "resources": [
                    {"item_id": "iron_ore", "item_name": "Iron Ore", "richness": 100, "remaining": 50},
                    {"item_id": "copper_ore", "item_name": "Copper Ore", "richness": 100, "remaining": 50}
                ]
            },
            "cargo": [{ "item_id": "iron_ore", "quantity": 7 }]
        }));
        assert_eq!((state.bot.player.username.as_deref(), state.bot.player.id.as_deref(), state.bot.player.credits), (Some("Scout"), Some("player_1"), Some(1234)));
        assert_eq!((state.bot.location.system_id.as_deref(), state.bot.location.poi_id.as_deref()), (Some("sol"), Some("earth_station")));
        assert!(state.bot.location.docked_at.is_some());
        assert_eq!((state.bot.fuel, state.bot.max_fuel, state.bot.cargo.get("iron_ore")), (80, 100, Some(&7)));
        let poi = state.world.galaxy.poi_records.get("earth_station").expect("location POI");
        assert_eq!((poi.system_id.as_str(), poi.info.base_id.as_deref(), poi.info.poi_type.as_str()), ("sol", Some("earth_station"), "station"));
        assert_eq!(poi.resources.iter().map(|r| r.resource_id.as_str()).collect::<Vec<_>>(), ["iron_ore", "copper_ore"]);
    }

    #[test]
    fn projects_skills_and_modules_as_generated_types() {
        let state = seed_project(json!({
            "player": { "id": "player_1", "username": "Scout" },
            "skills": { "mining": { "name": "Mining", "level": 4, "xp": 120, "next_level_xp": 200 } },
            "modules": [{ "module_id": "mod_1", "type_id": "afterburner" }]
        }));
        assert_eq!(state.bot.skills.get("mining").and_then(|s| s.level), Some(4));
        assert_eq!(state.bot.modules.len(), 1);
        assert_eq!(state.bot.modules[0].module_id.as_deref(), Some("mod_1"));
        assert_eq!(state.bot.installed_modules.as_ref(), &["afterburner"]);
    }

    #[test]
    fn projects_aboard_and_waiting_passengers() {
        let mut state = ProjectedState::default();
        project_aboard_passengers(&mut state, serde_json::from_value(json!({
            "count": 1,
            "berths": { "economy": { "free": 3, "total": 4 }, "business": { "free": 2, "total": 2 }, "first": { "free": 1, "total": 1 } },
            "passengers": [{ "base_fare": 120, "bio": "Explorer", "citizen_id": "citizen_1", "class": "economy",
                "destination": "mars_station", "destination_name": "Mars Station", "destination_system": "sol",
                "name": "Ada", "speed_bonus": 20, "ticks_remaining": 30 }]
        })).unwrap());
        project_station_passengers(&mut state, serde_json::from_value(json!({
            "count": 1, "demand_level": "normal", "fare_surge": 1.0, "market_conditions": "Stable", "station": "earth_station",
            "waiting": [{ "bio": "Engineer", "citizen_id": "citizen_2", "citizenship": "core", "class": "business",
                "destination": "mars_station", "destination_name": "Mars Station", "destination_system": "sol",
                "destination_access_denied": true, "estimated_fare": 240, "name": "Grace" }]
        })).unwrap());
        assert_eq!((state.bot.passengers.aboard_count, state.bot.passengers.economy_berths.current, state.bot.passengers.economy_berths.max, state.bot.passengers.business_berths.max), (Some(1), 1, 4, 2));
        assert_eq!((state.bot.passengers.aboard[0].name.as_str(), state.world.passengers.station.as_str(), state.world.passengers.waiting_count), ("Ada", "earth_station", Some(1)));
        assert_eq!((state.world.passengers.waiting[0].estimated_fare, state.world.passengers.waiting[0].destination_access_denied), (Some(240), Some(true)));
    }

    #[test]
    fn successful_empty_passenger_responses_clear_stale_rows() {
        let mut state = ProjectedState::default();
        state.bot.passengers.aboard = Arc::new(vec![serde_json::from_value(json!({
            "base_fare": 0, "bio": "", "citizen_id": "stale-aboard", "class": "economy", "destination": "", "destination_name": "", "name": "stale aboard", "ticks_remaining": 0
        })).unwrap()]);
        state.world.passengers.waiting = Arc::new(vec![serde_json::from_value(json!({
            "bio": "", "citizen_id": "stale-waiting", "citizenship": "", "class": "economy", "destination": "", "destination_name": "", "name": "stale waiting"
        })).unwrap()]);
        project_aboard_passengers(&mut state, serde_json::from_value(json!({
            "count": 0, "berths": { "economy": { "free": 2, "total": 2 }, "business": { "free": 0, "total": 0 }, "first": { "free": 0, "total": 0 } }, "passengers": []
        })).unwrap());
        project_station_passengers(&mut state, serde_json::from_value(json!({
            "count": 0, "demand_level": "low", "fare_surge": 0.8, "market_conditions": "Well served", "station": "earth_station", "waiting": []
        })).unwrap());
        assert!(state.bot.passengers.aboard.is_empty() && state.world.passengers.waiting.is_empty());
        assert_eq!((state.bot.passengers.aboard_count, state.world.passengers.waiting_count), (Some(0), Some(0)));
    }

    #[test]
    fn treats_zero_cargo_used_as_empty_cargo() {
        let state = seed_project(json!({ "ship": { "cargo_used": 0, "cargo_capacity": 20 }, "cargo": [{ "item_id": "iron_ore", "quantity": 7 }] }));
        assert!(state.bot.cargo.is_empty());
    }

    #[test]
    fn projects_faction_identity_from_player_section() {
        let state = seed_project(json!({ "player": { "id": "player_1", "username": "Scout", "faction_id": "fac_traders", "clan_tag": "TRD" } }));
        assert_eq!((state.bot.player.faction_id.as_deref(), state.bot.player.clan_tag.as_deref()), (Some("fac_traders"), Some("TRD")));
    }

    #[test]
    fn projects_market_book_from_client_market_cache_shape() {
        let mut state = ProjectedState {
            bot: BotState {
                location: spacemolt_lib_rs::schema::V2GameStateLocation {
                    poi_id: Some("earth_station_poi".into()), docked_at: Some("docked".into()), ..Default::default()
                },
                ..Default::default()
            },
            market_base_id: Some("earth_station".into()), ..Default::default()
        };
        project_market_book_from_client(&mut state, &MarketBook {
            base_id: "earth_station".into(), base_name: None, tick: 42,
            items: HashMap::from([("iron_ore".into(), spacemolt_lib_rs::state::MarketItem::Snapshot(
                serde_json::from_value(json!({ "item_id": "iron_ore", "buy_orders": [{ "price_each": 8, "quantity": 10 }], "sell_orders": [{ "price_each": 12, "quantity": 4 }] })).unwrap(),
            ))]),
        });
        assert!(state.world.market.station_markets.contains_key("earth_station_poi"));
        assert!(state.world.market.buy_orders.contains_key("iron_ore") && state.world.market.sell_orders.contains_key("iron_ore"));
    }

    #[test]
    fn projects_observation_presence_into_nearby_state() {
        let mut state = ProjectedState::default();
        project_observation_view_from_client(&mut state, &ObservationView {
            poi_id: Some("earth_station".into()), system_id: Some("sol".into()), tick: 42,
            nearby: HashMap::from([("player_2".into(), serde_json::from_value(json!({ "player_id": "player_2", "username": "Neighbor", "in_combat": false })).unwrap())]),
            ..Default::default()
        });
        assert_eq!(state.bot.location.poi_id.as_deref(), Some("earth_station"));
        assert!(serde_json::to_string(state.bot.observation_nearby.as_ref()).unwrap().contains("Neighbor"));
    }

    #[test]
    fn projects_every_get_system_poi_into_durable_galaxy_knowledge() {
        let galaxy = project_get_system_json(&json!({
            "action": "get_system",
            "system": {
                "id": "alpha", "name": "Alpha Centauri", "empire": "solarian",
                "connections": [{ "system_id": "sol", "name": "Sol", "distance": 1 }],
                "pois": [
                    { "id": "alpha_star", "name": "Alpha Centauri A", "type": "star", "position": { "x": 10.0, "y": 20.0 }, "has_base": false, "online": 0, "fuel_reserve": 0 },
                    { "id": "alpha_prime", "name": "Alpha Prime", "type": "planet", "position": { "x": 30.0, "y": 40.0 }, "has_base": false, "online": 2, "fuel_reserve": 0 },
                    { "id": "alpha_station", "name": "Centauri Station", "type": "station", "position": { "x": 50.0, "y": 60.0 }, "has_base": true, "base_id": "base_alpha", "base_name": "Centauri Base", "online": 4, "fuel_reserve": 100 }
                ]
            }
        })).expect("get_system galaxy projection");
        assert_eq!(galaxy.poi_records.len(), 3);
        let planet = &galaxy.poi_records["alpha_prime"];
        assert_eq!((planet.system_id.as_str(), planet.info.name.as_str(), planet.info.poi_type.as_str(), planet.info.x, planet.info.y), ("alpha", "Alpha Prime", "planet", Some(30.0), Some(40.0)));
        assert_eq!(galaxy.poi_records.values().filter(|p| p.system_id == "alpha" && p.info.poi_type == "station").count(), 1);
        assert_eq!(galaxy.poi_id_for_base("base_alpha"), Some("alpha_station"));
    }

    #[test]
    fn station_get_poi_records_public_pump_quote_without_faction_bunker() {
        let typed = project_executed_command(&query_fixture("get_poi", include_str!("../testdata/observations/get_poi_station.json"))).unwrap();
        let q = typed[0].world.galaxy.poi_records["port_poi"].station_fuel.as_ref().expect("pump quote");
        assert_eq!((q.base_id.as_str(), q.price, q.price_all_in, q.tax_per_unit, q.reserve, q.capacity, q.refuel_service), ("port_base", Some(5), Some(6), Some(1), Some(800), Some(1000), true));
        assert!(q.observed_at_unix > 0);

        let raw: Value = serde_json::from_str(include_str!("../testdata/observations/get_poi_station.json")).unwrap();
        let wrapped = project_get_poi_json(&json!({ "result": raw })).unwrap();
        assert_eq!(wrapped.poi_records["port_poi"].station_fuel.as_ref().map(|q| (q.price_all_in, q.reserve)), Some((Some(6), Some(800))));

        let mut partial = raw.clone();
        partial.as_object_mut().unwrap().remove("fuel_price_all_in");
        partial["services"] = json!(["market"]);
        let q = project_get_poi_json(&partial).unwrap().poi_records["port_poi"].station_fuel.clone().unwrap();
        assert_eq!((q.price_all_in, q.refuel_service), (Some(6), false));

        let belt = project_executed_command(&query_fixture("get_poi", include_str!("../testdata/observations/get_poi.json"))).unwrap();
        assert!(belt[0].world.galaxy.poi_records["belt_1"].station_fuel.is_none());
    }

    #[test]
    fn golden_query_and_mutation_fixtures_reach_canonical_records() {
        let map = project_executed_command(&query_fixture("get_map", include_str!("../testdata/observations/get_map.json"))).unwrap();
        assert_eq!(map[0].world.galaxy.system_records["sol"].name.as_deref(), Some("Sol"));
        let sys = project_executed_command(&query_fixture("get_system", include_str!("../testdata/observations/get_system.json"))).unwrap();
        assert_eq!((sys[0].world.galaxy.poi_records.len(), sys[0].world.galaxy.poi_records["earth"].info.name.as_str()), (5, "Earth Station"));
        let poi = project_executed_command(&query_fixture("get_poi", include_str!("../testdata/observations/get_poi.json"))).unwrap();
        assert_eq!(poi[0].world.galaxy.poi_records["belt_1"].resources[0].resource_id, "iron_ore");

        let station = project_get_poi_json(&json!({
            "poi": { "id": "9d742eadce7c211220fa20ba10093462", "name": "", "system_id": "blackthorn", "type": "station", "description": "", "position": { "x": 1.0, "y": 2.0 } },
            "base": { "id": "566fbb2d3a304fa2d846147aed2aec0c", "name": "Blackthorn Exchange" }
        })).unwrap();
        let st = &station.poi_records["9d742eadce7c211220fa20ba10093462"];
        assert_eq!((st.info.name.as_str(), st.info.base_name.as_deref(), st.info.base_id.as_deref()),
            ("Blackthorn Exchange", Some("Blackthorn Exchange"), Some("566fbb2d3a304fa2d846147aed2aec0c")));

        let details: Value = serde_json::from_str(include_str!("../testdata/observations/survey_system.json")).unwrap();
        let survey = project_executed_command(&ExecutedSpacemoltCommand {
            tool: "spacemolt".into(), action: "survey_system".into(),
            result: spacemolt_lib_rs::CommandResult::Mutation(spacemolt_lib_rs::protocol::MutationResult {
                command: "survey_system".into(), tick: 1, delta: json!({"details": details}), auto_docked: false, auto_undocked: false,
            }),
        }).unwrap();
        let g = survey[0].world.galaxy.as_ref();
        assert_eq!((g.poi_records["chart"].resources[0].resource_id.as_str(), g.poi_records["deep"].resources[0].resource_id.as_str(), g.poi_records["belt_1"].resources[0].resource_id.as_str()), ("copper_ore", "iridium", "iron_ore"));
        assert_eq!((g.system_records["sol"].bloom_status.as_deref(), g.system_records["sol"].faint_signatures.len(), g.system_records["sol"].wildlife.len()), (Some("active"), 1, 1));
    }

    #[test]
    fn golden_status_and_subscription_updates_share_location_projection() {
        for fixture in [include_str!("../testdata/observations/status.json"), include_str!("../testdata/observations/subscription.json")] {
            let obs = project_location_update(&serde_json::from_str(fixture).unwrap(), 100).unwrap();
            assert_eq!((obs.status_system.as_deref(), obs.world.galaxy.poi_records["earth"].first_visited_unix), (Some("sol"), Some(100)));
        }
    }

    #[test]
    fn account_resources_match_the_wire_observation() {
        let mut cache = spacemolt_lib_rs::state::StateCache::default();
        let resources = json!([{"item_id":"ore","item_name":"Ore","richness":7,"remaining":0}]);
        cache.seed(&json!({"location":{"system_id":"s","poi_id":"p","resources":resources}}));
        let projected = project_account_state(&cache);
        assert_eq!(projected.world.galaxy.poi_records["p"].resources, resources_from_json(Some(&resources)));
    }

    #[test]
    fn status_and_subscription_gates_are_directed_partial_observations() {
        let mut projected = ProjectedState::default();
        projected.bot.location.system_id = Some("source".into());
        projected.bot.location.connections = vec!["next".into(), "source".into(), "next".into()];
        project_current_location_into_galaxy(&mut projected);
        let mut loc = json!({"system_id":"source","connections":["next"]});
        let obs = project_location_update(&loc, 100).unwrap();
        for g in [&projected.world.galaxy, &obs.world.galaxy] {
            assert_eq!(g.system_records["source"].connections, ["next"]);
            assert!(!g.system_records["source"].connections_complete);
            assert_eq!(g.hop_distance("source", "next"), Some(1));
            assert_eq!(g.hop_distance("next", "source"), None);
        }
        loc["in_transit"] = json!(true);
        assert!(project_location_update(&loc, 101).unwrap().world.galaxy.system_records["source"].connections.is_empty());
    }

    #[test]
    fn location_updates_project_resources_into_the_canonical_poi() {
        let obs = project_location_update(&json!({
            "location": { "system_id": "sol", "poi_id": "belt_1", "in_transit": false,
                "resources": [{"resource_id": "iron_ore", "name": "Iron Ore", "richness": 8}, {"resource_id": "copper_ore", "name": "Copper Ore"}] }
        }), 100).unwrap();
        let res = &obs.world.galaxy.poi_records["belt_1"].resources;
        assert_eq!(res.iter().map(|r| r.resource_id.as_str()).collect::<Vec<_>>(), ["iron_ore", "copper_ore"]);
    }
}
