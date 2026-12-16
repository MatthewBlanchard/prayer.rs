//! Shared navigation target selection helpers.

pub mod fuel;

use crate::engine::ActiveCommandState;
use crate::read_context::{ExecutionReadContext, PlanningState};
use crate::state::GalaxyData;
use prayer_actions::ActionArg;

pub trait NavigationState {
    fn system(&self) -> Option<&str>;
    fn current_poi(&self) -> Option<&str>;
    fn nearest_station(&self) -> Option<&str>;
    fn home_poi(&self) -> Option<&str>;
    fn home_base(&self) -> Option<&str>;
    fn galaxy(&self) -> &GalaxyData;

    fn effective_poi_system_id(&self, poi_id: &str) -> Option<&str> {
        self.galaxy().poi_records.get(poi_id).map(|p| p.system_id.as_str())
            .or_else(|| (self.current_poi() == Some(poi_id)).then(|| self.system()).flatten())
    }
}

impl NavigationState for PlanningState {
    fn system(&self) -> Option<&str> { self.system.as_deref() }
    fn current_poi(&self) -> Option<&str> { self.current_poi.as_deref() }
    fn nearest_station(&self) -> Option<&str> { self.nearest_station.as_deref() }
    fn home_poi(&self) -> Option<&str> { self.home_poi.as_deref() }
    fn home_base(&self) -> Option<&str> { self.home_base.as_deref() }
    fn galaxy(&self) -> &GalaxyData { &self.galaxy }
}

impl NavigationState for ExecutionReadContext<'_> {
    fn system(&self) -> Option<&str> { self.bot.location.system_id.as_deref() }
    fn current_poi(&self) -> Option<&str> { self.bot.location.poi_id.as_deref() }
    fn nearest_station(&self) -> Option<&str> { self.world.nearest_station.as_deref() }
    fn home_poi(&self) -> Option<&str> { self.bot.player.home_poi.as_deref() }
    fn home_base(&self) -> Option<&str> { self.bot.player.home_base.as_deref() }
    fn galaxy(&self) -> &GalaxyData { &self.world.galaxy }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationTarget {
    pub label: String,
    pub system: String,
    pub poi: Option<String>,
}

pub fn active_command_navigation_target(
    state: &impl NavigationState, active_command: &ActiveCommandState,
) -> Option<NavigationTarget> {
    match active_command {
        ActiveCommandState::Go(go) => resolve_go_target(state, &go.target).ok(),
        ActiveCommandState::Mine(mine) => {
            let poi = nearest_mining_poi(state, mine.resource.as_deref(), |_| true)?;
            poi_navigation_target(state, &poi.clone(), poi)
        }
        ActiveCommandState::Refuel(refuel) => {
            let (system, poi) = refuel.target_system.clone().zip(refuel.target_poi.clone())
                .or_else(|| nearest_refuel_station(state))?;
            Some(NavigationTarget { label: poi.clone(), system, poi: Some(poi) })
        }
        ActiveCommandState::Find(_) => nearest_find_navigation_target(state),
        ActiveCommandState::Wait(_) => None,
    }
}

pub fn resolve_go_target(state: &impl NavigationState, target: &str) -> Result<NavigationTarget, String> {
    if state.galaxy().system_records.contains_key(target) {
        return Ok(NavigationTarget { label: target.into(), system: target.into(), poi: None });
    }
    let poi_id = resolve_poi_id(state, target).ok_or_else(|| format!("Unknown destination: '{target}'."))?;
    let system = state.galaxy().poi_records.get(poi_id.as_str()).map(|p| p.system_id.clone())
        .or_else(|| state.system().map(str::to_string))
        .unwrap_or_else(|| target.into());
    Ok(NavigationTarget { label: target.into(), system, poi: Some(poi_id) })
}

pub fn nearest_station_poi(state: &impl NavigationState) -> Option<String> {
    state.nearest_station().filter(|s| !is_unsafe_refuel_station(state, s)).map(str::to_string)
        .or_else(|| nearest_refuel_station(state).map(|(_, poi)| poi))
}

pub fn nearest_mining_poi(
    state: &impl NavigationState, resource: Option<&str>, poi_filter: impl Fn(&str) -> bool,
) -> Option<String> {
    let pois = &state.galaxy().poi_records;
    let candidates: Vec<String> = if let Some(res_id) = resource {
        pois.values().filter(|p| p.resources.iter().any(|r| r.resource_id.eq_ignore_ascii_case(res_id)))
            .map(|p| p.id.clone()).collect()
    } else {
        let typed: Vec<String> = pois.values()
            .filter(|p| matches!(p.info.poi_type.to_ascii_lowercase().as_str(), "asteroid_belt" | "asteroid_field" | "asteroid_cluster" | "asteroid"))
            .map(|p| p.id.clone()).collect();
        if typed.is_empty() { pois.keys().cloned().collect() } else { typed }
    };
    let current_system = state.system().unwrap_or_default();
    candidates.into_iter()
        .filter(|poi| poi_filter(poi))
        .filter_map(|poi| {
            let sys = pois.get(&poi).map(|p| p.system_id.as_str()).unwrap_or(current_system);
            Some((poi, state.galaxy().hop_distance(current_system, sys)?))
        })
        .min_by_key(|(_, d)| *d)
        .map(|(poi, _)| poi)
}

pub fn nearest_refuel_station(state: &impl NavigationState) -> Option<(String, String)> {
    let current_system = state.system()?;
    let galaxy = state.galaxy();
    if let Some(cur) = state.current_poi() {
        if galaxy.poi_records.get(cur).is_some_and(|p| p.system_id == current_system && p.info.poi_type.eq_ignore_ascii_case("station"))
            && is_empire_station(state, cur) && !is_unsafe_refuel_station(state, cur)
        {
            return Some((current_system.into(), cur.into()));
        }
    }
    galaxy.poi_records.values()
        .filter(|p| p.info.poi_type.eq_ignore_ascii_case("station") && is_empire_station(state, &p.id) && !is_unsafe_refuel_station(state, &p.id))
        .filter_map(|p| Some((galaxy.path_cost(current_system, &p.system_id)?, p.system_id.clone(), p.id.clone())))
        .min()
        .map(|(_, sys, poi)| (sys, poi))
}

pub fn nearest_find_navigation_target(state: &impl NavigationState) -> Option<NavigationTarget> {
    let current_system = state.system()?;
    if let Some(poi) = nearest_unvisited_poi_in_system(state, current_system) {
        return poi_navigation_target(state, &poi.clone(), poi);
    }
    ordered_find_target_systems(state, current_system).into_iter()
        .find(|s| s == current_system || state.galaxy().next_hop_toward(current_system, s).is_some())
        .map(|system| NavigationTarget { label: system.clone(), system, poi: None })
}

pub fn ordered_find_target_systems(state: &impl NavigationState, current_system: &str) -> Vec<String> {
    let mut out = Vec::new();
    if nearest_unvisited_poi_in_system(state, current_system).is_some() {
        out.push(current_system.into());
    }
    let galaxy = state.galaxy();
    let mut candidates: Vec<String> = galaxy.system_records.keys().cloned().collect();
    candidates.sort();
    candidates.sort_by_key(|s| galaxy.hop_distance(current_system, s).unwrap_or(usize::MAX / 2));
    for sys in candidates {
        if sys != current_system && (nearest_unvisited_poi_in_system(state, &sys).is_some()
            || !galaxy.system_records.get(&sys).is_some_and(|s| s.first_entered_unix.is_some()))
        {
            out.push(sys);
        }
    }
    out
}

pub fn nearest_unvisited_poi_in_system(state: &impl NavigationState, system_id: &str) -> Option<String> {
    state.galaxy().poi_records.values()
        .filter(|p| p.system_id == system_id && p.first_visited_unix.is_none())
        .map(|p| p.id.clone())
        .min()
}

fn resolve_poi_id(state: &impl NavigationState, value: &str) -> Option<String> {
    let pois = &state.galaxy().poi_records;
    if pois.contains_key(value) { return Some(value.into()); }
    pois.values().find(|p| p.info.base_id.as_deref() == Some(value)).map(|p| p.id.clone())
}

fn poi_navigation_target(state: &impl NavigationState, label: &str, poi_id: String) -> Option<NavigationTarget> {
    let system = state.galaxy().poi_records.get(&poi_id).map(|p| p.system_id.clone())
        .or_else(|| state.system().map(str::to_string))?;
    Some(NavigationTarget { label: label.into(), system, poi: Some(poi_id) })
}

fn is_unsafe_refuel_station(state: &impl NavigationState, poi_id: &str) -> bool {
    let sys_rec = state.effective_poi_system_id(poi_id).and_then(|id| state.galaxy().system_records.get(id));
    if sys_rec.is_some_and(|s| s.is_stronghold || s.empire.as_deref().is_some_and(is_pirate_label)) {
        return true;
    }
    state.galaxy().poi_records.get(poi_id).is_some_and(|p| {
        let i = &p.info;
        is_pirate_label(&i.name) || i.base_name.as_deref().is_some_and(is_pirate_label)
            || is_pirate_label(&i.class_name) || is_pirate_label(&i.description)
    })
}

fn is_empire_station(state: &impl NavigationState, poi_id: &str) -> bool {
    state.effective_poi_system_id(poi_id)
        .and_then(|id| state.galaxy().system_records.get(id))
        .and_then(|s| s.empire.as_deref())
        .is_some_and(|e| !e.trim().is_empty())
}

fn is_pirate_label(value: &str) -> bool {
    value.trim().to_ascii_lowercase()
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .any(|part| matches!(part, "pirate" | "pirates"))
}

pub fn active_command_first_arg(args: &[ActionArg]) -> Option<String> {
    args.first().map(ActionArg::as_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct NavFixture {
        bot: crate::BotState,
        world: crate::read_context::WorldReadState,
        runtime: crate::read_context::ExecutionRuntimeState,
    }
    impl NavFixture {
        fn context(&self) -> ExecutionReadContext<'_> {
            ExecutionReadContext { bot: &self.bot, world: &self.world, runtime: &self.runtime }
        }
    }

    fn nav_fixture(system: &str, poi: Option<&str>, galaxy: crate::GalaxyData) -> NavFixture {
        let mut bot = crate::BotState::default();
        bot.location = spacemolt_lib_rs::schema::V2GameStateLocation {
            system_id: Some(system.into()), poi_id: poi.map(str::to_string), ..Default::default()
        };
        NavFixture {
            bot,
            world: crate::read_context::WorldReadState { galaxy: std::sync::Arc::new(galaxy), ..Default::default() },
            ..Default::default()
        }
    }

    fn sys(id: &str, connections: &[&str], empire: Option<&str>, is_stronghold: bool) -> (String, crate::state::SystemKnowledge) {
        (id.into(), crate::state::SystemKnowledge {
            id: id.into(), connections: connections.iter().map(|v| (*v).into()).collect(),
            empire: empire.map(str::to_string), is_stronghold, ..Default::default()
        })
    }

    fn stn(id: &str, system_id: &str) -> (String, crate::state::PoiKnowledge) {
        (id.into(), crate::state::PoiKnowledge {
            id: id.into(), system_id: system_id.into(),
            info: crate::state::PoiInfoData { poi_type: "station".into(), ..Default::default() }, ..Default::default()
        })
    }

    #[test]
    fn resolve_go_target_errors_when_target_unknown() {
        let state = NavFixture::default();
        let err = resolve_go_target(&state.context(), "missing_target").expect_err("expected error");
        assert!(err.contains("Unknown destination"));
    }

    #[test]
    fn nearest_refuel_station_uses_the_same_weighted_cost_as_navigation() {
        let galaxy = crate::GalaxyData {
            system_records: HashMap::from([
                sys("start", &["penalty", "q"], Some("solarian"), false),
                sys("penalty", &["near"], Some("solarian"), false),
                sys("near", &[], Some("solarian"), false),
                sys("q", &["r"], Some("solarian"), false),
                sys("r", &["far"], Some("solarian"), false),
                sys("far", &[], Some("solarian"), false),
                sys("hostile", &["penalty"], Some("solarian"), true),
            ]),
            poi_records: HashMap::from([stn("near_station", "near"), stn("far_station", "far")]),
            ..Default::default()
        };
        let state = nav_fixture("start", Some("field"), galaxy);
        assert_eq!(nearest_refuel_station(&state.context()), Some(("far".into(), "far_station".into())));
        assert_eq!(state.world.galaxy.next_hop_toward("start", "far"), Some("q".into()));
    }

    #[test]
    fn nearest_refuel_station_skips_unreachable_candidates() {
        let galaxy = crate::GalaxyData {
            system_records: HashMap::from([
                sys("start", &["reachable"], Some("solarian"), false),
                sys("reachable", &[], Some("solarian"), false),
                sys("isolated", &[], Some("solarian"), false),
            ]),
            poi_records: HashMap::from([stn("reachable_station", "reachable"), stn("isolated_station", "isolated")]),
            ..Default::default()
        };
        let state = nav_fixture("start", Some("field"), galaxy);
        assert_eq!(nearest_refuel_station(&state.context()), Some(("reachable".into(), "reachable_station".into())));
    }

    #[test]
    fn nearest_refuel_station_skips_closer_non_empire_station() {
        let galaxy = crate::GalaxyData {
            system_records: HashMap::from([
                sys("start", &["neutral"], None, false),
                sys("neutral", &["empire"], None, false),
                sys("empire", &[], Some("solarian"), false),
            ]),
            poi_records: HashMap::from([stn("neutral_station", "neutral"), stn("empire_station", "empire")]),
            ..Default::default()
        };
        let state = nav_fixture("start", Some("field"), galaxy);
        assert_eq!(nearest_refuel_station(&state.context()), Some(("empire".into(), "empire_station".into())));
    }
}
