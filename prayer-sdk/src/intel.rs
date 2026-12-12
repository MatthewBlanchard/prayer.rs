//! Pilot-scoped faction reports. Never stored in the durable world or execution state.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use prayer_state::{GalaxyData, PoiInfoData, PoiKnowledge, PoiResourceData, SystemKnowledge};
use spacemolt_lib_rs::schema::{IntelPage, IntelPageEntry};

pub(crate) const PAGE_SIZE: i64 = 50;
const MAX_ROWS: i64 = 4096;

/// A missing observation time is distinct from a historical measurement.
/// Live requires both the server's coverage and a reading at its current tick.
#[derive(Debug, PartialEq, Eq)]
pub enum Reading {
    Missing,
    Stale(i64),
    Live(i64),
}

#[derive(Debug, Clone)]
pub struct Report {
    /// Chart metadata follows submission order. Matching POI readings may
    /// come from a different submission with a newer observation tick.
    pub entry: IntelPageEntry,
    pub queried_at_tick: i64,
    pub live_coverage: bool,
}

/// Point-in-time planning view for the requesting pilot. Reports retain their
/// source fields even where direct observations win in the projected galaxy.
#[derive(Debug)]
pub struct FactionIntel {
    pub player_id: String,
    pub faction_id: String,
    /// Server tick of the most recent page, not a wall-clock estimate.
    pub current_tick: i64,
    pub intel_level: i64,
    /// A sweep is still in progress when this is present.
    pub next_offset: Option<i64>,
    pub reports: BTreeMap<String, Report>,
    pub galaxy: GalaxyData,
}

impl Report {
    fn reading(&self, current: i64, tick: Option<i64>) -> Reading {
        match tick {
            Some(t) if t > 0 && t <= self.queried_at_tick => {
                if self.live_coverage && t == current {
                    Reading::Live(t)
                } else {
                    Reading::Stale(t)
                }
            }
            _ => Reading::Missing,
        }
    }
}

impl FactionIntel {
    /// Submission time belongs to the chart. Only POIs carry scan times.
    pub fn poi_reading(&self, system: &str, poi: &str) -> Reading {
        let Some(report) = self.reports.get(system) else {
            return Reading::Missing;
        };
        let tick = report
            .entry
            .pois
            .iter()
            .find(|p| p.id == poi)
            .and_then(|p| p.read_at_tick);
        report.reading(self.current_tick, tick)
    }

    /// Every resource in a POI snapshot shares one observation time.
    pub fn resource_reading(&self, system: &str, poi: &str, resource: &str) -> Reading {
        let Some(report) = self.reports.get(system) else {
            return Reading::Missing;
        };
        let tick = report
            .entry
            .pois
            .iter()
            .find(|p| p.id == poi)
            .filter(|p| p.resources.iter().any(|r| r.resource_id == resource))
            .and_then(|p| p.read_at_tick);
        report.reading(self.current_tick, tick)
    }
}

#[derive(Default)]
pub(crate) struct Charts {
    pub offset: i64,
    pub level: i64,
    tick: i64,
    total: i64,
    reports: BTreeMap<String, Report>,
    seen: HashSet<String>,
}

impl Charts {
    // A newer chart replaces topology and POI membership. For matching POIs,
    // keep the latest verified observation as a unit, including empty stock.
    // An older chart can still contribute a more recent scan.
    fn merge(mut incoming: IntelPageEntry, previous: IntelPageEntry) -> IntelPageEntry {
        let mut other = previous;
        if incoming.submitted_at_tick < other.submitted_at_tick {
            std::mem::swap(&mut incoming, &mut other);
        }
        let mut prior: BTreeMap<_, _> = other.pois.into_iter().map(|p| (p.id.clone(), p)).collect();
        for poi in &mut incoming.pois {
            if let Some(old) = prior.remove(&poi.id) {
                if old.read_at_tick.unwrap_or(0) > poi.read_at_tick.unwrap_or(0) {
                    poi.read_at_tick = old.read_at_tick;
                    poi.resources = old.resources;
                    poi.hazard = old.hazard;
                }
            }
        }
        incoming
    }

    pub fn ingest(&mut self, page: IntelPage) -> bool {
        let end = self.offset.saturating_add(page.count);
        if page.intel_level < 1
            || page.current_tick < self.tick
            || page.offset.is_some_and(|offset| offset != self.offset)
            || page.count != page.entries.len() as i64
            || page.count > PAGE_SIZE
            || page.entries.iter().any(|e| {
                let mut ids = HashSet::new();
                e.system_id.trim().is_empty()
                    || !(0..=page.current_tick).contains(&e.submitted_at_tick)
                    || e.pois.iter().any(|p| {
                        !ids.insert(&p.id)
                            || p.read_at_tick
                                .is_some_and(|t| t < 0 || t > page.current_tick)
                    })
            })
            || page.total > MAX_ROWS
            || end > page.total
            || (page.count == 0 && end != page.total)
            || (self.offset > 0 && (self.total != page.total || self.level != page.intel_level))
        {
            return false;
        }
        if self.level != page.intel_level {
            self.reports.clear();
        }
        self.level = page.intel_level;
        self.tick = page.current_tick;
        self.total = page.total;
        let live: HashSet<_> = page.live_systems.into_iter().collect();
        // Coverage can disappear even when two pages share a server tick.
        // Never keep a live quantity solely on the strength of an older page.
        for (id, report) in &mut self.reports {
            report.live_coverage = live.contains(id);
        }
        for entry in page.entries {
            let id = entry.system_id.clone();
            self.seen.insert(id.clone());
            let entry = match self.reports.remove(&id) {
                Some(previous) => Self::merge(entry, previous.entry),
                None => entry,
            };
            self.reports.insert(
                id.clone(),
                Report {
                    entry,
                    queried_at_tick: self.tick,
                    live_coverage: live.contains(&id),
                },
            );
        }
        self.offset = end;
        if end == page.total {
            self.reports.retain(|id, _| self.seen.contains(id));
            self.seen.clear();
            self.offset = 0;
        }
        true
    }

    pub fn project(
        &self,
        player_id: String,
        faction_id: String,
        direct: &GalaxyData,
    ) -> FactionIntel {
        let mut galaxy = direct.clone();
        galaxy.invalidate_routes();
        let mut destinations = BTreeMap::new();
        for (id, report) in &self.reports {
            let entry = &report.entry;
            let system =
                galaxy
                    .system_records
                    .entry(id.clone())
                    .or_insert_with(|| SystemKnowledge {
                        id: id.clone(),
                        ..Default::default()
                    });
            system.name.get_or_insert_with(|| entry.name.clone());
            if system.empire.is_none() {
                system.empire.clone_from(&entry.empire);
            }
            // Direct observations use wall time, not game ticks. Never order
            // those clocks against one another or override authoritative absence.
            if !system.connections_complete && system.connections.is_empty() {
                let mut edges = BTreeSet::new();
                for edge in &entry.connections {
                    if !edge.system_id.trim().is_empty() && edge.system_id != *id {
                        destinations.insert(&edge.system_id, &edge.name);
                        edges.insert(edge.system_id.clone());
                    }
                }
                system.connections = edges.into_iter().collect();
            }
            let complete = system.pois_complete;
            for poi in &entry.pois {
                // No lifecycle or collapse tombstones in the jump graph.
                // Keep transient mouths as evidence only, never as destinations.
                if poi.id.trim().is_empty()
                    || poi.type_.to_ascii_lowercase().contains("wormhole")
                    || (complete && !direct.poi_records.contains_key(&poi.id))
                {
                    continue;
                }
                let record =
                    galaxy
                        .poi_records
                        .entry(poi.id.clone())
                        .or_insert_with(|| PoiKnowledge {
                            id: poi.id.clone(),
                            system_id: id.clone(),
                            info: PoiInfoData {
                                id: poi.id.clone(),
                                system_id: id.clone(),
                                name: poi.name.clone(),
                                poi_type: poi.type_.clone(),
                                class_name: poi.class.clone().unwrap_or_default(),
                                description: poi.description.clone().unwrap_or_default(),
                                x: Some(poi.position.x),
                                y: Some(poi.position.y),
                                base_id: poi.base_id.clone(),
                                base_name: poi.base_name.clone(),
                                has_base: poi.base_id.as_ref().is_some_and(|id| !id.is_empty()),
                                ..Default::default()
                            },
                            ..Default::default()
                        });
                if record.system_id != *id
                    || record.resources_complete
                    || !record.resources.is_empty()
                {
                    continue;
                }
                let live = matches!(
                    report.reading(self.tick, poi.read_at_tick),
                    Reading::Live(_)
                );
                let mut seen = HashSet::new();
                for r in &poi.resources {
                    if r.resource_id.is_empty() || !seen.insert(&r.resource_id) {
                        continue;
                    }
                    // Retain historical quantities in the report only. An
                    // undated or stale quantity cannot stand in for live stock.
                    record.resources.push(PoiResourceData {
                        resource_id: r.resource_id.clone(),
                        richness: Some(r.richness),
                        remaining: live.then_some(r.remaining),
                        remaining_display: if live {
                            r.remaining_display.clone().unwrap_or_default()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    });
                }
            }
        }
        // A connection names its destination but establishes no outbound
        // edges, visits, survey completeness or access rights there.
        for (id, name) in destinations {
            galaxy
                .system_records
                .entry(id.clone())
                .or_insert_with(|| SystemKnowledge {
                    id: id.clone(),
                    name: name.clone(),
                    ..Default::default()
                });
        }
        FactionIntel {
            player_id,
            faction_id,
            current_tick: self.tick,
            intel_level: self.level,
            next_offset: (self.offset != 0).then_some(self.offset),
            reports: self.reports.clone(),
            galaxy,
        }
    }
}
