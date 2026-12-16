//! Live-session state preservation and effective-state application.

use super::super::*;

fn same_docked_poi(prev: &BotState, cur: &BotState) -> bool {
    cur.location.docked_at.is_some() && cur.location.poi_id.is_some() && cur.location.poi_id == prev.location.poi_id
}

pub fn carry_station_mission_board_forward(prev: &BotState, fetched: &mut BotState) {
    if !same_docked_poi(prev, fetched) { return; }
    let (pm, fm) = (prev.missions.as_ref(), fetched.missions.as_ref());
    if (pm.available.is_empty() && pm.available_details.is_empty()) || !fm.available.is_empty() || !fm.available_details.is_empty() { return; }
    let mut missions = fm.clone();
    missions.available = pm.available.clone();
    missions.available_details = pm.available_details.clone();
    fetched.missions = Arc::new(missions);
}

pub fn carry_station_crafting_queue_forward(prev: &BotState, fetched: &mut BotState) {
    if same_docked_poi(prev, fetched) && !prev.crafting_queue.is_empty() && fetched.crafting_queue.is_empty() {
        fetched.crafting_queue = Arc::clone(&prev.crafting_queue);
    }
}

pub fn carry_passengers_forward(prev: &BotState, fetched: &mut BotState, passengers_fetched: bool, _docked: bool) {
    if !passengers_fetched {
        fetched.passengers.aboard_count = prev.passengers.aboard_count;
        fetched.passengers.economy_berths = prev.passengers.economy_berths.clone();
        fetched.passengers.business_berths = prev.passengers.business_berths.clone();
        fetched.passengers.first_berths = prev.passengers.first_berths.clone();
        fetched.passengers.aboard = Arc::clone(&prev.passengers.aboard);
    }
}

pub fn canonicalize_owned_ship_active_from_status(state: &mut BotState) {
    let active_id = state.ship.id.as_deref().unwrap_or_default().trim();
    if active_id.is_empty() || state.owned_ship_details.is_empty() { return; }
    let mut details = state.owned_ship_details.as_ref().clone();
    let mut found = false;
    for s in &mut details {
        s.is_active = s.ship_id == active_id;
        found |= s.is_active;
        if s.is_active { s.location = Some("Active ship".into()); }
    }
    if !found { return; }
    details.sort_by(|a, b| b.is_active.cmp(&a.is_active).then_with(|| a.location.cmp(&b.location)).then_with(|| a.ship_id.cmp(&b.ship_id)));
    state.owned_ship_details = Arc::new(details);
}

#[cfg(test)]
pub fn apply_live_state(session: &mut SessionHandle, fetched: BotState, knowledge: &WorldState) {
    apply_live_state_inner(session, fetched, knowledge, false, false, false, false, false);
}

pub fn preserve_core_status_from_previous(prev: &BotState, fetched: &mut BotState) {
    macro_rules! fill { ($dst:expr, $src:expr, $($f:ident),*) => { $(if $dst.$f.is_none() { $dst.$f = $src.$f.clone(); })* }; }
    fill!(fetched.location, prev.location, system_id, poi_id, docked_at);
    fill!(fetched.player, prev.player, home_base, home_poi, home_system, username, id, empire, clan_tag, status_message, primary_color, secondary_color, is_cloaked, credits);
    if fetched.max_fuel == 0 && prev.max_fuel != 0 {
        (fetched.fuel_pct, fetched.fuel, fetched.max_fuel) = (prev.fuel_pct, prev.fuel, prev.max_fuel);
    }
    if fetched.cargo_capacity == 0 && prev.cargo_capacity != 0 {
        (fetched.cargo_pct, fetched.cargo_used, fetched.cargo_capacity) = (prev.cargo_pct, prev.cargo_used, prev.cargo_capacity);
        fetched.cargo = Arc::clone(&prev.cargo);
        fetched.cargo_items = Arc::clone(&prev.cargo_items);
    }
    if fetched.ship == prayer_runtime::engine::ShipState::default() { fetched.ship = prev.ship.clone(); }
    if fetched.installed_modules.is_empty() && !prev.installed_modules.is_empty() { fetched.installed_modules = Arc::clone(&prev.installed_modules); }
}

#[allow(clippy::too_many_arguments)]
pub fn apply_live_state_inner(
    session: &mut SessionHandle,
    mut fetched: BotState,
    knowledge: &WorldState,
    docked_crafting_queue_fetched: bool,
    commission_status_fetched: bool,
    passengers_fetched: bool,
    docked_passengers_fetched: bool,
    preserve_core_status: bool,
) {
    let previous = session.actor.observed.clone();
    if preserve_core_status { preserve_core_status_from_previous(&previous, &mut fetched); }
    if fetched.owned_ship_details.is_empty() && !previous.owned_ship_details.is_empty() {
        fetched.owned_ship_details = Arc::clone(&previous.owned_ship_details);
    }
    if !commission_status_fetched { fetched.active_commissions = Arc::clone(&previous.active_commissions); }
    canonicalize_owned_ship_active_from_status(&mut fetched);
    carry_station_mission_board_forward(&previous, &mut fetched);
    if !docked_crafting_queue_fetched { carry_station_crafting_queue_forward(&previous, &mut fetched); }
    carry_passengers_forward(&previous, &mut fetched, passengers_fetched, docked_passengers_fetched);
    session.replace_observed(Arc::new(fetched));
    session.actor.observation.observed_at_utc = Some(Utc::now());
    session.knowledge_version = knowledge.knowledge_version;
    session.has_state = true;
}
