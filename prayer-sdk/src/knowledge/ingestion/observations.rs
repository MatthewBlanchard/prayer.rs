//! Observation ingestion, merge semantics, and change detection.

use super::super::*;

fn trimmed_non_empty(v: Option<&str>) -> Option<&str> { v.map(str::trim).filter(|s| !s.is_empty()) }

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergeOutcome {
    pub world_changed: bool,
    pub persisted_changed: bool,
}

pub fn apply_observation_metadata(
    knowledge: &WorldState,
    metadata: &mut prayer_runtime::knowledge::WorldRuntimeMetadata,
    observation: &StateObservation,
) {
    let (fetched, world) = (&observation.bot.state, &observation.world);
    let now = Instant::now();
    if observation.map_fetched { metadata.map_fetched_at = Some(now); }
    if observation.agents_fetched {
        if let Some(sys) = trimmed_non_empty(observation.agents.as_ref().map(|a| a.system_id.as_str()).or(observation.status_system.as_deref())) {
            metadata.agents_fetched_at_by_system.insert(canonical_system_id_for_knowledge(knowledge, sys), now);
        }
    }
    if observation.nearby_fetched {
        if let Some(poi) = trimmed_non_empty(observation.wildlife.as_ref().map(|w| w.snapshot.poi_id.as_str()).or(observation.status_poi.as_deref())) {
            metadata.nearby_fetched_at_by_poi.insert(poi.into(), now);
        }
    }
    if observation.wrecks_fetched {
        if let Some(poi) = trimmed_non_empty(world.salvage.last_seen_poi.as_deref().or(observation.status_poi.as_deref())) {
            metadata.wrecks_fetched_at_by_poi.insert(poi.into(), now);
        }
    }
    if observation.docked_faction_storage_fetched {
        if let (Some(f), Some(s)) = (faction_storage_key_for_actor(fetched), trimmed_non_empty(fetched.location.poi_id.as_deref())) {
            metadata.faction_storage_fetched_at_by_key.insert(faction_station_storage_key(f, s), now);
        }
    }
    if observation.docked_storage_fetched {
        if let Some(player) = storage_player_key_for_actor(fetched) {
            for s in world.storage.keys().map(String::as_str).chain(fetched.location.poi_id.as_deref()) {
                let s = s.trim();
                if !s.is_empty() { metadata.storage_fetched_at_by_key.insert(player_station_storage_key(player, s), now); }
            }
        }
    }
    if observation.docked_passengers_fetched {
        let station_id = trimmed_non_empty(fetched.location.poi_id.as_deref()).unwrap_or(world.passengers.station.as_str()).trim();
        if !station_id.is_empty() {
            metadata.station_passengers_fetched_at_by_station.insert(station_id.into(), now);
        }
    }
}

pub fn observation_has_metadata_updates(observation: &StateObservation) -> bool {
    observation.map_fetched
        || observation.agents_fetched
        || observation.nearby_fetched
        || observation.wrecks_fetched
        || observation.docked_faction_storage_fetched
        || observation.docked_storage_fetched
        || observation.docked_passengers_fetched
}

pub fn observation_mutates_world(knowledge: &WorldState, observation: &StateObservation) -> bool {
    let (fetched, world) = (&observation.bot.state, &observation.world);
    if observation.catalog.as_ref().is_some_and(|c| knowledge.catalog.as_ref() != c) {
        return true;
    }
    if galaxy_observation_changes(knowledge.galaxy.as_ref(), observation) {
        return true;
    }
    if world.market.shipyard_listings.iter().any(|id| !knowledge.shipyard_listing_ids.contains(id)) {
        return true;
    }
    if world.market.station_markets.iter().any(|(station_id, snap)| {
        knowledge.station_markets.get(station_id).map(Arc::as_ref) != Some(snap.as_ref())
    }) {
        return true;
    }
    if observation.docked_passengers_fetched {
        let station_id = trimmed_non_empty(fetched.location.poi_id.as_deref()).unwrap_or(world.passengers.station.as_str()).trim();
        if !station_id.is_empty() {
            let sp = prayer_state::PassengerState {
                station: station_id.into(), waiting_count: world.passengers.waiting_count,
                waiting: Arc::clone(&world.passengers.waiting), ..Default::default()
            };
            if knowledge.station_passengers.get(station_id) != Some(&sp) {
                return true;
            }
        }
    }
    if let Some(poi) = trimmed_non_empty(world.salvage.last_seen_poi.as_deref()) {
        if knowledge.salvage_by_poi.get(poi) != Some(world.salvage.as_ref()) {
            return true;
        }
    }
    if !world.storage.is_empty() {
        if let Some(player) = storage_player_key_for_actor(fetched) {
            let existing = knowledge.storage_by_player.get(player);
            if world.storage.iter().any(|(station_id, items)| existing.and_then(|s| s.get(station_id)) != Some(items)) {
                return true;
            }
        }
    }
    if observation.docked_faction_storage_fetched {
        if let (Some(fk), Some(poi)) = (faction_storage_key_for_actor(fetched), trimmed_non_empty(fetched.location.poi_id.as_deref())) {
            if knowledge.faction_storage_by_faction_poi.get(fk).and_then(|s| s.get(poi)) != Some(world.faction_storage.as_ref()) {
                return true;
            }
        }
    }
    if !world.faction_garage.ships.is_empty() {
        if let Some(fk) = faction_garage_key_for_actor(fetched) {
            if faction_garage_has_locations(&world.faction_garage)
                && knowledge.faction_garage_by_faction.get(fk) != Some(&world.faction_garage)
            {
                return true;
            }
        }
    }
    if observation.agents.is_some() {
        return true;
    }
    if let Some(w) = &observation.wildlife {
        if !w.snapshot.poi_id.trim().is_empty()
            && knowledge.wildlife_by_poi.get(&w.snapshot.poi_id) != Some(&w.snapshot)
        {
            return true;
        }
    }
    false
}

pub fn merge_knowledge_state_changes_with_metadata(
    knowledge: &mut WorldState,
    metadata: &mut prayer_runtime::knowledge::WorldRuntimeMetadata,
    observation: &StateObservation,
) -> MergeOutcome {
    let (fetched, world) = (&observation.bot.state, &observation.world);
    let fetched_galaxy = world.galaxy.as_ref();
    let mut world_changed = false;
    let mut persisted_changed = false;

    if let Some(catalog) = &observation.catalog {
        if knowledge.catalog.as_ref() != catalog {
            info!(catalog_version = catalog.version.as_deref().unwrap_or("(none)"), items = catalog.items.len(), ships = catalog.ships.len(), recipes = catalog.recipes.len(), "replacing canonical catalog snapshot");
            knowledge.catalog = Arc::new(catalog.clone());
            world_changed = true;
            persisted_changed = true;
        }
    }

    if galaxy_observation_changes(knowledge.galaxy.as_ref(), observation) {
        let mut galaxy = knowledge.galaxy.as_ref().clone();
        for (id, inc) in &fetched_galaxy.system_records {
            if inc.pois_complete || inc.survey_complete {
                galaxy.poi_records.retain(|key, p| p.system_id != *id ||
                    !missing_from_refresh(knowledge.galaxy.as_ref(), fetched_galaxy, key, p, inc));
            }
        }
        for (id, inc) in &fetched_galaxy.system_records { merge_system_record(galaxy.system_records.entry(id.clone()).or_default(), inc); }
        for (id, inc) in &fetched_galaxy.poi_records { merge_observed_poi(&mut galaxy, id, inc); }
        if galaxy != *knowledge.galaxy {
            let routing_changed = galaxy.system_records.len() != knowledge.galaxy.system_records.len()
                || galaxy.system_records.iter().any(|(id, s)| knowledge.galaxy.system_records.get(id).is_none_or(|k| k.connections != s.connections || k.is_stronghold != s.is_stronghold));
            if routing_changed { galaxy.invalidate_routes(); }
            knowledge.galaxy = Arc::new(galaxy);
            world_changed = true;
            persisted_changed = true;
        }
    }

    apply_observation_metadata(knowledge, metadata, observation);

    if world.market.shipyard_listings.iter().any(|id| !knowledge.shipyard_listing_ids.contains(id)) {
        world_changed = true;
        persisted_changed = true;
    }
    merge_unique_strings(&mut knowledge.shipyard_listing_ids, &world.market.shipyard_listings);
    for (station_id, snap) in world.market.station_markets.iter() {
        let existing = knowledge.station_markets.get(station_id);
        if !existing.is_some_and(|k| Arc::ptr_eq(k, snap) || prayer_runtime::knowledge::station_market_snapshot_eq(k, snap)) {
            world_changed = true;
        }
        if existing.map(Arc::as_ref) != Some(snap.as_ref()) {
            Arc::make_mut(&mut knowledge.station_markets).insert(station_id.clone(), Arc::clone(snap));
        }
    }
    if observation.docked_passengers_fetched {
        let station_id = trimmed_non_empty(fetched.location.poi_id.as_deref()).unwrap_or(world.passengers.station.as_str()).trim();
        if !station_id.is_empty() {
            let sp = prayer_state::PassengerState {
                station: station_id.into(), waiting_count: world.passengers.waiting_count,
                waiting: Arc::clone(&world.passengers.waiting), ..Default::default()
            };
            if knowledge.station_passengers.get(station_id) != Some(&sp) {
                knowledge.station_passengers.insert(station_id.into(), sp);
                info!(station_id, waiting_count = world.passengers.waiting_count, waiting_len = world.passengers.waiting.len(), "merged station passenger board into knowledge");
            }
        } else {
            info!(current_poi = fetched.location.poi_id.as_deref().unwrap_or("(none)"), passenger_station = %world.passengers.station, "skipped station passenger board merge without station id");
        }
    }
    if let Some(poi) = trimmed_non_empty(world.salvage.last_seen_poi.as_deref()) {
        if knowledge.salvage_by_poi.get(poi) != Some(world.salvage.as_ref()) {
            knowledge.salvage_by_poi.insert(poi.into(), world.salvage.as_ref().clone());
        }
    }
    if !world.storage.is_empty() {
        if let Some(player) = storage_player_key_for_actor(fetched) {
            let storage = knowledge.storage_by_player.entry(player.into()).or_default();
            for (station_id, items) in world.storage.iter() {
                if storage.get(station_id) != Some(items) {
                    world_changed = true;
                    persisted_changed = true;
                    storage.insert(station_id.clone(), items.clone());
                }
            }
        }
    }
    if observation.docked_faction_storage_fetched {
        if let (Some(fk), Some(poi)) = (faction_storage_key_for_actor(fetched), trimmed_non_empty(fetched.location.poi_id.as_deref())) {
            if knowledge.faction_storage_by_faction_poi.get(fk).and_then(|s| s.get(poi)) != Some(world.faction_storage.as_ref()) {
                world_changed = true;
                persisted_changed = true;
                knowledge.faction_storage_by_faction_poi.entry(fk.into()).or_default().insert(poi.into(), world.faction_storage.as_ref().clone());
            }
        }
    }
    if !world.faction_garage.ships.is_empty() {
        if let Some(fk) = faction_garage_key_for_actor(fetched) {
            if faction_garage_has_locations(&world.faction_garage)
                && knowledge.faction_garage_by_faction.get(fk) != Some(&world.faction_garage)
            {
                persisted_changed = true;
                knowledge.faction_garage_by_faction.insert(fk.into(), world.faction_garage.clone());
            }
        }
    }
    if let Some(agents) = &observation.agents {
        let sys = canonical_system_id_for_knowledge(knowledge, &agents.system_id);
        let mut current_agents = Vec::with_capacity(agents.agents.len());
        for s in &agents.agents {
            let mut s = s.clone();
            s.last_seen_system = sys.clone();
            let key = s.sighting_key().to_string();
            let before = knowledge.agent_sightings.get(&key).cloned();
            merge_agent_sighting(&mut knowledge.agent_sightings, &s);
            if before.as_ref() != knowledge.agent_sightings.get(&key) {
                world_changed = true;
                persisted_changed = true;
            }
            current_agents.push(s);
        }
        current_agents.sort_by(|a, b| a.sighting_key().cmp(b.sighting_key()).then_with(|| a.contact.username.cmp(&b.contact.username)));
        if !knowledge.system_agents_by_system.get(&sys).is_some_and(|k| {
            k.len() == current_agents.len() && k.iter().zip(&current_agents).all(|(l, r)| prayer_runtime::knowledge::agent_current_snapshot_eq(l, r))
        }) {
            world_changed = true;
            persisted_changed = true;
            knowledge.system_agents_by_system.insert(sys, current_agents);
        }
    }
    if let Some(w) = &observation.wildlife {
        if !w.snapshot.poi_id.trim().is_empty()
            && !knowledge.wildlife_by_poi.get(&w.snapshot.poi_id).is_some_and(|k| prayer_runtime::knowledge::wildlife_snapshot_eq(k, &w.snapshot))
        {
            world_changed = true;
            persisted_changed = true;
            knowledge.wildlife_by_poi.insert(w.snapshot.poi_id.clone(), w.snapshot.clone());
        }
    }
    MergeOutcome { world_changed, persisted_changed }
}

pub fn merge_knowledge_state_with_metadata(
    knowledge: &mut WorldState,
    metadata: &mut prayer_runtime::knowledge::WorldRuntimeMetadata,
    observation: &StateObservation,
) -> bool {
    merge_knowledge_state_changes_with_metadata(knowledge, metadata, observation).world_changed
}

// Surveys cover transient endpoints but are not a complete station or resource list.
fn missing_from_refresh(current: &GalaxyData, incoming: &GalaxyData, key: &str,
    poi: &prayer_state::PoiKnowledge, system: &prayer_state::SystemKnowledge) -> bool {
    if incoming.poi_records.get(key).is_some_and(|p| p.system_id == poi.system_id) { return false; }
    let previous = current.system_records.get(&poi.system_id);
    let scan = system.pois_complete.then_some(system.last_scanned_unix.unwrap_or(system.observed_at_unix));
    let survey = system.survey_complete.then_some(system.last_surveyed_unix).flatten();
    let mut stamp = scan;
    let mut prior = previous.and_then(|s| s.last_scanned_unix);
    if poi.is_wormhole() {
        stamp = stamp.max(survey);
        prior = prior.max(previous.and_then(|s| s.last_surveyed_unix));
    }
    stamp.is_some() && stamp >= prior && stamp > poi.last_observed_unix
}

fn galaxy_observation_changes(current: &GalaxyData, observation: &StateObservation) -> bool {
    let incoming = observation.world.galaxy.as_ref();
    if incoming.system_records.is_empty() && incoming.poi_records.is_empty() {
        return false;
    }
    for (sys_id, inc) in &incoming.system_records {
        match current.system_records.get(sys_id) {
            Some(cur) => {
                let mut probe = cur.clone();
                merge_system_record(&mut probe, inc);
                if probe != *cur {
                    return true;
                }
            }
            None => return true,
        }
        if (inc.pois_complete || inc.survey_complete) && current.poi_records.iter().any(|(id, p)|
            p.system_id == *sys_id && missing_from_refresh(current, incoming, id, p, inc)) {
            return true;
        }
    }
    for (poi_id, inc) in &incoming.poi_records {
        let eff_scanned = latest(
            current.system_records.get(&inc.system_id).and_then(|s| s.last_scanned_unix),
            incoming.system_records.get(&inc.system_id).and_then(|s| s.last_scanned_unix),
        );
        let cutoff = eff_scanned.max(current.system_records.get(&inc.system_id).and_then(|s| s.last_surveyed_unix))
            .max(incoming.system_records.get(&inc.system_id).and_then(|s| s.last_surveyed_unix));
        if inc.is_wormhole() && cutoff > inc.last_observed_unix {
            continue;
        }
        match current.poi_records.get(poi_id) {
            Some(cur) => {
                let mut probe = cur.clone();
                merge_poi_record(&mut probe, inc);
                if probe != *cur {
                    return true;
                }
            }
            None => return true,
        }
    }
    false
}
fn merge_system_record(cur: &mut prayer_state::SystemKnowledge, inc: &prayer_state::SystemKnowledge) {
    if cur.id.is_empty() { *cur = inc.clone(); return; }
    if cur.id != inc.id { warn!(current_id = %cur.id, incoming_id = %inc.id, "rejected conflicting system observation identity"); return; }
    let facts_differ = inc.name.as_ref().is_some_and(|v| cur.name.as_ref() != Some(v))
        || inc.coordinates.is_some_and(|v| cur.coordinates != Some(v))
        || ((inc.connections_complete || !inc.connections.is_empty()) && cur.connections != inc.connections)
        || inc.empire.as_ref().is_some_and(|v| cur.empire.as_ref() != Some(v))
        || (inc.stronghold_observed && (!cur.stronghold_observed || inc.is_stronghold != cur.is_stronghold))
        || (inc.pois_complete && (cur.poi_count != inc.poi_count || !cur.pois_complete))
        || (inc.survey_complete && (!cur.survey_complete || cur.bloom_status != inc.bloom_status || cur.bloom_intensity != inc.bloom_intensity || cur.faint_signatures != inc.faint_signatures || cur.wildlife != inc.wildlife));
    if inc.observed_at_unix >= cur.observed_at_unix && facts_differ {
        if inc.name.is_some() { cur.name = inc.name.clone(); }
        if inc.coordinates.is_some() { cur.coordinates = inc.coordinates; }
        if inc.connections_complete { cur.connections = inc.connections.clone(); cur.connections_complete = true; }
        else { for c in &inc.connections { if !cur.connections.contains(c) { cur.connections.push(c.clone()); } } }
        if inc.empire.is_some() { cur.empire = inc.empire.clone(); }
        if inc.stronghold_observed { cur.is_stronghold = inc.is_stronghold; cur.stronghold_observed = true; }
        if inc.pois_complete { cur.poi_count = inc.poi_count; cur.pois_complete = true; }
        if inc.survey_complete {
            cur.bloom_status = inc.bloom_status.clone(); cur.bloom_intensity = inc.bloom_intensity;
            cur.faint_signatures = inc.faint_signatures.clone(); cur.wildlife = inc.wildlife.clone(); cur.survey_complete = true;
        }
        cur.observed_at_unix = inc.observed_at_unix;
    }
    cur.first_entered_unix = earliest(cur.first_entered_unix, inc.first_entered_unix);
    cur.last_entered_unix = latest(cur.last_entered_unix, inc.last_entered_unix);
    cur.last_scanned_unix = latest(cur.last_scanned_unix, inc.last_scanned_unix);
    cur.last_surveyed_unix = latest(cur.last_surveyed_unix, inc.last_surveyed_unix);
}

fn merge_observed_poi(galaxy: &mut GalaxyData, id: &str, incoming: &prayer_state::PoiKnowledge) {
    if incoming.is_wormhole()
        && galaxy.system_records.get(&incoming.system_id).and_then(|s| s.last_scanned_unix.max(s.last_surveyed_unix)) > incoming.last_observed_unix
    {
        return;
    }
    merge_poi_record(galaxy.poi_records.entry(id.to_owned()).or_default(), incoming);
}

fn merge_poi_record(cur: &mut prayer_state::PoiKnowledge, inc: &prayer_state::PoiKnowledge) {
    if cur.id.is_empty() { *cur = inc.clone(); return; }
    if cur.id != inc.id || cur.system_id != inc.system_id {
        warn!(current_id = %cur.id, incoming_id = %inc.id, current_system = %cur.system_id, incoming_system = %inc.system_id, "rejected conflicting POI observation identity");
        return;
    }
    let newer = inc.last_observed_unix >= cur.last_observed_unix;
    let kind = inc.info.poi_type.as_str();
    if cur.info.poi_type == "wormhole_collapsed" && inc.last_observed_unix <= cur.last_observed_unix && kind == "wormhole_entrance" {
        return;
    }
    if newer && !kind.is_empty() {
        if inc.is_wormhole() { cur.last_observed_unix = inc.last_observed_unix; }
        if kind != "wormhole_entrance" && (cur.info.poi_type == "wormhole_entrance" || kind == "wormhole_collapsed") {
            cur.wormhole_destination_id = None;
            cur.wormhole_inspected_unix = None;
            cur.last_observed_unix = inc.last_observed_unix;
        } else if kind == "wormhole_entrance" {
            if inc.wormhole_inspected_unix.is_some() || inc.wormhole_destination_id.is_some() {
                cur.wormhole_destination_id = inc.wormhole_destination_id.clone().filter(|_| inc.is_routable_entrance());
                cur.wormhole_inspected_unix = inc.wormhole_inspected_unix;
            }
            cur.last_observed_unix = inc.last_observed_unix;
        }
    }
    if newer && (inc.info != cur.info || (inc.info_complete && !cur.info_complete)
        || ((inc.resources_complete || !inc.resources.is_empty()) && (inc.resources != cur.resources || (inc.resources_complete && !cur.resources_complete))))
    {
        if inc.info_complete { cur.info = inc.info.clone(); cur.info_complete = true; } else { merge_partial_poi_info(&mut cur.info, &inc.info); }
        if inc.resources_complete { cur.resources = inc.resources.clone(); cur.resources_complete = true; }
        else {
            for r in &inc.resources {
                if let Some(ex) = cur.resources.iter_mut().find(|e| e.resource_id == r.resource_id) { merge_partial_resource(ex, r); }
                else { cur.resources.push(r.clone()); }
            }
        }
        cur.last_observed_unix = latest(cur.last_observed_unix, inc.last_observed_unix);
    }
    if let Some(q) = inc.station_fuel.as_ref() {
        if cur.station_fuel.as_ref().is_none_or(|k| q.observed_at_unix >= k.observed_at_unix) { cur.station_fuel = Some(q.clone()); }
    }
    cur.first_discovered_unix = earliest(cur.first_discovered_unix, inc.first_discovered_unix);
    cur.first_visited_unix = earliest(cur.first_visited_unix, inc.first_visited_unix);
    cur.last_visited_unix = latest(cur.last_visited_unix, inc.last_visited_unix);
}

fn merge_partial_poi_info(cur: &mut prayer_state::PoiInfoData, inc: &prayer_state::PoiInfoData) {
    macro_rules! set_str { ($($f:ident),*) => { $(if !inc.$f.is_empty() { cur.$f = inc.$f.clone(); })* }; }
    macro_rules! set_opt { ($($f:ident),*) => { $(if inc.$f.is_some() { cur.$f = inc.$f.clone(); })* }; }
    set_str!(id, system_id, name, poi_type, class_name, description);
    set_opt!(x, y, base_id, base_name, online, fuel_reserve, fuel_capacity, fuel_price, faction_fuel_reserve, faction_fuel_capacity);
    cur.hidden |= inc.hidden;
    cur.has_base |= inc.has_base;
}

fn merge_partial_resource(cur: &mut prayer_state::PoiResourceData, inc: &prayer_state::PoiResourceData) {
    if !inc.name.is_empty() { cur.name = inc.name.clone(); }
    if !inc.richness_text.is_empty() { cur.richness_text = inc.richness_text.clone(); }
    if inc.richness.is_some() { cur.richness = inc.richness; }
    if inc.remaining.is_some() { cur.remaining = inc.remaining; }
    if !inc.remaining_display.is_empty() { cur.remaining_display = inc.remaining_display.clone(); }
}

fn earliest(a: Option<i64>, b: Option<i64>) -> Option<i64> { match (a, b) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) } }
fn latest(a: Option<i64>, b: Option<i64>) -> Option<i64> { match (a, b) { (Some(a), Some(b)) => Some(a.max(b)), (a, b) => a.or(b) } }

#[cfg(test)]
mod canonical_merge_tests {
    use super::*;
    use prayer_runtime::snapshot::WorldObservation;
    use prayer_state::{PoiInfoData, PoiKnowledge, PoiResourceData, StationFuelQuote, SystemKnowledge};

    fn observation(system: SystemKnowledge, poi: PoiKnowledge) -> StateObservation {
        StateObservation {
            world: WorldObservation {
                galaxy: Arc::new(GalaxyData {
                    system_records: HashMap::from([(system.id.clone(), system)]),
                    poi_records: HashMap::from([(poi.id.clone(), poi)]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn portal(at: i64, kind: &str, exit: Option<&str>) -> StateObservation {
        let response = serde_json::from_value(serde_json::json!({
            "kind":"normal", "poi":{"id":"entry","name":"Entrance","system_id":"a","type":kind},
            "wormhole_destination":"Display name", "wormhole_prediction_hint":"c", "wormhole_destination_id":exit
        })).unwrap();
        let mut galaxy = crate::spacemolt_projection::project_get_poi_galaxy(response).unwrap();
        let mut poi = galaxy.poi_records.remove("entry").unwrap();
        poi.last_observed_unix = Some(at);
        poi.wormhole_inspected_unix = poi.wormhole_inspected_unix.map(|_| at);
        observation(SystemKnowledge { id: "a".into(), observed_at_unix: at, ..Default::default() }, poi)
    }

    #[test]
    fn wormhole_projection_uses_only_observed_system_ids_and_roundtrips() {
        for (kind, exit, expected) in [
            ("wormhole_entrance", Some("b"), Some("b")), ("wormhole_entrance", None, None),
            ("wormhole_entrance", Some(" "), None), ("wormhole_entrance", Some("a"), None),
            ("wormhole_collapsed", Some("b"), None), ("station", Some("b"), None),
        ] {
            let source = portal(crate::spacemolt_projection::observation_unix(), kind, exit);
            let galaxy: GalaxyData = serde_json::from_value(serde_json::to_value(source.world.galaxy.as_ref()).unwrap()).unwrap();
            let poi = &galaxy.poi_records["entry"];
            assert_eq!(poi.wormhole_destination_id.as_deref(), expected);
            assert_eq!(poi.is_routable_entrance(), expected.is_some());
            let json = serde_json::to_value(crate::state_mapping::map_shared_galaxy_map(&galaxy).unwrap()).unwrap();
            if kind == "wormhole_collapsed" {
                assert_eq!(json["knownPois"], serde_json::json!([]));
                continue;
            }
            assert_eq!(json["knownPois"][0]["type"], kind);
            assert_eq!(json["knownPois"][0].get("wormholeDestinationId"), Some(&serde_json::json!(expected)));
        }
        let legacy: PoiKnowledge = serde_json::from_value(serde_json::json!({"id":"entry","system_id":"a"})).unwrap();
        assert!(!legacy.is_routable_entrance());
    }

    #[test]
    fn wormhole_changes_and_collapses_cannot_be_undone_by_stale_reads() {
        let mut world = WorldState::default();
        let entrance = |at, exit| portal(at, "wormhole_entrance", exit);
        let merge = |w: &mut WorldState, o: &StateObservation| { merge_knowledge_state_if_changed(w, o); };
        merge(&mut world, &entrance(1, Some("b")));
        merge(&mut world, &entrance(2, Some("c")));
        merge(&mut world, &entrance(1, Some("b")));
        assert_eq!(world.galaxy.poi_records["entry"].wormhole_destination_id.as_deref(), Some("c"));
        let mut list = entrance(3, None);
        Arc::make_mut(&mut list.world.galaxy).poi_records.get_mut("entry").unwrap().wormhole_inspected_unix = None;
        merge(&mut world, &list);
        assert!(world.galaxy.poi_records["entry"].is_routable_entrance());
        merge(&mut world, &entrance(4, None));
        assert!(!world.galaxy.poi_records["entry"].is_routable_entrance());
        merge(&mut world, &entrance(5, Some("b")));
        merge(&mut world, &portal(6, "wormhole_collapsed", None));
        merge(&mut world, &entrance(5, Some("b")));
        merge(&mut world, &entrance(6, Some("b")));
        let poi = &world.galaxy.poi_records["entry"];
        assert_eq!(poi.info.poi_type, "wormhole_collapsed");
        assert!(poi.wormhole_destination_id.is_none());
        merge(&mut world, &entrance(7, Some("b")));
        merge(&mut world, &portal(8, "station", None));
        assert!(world.galaxy.poi_records["entry"].wormhole_destination_id.is_none());
    }

    #[test]
    fn unchanged_endpoints_seen_again_survive_a_complete_survey() {
        for kind in ["wormhole_entrance", "wormhole_exit"] {
            let mut world = WorldState::default();
            merge_knowledge_state_if_changed(&mut world, &portal(10, kind, Some("b")));
            let mut fresh = portal(20, kind, None);
            let g = Arc::make_mut(&mut fresh.world.galaxy);
            g.poi_records.get_mut("entry").unwrap().wormhole_inspected_unix = None;
            let s = g.system_records.get_mut("a").unwrap();
            s.survey_complete = true;
            s.last_surveyed_unix = Some(20);
            merge_knowledge_state_if_changed(&mut world, &fresh);
            let poi = &world.galaxy.poi_records["entry"];
            assert!(world.galaxy.visible_poi(poi, 20));
            assert_eq!(poi.last_observed_unix, Some(20));
            if kind == "wormhole_entrance" { assert!(poi.is_routable_entrance()); }
        }
    }

    #[test]
    fn survey_retires_only_missing_older_endpoints_and_blocks_replay() {
        for kind in ["wormhole_entrance", "wormhole_exit", "wormhole_collapsed", "station"] {
            let mut world = WorldState::default();
            let entry = portal(10, kind, Some("b"));
            merge_knowledge_state_if_changed(&mut world, &entry);
            let poi = &world.galaxy.poi_records["entry"];
            assert!(world.galaxy.current_poi(poi, 86409));
            assert_eq!(world.galaxy.current_poi(poi, 86410), kind == "station");
            for stamp in [9, 10, 11] {
                let mut survey = StateObservation::default();
                Arc::make_mut(&mut survey.world.galaxy).system_records.insert("a".into(), SystemKnowledge {
                    id: "a".into(), survey_complete: true, last_surveyed_unix: Some(stamp),
                    observed_at_unix: stamp, ..Default::default()
                });
                merge_knowledge_state_if_changed(&mut world, &survey);
                merge_knowledge_state_if_changed(&mut world, &entry);
                assert_eq!(world.galaxy.poi_records.contains_key("entry"), stamp <= 10 || kind == "station");
            }
        }
    }

    #[test]
    fn wormhole_missing_from_newer_scan_stays_removed() {
        let mut world = WorldState::default();
        let entry = portal(10, "wormhole_entrance", Some("b"));
        merge_knowledge_state_if_changed(&mut world, &entry);
        for stamp in [9, 11] {
            let mut scan = StateObservation::default();
            Arc::make_mut(&mut scan.world.galaxy).system_records.insert("a".into(), SystemKnowledge { id: "a".into(), pois_complete: true, last_scanned_unix: Some(stamp), observed_at_unix: stamp, ..Default::default() });
            merge_knowledge_state_if_changed(&mut world, &scan);
            assert_eq!(world.galaxy.poi_records.contains_key("entry"), stamp < 10);
        }
        merge_knowledge_state_if_changed(&mut world, &entry);
        assert!(!world.galaxy.poi_records.contains_key("entry"));
    }

    #[test]
    fn stale_and_missing_fields_cannot_overwrite_newer_canonical_facts() {
        let mut k = WorldState::default();
        let make = |at, sn: &str, pn: &str, emp: Option<&str>| observation(
            SystemKnowledge { id: "sol".into(), name: Some(sn.into()), empire: emp.map(str::to_string), observed_at_unix: at, ..Default::default() },
            PoiKnowledge { id: "earth".into(), system_id: "sol".into(), info: PoiInfoData { id: "earth".into(), system_id: "sol".into(), name: pn.into(), ..Default::default() }, last_observed_unix: Some(at), ..Default::default() },
        );
        assert!(merge_knowledge_state_if_changed(&mut k, &make(200, "Sol", "Earth", Some("solarian"))));
        assert!(!merge_knowledge_state_if_changed(&mut k, &make(100, "Old Sol", "Old Earth", None)));
        assert_eq!(k.galaxy.system_records["sol"].name.as_deref(), Some("Sol"));
        assert_eq!(k.galaxy.system_records["sol"].empire.as_deref(), Some("solarian"));
        assert_eq!(k.galaxy.poi_records["earth"].info.name, "Earth");
    }

    #[test]
    fn replaying_identical_observation_does_not_bump_version() {
        let mut k = WorldState::default();
        let value = observation(
            SystemKnowledge { id: "sol".into(), name: Some("Sol".into()), observed_at_unix: 200, ..Default::default() },
            PoiKnowledge { id: "earth".into(), system_id: "sol".into(), last_observed_unix: Some(200), ..Default::default() },
        );
        assert!(merge_knowledge_state_if_changed(&mut k, &value));
        let v = k.knowledge_version;
        assert!(!merge_knowledge_state_if_changed(&mut k, &value));
        assert_eq!(k.knowledge_version, v);
    }

    #[test]
    fn changed_connections_invalidate_the_warmed_route_table() {
        let sys = |id: &str, conns: Vec<&str>, at| SystemKnowledge { id: id.into(), connections: conns.into_iter().map(str::to_string).collect(), connections_complete: true, observed_at_unix: at, ..Default::default() };
        let mut k = WorldState {
            galaxy: Arc::new(GalaxyData { system_records: HashMap::from([("alpha".into(), sys("alpha", vec!["old_neighbor"], 1)), ("old_neighbor".into(), sys("old_neighbor", vec![], 1))]), ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(k.galaxy.shortest_path_hops("alpha", "old_neighbor"), Some(vec!["old_neighbor".into()]));
        let changed = StateObservation {
            world: WorldObservation { galaxy: Arc::new(GalaxyData { system_records: HashMap::from([("alpha".into(), sys("alpha", vec!["new_neighbor"], 2))]), ..Default::default() }), ..Default::default() },
            ..Default::default()
        };
        assert!(merge_knowledge_state_if_changed(&mut k, &changed));
        assert_eq!(k.galaxy.shortest_path_hops("alpha", "new_neighbor"), Some(vec!["new_neighbor".into()]));
        assert_eq!(k.galaxy.shortest_path_hops("alpha", "old_neighbor"), None);
    }

    #[test]
    fn station_fuel_quote_keeps_its_own_clock() {
        let quote = |price, at| StationFuelQuote { base_id: "base".into(), price_all_in: Some(price), refuel_service: true, observed_at_unix: at, ..Default::default() };
        let rec = |obs, fuel| PoiKnowledge { id: "station".into(), system_id: "sol".into(), last_observed_unix: Some(obs), station_fuel: fuel, ..Default::default() };
        let mut cur = rec(10, Some(quote(6, 10)));
        merge_poi_record(&mut cur, &rec(20, None));
        assert_eq!(cur.station_fuel, Some(quote(6, 10)));
        merge_poi_record(&mut cur, &rec(5, Some(quote(7, 30))));
        assert_eq!(cur.station_fuel, Some(quote(7, 30)));
        merge_poi_record(&mut cur, &rec(40, Some(quote(9, 25))));
        assert_eq!(cur.station_fuel, Some(quote(7, 30)));
    }

    #[test]
    fn newer_identity_only_poi_preserves_complete_metadata() {
        let mut cur = PoiKnowledge {
            id: "station".into(), system_id: "sol".into(), info_complete: true, last_observed_unix: Some(10),
            info: PoiInfoData { id: "station".into(), system_id: "sol".into(), name: "Sol Station".into(), poi_type: "station".into(), has_base: true, base_id: Some("base".into()), ..Default::default() },
            ..Default::default()
        };
        let partial = PoiKnowledge { id: "station".into(), system_id: "sol".into(), info: PoiInfoData { id: "station".into(), system_id: "sol".into(), ..Default::default() }, last_observed_unix: Some(20), ..Default::default() };
        merge_poi_record(&mut cur, &partial);
        assert_eq!((cur.info.name.as_str(), cur.info.poi_type.as_str(), cur.info.has_base, cur.info.base_id.as_deref()), ("Sol Station", "station", true, Some("base")));
    }

    #[test]
    fn newer_partial_system_preserves_observed_stronghold() {
        let mut cur = SystemKnowledge { id: "sol".into(), is_stronghold: true, stronghold_observed: true, observed_at_unix: 10, ..Default::default() };
        merge_system_record(&mut cur, &SystemKnowledge { id: "sol".into(), observed_at_unix: 20, ..Default::default() });
        assert!(cur.is_stronghold);
    }

    #[test]
    fn newer_partial_resource_preserves_unobserved_details() {
        let mut cur = PoiKnowledge {
            id: "belt".into(), system_id: "sol".into(), last_observed_unix: Some(10),
            resources: vec![PoiResourceData { resource_id: "iron".into(), name: "Iron".into(), richness_text: "Rich".into(), richness: Some(8), remaining: Some(100), remaining_display: "100".into() }],
            ..Default::default()
        };
        let partial = PoiKnowledge { id: "belt".into(), system_id: "sol".into(), resources: vec![PoiResourceData { resource_id: "iron".into(), remaining: Some(90), ..Default::default() }], last_observed_unix: Some(20), ..Default::default() };
        merge_poi_record(&mut cur, &partial);
        assert_eq!((cur.resources[0].name.as_str(), cur.resources[0].richness, cur.resources[0].remaining), ("Iron", Some(8), Some(90)));
    }

    #[test]
    fn authoritative_empty_survey_clears_stale_values() {
        let mut cur = SystemKnowledge {
            id: "sol".into(), bloom_status: Some("active".into()), bloom_intensity: Some(2.0),
            faint_signatures: vec![serde_json::json!({"kind":"ore"})], wildlife: vec![serde_json::json!({"kind":"bird"})],
            survey_complete: true, observed_at_unix: 10, ..Default::default()
        };
        merge_system_record(&mut cur, &SystemKnowledge { id: "sol".into(), survey_complete: true, observed_at_unix: 20, ..Default::default() });
        assert!(cur.bloom_status.is_none() && cur.bloom_intensity.is_none() && cur.faint_signatures.is_empty() && cur.wildlife.is_empty());
    }
}

pub fn canonical_system_id_for_knowledge(knowledge: &WorldState, system_id: &str) -> String {
    let system_id = system_id.trim();
    if system_id == MOBILE_BASE_POI_ID {
        return knowledge.galaxy.poi_records.get(MOBILE_BASE_POI_ID)
            .map(|p| p.system_id.trim()).filter(|v| !v.is_empty()).unwrap_or(system_id).to_string();
    }
    system_id.to_string()
}

pub use prayer_runtime::knowledge::merge_agent_sighting;

pub fn merge_knowledge_state_if_changed_with_metadata(
    knowledge: &mut WorldState,
    metadata: &mut prayer_runtime::knowledge::WorldRuntimeMetadata,
    observation: &StateObservation,
) -> bool {
    let changed = merge_knowledge_state_with_metadata(knowledge, metadata, observation);
    if changed { knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1); }
    changed
}

#[cfg(test)]
pub fn merge_knowledge_state(knowledge: &mut WorldState, observation: &StateObservation) -> bool {
    merge_knowledge_state_with_metadata(knowledge, &mut Default::default(), observation)
}

#[cfg(test)]
pub fn merge_knowledge_state_if_changed(knowledge: &mut WorldState, observation: &StateObservation) -> bool {
    merge_knowledge_state_if_changed_with_metadata(knowledge, &mut Default::default(), observation)
}

pub use prayer_runtime::knowledge::salvage_snapshot_fresh;
#[cfg(test)]
pub use prayer_runtime::knowledge::world_knowledge_persisted_eq;
