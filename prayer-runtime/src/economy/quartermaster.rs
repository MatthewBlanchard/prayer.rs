//! Transport-neutral facility snapshots and station identity mechanics.

use std::collections::BTreeSet;
use spacemolt_lib_rs::schema::{FacilityFactionListResponse, FacilityListResponse, FacilityResponse};
use crate::economy::EconomyReadState;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FacilitySnapshot {
    pub current: Option<FacilityResponse>,
    pub faction_current: Option<FacilityResponse>,
}

pub trait FacilitySnapshotSource {
    fn facility_snapshot(&self, poi_id: &str) -> Option<FacilitySnapshot>;
}

pub trait QuartermasterPlanningSource: FacilitySnapshotSource {
    fn faction_storage_quantity(&self, state: &EconomyReadState, station_id: &str, item_id: &str) -> i64;
}

pub fn station_poi_id<'a>(state: &'a EconomyReadState, station_id: &'a str) -> Option<&'a str> {
    let id = station_id.trim();
    if id.is_empty() { return None; }
    if state.effective_poi_system_id(id).is_some() { return Some(id); }
    state.galaxy.poi_records.values().find(|p| p.info.base_id.as_deref() == Some(id)).map(|p| p.id.as_str())
}

pub fn same_station_or_base(state: &EconomyReadState, left: &str, right: &str) -> bool {
    let (l, r) = (left.trim(), right.trim());
    if l.is_empty() || r.is_empty() { return false; }
    l == r || matches!((station_poi_id(state, l), station_poi_id(state, r)), (Some(lp), Some(rp)) if lp == rp)
}

pub fn recipe_is_manual_craftable(recipe_id: &str, category: &str) -> bool {
    let cat = category.trim();
    !cat.eq_ignore_ascii_case("ship passive") && !cat.eq_ignore_ascii_case("passive") && !recipe_id.starts_with("onboard_")
}

pub fn required_facility_types<'a>(state: &EconomyReadState, recipe_id: &str, declared: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut types = declared.into_iter().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string).collect::<BTreeSet<_>>();
    for (ft, entry) in &state.catalog.facilities {
        if entry.recipe_id.as_deref() != Some(recipe_id) { continue; }
        let norm = entry.id.trim();
        let norm = if norm.is_empty() { ft.as_str() } else { norm };
        if !norm.is_empty() { types.insert(norm.to_string()); }
    }
    types.into_iter().collect()
}

pub fn station_supports_recipe(
    state: &EconomyReadState,
    snapshots: &impl FacilitySnapshotSource,
    station_id: &str,
    facility_id: Option<&str>,
    required_facility_types: &[String],
) -> bool {
    if required_facility_types.is_empty() { return true; }
    let Some(snapshot) = station_poi_id(state, station_id).and_then(|poi| snapshots.facility_snapshot(poi)) else { return false };
    let matches = |id: &str, kind: &str| facility_id.is_none_or(|w| w == id) && required_facility_types.iter().any(|w| w == kind);
    [snapshot.current, snapshot.faction_current].into_iter().flatten().any(|resp| match resp {
        FacilityResponse::FacilityListResponse(FacilityListResponse {
            player_facilities, faction_facilities, station_facilities, public_facilities, ..
        }) => {
            player_facilities.iter().any(|r| matches(&r.facility_id, &r.type_))
                || faction_facilities.iter().any(|r| matches(&r.facility_id, &r.type_))
                || station_facilities.iter().chain(public_facilities.iter()).any(|r| {
                    facility_owner_matches(state, r.owner_id.as_deref()) && matches(&r.facility_id, &r.type_)
                })
        }
        FacilityResponse::FacilityFactionListResponse(FacilityFactionListResponse { faction_facilities, .. }) => {
            faction_facilities.iter().any(|r| matches(&r.facility_id, &r.type_))
        }
        _ => false,
    })
}

fn facility_owner_matches(state: &EconomyReadState, owner: Option<&str>) -> bool {
    owner.is_some_and(|owner| {
        [state.player_id.as_deref(), state.username.as_deref(), state.faction_id.as_deref(), state.clan_tag.as_deref()]
            .into_iter().flatten().any(|c| !c.trim().is_empty() && c.trim() == owner)
    })
}
