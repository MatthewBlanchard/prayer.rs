use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use prayer_runtime::economy::{
    ArbitradePackage, ArbitradePackageMember, ArbitrageDeal, EconomyReadState, LogisticsItem,
    LogisticsPackage, PassengerBerthUsage, PassengerFareDeal,
};
use prayer_runtime::engine::{
    ActiveCommissionInfo, AgentSightingData, CatalogData, FactionGarageShipObservation, GalaxyData,
    MarketData, PoiInfoData, PoiResourceData, SpaceLootInfo,
};
use prayer_runtime::read_context::WorldReadState;
use prayer_state::{BotState, FactionGarageInfo, SalvageData, StationMarketData, WildlifeCreatureData, WildlifePoiSnapshotData};
use serde_json::Value;

use crate::{
    RuntimeArbitradePackageDto, RuntimeArbitradePackageMemberDto, RuntimeArbitrageAcquireFromDto,
    RuntimeArbitrageDealDto, RuntimeArbitrageDisposeToDto, RuntimeCatalogueDto,
    RuntimeCommanderGalaxyStateDto, RuntimeFactionGarageDto, RuntimeFactionGarageShipProjectionDto,
    RuntimeGalaxyCatalogDto, RuntimeGalaxyKnownPoiInfoDto, RuntimeGalaxyMapSnapshotDto,
    RuntimeGalaxyMarketDto, RuntimeGalaxyPoiInfoDto, RuntimeGalaxyResourcesDto,
    RuntimeGalaxySystemInfoDto, RuntimeGalaxyWildlifeDto, RuntimeGameChatMessageDto,
    RuntimeGameNotificationDto, RuntimeItemQuantityProjectionDto, RuntimeLocationDto,
    RuntimeLogisticsEndpointDto, RuntimeLogisticsItemDto, RuntimeLogisticsPackageDto,
    RuntimeMarketQueryOrderProjectionDto, RuntimeMarketQueryRequest, RuntimeMarketQueryResponse,
    RuntimeMarketStateDto, RuntimeOwnedShipProjectionDto, RuntimePassengerBerthUsageDto,
    RuntimePassengerBerthViewDto, RuntimePassengerFareDealDto, RuntimePassengerStateDto,
    RuntimePlayerShipProjectionDto, RuntimePoiInfoDto, RuntimePoiResourceInfoDto,
    RuntimeResourceDestinationPoiDto, RuntimeResourceSourcePoiDto, RuntimeResourceSourcesResponse,
    RuntimeSalvageStateDto, RuntimeShipyardListingEntryDto, RuntimeShipyardShowroomEntryDto,
    RuntimeSpaceLootInfoDto, RuntimeStationContextDto, RuntimeStationFuelDto,
    RuntimeWildlifeCreatureDto, RuntimeWildlifePoiDto, RuntimeWildlifeSpeciesDto,
    RuntimeWildlifeSystemDto, SdkError, SocialBotDto, SocialResponse,
};

macro_rules! map_fields {
    ($dst:ident, $src:expr, move: [$($m:ident),* $(,)?], clone: [$($c:ident),* $(,)?] $(, $($k:ident : $v:expr),* $(,)?)?) => {
        $dst { $($m: $src.$m,)* $($c: $src.$c.clone(),)* $($($k: $v,)*)? }
    };
}

pub fn map_shared_runtime_world_state(
    catalog: &CatalogData,
    galaxy: &GalaxyData,
    wildlife_by_poi: &HashMap<String, WildlifePoiSnapshotData>,
) -> Result<RuntimeCommanderGalaxyStateDto, SdkError> {
    Ok(RuntimeCommanderGalaxyStateDto {
        map: map_shared_galaxy_map(galaxy)?,
        catalog: map_galaxy_catalog(catalog),
        resources: map_galaxy_resources(galaxy, None, &HashMap::new())?,
        wildlife: map_shared_galaxy_wildlife(wildlife_by_poi),
        updated_at_utc: Utc::now(),
    })
}

pub fn map_commander_session_state(actor: &BotState, world: &WorldReadState) -> Result<Value, SdkError> {
    let system = required_non_empty_state_field("system", projection_system_id_actor(actor))?;
    let current_poi_id = required_non_empty_state_field("current_poi", projection_poi_id_actor(actor))?;
    let home_base = actor.player.home_base.clone().unwrap_or_default();
    let home_poi = actor.player.home_poi.clone().unwrap_or_else(|| home_base.clone());
    let ship = map_player_ship_actor(actor)?;
    let current_poi = map_poi_info_scoped(actor, &world.galaxy, &current_poi_id, &system).unwrap_or_else(|| {
        RuntimePoiInfoDto {
            id: current_poi_id.clone(), system_id: system.clone(), name: current_poi_id.clone(),
            r#type: effective_poi_type_actor(actor, &world.galaxy, &current_poi_id).unwrap_or_default().to_string(),
            class_name: String::new(), description: String::new(), hidden: false,
            x: None, y: None, has_base: false, base_id: None, base_name: None, online: 0,
            fuel_reserve: None, fuel_capacity: None, fuel_price: None,
            faction_fuel_reserve: None, faction_fuel_capacity: None,
            resources: map_poi_resources_from_galaxy(&world.galaxy, &current_poi_id),
        }
    });
    let station_market = actor.location.poi_id.as_deref()
        .and_then(|poi| world.market.station_markets.get(poi))
        .or_else(|| world.nearest_station.as_deref().and_then(|s| world.market.station_markets.get(s)));
    let current_market = map_focused_current_market(actor, world, station_market);
    let mut value = serde_json::Map::new();
    macro_rules! put {
        ($($k:literal => $e:expr),* $(,)?) => {
            $(value.insert($k.to_string(), serde_json::to_value($e)
                .map_err(|err| SdkError::InvalidRuntimeState(format!("serialize commander session field {}: {err}", $k)))?);)*
        };
    }
    let p = &actor.player;
    let loc = &actor.location;
    put!(
        "system" => system, "currentPoi" => current_poi.clone(), "pois" => vec![current_poi],
        "systems" => Vec::<String>::new(), "storageByPoi" => world.storage.as_ref(),
        "factionStorage" => world.faction_storage.as_deref(),
        "economyDeals" => Vec::<RuntimeArbitrageDealDto>::new(),
        "ownBuyOrders" => actor.own_buy_orders.as_ref(), "ownSellOrders" => actor.own_sell_orders.as_ref(),
        "craftingQueue" => actor.crafting_queue.as_ref(), "ship" => ship, "cargo" => actor.cargo.as_ref(),
        "credits" => p.credits.unwrap_or_default(), "docked" => loc.docked_at.is_some(),
        "homeBase" => home_base, "homePoi" => home_poi,
        "inTransit" => loc.in_transit.unwrap_or(false), "transitType" => &loc.transit_type,
        "transitDestSystem" => &loc.transit_dest_system_id, "transitDestPoi" => &loc.transit_dest_poi_id,
        "location" => map_location_scoped(actor, world),
        "username" => p.username.as_deref().unwrap_or_default(), "playerId" => &p.id,
        "empire" => p.empire.as_deref().unwrap_or_default(), "clanTag" => &p.clan_tag,
        "statusMessage" => &p.status_message, "primaryColor" => &p.primary_color,
        "secondaryColor" => &p.secondary_color, "isCloaked" => p.is_cloaked,
        "towingWreckId" => &p.towing_wreck_id, "salvage" => map_salvage_value(&world.salvage),
        "standings" => &p.standings, "playerStats" => &p.stats,
        "factionId" => p.faction_id.as_deref().unwrap_or_default(),
        "factionRank" => p.faction_rank.as_deref().unwrap_or_default(),
        "skills" => actor.skills.as_ref(), "modules" => actor.modules.as_ref(),
        "shipyardShowroom" => map_shipyard_showroom(&world.catalog),
        "shipyardListings" => Vec::<RuntimeShipyardListingEntryDto>::new(),
        "shipCatalogue" => empty_runtime_catalogue(),
        "ownedShips" => map_actor_owned_ships(actor),
        "factionGarage" => map_faction_garage_value(&world.faction_garage),
        "passengers" => map_scoped_passengers(actor, world),
        "availableRecipes" => Vec::<spacemolt_lib_rs::schema::CatalogDumpItemsItem>::new(),
        "activeMissions" => map_actor_active_missions(actor),
        "availableMissions" => map_actor_available_missions(actor),
        "notifications" => Vec::<RuntimeGameNotificationDto>::new(),
        "chatMessages" => Vec::<RuntimeGameChatMessageDto>::new(),
        "currentMarket" => current_market.clone(),
        "station" => map_commander_station_context(actor, &world.catalog, current_market),
    );
    Ok(Value::Object(value))
}

fn empty_runtime_catalogue() -> RuntimeCatalogueDto {
    RuntimeCatalogueDto {
        r#type: String::new(), category: None, id: None, page: None, page_size: None,
        total_pages: None, total_items: None, total: None, message: String::new(),
        items: Vec::new(), entries: Vec::new(), ships: Vec::new(),
    }
}

fn transit_fallback<'a>(state: &'a BotState, dest: Option<&'a str>) -> Option<&'a str> {
    state.location.in_transit.unwrap_or(false).then_some(dest?).map(str::trim).filter(|v| !v.is_empty())
}

fn projection_system_id_actor(state: &BotState) -> Option<&str> {
    state.effective_system_id().or_else(|| transit_fallback(state, state.location.transit_dest_system_id.as_deref()))
}

fn projection_poi_id_actor(state: &BotState) -> Option<&str> {
    state.effective_poi_id().or_else(|| transit_fallback(state, state.location.transit_dest_poi_id.as_deref()))
}

fn effective_poi_type_actor<'a>(actor: &'a BotState, galaxy: &'a GalaxyData, poi_id: &str) -> Option<&'a str> {
    galaxy.poi_records.get(poi_id).map(|p| p.info.poi_type.as_str()).or_else(|| {
        let (system, current) = (actor.effective_system_id()?, actor.effective_poi_id()?);
        (actor.location.docked_at.is_none() && poi_id == current && current == system).then_some("space")
    })
}

fn poi_trimmed_name(galaxy: &GalaxyData, poi_id: &str) -> Option<String> {
    galaxy.poi_records.get(poi_id)
        .map(|p| p.info.name.trim())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

fn non_empty_or(value: &str, fallback: &str) -> String {
    if value.is_empty() { fallback.to_string() } else { value.to_string() }
}

fn hop_i32(galaxy: &GalaxyData, from: Option<&str>, to: &str) -> Option<i32> {
    from.and_then(|c| galaxy.hop_distance(c, to)).and_then(|d| i32::try_from(d).ok())
}

fn map_poi_resource(r: &PoiResourceData) -> RuntimePoiResourceInfoDto {
    map_fields!(RuntimePoiResourceInfoDto, r, move: [richness, remaining], clone: [resource_id, name, richness_text, remaining_display])
}

fn map_poi_resources_from_galaxy(galaxy: &GalaxyData, poi_id: &str) -> Vec<RuntimePoiResourceInfoDto> {
    galaxy.poi_records.get(poi_id).into_iter().flat_map(|p| &p.resources).map(map_poi_resource).collect()
}

fn map_poi_info_scoped(actor: &BotState, galaxy: &GalaxyData, poi_id: &str, fallback_system: &str) -> Option<RuntimePoiInfoDto> {
    let info = &galaxy.poi_records.get(poi_id)?.info;
    let base_id = info.base_id.clone();
    Some(map_fields!(
        RuntimePoiInfoDto, info,
        move: [hidden, x, y, fuel_reserve, fuel_capacity, fuel_price, faction_fuel_reserve, faction_fuel_capacity],
        clone: [class_name, description],
        id: poi_id.to_string(),
        system_id: non_empty_or(&info.system_id, fallback_system),
        name: non_empty_or(&info.name, poi_id),
        r#type: if info.poi_type.is_empty() {
            effective_poi_type_actor(actor, galaxy, poi_id).unwrap_or_default().to_string()
        } else { info.poi_type.clone() },
        has_base: info.has_base || base_id.is_some(),
        base_id: base_id.clone(),
        base_name: info.base_name.clone().or(base_id),
        online: info.online.unwrap_or(0),
        resources: map_poi_resources_from_galaxy(galaxy, poi_id),
    ))
}

fn map_player_ship_actor(state: &BotState) -> Result<RuntimePlayerShipProjectionDto, SdkError> {
    let system_id = required_non_empty_state_field("system", projection_system_id_actor(state))?;
    let (fuel, max_fuel) = if state.max_fuel > 0 { (state.fuel, state.max_fuel) } else { (state.fuel_pct, 100) };
    let s = &state.ship;
    Ok(RuntimePlayerShipProjectionDto {
        name: s.name.clone().unwrap_or_default(), class_id: s.class_id.clone().unwrap_or_default(),
        system_id, armor: s.armor.unwrap_or_default(), speed: s.speed.unwrap_or_default(),
        cpu_used: s.cpu_used.unwrap_or_default(), cpu_capacity: s.cpu_capacity.unwrap_or_default(),
        power_used: s.power_used.unwrap_or_default(), power_capacity: s.power_capacity.unwrap_or_default(),
        module_count: state.modules.len() as i64, fuel, max_fuel, fuel_percent: state.fuel_pct,
        hull: s.hull.unwrap_or_default(), max_hull: s.max_hull.unwrap_or_default(),
        shield: s.shield.unwrap_or_default(), max_shield: s.max_shield.unwrap_or_default(),
        cargo_used: state.cargo_used, cargo_capacity: state.cargo_capacity,
    })
}

fn map_location_scoped(actor: &BotState, world: &WorldReadState) -> RuntimeLocationDto {
    RuntimeLocationDto {
        spacemolt: actor.location.clone(),
        nearby_creature_count: world.nearby_creature_count,
        nearby_creatures: actor.location.poi_id.as_deref()
            .and_then(|poi| world.wildlife_by_poi.get(poi))
            .map(|snap| snap.creatures.iter().map(map_wildlife_creature).collect())
            .unwrap_or_default(),
    }
}

fn map_focused_current_market(
    actor: &BotState,
    world: &WorldReadState,
    snapshot: Option<&StationMarketData>,
) -> Option<RuntimeMarketStateDto> {
    actor.location.docked_at.as_ref()?;
    let poi_id = actor.location.poi_id.clone();
    let station_id = world.nearest_station.clone().or_else(|| poi_id.clone())?;
    Some(RuntimeMarketStateDto {
        station_id,
        station_name: poi_id.as_deref().and_then(|id| poi_trimmed_name(&world.galaxy, id)),
        poi_id,
        sell_orders: world.market.sell_orders.clone(),
        buy_orders: world.market.buy_orders.clone(),
        observed_at_unix: snapshot.and_then(|v| v.observed_at_unix),
        current_tick: snapshot.and_then(|v| v.current_tick),
    })
}

fn map_commander_station_context(
    actor: &BotState,
    catalog: &CatalogData,
    market: Option<RuntimeMarketStateDto>,
) -> Option<RuntimeStationContextDto> {
    actor.location.docked_at.as_ref()?;
    let station_id = projection_poi_id_actor(actor)?.to_string();
    Some(RuntimeStationContextDto {
        station_name: station_id.clone(), station_id, market,
        shipyard_showroom: map_shipyard_showroom(catalog),
        shipyard_listings: Vec::new(), craftable: Vec::new(),
        crafting_queue: actor.crafting_queue.as_ref().clone(),
    })
}

fn map_scoped_passengers(actor: &BotState, world: &WorldReadState) -> RuntimePassengerStateDto {
    let b = |v: &prayer_state::PassengerBerthView| RuntimePassengerBerthViewDto { current: v.current, max: v.max };
    RuntimePassengerStateDto {
        aboard_count: actor.passengers.aboard_count,
        economy_berths: b(&actor.passengers.economy_berths),
        business_berths: b(&actor.passengers.business_berths),
        first_berths: b(&actor.passengers.first_berths),
        aboard: actor.passengers.aboard.as_ref().clone(),
        station: world.station_passengers.station.clone(),
        waiting_count: world.station_passengers.waiting_count,
        waiting: world.station_passengers.waiting.as_ref().clone(),
    }
}

fn map_salvage_value(salvage: &SalvageData) -> RuntimeSalvageStateDto {
    let map_sorted = |items: &[SpaceLootInfo]| {
        let mut out: Vec<_> = items.iter().map(map_space_loot_info).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    };
    RuntimeSalvageStateDto {
        visible_lootables: map_sorted(&salvage.visible_lootables),
        lootables_by_poi: salvage.lootables_by_poi.iter().map(|(poi, v)| (poi.clone(), map_sorted(v))).collect(),
        last_seen_poi: salvage.last_seen_poi.clone(),
        last_seen_system: salvage.last_seen_system.clone(),
        observed_at_unix: salvage.observed_at_unix,
    }
}

fn map_shared_galaxy_wildlife(wildlife_by_poi: &HashMap<String, WildlifePoiSnapshotData>) -> RuntimeGalaxyWildlifeDto {
    let mut pois: Vec<_> = wildlife_by_poi.values().map(|s| RuntimeWildlifePoiDto {
        system_id: s.system_id.clone(), poi_id: s.poi_id.clone(),
        creature_count: s.creature_count, observed_at_unix: s.observed_at_unix,
        creatures: s.creatures.iter().map(map_wildlife_creature).collect(),
    }).collect();
    pois.sort_by(|a, b| a.system_id.cmp(&b.system_id).then_with(|| a.poi_id.cmp(&b.poi_id)));

    let mut by_system: HashMap<String, Vec<&RuntimeWildlifePoiDto>> = HashMap::new();
    for poi in &pois { by_system.entry(poi.system_id.clone()).or_default().push(poi); }

    let mut systems: Vec<_> = by_system.into_iter().map(|(system_id, snapshots)| {
        let (mut counts, mut poi_ids, mut creature_count, mut observed_at_unix) =
            (HashMap::<(String, String, String), i64>::new(), Vec::new(), 0_i64, 0_i64);
        for s in snapshots {
            poi_ids.push(s.poi_id.clone());
            creature_count = creature_count.saturating_add(s.creature_count);
            observed_at_unix = observed_at_unix.max(s.observed_at_unix);
            for c in &s.creatures {
                *counts.entry((c.species.clone(), c.name.clone(), c.role.clone())).or_default() += 1;
            }
        }
        sort_dedup_strings(&mut poi_ids);
        let mut species: Vec<_> = counts.into_iter()
            .map(|((species, name, role), count)| RuntimeWildlifeSpeciesDto { species, name, role, count })
            .collect();
        species.sort_by(|a, b| a.species.cmp(&b.species).then_with(|| a.name.cmp(&b.name)));
        RuntimeWildlifeSystemDto { system_id, creature_count, species, pois: poi_ids, observed_at_unix }
    }).collect();
    systems.sort_by(|a, b| a.system_id.cmp(&b.system_id));
    RuntimeGalaxyWildlifeDto { systems, pois }
}

fn map_wildlife_creature(c: &WildlifeCreatureData) -> RuntimeWildlifeCreatureDto {
    map_fields!(
        RuntimeWildlifeCreatureDto, c.creature,
        move: [hull, max_hull, in_combat],
        clone: [creature_id, species, name, role],
        system_id: c.system_id.clone(), poi_id: c.poi_id.clone(), observed_at_unix: c.observed_at_unix,
    )
}

/// Shared-world map projection with no actor fallback or compatibility state.
pub fn map_shared_galaxy_map(galaxy: &GalaxyData) -> Result<RuntimeGalaxyMapSnapshotDto, SdkError> {
    let mut known_pois: Vec<_> = galaxy.poi_records.values().map(|poi| {
        let info = &poi.info;
        map_fields!(
            RuntimeGalaxyKnownPoiInfoDto, poi,
            move: [first_discovered_unix, last_observed_unix, first_visited_unix, last_visited_unix],
            clone: [id, system_id],
            wormhole_destination_id: poi.wormhole_destination_id.clone().filter(|_| poi.is_routable_entrance()),
            name: non_empty_or(&info.name, &poi.id),
            r#type: info.poi_type.clone(),
            x: info.x, y: info.y,
            has_base: info.has_base || info.base_id.is_some(),
            base_id: info.base_id.clone(), base_name: info.base_name.clone(),
            resources: poi.resources.iter().map(map_poi_resource).collect(),
            station_fuel: poi.station_fuel.as_ref().map(|q| map_fields!(
                RuntimeStationFuelDto, q,
                move: [price, price_all_in, tax_per_unit, reserve, capacity, refuel_service, observed_at_unix],
                clone: [base_id],
            )),
        )
    }).collect();
    known_pois.sort_by(|a, b| a.id.cmp(&b.id));

    let mut systems: Vec<_> = galaxy.system_records.values().map(|sys| {
        let (x, y) = sys.coordinates.map(|(x, y)| (Some(x), Some(y))).unwrap_or((None, None));
        let mut poi_ids: Vec<_> = galaxy.poi_records.values()
            .filter_map(|p| (p.system_id == sys.id).then_some(p.id.clone()))
            .collect();
        sort_dedup_strings(&mut poi_ids);
        map_fields!(
            RuntimeGalaxySystemInfoDto, sys,
            move: [is_stronghold, poi_count, pois_complete, first_entered_unix, last_entered_unix,
                   last_scanned_unix, last_surveyed_unix, bloom_intensity],
            clone: [id, name, connections, bloom_status, faint_signatures, wildlife],
            empire: sys.empire.clone().unwrap_or_default(),
            pois: poi_ids.into_iter().map(|id| {
                let info = galaxy.poi_records.get(&id).map(|p| &p.info);
                RuntimeGalaxyPoiInfoDto { x: info.and_then(|v| v.x), y: info.and_then(|v| v.y), id }
            }).collect(),
            x: x, y: y,
        )
    }).collect();
    systems.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(RuntimeGalaxyMapSnapshotDto { systems, known_pois })
}

pub fn map_galaxy_resources(
    galaxy: &GalaxyData,
    actor_system: Option<&str>,
    actor_cargo: &HashMap<String, i64>,
) -> Result<RuntimeGalaxyResourcesDto, SdkError> {
    let (mut systems_by_resource, mut pois_by_resource) = (HashMap::<String, Vec<String>>::new(), HashMap::<String, Vec<String>>::new());
    for poi in galaxy.poi_records.values() {
        for r in &poi.resources {
            push_unique_string(systems_by_resource.entry(r.resource_id.clone()).or_default(), &poi.system_id);
            push_unique_string(pois_by_resource.entry(r.resource_id.clone()).or_default(), &poi.id);
        }
    }
    if systems_by_resource.is_empty() {
        let mut known_systems: Vec<_> = galaxy.system_records.keys().cloned().collect();
        if let Some(system) = actor_system { push_unique_string(&mut known_systems, system); }
        for item in actor_cargo.keys() { systems_by_resource.insert(item.clone(), known_systems.clone()); }
    }
    Ok(RuntimeGalaxyResourcesDto { systems_by_resource, pois_by_resource })
}

pub fn map_shared_resource_sources(galaxy: &GalaxyData, requested: &str) -> Result<RuntimeResourceSourcesResponse, SdkError> {
    let requested = requested.trim();
    if requested.is_empty() { return Err(SdkError::BadRequest("resource_id is required".into())); }
    let known: BTreeSet<_> = galaxy.poi_records.values()
        .flat_map(|p| &p.resources)
        .filter(|r| !r.resource_id.trim().is_empty())
        .map(|r| r.resource_id.clone())
        .collect();
    let wanted = normalize_lookup_token(requested);
    let resource_id = known.iter().find(|id| normalize_lookup_token(id) == wanted).cloned().ok_or_else(|| {
        let suggestion = known.iter().min_by_key(|id| levenshtein(&wanted, &normalize_lookup_token(id)));
        SdkError::BadRequest(suggestion.map_or_else(
            || format!("unknown resource_id '{requested}'"),
            |id| format!("unknown resource_id '{requested}', did you mean '{id}'?"),
        ))
    })?;
    let target_norm = normalize_lookup_token(&resource_id);
    let mut sources: Vec<_> = galaxy.poi_records.values().filter_map(|poi| {
        let resource = poi.resources.iter()
            .find(|v| normalize_lookup_token(&v.resource_id) == target_norm)
            .map(map_poi_resource)?;
        let depleted = resource.remaining == Some(0) || resource.remaining_display.eq_ignore_ascii_case("depleted");
        let info = &poi.info;
        Some(RuntimeResourceSourcePoiDto {
            name: non_empty_or(&info.name, &poi.id),
            r#type: info.poi_type.clone(),
            has_base: info.has_base || info.base_id.is_some(),
            poi_id: poi.id.clone(), system_id: poi.system_id.clone(),
            jumps: None, depleted, resource: Some(resource),
        })
    }).collect();
    sources.sort_by(|a, b| a.depleted.cmp(&b.depleted).then(a.system_id.cmp(&b.system_id)).then(a.poi_id.cmp(&b.poi_id)));

    let mut destinations: Vec<_> = galaxy.poi_records.values()
        .filter(|poi| is_storage_destination_info(&poi.info))
        .map(|poi| RuntimeResourceDestinationPoiDto {
            name: non_empty_or(&poi.info.name, &poi.id),
            r#type: poi.info.poi_type.clone(),
            has_base: true, poi_id: poi.id.clone(), system_id: poi.system_id.clone(), jumps: None,
        }).collect();
    destinations.sort_by(|a, b| a.system_id.cmp(&b.system_id).then(a.poi_id.cmp(&b.poi_id)));
    Ok(RuntimeResourceSourcesResponse { resource_id, sources, destinations })
}

pub fn map_actor_resource_sources(
    galaxy: &GalaxyData,
    actor_system: Option<&str>,
    home_base: Option<&str>,
    requested: &str,
) -> Result<RuntimeResourceSourcesResponse, SdkError> {
    let mut response = map_shared_resource_sources(galaxy, requested)?;
    for s in &mut response.sources { s.jumps = hop_i32(galaxy, actor_system, &s.system_id); }
    for d in &mut response.destinations { d.jumps = hop_i32(galaxy, actor_system, &d.system_id); }
    if let Some(home) = home_base.map(str::trim).filter(|h| !h.is_empty()) {
        if let Some(idx) = response.destinations.iter().position(|r| r.poi_id == home) {
            let mut row = response.destinations.remove(idx);
            row.name = format!("{} (home)", row.name);
            response.destinations.insert(0, row);
        }
    }
    response.sources.sort_by(|a, b| {
        a.depleted.cmp(&b.depleted)
            .then(a.jumps.is_none().cmp(&b.jumps.is_none()))
            .then(a.jumps.cmp(&b.jumps))
            .then(a.system_id.cmp(&b.system_id))
            .then(a.poi_id.cmp(&b.poi_id))
    });
    let home_cmp = home_base.unwrap_or_default();
    response.destinations.sort_by(|a, b| {
        (a.poi_id != home_cmp).cmp(&(b.poi_id != home_cmp))
            .then(a.jumps.is_none().cmp(&b.jumps.is_none()))
            .then(a.jumps.cmp(&b.jumps))
            .then(a.poi_id.cmp(&b.poi_id))
    });
    Ok(response)
}

fn is_storage_destination_info(info: &PoiInfoData) -> bool {
    info.has_base || info.base_id.is_some() || info.poi_type.eq_ignore_ascii_case("station")
}

fn normalize_lookup_token(value: &str) -> String {
    value.trim().to_lowercase().replace([' ', '-'], "_")
}

fn levenshtein(a: &str, b: &str) -> usize {
    let mut costs: Vec<usize> = (0..=b.chars().count()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut last = i;
        costs[0] = i + 1;
        for (j, cb) in b.chars().enumerate() {
            let old = costs[j + 1];
            costs[j + 1] = (costs[j + 1] + 1).min(costs[j] + 1).min(last + usize::from(ca != cb));
            last = old;
        }
    }
    costs.last().copied().unwrap_or(0)
}

/// Project accumulated agent sightings into the social response. Input is
/// expected pre-sorted (most recently seen first).
pub fn map_social_bots(sightings: Vec<AgentSightingData>) -> SocialResponse {
    let utc = |unix: i64| DateTime::<Utc>::from_timestamp(unix, 0).unwrap_or_default();
    let bots = sightings.into_iter().map(|s| map_fields!(
        SocialBotDto, s.contact,
        move: [username, faction_id, faction_tag, clan_tag, ship_class, ship_name,
               status_message, primary_color, secondary_color, in_combat],
        clone: [],
        actor_kind: "player".to_string(), synthetic: false,
        player_id: Some(s.contact.player_id),
        offline: s.contact.offline.unwrap_or(false),
        last_seen_system: s.last_seen_system,
        first_seen_utc: utc(s.first_seen_unix), last_seen_utc: utc(s.last_seen_unix),
        times_seen: s.times_seen,
    )).collect();
    SocialResponse { bots, chat: None }
}

pub fn map_galaxy_market(galaxy: &GalaxyData, market: &MarketData) -> RuntimeGalaxyMarketDto {
    let markets_by_station = market.station_markets.iter().map(|(station_id, snap)| {
        let poi_id = galaxy.poi_id_for_base(station_id).map(str::to_string).unwrap_or_else(|| station_id.clone());
        let station_name = poi_trimmed_name(galaxy, &poi_id);
        (station_id.clone(), RuntimeMarketStateDto {
            station_id: station_id.clone(), poi_id: Some(poi_id), station_name,
            sell_orders: snap.sell_orders.clone(), buy_orders: snap.buy_orders.clone(),
            observed_at_unix: snap.observed_at_unix, current_tick: snap.current_tick,
        })
    }).collect();
    let agg = market.global_price_aggregates();
    RuntimeGalaxyMarketDto {
        markets_by_station,
        global_median_buy_prices: agg.median_buy_prices,
        global_median_sell_prices: agg.median_sell_prices,
        global_weighted_mid_prices: agg.weighted_mid_prices,
    }
}

pub fn map_market_query(
    catalog: &CatalogData,
    galaxy: &GalaxyData,
    market: &MarketData,
    actor_system: Option<&str>,
    request: RuntimeMarketQueryRequest,
) -> Result<RuntimeMarketQueryResponse, SdkError> {
    let sides = match request.side.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => vec!["sell", "buy"],
        Some(s) if s.eq_ignore_ascii_case("both") || s.eq_ignore_ascii_case("all") => vec!["sell", "buy"],
        Some(s) if ["sell", "ask", "asks"].iter().any(|k| s.eq_ignore_ascii_case(k)) => vec!["sell"],
        Some(s) if ["buy", "bid", "bids"].iter().any(|k| s.eq_ignore_ascii_case(k)) => vec!["buy"],
        Some(s) => return Err(SdkError::BadRequest(format!("unsupported market side '{s}'; use sell, buy, or both"))),
    };
    let sort = request.sort.as_deref().map(str::trim).filter(|v| !v.is_empty())
        .unwrap_or(if sides == ["buy"] { "price_desc" } else { "price_asc" });
    if !["price_asc", "price_desc", "quantity_desc", "jumps", "station", "item"].contains(&sort) {
        return Err(SdkError::BadRequest(format!(
            "unsupported market sort '{sort}'; use price_asc, price_desc, quantity_desc, jumps, station, or item"
        )));
    }
    let norm = |v: Option<&str>| v.map(str::trim).filter(|s| !s.is_empty()).map(normalize_lookup_token);
    let matches_id_name = |id: &str, name: Option<&str>, f: Option<&str>| {
        f.is_none_or(|f| normalize_lookup_token(id).contains(f) || name.map(normalize_lookup_token).is_some_and(|n| n.contains(f)))
    };
    let (limit, own_only) = (request.limit.unwrap_or(50).clamp(1, 200), request.own_only.unwrap_or(false));
    let (item_f, station_f, sys_f) = (norm(request.item_id.as_deref()), norm(request.station.as_deref()), norm(request.system.as_deref()));

    let mut orders = Vec::new();
    for (station_id, snap) in &market.station_markets {
        let info = galaxy.poi_records.get(station_id);
        let station_name = info.map(|p| p.info.name.as_str()).filter(|n| !n.trim().is_empty());
        let system_id = info.map(|p| p.system_id.as_str()).filter(|s| !s.trim().is_empty());
        if !matches_id_name(station_id, station_name, station_f.as_deref())
            || sys_f.as_deref().is_some_and(|f| !system_id.map(normalize_lookup_token).is_some_and(|s| s.contains(f)))
        {
            continue;
        }
        let jumps = system_id.and_then(|t| hop_i32(galaxy, actor_system, t));
        for &side in &sides {
            let book = if side == "sell" { &snap.sell_orders } else { &snap.buy_orders };
            for (item_id, entries) in book {
                let item_name = catalog.items.get(item_id)
                    .map(spacemolt_lib_rs::schema::CatalogDumpItemsItem::name)
                    .filter(|n| !n.eq_ignore_ascii_case(item_id))
                    .map(ToOwned::to_owned);
                if !matches_id_name(item_id, item_name.as_deref(), item_f.as_deref()) { continue; }
                for o in entries {
                    let price_each = o.price_each as f64;
                    if request.min_price.is_some_and(|m| price_each < m)
                        || request.max_price.is_some_and(|m| price_each > m)
                        || request.min_quantity.is_some_and(|m| o.quantity < m)
                        || (own_only && o.my_quantity.unwrap_or(0) <= 0)
                    {
                        continue;
                    }
                    orders.push(RuntimeMarketQueryOrderProjectionDto {
                        station_id: station_id.clone(), station_name: station_name.map(ToOwned::to_owned),
                        system_id: system_id.map(ToOwned::to_owned), jumps,
                        item_id: item_id.clone(), item_name: item_name.clone(),
                        side: side.to_string(), price_each, quantity: o.quantity,
                        observed_at_unix: snap.observed_at_unix, current_tick: snap.current_tick,
                        source: o.source.clone(), my_quantity: o.my_quantity,
                    });
                }
            }
        }
    }
    let tie = |a: &RuntimeMarketQueryOrderProjectionDto, b: &RuntimeMarketQueryOrderProjectionDto| {
        a.jumps.unwrap_or(i32::MAX).cmp(&b.jumps.unwrap_or(i32::MAX))
            .then_with(|| (&a.station_id, &a.item_id, &a.side).cmp(&(&b.station_id, &b.item_id, &b.side)))
    };
    orders.sort_by(|a, b| match sort {
        "price_desc" => b.price_each.total_cmp(&a.price_each).then_with(|| tie(a, b)),
        "quantity_desc" => b.quantity.cmp(&a.quantity).then_with(|| tie(a, b)),
        "jumps" => tie(a, b),
        "station" => (&a.station_id, &a.item_id, &a.side).cmp(&(&b.station_id, &b.item_id, &b.side))
            .then_with(|| a.price_each.total_cmp(&b.price_each)),
        "item" => (&a.item_id, &a.side).cmp(&(&b.item_id, &b.side))
            .then_with(|| a.price_each.total_cmp(&b.price_each))
            .then_with(|| a.station_id.cmp(&b.station_id)),
        _ => a.price_each.total_cmp(&b.price_each).then_with(|| tie(a, b)),
    });
    let total_matches = orders.len();
    orders.truncate(limit);
    let returned = orders.len();
    Ok(RuntimeMarketQueryResponse { orders, total_matches, returned, truncated: total_matches > returned })
}

pub fn map_arbitrage_deal(deal: ArbitrageDeal, state: &EconomyReadState) -> RuntimeArbitrageDealDto {
    let source_kind = deal.acquire_from.kind().to_string();
    let source_station = state.galaxy.poi_id_for_base(&deal.buy_station_id).unwrap_or(&deal.buy_station_id);
    let owner = match source_kind.as_str() {
        "market" => Some("market"),
        "personal_storage" => state.player_id.as_deref().or(state.username.as_deref()),
        _ => None,
    };
    let acquire_from = RuntimeArbitrageAcquireFromDto {
        claim_key: owner.map(|o| format!("{source_kind}|{o}|{source_station}|{}", deal.item_id)),
        kind: source_kind,
    };
    let dispose_to = RuntimeArbitrageDisposeToDto { kind: deal.dispose_to.kind().to_string() };
    let (risk_band, j1, j2) = (deal.risk_band.as_str().to_string(), deal.jumps_to_buy as i64, deal.jumps_buy_to_sell as i64);
    map_fields!(
        RuntimeArbitrageDealDto, deal,
        move: [item_id, buy_station_id, buy_system_id, buy_price, sell_station_id, sell_system_id,
               sell_price, profit_per_unit, item_size, quantity, total_profit, capital_required,
               roi, gross_margin, break_even_cover, data_age_seconds, raw_score, score],
        clone: [],
        acquire_from: acquire_from, dispose_to: dispose_to, risk_band: risk_band,
        jumps_to_buy: j1, jumps_buy_to_sell: j2,
    )
}

pub fn map_arbitrade_package(pkg: ArbitradePackage, state: &EconomyReadState) -> RuntimeArbitradePackageDto {
    let deals = pkg.deals.into_iter().map(|d| map_arbitrage_deal(d, state)).collect();
    let passenger_fares = pkg.passenger_fares.into_iter().map(map_passenger_fare_deal).collect();
    let members = pkg.members.into_iter().map(|m| match m {
        ArbitradePackageMember::ItemDeal(d) => RuntimeArbitradePackageMemberDto::ItemDeal { deal: map_arbitrage_deal(d, state) },
        ArbitradePackageMember::PassengerFare(f) => RuntimeArbitradePackageMemberDto::PassengerFare { fare: map_passenger_fare_deal(f) },
    }).collect();
    let berth = |u: PassengerBerthUsage| RuntimePassengerBerthUsageDto { economy: u.economy, business: u.business, first: u.first };
    let (berth_used, berth_capacity) = (berth(pkg.berth_used), berth(pkg.berth_capacity));
    let (risk_band, anchor_kind) = (pkg.risk_band.as_str().to_string(), pkg.anchor_kind.as_str().to_string());
    let (j1, j2) = (pkg.jumps_to_buy as i64, pkg.jumps_buy_to_sell as i64);
    map_fields!(
        RuntimeArbitradePackageDto, pkg,
        move: [buy_station_id, buy_system_id, sell_station_id, sell_system_id, cargo_used,
               cargo_capacity, capital_required, total_profit, passenger_revenue, roi,
               gross_margin, break_even_cover, data_age_seconds, raw_score, score],
        clone: [],
        deals: deals, members: members, passenger_fares: passenger_fares,
        berth_used: berth_used, berth_capacity: berth_capacity, risk_band: risk_band,
        jumps_to_buy: j1, jumps_buy_to_sell: j2, anchor_kind: anchor_kind,
    )
}

fn map_passenger_fare_deal(f: PassengerFareDeal) -> RuntimePassengerFareDealDto {
    let (total_jumps, risk_band) = (f.total_jumps as i64, f.risk_band.to_string());
    map_fields!(
        RuntimePassengerFareDealDto, f,
        move: [citizen_id, name, class_name, origin_station_id, destination_station_id,
               destination_system_id, estimated_fare, base_fare, speed_bonus, berth_units,
               fare_per_jump, score],
        clone: [],
        total_jumps: total_jumps, risk_band: risk_band,
    )
}

pub fn map_logistics_package(pkg: LogisticsPackage) -> RuntimeLogisticsPackageDto {
    let source_station_id = pkg.source_station_id;
    let items = pkg.items.into_iter().map(|i| map_logistics_item(i, &source_station_id)).collect();
    let (j1, j2, jt) = (pkg.jumps_to_source as i64, pkg.jumps_source_to_destination as i64, pkg.total_jumps as i64);
    map_fields!(
        RuntimeLogisticsPackageDto, pkg,
        move: [source_system_id, destination_station_id, destination_system_id, cargo_used, cargo_capacity, score],
        clone: [],
        source_station_id: source_station_id, items: items,
        jumps_to_source: j1, jumps_source_to_destination: j2, total_jumps: jt,
    )
}

fn map_logistics_item(i: LogisticsItem, source_station_id: &str) -> RuntimeLogisticsItemDto {
    let kind = i.source.kind().to_string();
    let claim_key = (kind == "market").then(|| format!("market|market|{source_station_id}|{}", i.item_id));
    let destination = RuntimeLogisticsEndpointDto { kind: i.destination.kind().to_string(), claim_key: None };
    map_fields!(
        RuntimeLogisticsItemDto, i,
        move: [item_id, quantity, item_size, source_price, destination_price, priority, value_per_unit, route_value, score],
        clone: [],
        source: RuntimeLogisticsEndpointDto { kind, claim_key },
        destination: destination,
    )
}

/// Market order books for the docked station, when known.
pub fn map_galaxy_catalog(catalog: &CatalogData) -> RuntimeGalaxyCatalogDto {
    RuntimeGalaxyCatalogDto {
        items_by_id: catalog.items.clone(), ships_by_id: catalog.ships.clone(),
        recipes_by_id: catalog.recipes.clone(), facilities_by_id: catalog.facilities.clone(),
        skills_by_id: catalog.skills.clone(),
    }
}

pub fn map_focused_station_context(
    actor: &BotState,
    catalog: &CatalogData,
    galaxy: &GalaxyData,
    station_market: Option<&StationMarketData>,
) -> Option<RuntimeStationContextDto> {
    actor.location.docked_at.as_ref()?;
    let station_id = actor.location.poi_id.clone().or_else(|| actor.location.system_id.clone())?;
    let station_name_opt = poi_trimmed_name(galaxy, &station_id);
    let market = station_market.map(|snap| RuntimeMarketStateDto {
        station_id: station_id.clone(), station_name: station_name_opt.clone(),
        poi_id: Some(station_id.clone()),
        sell_orders: snap.sell_orders.clone(), buy_orders: snap.buy_orders.clone(),
        observed_at_unix: snap.observed_at_unix, current_tick: snap.current_tick,
    });
    Some(RuntimeStationContextDto {
        station_name: station_name_opt.unwrap_or_else(|| station_id.clone()),
        station_id, market, shipyard_showroom: map_shipyard_showroom(catalog),
        shipyard_listings: Vec::new(), craftable: Vec::new(),
        crafting_queue: actor.crafting_queue.as_ref().clone(),
    })
}

pub fn map_actor_active_missions(state: &BotState) -> Vec<spacemolt_lib_rs::schema::V2GameStateMissionsActiveItem> {
    state.missions.active_details.clone()
}

pub fn map_actor_available_missions(state: &BotState) -> Vec<spacemolt_lib_rs::schema::MissionInfo> {
    state.missions.available_details.clone()
}

fn required_non_empty_state_field(field: &str, value: Option<&str>) -> Result<String, SdkError> {
    value.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
        .ok_or_else(|| SdkError::InvalidRuntimeState(format!("missing required runtime state field '{field}'")))
}

fn push_unique_string(values: &mut Vec<String>, candidate: &str) {
    if !candidate.is_empty() && !values.iter().any(|v| v == candidate) { values.push(candidate.to_string()); }
}

fn sort_dedup_strings(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}

pub fn map_actor_owned_ships(actor: &BotState) -> Vec<RuntimeOwnedShipProjectionDto> {
    actor.owned_ship_details.iter().map(|ship| RuntimeOwnedShipProjectionDto {
        owner_handle: String::new(), owner_kind: String::new(), owner_id: String::new(),
        owner_name: String::new(), faction_id: String::new(), faction_tag: String::new(),
        ship: ship.clone(),
    }).collect()
}

pub fn map_actor_active_commissions(actor: &BotState) -> Vec<ActiveCommissionInfo> {
    actor.active_commissions.as_ref().clone()
}

pub fn map_faction_garage_value(garage: &FactionGarageInfo) -> RuntimeFactionGarageDto {
    RuntimeFactionGarageDto {
        used: garage.used, capacity: garage.capacity,
        ships: garage.ships.iter().map(|s: &FactionGarageShipObservation| RuntimeFactionGarageShipProjectionDto {
            owner_handle: String::new(), base_id: s.base_id.clone(), base_name: s.base_name.clone(),
            system_name: s.system_name.clone(), faction_id: String::new(), faction_tag: String::new(),
            ship: s.ship.clone(),
        }).collect(),
    }
}

pub fn map_item_quantities(items: &HashMap<String, i64>) -> HashMap<String, RuntimeItemQuantityProjectionDto> {
    items.iter().map(|(id, &quantity)| (id.clone(), RuntimeItemQuantityProjectionDto { item_id: id.clone(), quantity })).collect()
}

fn map_space_loot_info(l: &SpaceLootInfo) -> RuntimeSpaceLootInfoDto {
    map_fields!(
        RuntimeSpaceLootInfoDto, l,
        move: [salvage_value, expire_tick],
        clone: [id, kind, poi_id, system_id, cargo, modules, created_at, expires_at, ship_class, ship_name, victim_name, killer_name],
    )
}

fn map_shipyard_showroom(catalog: &CatalogData) -> Vec<RuntimeShipyardShowroomEntryDto> {
    let mut ships: Vec<_> = catalog.ships.iter()
        .filter(|(_, s)| !s.hidden.unwrap_or(false))
        .map(|(id, s)| RuntimeShipyardShowroomEntryDto {
            ship_class_id: id.clone(), ship_id: None, name: s.name.clone(),
            category: s.category.clone().unwrap_or_else(|| s.class.clone()),
            tier: s.shipyard_tier, scale: s.scale, hull: s.base_hull, shield: s.base_shield,
            cargo: s.cargo_capacity, speed: s.base_speed, price: None,
        }).collect();
    ships.sort_by(|a, b| {
        a.tier.unwrap_or(i64::MAX).cmp(&b.tier.unwrap_or(i64::MAX))
            .then_with(|| (&a.name, &a.ship_class_id).cmp(&(&b.name, &b.ship_class_id)))
    });
    ships
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commander_projection_requires_actor_position() {
        let err = map_commander_session_state(&BotState::default(), &WorldReadState::default())
            .expect_err("missing actor position must fail");
        assert!(err.to_string().contains("system"));
    }

    #[test]
    fn galaxy_map_exposes_station_fuel_quotes_in_camel_case() {
        let mut galaxy = GalaxyData::default();
        for (id, fuel) in [
            ("port", Some(prayer_state::StationFuelQuote {
                base_id: "port_base".into(), price: Some(5), price_all_in: Some(6),
                tax_per_unit: Some(1), reserve: Some(0), capacity: Some(1000),
                refuel_service: true, observed_at_unix: 42,
            })),
            ("belt", None),
        ] {
            galaxy.poi_records.insert(id.into(), prayer_state::PoiKnowledge {
                id: id.into(), system_id: "sol".into(), station_fuel: fuel, ..Default::default()
            });
        }
        let map = serde_json::to_value(map_shared_galaxy_map(&galaxy).unwrap()).unwrap();
        let pois = map["knownPois"].as_array().unwrap();
        let port = pois.iter().find(|p| p["id"] == "port").unwrap();
        assert_eq!(port["stationFuel"], serde_json::json!({
            "baseId": "port_base", "price": 5, "priceAllIn": 6, "taxPerUnit": 1,
            "reserve": 0, "capacity": 1000, "refuelService": true, "observedAtUnix": 42
        }));
        assert!(pois.iter().find(|p| p["id"] == "belt").unwrap().get("stationFuel").is_none());
    }

    #[test]
    fn galaxy_map_exposes_survey_observations() {
        let mut galaxy = GalaxyData::default();
        galaxy.system_records.insert("sol".into(), prayer_state::SystemKnowledge {
            id: "sol".into(),
            faint_signatures: vec![serde_json::json!({"type": "mineral", "difficulty": "hard"})],
            wildlife: vec![serde_json::json!({"species": "void_ray", "estimate": 2})],
            ..Default::default()
        });
        let map = map_shared_galaxy_map(&galaxy).expect("galaxy map");
        assert_eq!(map.systems[0].faint_signatures[0]["type"], "mineral");
        assert_eq!(map.systems[0].wildlife[0]["species"], "void_ray");
    }
}
