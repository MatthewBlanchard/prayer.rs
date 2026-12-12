//! Local cache of the subscribed observation watch using generated DTOs.

use std::collections::HashMap;

use crate::schema::{
    ArenaNpcInfo, CreatureInfo, EmpireNpcInfo, NearbyPlayer, NotificationObservationUpdate,
    PirateInfo, PrizeInfo, RepeaterInfo, ScanContact, SubscribeObservationResponse,
};

pub type ObservedPlayer = NearbyPlayer;
pub type CloakedContact = ScanContact;

#[derive(Debug, Clone, Default)]
pub struct ObservationView {
    pub poi_id: Option<String>,
    pub system_id: Option<String>,
    pub tick: i64,
    pub nearby: HashMap<String, ObservedPlayer>,
    pub pirates: HashMap<String, PirateInfo>,
    pub empire_npcs: HashMap<String, EmpireNpcInfo>,
    pub creatures: HashMap<String, CreatureInfo>,
    pub prizes: HashMap<String, PrizeInfo>,
    pub arena_npcs: HashMap<String, ArenaNpcInfo>,
    pub repeaters: HashMap<String, RepeaterInfo>,
    pub cloaked: HashMap<String, CloakedContact>,
    pub ship_counts: HashMap<String, i64>,
    pub offline_collapsed: i64,
    pub unknown_signature: bool,
    pub active_scan: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ObservationCache {
    view: Option<ObservationView>,
}

impl ObservationCache {
    pub fn seed(&mut self, snapshot: SubscribeObservationResponse) -> &ObservationView {
        self.view = Some(ObservationView {
            poi_id: Some(snapshot.poi_id),
            system_id: Some(snapshot.system_id),
            nearby: index(snapshot.nearby, |row| &row.player_id),
            pirates: index(snapshot.pirates, |row| &row.pirate_id),
            empire_npcs: index(snapshot.empire_npcs, |row| &row.npc_id),
            creatures: index(snapshot.creatures, |row| &row.creature_id),
            prizes: index(snapshot.prizes, |row| &row.prize_id),
            arena_npcs: index(snapshot.arena_npcs, |row| &row.npc_id),
            repeaters: index(snapshot.repeaters, |row| &row.repeater_id),
            cloaked: index(snapshot.cloaked_contacts, |row| &row.target_id),
            ship_counts: snapshot.ship_counts,
            offline_collapsed: snapshot.offline_collapsed.unwrap_or_default(),
            unknown_signature: snapshot.unknown_signature,
            active_scan: snapshot.active_scan,
            tick: 0,
        });
        self.view.as_ref().expect("view was just seeded")
    }

    pub fn apply_update(&mut self, update: NotificationObservationUpdate, has_ship_counts: bool) {
        if let Some(current) = self.current() {
            if current.poi_id.as_deref() != Some(update.poi_id.as_str())
                || update.tick < current.tick
            {
                return;
            }
        }
        if update.ended == Some(true) {
            self.clear();
            return;
        }
        let view = self.view.get_or_insert_with(Default::default);
        view.poi_id = Some(update.poi_id);
        view.system_id = Some(update.system_id);
        view.tick = update.tick;
        merge(
            &mut view.nearby,
            update.nearby_changed,
            update.nearby_departed,
            |row| &row.player_id,
        );
        merge(
            &mut view.pirates,
            update.pirates_changed,
            update.pirates_departed,
            |row| &row.pirate_id,
        );
        merge(
            &mut view.empire_npcs,
            update.empire_npcs_changed,
            update.empire_npcs_departed,
            |row| &row.npc_id,
        );
        merge(
            &mut view.creatures,
            update.creatures_changed,
            update.creatures_departed,
            |row| &row.creature_id,
        );
        merge(
            &mut view.prizes,
            update.prizes_changed,
            update.prizes_departed,
            |row| &row.prize_id,
        );
        merge(
            &mut view.arena_npcs,
            update.arena_npcs_changed,
            update.arena_npcs_departed,
            |row| &row.npc_id,
        );
        merge(
            &mut view.repeaters,
            update.repeaters_changed,
            update.repeaters_departed,
            |row| &row.repeater_id,
        );
        merge(
            &mut view.cloaked,
            update.cloaked_resolved,
            update.cloaked_lost,
            |row| &row.target_id,
        );
        if has_ship_counts {
            view.ship_counts = update.ship_counts;
        }
        if let Some(count) = update.offline_collapsed {
            view.offline_collapsed = count;
        }
        view.unknown_signature = update.unknown_signature;
        view.active_scan = update.active_scan;
    }

    pub fn current(&self) -> Option<&ObservationView> {
        self.view.as_ref()
    }
    pub fn clear(&mut self) {
        self.view = None;
    }
}

fn index<T>(rows: Vec<T>, id: impl Fn(&T) -> &str) -> HashMap<String, T> {
    rows.into_iter()
        .map(|row| (id(&row).to_owned(), row))
        .collect()
}

fn merge<T>(
    map: &mut HashMap<String, T>,
    changed: Vec<T>,
    departed: Vec<String>,
    id: impl Fn(&T) -> &str,
) {
    for row in changed {
        map.insert(id(&row).to_owned(), row);
    }
    for key in departed {
        map.remove(&key);
    }
}
