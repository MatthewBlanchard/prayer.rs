//! Per-account local cache of the eight game-state sections.

use std::collections::HashMap;
use std::time::SystemTime;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use crate::protocol::{GameState, StateDelta, StateSection};
use crate::schema::{
    V2GameStateCargoItem, V2GameStateLocation, V2GameStateMissions, V2GameStateModulesItem,
    V2GameStatePlayer, V2GameStateQueue, V2GameStateShip, V2GameStateSkillsValue,
};

// Each snapshot owns its revision metadata but shares immutable JSON and
// successful decodes. Replacement and in-place patches invalidate only one section.
#[derive(Debug, Clone)]
struct Section {
    value: Value,
    decoded: OnceLock<Decoded>,
}

impl PartialEq for Section {
    fn eq(&self, other: &Self) -> bool { self.value == other.value }
}

#[derive(Debug, Clone)]
enum Decoded {
    Player(Arc<V2GameStatePlayer>),
    Cargo(Arc<Vec<V2GameStateCargoItem>>),
    Modules(Arc<Vec<V2GameStateModulesItem>>),
    Skills(Arc<HashMap<String, V2GameStateSkillsValue>>),
    Ship(Arc<V2GameStateShip>),
    Location(Arc<V2GameStateLocation>),
    Missions(Arc<V2GameStateMissions>),
    Queue(Arc<V2GameStateQueue>),
}

macro_rules! section_read {
    ($owned:ident, $shared:ident, $variant:ident, $ty:ty) => {
        pub fn $shared(&self) -> Result<Option<Arc<$ty>>, serde_json::Error> {
            let Some(section) = self.state.get(&StateSection::$variant) else { return Ok(None) };
            if let Some(Decoded::$variant(v)) = section.decoded.get() { return Ok(Some(Arc::clone(v))); }
            let v = Arc::new(<$ty as serde::Deserialize>::deserialize(&section.value)?);
            let _ = section.decoded.set(Decoded::$variant(Arc::clone(&v)));
            Ok(Some(v))
        }
        pub fn $owned(&self) -> Result<Option<$ty>, serde_json::Error> {
            Ok(self.$shared()?.map(|v| (*v).clone()))
        }
    };
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateCache {
    revision: u64,
    tick: Option<u64>,
    section_revision: HashMap<StateSection, u64>,
    section_tick: HashMap<StateSection, u64>,
    pub(crate) identity_version: u64,
    pub(crate) location_epoch: u64,
    state: HashMap<StateSection, Arc<Section>>,
    freshness: HashMap<StateSection, SectionFreshness>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SectionFreshness {
    pub fresh_at: Option<SystemTime>,
    pub dirty_since: Option<SystemTime>,
    pub source_query: Option<String>,
}

const IDENTITY_FIELDS: [&str; 3] = ["id", "faction_id", "faction_rank"];
const LOCATION_FIELDS: [&str; 4] = ["system_id", "poi_id", "docked_at", "in_transit"];

impl StateCache {
    pub fn revision(&self) -> u64 { self.revision }
    pub fn tick(&self) -> Option<u64> { self.tick }
    pub fn section_revision(&self, s: StateSection) -> u64 { self.section_revision.get(&s).copied().unwrap_or_default() }
    pub fn section_tick(&self, s: StateSection) -> Option<u64> { self.section_tick.get(&s).copied() }
    pub fn freshness(&self, s: StateSection) -> Option<&SectionFreshness> { self.freshness.get(&s) }
    pub fn section_count(&self) -> usize { self.state.len() }

    pub(crate) fn raw_snapshot(&self) -> impl Iterator<Item = (&StateSection, &Value)> { self.state.iter().map(|(k,v)| (k, &v.value)) }
    pub(crate) fn raw_section(&self, s: StateSection) -> Option<&Value> { self.state.get(&s).map(|v| &v.value) }
    pub(crate) fn raw_ship(&self) -> Option<&Value> { self.raw_section(StateSection::Ship) }
    pub(crate) fn raw_cargo(&self) -> Option<&Value> { self.raw_section(StateSection::Cargo) }

    pub(crate) fn ordered_delta(&mut self, delta: &StateDelta, tick: Option<u64>) -> StateDelta {
        let mut accepted = delta.clone();
        if let (Some(tick), Some(fields)) = (tick, accepted.as_object_mut()) {
            self.tick = Some(self.tick.unwrap_or_default().max(tick));
            for section in StateSection::ALL {
                let name = section.as_str();
                let wallet = section == StateSection::Player && fields.contains_key("credits");
                if !wallet && !fields.contains_key(name) { continue; }
                if self.section_tick(section).is_some_and(|old| old > tick) {
                    fields.remove(name);
                    if wallet { fields.remove("credits"); }
                } else {
                    self.section_tick.insert(section, tick);
                }
            }
        }
        accepted
    }

    fn advance(&mut self, section: StateSection) {
        self.revision = self.revision.wrapping_add(1);
        self.section_revision.insert(section, self.revision);
    }

    fn track_player(&mut self, next: Option<&Value>) {
        let old = self.raw_section(StateSection::Player);
        if IDENTITY_FIELDS.iter().any(|k| old.and_then(|p| p.get(*k)) != next.and_then(|p| p.get(*k))) {
            self.identity_version = self.identity_version.wrapping_add(1);
        }
    }

    fn track_location(&mut self, next: Option<&Value>) {
        let old = self.raw_section(StateSection::Location);
        if old.is_some() != next.is_some()
            || LOCATION_FIELDS.iter().any(|k| old.and_then(|v| v.get(*k)) != next.and_then(|v| v.get(*k)))
        {
            self.location_epoch = self.location_epoch.wrapping_add(1);
        }
    }

    fn insert_section(&mut self, section: StateSection, value: Value) {
        if section == StateSection::Player { self.track_player(Some(&value)); }
        if section == StateSection::Location { self.track_location(Some(&value)); }
        self.state.insert(section, Arc::new(Section { value, decoded: OnceLock::new() }));
    }

    fn edit(&mut self, key: StateSection) -> Option<&mut Value> {
        let section = Arc::make_mut(self.state.get_mut(&key)?);
        section.decoded.take();
        Some(&mut section.value)
    }

    pub(crate) fn patch_presence(&mut self, patch: serde_json::Map<String, Value>) -> Vec<StateSection> {
        let Some(Value::Object(location)) = self.edit(StateSection::Location) else { return Vec::new(); };
        location.extend(patch);
        self.revision = self.revision.wrapping_add(1);
        vec![StateSection::Location]
    }

    pub(crate) fn begin_epoch(&mut self) {
        self.tick = None;
        self.section_tick.clear();
        for s in StateSection::ALL { self.mark_dirty(s); }
    }

    pub(crate) fn accept_tick(&mut self, section: StateSection, tick: Option<u64>) -> bool {
        if let Some(tick) = tick {
            if self.section_tick(section).is_some_and(|prior| prior > tick) { return false; }
            self.tick = Some(self.tick.unwrap_or_default().max(tick));
            self.section_tick.insert(section, tick);
        }
        true
    }

    pub(crate) fn with_idle_core(&self, raw: &Value, at: SystemTime) -> Option<Self> {
        use StateSection::{Cargo, Location, Player, Queue, Ship};
        let mut next = self.clone();
        let tick = raw.get("tick").and_then(Value::as_u64);
        for s in [Player, Ship, Location, Cargo, Queue] {
            if !next.accept_tick(s, tick) || self.freshness(s).and_then(|f| f.fresh_at).is_some_and(|t| t > at) {
                return None;
            }
            next.insert_section(s, raw.get(s.as_str())?.clone());
            next.mark_fresh(s, "spacemolt/get_status", at);
        }
        next.player().ok()??;
        next.ship().ok()??;
        next.location().ok()??;
        next.cargo().ok()??;
        next.queue().ok()??;
        Some(next)
    }

    pub(crate) fn seed_since(&mut self, snapshot: &GameState, revision: u64, wallet_current: bool) -> Vec<StateSection> {
        let tick = snapshot.get("tick").and_then(Value::as_u64);
        let now = SystemTime::now();
        let mut changed = Vec::new();
        for section in StateSection::ALL {
            if self.section_revision(section) > revision
                || (section == StateSection::Player && !wallet_current)
                || !self.accept_tick(section, tick)
            {
                continue;
            }
            if let Some(value) = snapshot.get(section.as_str()) {
                self.insert_section(section, value.clone());
                self.mark_fresh(section, "spacemolt/get_status", now);
                changed.push(section);
            } else {
                if section == StateSection::Player { self.track_player(None); }
                if section == StateSection::Location { self.track_location(None); }
                if self.state.remove(&section).is_some() { changed.push(section); }
                self.freshness.remove(&section);
                self.advance(section);
            }
        }
        changed
    }

    pub fn seed(&mut self, snapshot: &GameState) -> Vec<StateSection> { self.seed_since(snapshot, self.revision, true) }

    pub fn replace_section(&mut self, section: StateSection, value: Value, source: &str) -> Vec<StateSection> {
        self.insert_section(section, value);
        self.mark_fresh(section, source, SystemTime::now());
        vec![section]
    }

    pub fn mark_dirty(&mut self, section: StateSection) {
        self.advance(section);
        self.freshness.entry(section).or_default().dirty_since.get_or_insert_with(SystemTime::now);
    }

    fn mark_fresh(&mut self, section: StateSection, source: &str, at: SystemTime) {
        self.advance(section);
        self.freshness.insert(section, SectionFreshness { fresh_at: Some(at), dirty_since: None, source_query: Some(source.to_string()) });
    }

    pub fn apply_delta(&mut self, delta: &StateDelta) -> Vec<StateSection> {
        let now = SystemTime::now();
        let mut changed = Vec::new();
        for section in StateSection::ALL {
            if let Some(value) = delta.get(section.as_str()) {
                self.insert_section(section, value.clone());
                self.mark_fresh(section, "action_result", now);
                changed.push(section);
            }
        }
        changed
    }

    pub fn patch_section(&mut self, section: StateSection, patch: serde_json::Map<String, Value>) -> Vec<StateSection> {
        let Some(Value::Object(cur)) = self.raw_section(section) else { return Vec::new(); };
        if section == StateSection::Player
            && IDENTITY_FIELDS.iter().any(|k| patch.get(*k).is_some_and(|v| cur.get(*k) != Some(v)))
        {
            self.identity_version = self.identity_version.wrapping_add(1);
        }
        let Some(Value::Object(cur)) = self.edit(section) else { return Vec::new(); };
        cur.extend(patch);
        let dirty = self.freshness(section).and_then(|f| f.dirty_since);
        self.mark_fresh(section, "push", SystemTime::now());
        self.freshness.entry(section).or_default().dirty_since = dirty;
        vec![section]
    }

    section_read!(player, shared_player, Player, V2GameStatePlayer);
    section_read!(ship, shared_ship, Ship, V2GameStateShip);
    section_read!(location, shared_location, Location, V2GameStateLocation);
    section_read!(cargo, shared_cargo, Cargo, Vec<V2GameStateCargoItem>);
    section_read!(modules, shared_modules, Modules, Vec<V2GameStateModulesItem>);
    section_read!(missions, shared_missions, Missions, V2GameStateMissions);
    section_read!(skills, shared_skills, Skills, HashMap<String, V2GameStateSkillsValue>);
    section_read!(queue, shared_queue, Queue, V2GameStateQueue);

    pub fn has_pending_action(&self) -> bool {
        self.raw_section(StateSection::Queue).and_then(|q| q.get("has_pending")).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn credits(&self) -> Option<i64> { self.shared_player().ok().flatten().and_then(|p| p.credits) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use super::*;

    #[test]
    fn shared_sections_isolate_changes_and_keep_decode_errors_visible() {
        let mut live = StateCache::default();
        live.seed(&json!({"player":{"credits":3},"cargo":[],"location":{"poi_id":"a"}}));
        let old = live.clone();
        let before = old.shared_player().unwrap().unwrap();
        assert!(Arc::ptr_eq(&before, &live.shared_player().unwrap().unwrap()));
        live.patch_section(StateSection::Player, json!({"credits":8}).as_object().unwrap().clone());
        assert_eq!((old.credits(), live.credits()), (Some(3), Some(8)));
        assert!(Arc::ptr_eq(&old.shared_cargo().unwrap().unwrap(), &live.shared_cargo().unwrap().unwrap()));
        live.patch_presence(json!({"poi_id":"b"}).as_object().unwrap().clone());
        assert_eq!(old.location().unwrap().unwrap().poi_id.as_deref(), Some("a"));
        assert_eq!(live.location().unwrap().unwrap().poi_id.as_deref(), Some("b"));
        live.replace_section(StateSection::Player, json!(false), "test");
        assert!(live.player().is_err());
        assert_eq!(old.credits(), Some(3));
    }

    #[test]
    fn full_and_partial_scopes_have_independent_watermarks() {
        let mut cache = StateCache::default();
        cache.seed(&json!({"tick":10,"player":{"credits":3},"cargo":[],"location":{"poi_id":"a"}}));
        let before = cache.revision();
        let push = cache.ordered_delta(&json!({"player":{"credits":8},"location":{"poi_id":"b"}}), Some(13));
        cache.apply_delta(&push);
        cache.seed_since(&json!({"tick":12,"player":{"credits":4},"cargo":[{"quantity":4}],"location":{"poi_id":"a"}}), before, true);
        assert_eq!(cache.credits(), Some(8));
        assert_eq!(cache.raw_section(StateSection::Location).unwrap()["poi_id"], "b");
        assert_eq!(cache.raw_cargo().unwrap()[0]["quantity"], 4);
        cache.seed(&json!({"tick":11,"player":{"credits":0},"cargo":[]}));
        assert_eq!(cache.credits(), Some(8));
        assert_eq!(cache.raw_cargo().unwrap()[0]["quantity"], 4);
        cache.begin_epoch();
        cache.patch_section(StateSection::Player, serde_json::Map::from_iter([("credits".into(), 3.into())]));
        assert!(cache.freshness(StateSection::Player).unwrap().dirty_since.is_some());
        cache.seed(&json!({"tick":1,"player":{"credits":2}}));
        assert_eq!((cache.credits(), cache.tick()), (Some(2), Some(1)));
    }

    #[test]
    fn seed_replaces_cache_and_reports_sections() {
        let mut cache = StateCache::default();
        let changed = cache.seed(&json!({"player":{"credits":42},"ship":{"id":"ship_1"},"queue":{"has_pending":true},"ignored":true}));
        assert_eq!(changed, vec![StateSection::Player, StateSection::Ship, StateSection::Queue]);
        assert_eq!(cache.credits(), Some(42));
        assert!(cache.has_pending_action());
        assert!(cache.raw_section(StateSection::Cargo).is_none());
    }

    #[test]
    fn apply_delta_replaces_present_sections_only() {
        let mut cache = StateCache::default();
        cache.seed(&json!({"player":{"credits":1},"ship":{"id":"old"}}));
        assert_eq!(cache.apply_delta(&json!({"ship":{"id":"new"}})), vec![StateSection::Ship]);
        assert_eq!(cache.credits(), Some(1));
        assert_eq!(cache.ship().unwrap().unwrap().id.as_deref(), Some("new"));
    }

    #[test]
    fn authoritative_partial_refresh_keeps_unrelated_sections_and_clears_dirty() {
        let mut cache = StateCache::default();
        cache.seed(&json!({"cargo":[{"item_id":"ore","quantity":5}],"ship":{"cargo_used":5}}));
        cache.mark_dirty(StateSection::Cargo);
        cache.replace_section(StateSection::Cargo, json!([]), "spacemolt/get_cargo");
        assert!(cache.cargo().unwrap().unwrap().is_empty());
        assert_eq!(cache.ship().unwrap().unwrap().cargo_used, Some(5));
        let f = cache.freshness(StateSection::Cargo).unwrap();
        assert!(f.dirty_since.is_none());
        assert_eq!(f.source_query.as_deref(), Some("spacemolt/get_cargo"));
    }

    #[test]
    fn generated_accessors_traverse_facts_without_json_pointers() {
        let mut cache = StateCache::default();
        cache.seed(&json!({"player":{"id":"p1","credits":42},"ship":{"id":"s1","fuel":7,"max_fuel":10},"cargo":[{"item_id":"ore","quantity":5}]}));
        assert_eq!(cache.player().unwrap().unwrap().credits, Some(42));
        assert_eq!(cache.ship().unwrap().unwrap().fuel, Some(7));
        assert_eq!(cache.cargo().unwrap().unwrap()[0].item_id.as_deref(), Some("ore"));
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reordered_partial_frames_are_filtered_per_scope() {
        let mut cache = StateCache::default();
        let first = cache.ordered_delta(&json!({"location":{"poi_id":"next"},"player":{"credits":70}}), Some(12));
        cache.apply_delta(&first);
        let loc_rev = cache.section_revision(StateSection::Location);
        let late = cache.ordered_delta(&json!({"location":{"poi_id":"old"},"credits":8,"cargo":[{"quantity":5}]}), Some(11));
        assert_eq!(late, json!({"cargo":[{"quantity":5}]}));
        cache.apply_delta(&late);
        assert_eq!(cache.section_revision(StateSection::Location), loc_rev);
        assert_eq!(cache.ordered_delta(&json!({"cargo":[],"player":{"credits":1}}), Some(9)), json!({}));
        assert_eq!(cache.tick(), Some(12));
    }
}
