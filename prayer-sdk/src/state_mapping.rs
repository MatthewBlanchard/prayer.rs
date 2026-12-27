use std::collections::HashMap;

use chrono::Utc;
use prayer_runtime::engine::{CatalogData, GalaxyData, PoiResourceData};
use prayer_state::{WildlifeCreatureData, WildlifePoiSnapshotData};

use crate::{
    RuntimeCommanderGalaxyStateDto, RuntimeGalaxyCatalogDto, RuntimeGalaxyKnownPoiInfoDto,
    RuntimeGalaxyMapSnapshotDto, RuntimeGalaxyPoiInfoDto, RuntimeGalaxyResourcesDto,
    RuntimeGalaxySystemInfoDto, RuntimeGalaxyWildlifeDto, RuntimePoiResourceInfoDto,
    RuntimeStationFuelDto, RuntimeWildlifeCreatureDto, RuntimeWildlifePoiDto,
    RuntimeWildlifeSpeciesDto, RuntimeWildlifeSystemDto, SdkError,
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

fn non_empty_or(value: &str, fallback: &str) -> String {
    if value.is_empty() { fallback.into() } else { value.into() }
}

fn map_poi_resource(r: &PoiResourceData) -> RuntimePoiResourceInfoDto {
    map_fields!(RuntimePoiResourceInfoDto, r, move: [richness, remaining], clone: [resource_id, name, richness_text, remaining_display])
}

pub fn map_shared_galaxy_wildlife(wildlife_by_poi: &HashMap<String, WildlifePoiSnapshotData>) -> RuntimeGalaxyWildlifeDto {
    let mut pois: Vec<_> = wildlife_by_poi.values().map(|s| RuntimeWildlifePoiDto {
        system_id: s.system_id.clone(), poi_id: s.poi_id.clone(),
        creature_count: s.creatures.len() as i64, observed_at_unix: s.observed_at_unix,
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
    let now = crate::spacemolt_projection::observation_unix();
    let visible = galaxy.poi_records.values().filter(|p| galaxy.visible_poi(p, now));
    let mut known_pois: Vec<_> = visible.clone().map(|poi| {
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

    let mut pois_by_system: HashMap<&str, Vec<&prayer_state::PoiKnowledge>> =
        HashMap::with_capacity(galaxy.system_records.len());
    for poi in visible {
        pois_by_system.entry(poi.system_id.as_str()).or_default().push(poi);
    }
    let mut systems: Vec<_> = galaxy.system_records.values().map(|sys| {
        let (x, y) = sys.coordinates.map(|(x, y)| (Some(x), Some(y))).unwrap_or((None, None));
        let mut sys_pois = pois_by_system.remove(sys.id.as_str()).unwrap_or_default();
        sys_pois.sort_by(|a, b| a.id.cmp(&b.id));
        sys_pois.dedup_by(|a, b| a.id == b.id);
        map_fields!(
            RuntimeGalaxySystemInfoDto, sys,
            move: [is_stronghold, poi_count, pois_complete, first_entered_unix, last_entered_unix,
                   last_scanned_unix, last_surveyed_unix, bloom_intensity],
            clone: [id, name, connections, bloom_status, faint_signatures, wildlife],
            empire: sys.empire.clone().unwrap_or_default(),
            pois: sys_pois.into_iter().map(|p| RuntimeGalaxyPoiInfoDto {
                x: p.info.x,
                y: p.info.y,
                id: p.id.clone(),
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
            if !poi.system_id.is_empty() {
                systems_by_resource.entry(r.resource_id.clone()).or_default().push(poi.system_id.clone());
            }
            if !poi.id.is_empty() {
                pois_by_resource.entry(r.resource_id.clone()).or_default().push(poi.id.clone());
            }
        }
    }
    for v in systems_by_resource.values_mut() { sort_dedup_strings(v); }
    for v in pois_by_resource.values_mut() { sort_dedup_strings(v); }
    if systems_by_resource.is_empty() {
        let mut known_systems: Vec<_> = galaxy.system_records.keys().cloned().collect();
        if let Some(system) = actor_system.filter(|s| !s.is_empty()) { known_systems.push(system.to_string()); }
        sort_dedup_strings(&mut known_systems);
        for item in actor_cargo.keys() { systems_by_resource.insert(item.clone(), known_systems.clone()); }
    }
    Ok(RuntimeGalaxyResourcesDto { systems_by_resource, pois_by_resource })
}

pub fn map_galaxy_catalog(catalog: &CatalogData) -> RuntimeGalaxyCatalogDto {
    RuntimeGalaxyCatalogDto {
        items_by_id: catalog.items.clone(), ships_by_id: catalog.ships.clone(),
        recipes_by_id: catalog.recipes.clone(), facilities_by_id: catalog.facilities.clone(),
        skills_by_id: catalog.skills.clone(),
    }
}

fn sort_dedup_strings(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}
