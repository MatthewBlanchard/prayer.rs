//! Per-account local cache of the eight game-state sections.

use std::collections::HashMap;
use std::time::SystemTime;

use serde_json::Value;

use crate::protocol::{GameState, StateDelta, StateSection};
use crate::schema::{
    V2GameStateCargoItem, V2GameStateLocation, V2GameStateMissions, V2GameStateModulesItem,
    V2GameStatePlayer, V2GameStateQueue, V2GameStateShip, V2GameStateSkillsValue,
};

/// Per-account cache seeded by `get_status` and updated by action deltas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateCache {
    revision: u64,
    tick: Option<u64>,
    section_revision: HashMap<StateSection, u64>,
    section_tick: HashMap<StateSection, u64>,
    pub(crate) identity_version: u64,
    pub(crate) location_epoch: u64,
    state: HashMap<StateSection, Value>,
    freshness: HashMap<StateSection, SectionFreshness>,
}

/// Reconciliation metadata for one cached section.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SectionFreshness {
    pub fresh_at: Option<SystemTime>,
    pub dirty_since: Option<SystemTime>,
    pub source_query: Option<String>,
}

// Compare at ingestion, before observers can coalesce successive player frames.
const IDENTITY_FIELDS: [&str; 3] = ["id", "faction_id", "faction_rank"];

impl StateCache {
    /// Monotonic revision within one account handle.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn tick(&self) -> Option<u64> {
        self.tick
    }
    pub fn section_revision(&self, section: StateSection) -> u64 {
        self.section_revision
            .get(&section)
            .copied()
            .unwrap_or_default()
    }
    pub fn section_tick(&self, section: StateSection) -> Option<u64> {
        self.section_tick.get(&section).copied()
    }
    pub(crate) fn ordered_delta(&mut self, delta: &StateDelta, tick: Option<u64>) -> StateDelta {
        let mut accepted = delta.clone();
        if let (Some(tick), Some(fields)) = (tick, accepted.as_object_mut()) {
            self.tick = Some(self.tick.unwrap_or_default().max(tick));
            for section in StateSection::ALL {
                let name = section.as_str();
                let wallet = section == StateSection::Player && fields.contains_key("credits");
                if !wallet && !fields.contains_key(name) {
                    continue;
                }
                if self.section_tick(section).is_some_and(|old| old > tick) {
                    fields.remove(name);
                    if wallet {
                        fields.remove("credits");
                    }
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
        if IDENTITY_FIELDS
            .iter()
            .any(|key| old.and_then(|p| p.get(*key)) != next.and_then(|p| p.get(*key)))
        {
            self.identity_version = self.identity_version.wrapping_add(1);
        }
    }

    // Presence shares the location JSON for compatibility, but owns no
    // movement timestamp, revision or freshness evidence.
    pub(crate) fn patch_presence(
        &mut self,
        patch: serde_json::Map<String, Value>,
    ) -> Vec<StateSection> {
        let Some(Value::Object(location)) = self.state.get_mut(&StateSection::Location) else {
            return Vec::new();
        };
        location.extend(patch);
        self.revision = self.revision.wrapping_add(1);
        vec![StateSection::Location]
    }
    fn track_location(&mut self, next: Option<&Value>) {
        let old = self.raw_section(StateSection::Location);
        if old.is_some() != next.is_some()
            || ["system_id", "poi_id", "docked_at", "in_transit"]
                .iter()
                .any(|k| old.and_then(|v| v.get(*k)) != next.and_then(|v| v.get(*k)))
        {
            self.location_epoch = self.location_epoch.wrapping_add(1);
        }
    }

    fn insert_section(&mut self, section: StateSection, value: Value) {
        if section == StateSection::Player {
            self.track_player(Some(&value));
        }
        if section == StateSection::Location {
            self.track_location(Some(&value))
        }
        self.state.insert(section, value);
    }

    pub(crate) fn begin_epoch(&mut self) {
        self.tick = None;
        self.section_tick.clear();
        for section in StateSection::ALL {
            self.mark_dirty(section)
        }
    }
    pub(crate) fn accept_tick(&mut self, section: StateSection, tick: Option<u64>) -> bool {
        if let Some(tick) = tick {
            if self.section_tick(section).is_some_and(|prior| prior > tick) {
                return false;
            }
            self.tick = Some(self.tick.unwrap_or_default().max(tick));
            self.section_tick.insert(section, tick);
        }
        true
    }
    /// Construct a candidate without marking any other section fresh.
    pub(crate) fn with_idle_core(&self, raw: &Value, at: SystemTime) -> Option<Self> {
        use StateSection::{Cargo, Location, Player, Queue, Ship};
        let mut next = self.clone();
        let tick = raw.get("tick").and_then(Value::as_u64);
        for section in [Player, Ship, Location, Cargo, Queue] {
            if !next.accept_tick(section, tick)
                || self
                    .freshness(section)
                    .and_then(|s| s.fresh_at)
                    .is_some_and(|t| t > at)
            {
                return None;
            }
            next.insert_section(section, raw.get(section.as_str())?.clone());
            next.mark_fresh(section, "spacemolt/get_status", at);
        }
        next.player().ok()??;
        next.ship().ok()??;
        next.location().ok()??;
        next.cargo().ok()??;
        next.queue().ok()??;
        Some(next)
    }

    /// A full response can refresh unaffected scopes even if a push overtook it.
    pub(crate) fn seed_since(
        &mut self,
        snapshot: &GameState,
        revision: u64,
        wallet_current: bool,
    ) -> Vec<StateSection> {
        let tick = snapshot.get("tick").and_then(Value::as_u64);
        let now = SystemTime::now();
        let mut changed = vec![];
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
                if section == StateSection::Player {
                    self.track_player(None)
                }
                if section == StateSection::Location {
                    self.track_location(None)
                }
                if self.state.remove(&section).is_some() {
                    changed.push(section)
                }
                self.freshness.remove(&section);
                self.advance(section);
            }
        }
        changed
    }
    pub fn seed(&mut self, snapshot: &GameState) -> Vec<StateSection> {
        self.seed_since(snapshot, self.revision, true)
    }

    /// Replace exactly one section from an authoritative lean query.
    pub fn replace_section(
        &mut self,
        section: StateSection,
        value: Value,
        source: &str,
    ) -> Vec<StateSection> {
        self.insert_section(section, value);
        self.mark_fresh(section, source, SystemTime::now());
        vec![section]
    }

    pub fn mark_dirty(&mut self, section: StateSection) {
        self.advance(section);
        let entry = self.freshness.entry(section).or_default();
        entry.dirty_since.get_or_insert_with(SystemTime::now);
    }

    pub fn freshness(&self, section: StateSection) -> Option<&SectionFreshness> {
        self.freshness.get(&section)
    }

    fn mark_fresh(&mut self, section: StateSection, source: &str, at: SystemTime) {
        self.advance(section);
        self.freshness.insert(
            section,
            SectionFreshness {
                fresh_at: Some(at),
                dirty_since: None,
                source_query: Some(source.to_string()),
            },
        );
    }

    /// Apply a delta, replacing each present section.
    pub fn apply_delta(&mut self, delta: &StateDelta) -> Vec<StateSection> {
        let mut changed = Vec::new();

        for section in StateSection::ALL {
            if let Some(value) = delta.get(section.as_str()) {
                self.insert_section(section, value.clone());
                self.mark_fresh(section, "action_result", SystemTime::now());
                changed.push(section);
            }
        }

        changed
    }

    /// Merge a partial patch into a single section in place.
    pub fn patch_section(
        &mut self,
        section: StateSection,
        patch: serde_json::Map<String, Value>,
    ) -> Vec<StateSection> {
        let Some(current) = self.state.get_mut(&section) else {
            return Vec::new();
        };
        let Some(current_obj) = current.as_object_mut() else {
            return Vec::new();
        };
        if section == StateSection::Player
            && IDENTITY_FIELDS.iter().any(|key| {
                patch
                    .get(*key)
                    .is_some_and(|value| current_obj.get(*key) != Some(value))
            })
        {
            self.identity_version = self.identity_version.wrapping_add(1);
        }
        for (key, value) in patch {
            current_obj.insert(key, value);
        }
        // A field patch cannot certify the rest of an invalidated section.
        let dirty = self.freshness(section).and_then(|f| f.dirty_since);
        self.mark_fresh(section, "push", SystemTime::now());
        self.freshness.entry(section).or_default().dirty_since = dirty;
        vec![section]
    }

    /// Live view of the cached state.
    pub(crate) fn raw_snapshot(&self) -> &HashMap<StateSection, Value> {
        &self.state
    }

    /// Number of game-state sections currently cached.
    pub fn section_count(&self) -> usize {
        self.state.len()
    }

    /// Get one cached state section.
    pub(crate) fn raw_section(&self, section: StateSection) -> Option<&Value> {
        self.state.get(&section)
    }

    pub(crate) fn raw_ship(&self) -> Option<&Value> {
        self.raw_section(StateSection::Ship)
    }

    pub(crate) fn raw_cargo(&self) -> Option<&Value> {
        self.raw_section(StateSection::Cargo)
    }

    /// Deserialize the cached player fact into its canonical generated type.
    pub fn player(&self) -> Result<Option<V2GameStatePlayer>, serde_json::Error> {
        self.typed_section(StateSection::Player)
    }

    /// Deserialize the cached ship fact into its canonical generated type.
    pub fn ship(&self) -> Result<Option<V2GameStateShip>, serde_json::Error> {
        self.typed_section(StateSection::Ship)
    }

    /// Deserialize the cached location fact into its canonical generated type.
    pub fn location(&self) -> Result<Option<V2GameStateLocation>, serde_json::Error> {
        self.typed_section(StateSection::Location)
    }

    /// Deserialize the cached cargo facts into their canonical generated type.
    pub fn cargo(&self) -> Result<Option<Vec<V2GameStateCargoItem>>, serde_json::Error> {
        self.typed_section(StateSection::Cargo)
    }

    /// Deserialize the cached module facts into their canonical generated type.
    pub fn modules(&self) -> Result<Option<Vec<V2GameStateModulesItem>>, serde_json::Error> {
        self.typed_section(StateSection::Modules)
    }

    /// Deserialize the cached mission facts into their canonical generated type.
    pub fn missions(&self) -> Result<Option<V2GameStateMissions>, serde_json::Error> {
        self.typed_section(StateSection::Missions)
    }

    /// Deserialize the cached skill facts into their canonical generated type.
    pub fn skills(
        &self,
    ) -> Result<Option<HashMap<String, V2GameStateSkillsValue>>, serde_json::Error> {
        self.typed_section(StateSection::Skills)
    }

    /// Deserialize the cached action queue into its canonical generated type.
    pub fn queue(&self) -> Result<Option<V2GameStateQueue>, serde_json::Error> {
        self.typed_section(StateSection::Queue)
    }

    fn typed_section<T: serde::de::DeserializeOwned>(
        &self,
        section: StateSection,
    ) -> Result<Option<T>, serde_json::Error> {
        self.raw_section(section)
            .cloned()
            .map(serde_json::from_value)
            .transpose()
    }

    /// True when a tick-deferred action is queued for this account.
    pub fn has_pending_action(&self) -> bool {
        self.raw_section(StateSection::Queue)
            .and_then(|queue| queue.get("has_pending"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Current credit balance, when the player section is seeded.
    pub fn credits(&self) -> Option<i64> {
        self.player()
            .ok()
            .flatten()
            .and_then(|player| player.credits)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn full_and_partial_scopes_have_independent_watermarks() {
        let mut cache = StateCache::default();
        cache.seed(&json!({"tick":10,"player":{"credits":3},"cargo":[],"location":{"poi_id":"a"}}));
        let before = cache.revision();
        let push = cache.ordered_delta(
            &json!({"player":{"credits":8},"location":{"poi_id":"b"}}),
            Some(13),
        );
        cache.apply_delta(&push);
        cache.seed_since(&json!({"tick":12,"player":{"credits":4},"cargo":[{"quantity":4}],"location":{"poi_id":"a"}}),before,true);
        assert_eq!(cache.credits(), Some(8));
        assert_eq!(
            cache.raw_section(StateSection::Location).unwrap()["poi_id"],
            "b"
        );
        assert_eq!(cache.raw_cargo().unwrap()[0]["quantity"], 4);
        cache.seed(&json!({"tick":11,"player":{"credits":0},"cargo":[]}));
        assert_eq!(cache.credits(), Some(8));
        assert_eq!(cache.raw_cargo().unwrap()[0]["quantity"], 4);
        cache.begin_epoch();
        cache.patch_section(
            StateSection::Player,
            serde_json::Map::from_iter([("credits".into(), 3.into())]),
        );
        assert!(cache
            .freshness(StateSection::Player)
            .unwrap()
            .dirty_since
            .is_some());
        cache.seed(&json!({"tick":1,"player":{"credits":2}}));
        assert_eq!(cache.credits(), Some(2));
        assert_eq!(cache.tick(), Some(1));
    }

    #[test]
    fn seed_replaces_cache_and_reports_sections() {
        let mut cache = StateCache::default();
        let changed = cache.seed(&json!({
            "player": { "credits": 42 },
            "ship": { "id": "ship_1" },
            "queue": { "has_pending": true },
            "ignored": true
        }));

        assert_eq!(
            changed,
            vec![
                StateSection::Player,
                StateSection::Ship,
                StateSection::Queue
            ]
        );
        assert_eq!(cache.credits(), Some(42));
        assert!(cache.has_pending_action());
        assert!(cache.raw_section(StateSection::Cargo).is_none());
    }

    #[test]
    fn apply_delta_replaces_present_sections_only() {
        let mut cache = StateCache::default();
        cache.seed(&json!({
            "player": { "credits": 1 },
            "ship": { "id": "old" }
        }));

        let changed = cache.apply_delta(&json!({
            "ship": { "id": "new" }
        }));

        assert_eq!(changed, vec![StateSection::Ship]);
        assert_eq!(cache.credits(), Some(1));
        assert_eq!(
            cache
                .ship()
                .expect("valid ship")
                .expect("ship")
                .id
                .as_deref(),
            Some("new")
        );
    }

    #[test]
    fn authoritative_partial_refresh_keeps_unrelated_sections_and_clears_dirty() {
        let mut cache = StateCache::default();
        cache.seed(&json!({ "cargo": [{"item_id":"ore","quantity":5}], "ship": {"cargo_used":5} }));
        cache.mark_dirty(StateSection::Cargo);
        cache.replace_section(StateSection::Cargo, json!([]), "spacemolt/get_cargo");
        assert!(cache
            .cargo()
            .expect("valid cargo")
            .expect("cargo")
            .is_empty());
        assert_eq!(
            cache.ship().expect("valid ship").expect("ship").cargo_used,
            Some(5)
        );
        let freshness = cache.freshness(StateSection::Cargo).expect("freshness");
        assert!(freshness.dirty_since.is_none());
        assert_eq!(
            freshness.source_query.as_deref(),
            Some("spacemolt/get_cargo")
        );
    }

    #[test]
    fn generated_accessors_traverse_facts_without_json_pointers() {
        let mut cache = StateCache::default();
        cache.seed(&json!({
            "player": { "id": "p1", "credits": 42 },
            "ship": { "id": "s1", "fuel": 7, "max_fuel": 10 },
            "cargo": [{ "item_id": "ore", "quantity": 5 }]
        }));

        let player = cache.player().expect("valid player").expect("player");
        let ship = cache.ship().expect("valid ship").expect("ship");
        let cargo = cache.cargo().expect("valid cargo").expect("cargo");
        assert_eq!(player.credits, Some(42));
        assert_eq!(ship.fuel, Some(7));
        assert_eq!(cargo[0].item_id.as_deref(), Some("ore"));
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reordered_partial_frames_are_filtered_per_scope() {
        let mut cache = StateCache::default();
        let first = cache.ordered_delta(
            &json!({"location":{"poi_id":"next"},"player":{"credits":70}}),
            Some(12),
        );
        cache.apply_delta(&first);
        let location = cache.section_revision(StateSection::Location);
        let late = cache.ordered_delta(
            &json!({"location":{"poi_id":"old"},"credits":8,"cargo":[{"quantity":5}]}),
            Some(11),
        );
        assert_eq!(late, json!({"cargo":[{"quantity":5}]}));
        cache.apply_delta(&late);
        assert_eq!(cache.section_revision(StateSection::Location), location);
        let stale = cache.ordered_delta(&json!({"cargo":[],"player":{"credits":1}}), Some(9));
        assert_eq!(stale, json!({}));
        assert_eq!(cache.tick(), Some(12));
    }
}
