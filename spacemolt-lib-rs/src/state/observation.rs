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
    pub fn seed(&mut self, s: SubscribeObservationResponse) -> &ObservationView {
        self.view = Some(ObservationView {
            poi_id: Some(s.poi_id),
            system_id: Some(s.system_id),
            nearby: index(s.nearby, |r| &r.player_id),
            pirates: index(s.pirates, |r| &r.pirate_id),
            empire_npcs: index(s.empire_npcs, |r| &r.npc_id),
            creatures: index(s.creatures, |r| &r.creature_id),
            prizes: index(s.prizes, |r| &r.prize_id),
            arena_npcs: index(s.arena_npcs, |r| &r.npc_id),
            repeaters: index(s.repeaters, |r| &r.repeater_id),
            cloaked: index(s.cloaked_contacts, |r| &r.target_id),
            ship_counts: s.ship_counts,
            offline_collapsed: s.offline_collapsed.unwrap_or_default(),
            unknown_signature: s.unknown_signature,
            active_scan: s.active_scan,
            tick: 0,
        });
        self.view.as_ref().expect("view was just seeded")
    }

    pub fn apply_update(&mut self, u: NotificationObservationUpdate, has_ship_counts: bool) {
        if let Some(cur) = self.current() {
            if cur.poi_id.as_deref() != Some(u.poi_id.as_str()) || u.tick < cur.tick { return; }
        }
        if u.ended == Some(true) { self.clear(); return; }
        let v = self.view.get_or_insert_with(Default::default);
        v.poi_id = Some(u.poi_id);
        v.system_id = Some(u.system_id);
        v.tick = u.tick;
        merge(&mut v.nearby, u.nearby_changed, u.nearby_departed, |r| &r.player_id);
        merge(&mut v.pirates, u.pirates_changed, u.pirates_departed, |r| &r.pirate_id);
        merge(&mut v.empire_npcs, u.empire_npcs_changed, u.empire_npcs_departed, |r| &r.npc_id);
        merge(&mut v.creatures, u.creatures_changed, u.creatures_departed, |r| &r.creature_id);
        merge(&mut v.prizes, u.prizes_changed, u.prizes_departed, |r| &r.prize_id);
        merge(&mut v.arena_npcs, u.arena_npcs_changed, u.arena_npcs_departed, |r| &r.npc_id);
        merge(&mut v.repeaters, u.repeaters_changed, u.repeaters_departed, |r| &r.repeater_id);
        merge(&mut v.cloaked, u.cloaked_resolved, u.cloaked_lost, |r| &r.target_id);
        if has_ship_counts { v.ship_counts = u.ship_counts; }
        if let Some(count) = u.offline_collapsed { v.offline_collapsed = count; }
        v.unknown_signature = u.unknown_signature;
        v.active_scan = u.active_scan;
    }

    pub fn current(&self) -> Option<&ObservationView> { self.view.as_ref() }
    pub fn clear(&mut self) { self.view = None; }
}

fn index<T>(rows: Vec<T>, id: impl Fn(&T) -> &str) -> HashMap<String, T> {
    rows.into_iter().map(|r| (id(&r).to_owned(), r)).collect()
}

fn merge<T>(map: &mut HashMap<String, T>, changed: Vec<T>, departed: Vec<String>, id: impl Fn(&T) -> &str) {
    for row in changed { map.insert(id(&row).to_owned(), row); }
    for key in departed { map.remove(&key); }
}
