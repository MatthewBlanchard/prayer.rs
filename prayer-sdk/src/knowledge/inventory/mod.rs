//! Canonical, read-only inventory/source projection.

use std::collections::HashSet;

use prayer_runtime::{BotState, GalaxyData};
use uuid::Uuid;

use super::{faction_station_storage_key, player_station_storage_key, RuntimeService, WorldState};

#[cfg(test)]
pub use prayer_runtime::knowledge::{
    inventory_availability, InventoryAvailability, InventoryAvailabilityReason,
};
pub use prayer_runtime::knowledge::{
    InventoryFreshnessPolicy, InventoryLocation, InventoryLot, InventoryLotId,
    InventoryObservation, InventoryOwner, InventoryOwnerSelector, InventoryProvenance,
    InventoryQuery, InventoryQueryError, InventorySource, InventorySourceMask,
};
#[derive(Debug, Clone, Default)]
pub struct InventoryIndex {
    lots: Vec<InventoryLot>,
    known_faction_locations: HashSet<(String, String)>,
}

impl InventoryIndex {
    pub fn project_canonical(knowledge: &WorldState, sessions: &[(Uuid, u64, BotState)]) -> Self {
        Self::project_canonical_with_metadata(knowledge, &Default::default(), sessions)
    }

    pub fn project_canonical_with_metadata(
        knowledge: &WorldState,
        metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata,
        sessions: &[(Uuid, u64, BotState)],
    ) -> Self {
        let mut index = Self::default();
        for (session_id, version, actor) in sessions {
            index.project_canonical_session(knowledge, metadata, *session_id, *version, actor);
        }
        index.project_canonical_markets(knowledge, sessions.first().map(|entry| &entry.2));
        index.project_canonical_passengers(knowledge, sessions.first().map(|entry| &entry.2));
        index
    }

    pub fn query_canonical<'a>(
        &'a self,
        actor: &BotState,
        galaxy: &GalaxyData,
        query: InventoryQuery<'_>,
    ) -> Result<Vec<&'a InventoryLot>, InventoryQueryError> {
        if query.sources.is_empty() {
            return Err(InventoryQueryError::EmptySourceMask);
        }
        debug_assert!(query.sources.has_only_known_sources());
        let location = query
            .location
            .map(|alias| {
                canonical_poi_for_actor(actor, galaxy, alias)
                    .ok_or_else(|| InventoryQueryError::UnresolvedLocation(alias.to_string()))
            })
            .transpose()?;
        Ok(self
            .lots
            .iter()
            .filter(|lot| {
                source_mask(&lot.source).is_some_and(|mask| query.sources.contains(mask))
                    && query.item_id.map_or(true, |item| item == lot.item_id)
                    && location
                        .as_ref()
                        .map_or(true, |poi| poi == &lot.location.poi_id)
                    && owner_matches(&lot.owner, query.owner.as_ref())
                    && (query.freshness == InventoryFreshnessPolicy::IncludeRemembered
                        || lot.observation.provenance == InventoryProvenance::Live)
            })
            .collect())
    }

    #[cfg(test)]
    pub fn availability(
        lot: &InventoryLot,
        reserved: i64,
        freshness: InventoryFreshnessPolicy,
    ) -> InventoryAvailability {
        inventory_availability(lot, reserved, freshness)
    }

    fn project_canonical_session(
        &mut self,
        knowledge: &WorldState,
        metadata: &prayer_runtime::knowledge::WorldRuntimeMetadata,
        session_id: Uuid,
        version: u64,
        actor: &BotState,
    ) {
        let owner_id = actor
            .player
            .id
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| actor.player.username.clone())
            .unwrap_or_default();
        let owner = InventoryOwner::Player {
            canonical_id: owner_id,
            display_name: actor.player.username.clone(),
        };
        let ship_poi = actor.effective_poi_id().unwrap_or("ship");
        for (item, quantity) in actor.cargo.iter() {
            self.push(
                item,
                *quantity,
                owner.clone(),
                location_for_actor(actor, &knowledge.galaxy, ship_poi),
                InventorySource::Cargo { session_id },
                InventoryProvenance::Live,
                Some(version),
            );
        }
        let mut remembered = std::collections::HashMap::new();
        for key in super::storage_player_keys_for_actor(actor) {
            if let Some(storage) = knowledge.storage_by_player.get(key) {
                for (poi, items) in storage {
                    let canonical = canonical_poi_for_actor(actor, &knowledge.galaxy, poi)
                        .unwrap_or_else(|| poi.clone());
                    remembered.entry(canonical).or_insert_with(|| items.clone());
                }
            }
        }
        for (poi, items) in remembered {
            let provenance =
                if metadata
                    .storage_fetched_at_by_key
                    .contains_key(&player_station_storage_key(
                        match &owner {
                            InventoryOwner::Player { canonical_id, .. } => canonical_id,
                            _ => unreachable!("personal storage owner must be a player"),
                        },
                        &poi,
                    ))
                {
                    InventoryProvenance::Live
                } else {
                    InventoryProvenance::Remembered
                };
            for (item, quantity) in items {
                self.push(
                    &item,
                    quantity,
                    owner.clone(),
                    location_for_actor(actor, &knowledge.galaxy, &poi),
                    InventorySource::PersonalStorage,
                    provenance,
                    None,
                );
            }
        }
        if let Some(faction) = actor
            .player
            .faction_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            if let Some(by_poi) = knowledge.faction_storage_by_faction_poi.get(faction) {
                for (poi, items) in by_poi {
                    let canonical = canonical_poi_for_actor(actor, &knowledge.galaxy, poi)
                        .unwrap_or_else(|| poi.clone());
                    self.known_faction_locations
                        .insert((faction.to_string(), canonical));
                    let provenance = if metadata
                        .faction_storage_fetched_at_by_key
                        .contains_key(&faction_station_storage_key(faction, poi))
                    {
                        InventoryProvenance::Live
                    } else {
                        InventoryProvenance::Remembered
                    };
                    for (item, quantity) in items {
                        self.push(
                            item,
                            *quantity,
                            InventoryOwner::Faction {
                                faction_id: faction.to_string(),
                            },
                            location_for_actor(actor, &knowledge.galaxy, poi),
                            InventorySource::FactionStorage,
                            provenance,
                            None,
                        );
                    }
                }
            }
        }
    }

    fn project_canonical_markets(&mut self, knowledge: &WorldState, actor: Option<&BotState>) {
        let Some(actor) = actor else {
            return;
        };
        for (poi, market) in &knowledge.station_markets {
            for (item, asks) in &market.sell_orders {
                for ask in asks {
                    self.push(
                        item,
                        ask.quantity,
                        InventoryOwner::Market,
                        location_for_actor(actor, &knowledge.galaxy, poi),
                        InventorySource::MarketAsk {
                            price_each: ask.price_each,
                            order_source: ask.source.clone(),
                        },
                        InventoryProvenance::Live,
                        None,
                    );
                }
            }
            for (item, bids) in &market.buy_orders {
                for bid in bids {
                    self.push(
                        item,
                        bid.quantity,
                        InventoryOwner::Market,
                        location_for_actor(actor, &knowledge.galaxy, poi),
                        InventorySource::MarketBid,
                        InventoryProvenance::Live,
                        None,
                    );
                }
            }
        }
    }

    fn project_canonical_passengers(&mut self, knowledge: &WorldState, actor: Option<&BotState>) {
        let Some(actor) = actor else {
            return;
        };
        for (station, board) in &knowledge.station_passengers {
            for passenger in board.waiting.iter() {
                self.push(
                    &passenger.citizen_id,
                    1,
                    InventoryOwner::Market,
                    location_for_actor(actor, &knowledge.galaxy, station),
                    InventorySource::Passenger,
                    InventoryProvenance::Live,
                    None,
                );
            }
        }
    }

    fn push(
        &mut self,
        item: &str,
        quantity: i64,
        owner: InventoryOwner,
        location: InventoryLocation,
        source: InventorySource,
        provenance: InventoryProvenance,
        version: Option<u64>,
    ) {
        let owner_key = match &owner {
            InventoryOwner::Player { canonical_id, .. } => canonical_id.as_str(),
            InventoryOwner::Faction { faction_id } => faction_id.as_str(),
            InventoryOwner::Market => "market",
        };
        let source_key = match &source {
            InventorySource::Cargo { session_id } => session_id.to_string(),
            InventorySource::PersonalStorage => "personal".into(),
            InventorySource::FactionStorage => "faction".into(),
            InventorySource::MarketAsk {
                price_each,
                order_source,
            } => format!(
                "ask:{price_each}:{}",
                order_source.as_deref().unwrap_or("real")
            ),
            InventorySource::MarketBid => "bid".into(),
            InventorySource::Passenger => "passenger".into(),
        };
        let id = InventoryLotId(format!(
            "{source_key}|{owner_key}|{}|{item}",
            location.poi_id
        ));
        self.lots.push(InventoryLot {
            id,
            item_id: item.to_string(),
            quantity,
            owner,
            location,
            source,
            observation: InventoryObservation {
                provenance,
                observed_at_unix: None,
                state_version: version,
            },
        });
    }
}

impl RuntimeService {
    pub fn economy_market_ask_candidates(
        &self,
        state: &prayer_runtime::economy::EconomyReadState,
        item_id: &str,
        max_price: i64,
    ) -> Vec<(String, i64, i64, Option<String>)> {
        let mut out = Vec::new();
        for (station, snapshot) in &state.market.station_markets {
            let mut orders = snapshot
                .sell_orders
                .get(item_id)
                .cloned()
                .unwrap_or_default();
            orders.sort_by_key(|order| order.price_each);
            for order in orders {
                if order.quantity <= 0 || order.price_each <= 0 || order.price_each > max_price {
                    continue;
                }
                out.push((station.clone(), order.quantity, order.price_each, order.source));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)));
        out
    }

    pub fn economy_personal_storage_quantity_at(
        &self,
        state: &prayer_runtime::economy::EconomyReadState,
        location: &str,
        item_id: &str,
    ) -> i64 {
        let knowledge = self.knowledge_state.read();
        let poi = state.galaxy.poi_id_for_base(location).unwrap_or(location);
        for owner in [state.player_id.as_deref(), state.username.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Some(quantity) = knowledge
                .storage_by_player
                .get(owner)
                .and_then(|by_poi| by_poi.get(poi).or_else(|| by_poi.get(location)))
                .and_then(|items| items.get(item_id))
                .copied()
            {
                return quantity.max(0);
            }
        }
        0
    }
}

fn canonical_poi_for_actor(actor: &BotState, galaxy: &GalaxyData, value: &str) -> Option<String> {
    if galaxy.poi_records.contains_key(value) || actor.effective_poi_id() == Some(value) {
        Some(value.to_string())
    } else {
        galaxy
            .poi_id_for_base(value)
            .or(Some(value))
            .map(str::to_string)
    }
}

fn location_for_actor(actor: &BotState, galaxy: &GalaxyData, poi: &str) -> InventoryLocation {
    let canonical = canonical_poi_for_actor(actor, galaxy, poi).unwrap_or_else(|| poi.to_string());
    let display_name = galaxy
        .poi_records
        .get(&canonical)
        .map(|poi| poi.info.name.clone())
        .filter(|name| !name.trim().is_empty());
    let system_id = galaxy
        .poi_records
        .get(&canonical)
        .map(|poi| poi.system_id.clone())
        .or_else(|| {
            (actor.effective_poi_id() == Some(canonical.as_str()))
                .then(|| actor.effective_system_id().map(str::to_string))
                .flatten()
        })
        .or_else(|| {
            galaxy
                .poi_records
                .get(&canonical)
                .map(|poi| poi.system_id.clone())
                .filter(|system| !system.trim().is_empty())
        });
    InventoryLocation {
        system_id,
        display_name,
        poi_id: canonical,
    }
}
fn source_mask(source: &InventorySource) -> Option<InventorySourceMask> {
    Some(match source {
        InventorySource::Cargo { .. } => InventorySourceMask::CARGO,
        InventorySource::PersonalStorage => InventorySourceMask::PERSONAL_STORAGE,
        InventorySource::FactionStorage => InventorySourceMask::FACTION_STORAGE,
        InventorySource::MarketAsk { .. } => InventorySourceMask::MARKET,
        InventorySource::MarketBid => InventorySourceMask::MARKET_BID,
        InventorySource::Passenger => InventorySourceMask::PASSENGER,
    })
}
fn owner_matches(owner: &InventoryOwner, selector: Option<&InventoryOwnerSelector<'_>>) -> bool {
    match selector {
        None => true,
        Some(InventoryOwnerSelector::Player(id)) => {
            matches!(owner, InventoryOwner::Player { canonical_id, display_name } if canonical_id == id || display_name.as_deref() == Some(*id))
        }
        Some(InventoryOwnerSelector::Faction(id)) => {
            matches!(owner, InventoryOwner::Faction { faction_id } if faction_id == id)
        }
        Some(InventoryOwnerSelector::Market) => matches!(owner, InventoryOwner::Market),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use super::*;

    fn actor() -> BotState {
        BotState {
            player: spacemolt_lib_rs::schema::V2GameStatePlayer {
                id: Some("player-1".into()),
                username: Some("LegacyName".into()),
                faction_id: Some("faction-1".into()),
                ..Default::default()
            },
            ..BotState::default()
        }
    }

    fn galaxy() -> Arc<GalaxyData> {
        let mut galaxy = GalaxyData::default();
        galaxy.poi_records.insert(
            "poi-station".into(),
            prayer_state::PoiKnowledge {
                id: "poi-station".into(),
                system_id: "sol".into(),
                info: prayer_state::PoiInfoData {
                    poi_type: "station".into(),
                    base_id: Some("base-station".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        Arc::new(galaxy)
    }

    fn knowledge() -> WorldState {
        WorldState {
            galaxy: galaxy(),
            storage_by_player: HashMap::from([
                (
                    "player-1".into(),
                    HashMap::from([("poi-station".into(), HashMap::from([("ore".into(), 7)]))]),
                ),
                (
                    "LegacyName".into(),
                    HashMap::from([("poi-other".into(), HashMap::from([("fuel".into(), 3)]))]),
                ),
            ]),
            faction_storage_by_faction_poi: HashMap::from([(
                "faction-1".into(),
                HashMap::from([("poi-station".into(), HashMap::from([("ore".into(), 11)]))]),
            )]),
            ..WorldState::default()
        }
    }

    #[test]
    fn canonical_projection_reads_actor_and_world_without_composition() {
        let mut actor = actor();
        actor.location.system_id = Some("sol".into());
        actor.location.poi_id = Some("poi-station".into());
        actor.cargo = Arc::new(HashMap::from([("cargo-item".into(), 5)]));
        let knowledge = knowledge();
        let mut metadata = prayer_runtime::knowledge::WorldRuntimeMetadata::default();
        metadata.storage_fetched_at_by_key.insert(
            player_station_storage_key("player-1", "poi-station"),
            std::time::Instant::now(),
        );
        let canonical_index = InventoryIndex::project_canonical_with_metadata(
            &knowledge,
            &metadata,
            &[(Uuid::nil(), 9, actor.clone())],
        );
        let lots = canonical_index
            .query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: None,
                    owner: None,
                    location: None,
                    sources: InventorySourceMask::ALL,
                    freshness: InventoryFreshnessPolicy::IncludeRemembered,
                },
            )
            .unwrap();
        assert!(lots.iter().any(|lot| lot.item_id == "cargo-item"
            && matches!(lot.source, InventorySource::Cargo { .. })));
        assert!(lots
            .iter()
            .any(|lot| lot.item_id == "ore"
                && lot.observation.provenance == InventoryProvenance::Live));
        assert!(lots.iter().any(|lot| lot.item_id == "fuel"
            && lot.observation.provenance == InventoryProvenance::Remembered));
    }

    #[test]
    fn live_empty_bucket_overrides_remembered_and_other_buckets_survive() {
        let actor = actor();
        let mut knowledge = knowledge();
        knowledge
            .storage_by_player
            .get_mut("player-1")
            .unwrap()
            .insert("poi-station".into(), HashMap::new());
        let mut metadata = prayer_runtime::knowledge::WorldRuntimeMetadata::default();
        metadata.storage_fetched_at_by_key.insert(
            player_station_storage_key("player-1", "poi-station"),
            std::time::Instant::now(),
        );
        let index = InventoryIndex::project_canonical_with_metadata(
            &knowledge,
            &metadata,
            &[(Uuid::nil(), 4, actor.clone())],
        );
        let personal = index
            .query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: None,
                    owner: Some(InventoryOwnerSelector::Player("player-1")),
                    location: None,
                    sources: InventorySourceMask::PERSONAL_STORAGE,
                    freshness: InventoryFreshnessPolicy::IncludeRemembered,
                },
            )
            .unwrap();
        assert!(!personal.iter().any(|lot| lot.item_id == "ore"));
        assert!(personal.iter().any(|lot| lot.item_id == "fuel"
            && lot.observation.provenance == InventoryProvenance::Remembered));
    }

    #[test]
    fn aliases_and_source_masks_are_strict() {
        let actor = actor();
        let knowledge = knowledge();
        let index =
            InventoryIndex::project_canonical(&knowledge, &[(Uuid::nil(), 1, actor.clone())]);
        let faction = index
            .query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: Some("ore"),
                    owner: Some(InventoryOwnerSelector::Faction("faction-1")),
                    location: Some("base-station"),
                    sources: InventorySourceMask::FACTION_STORAGE,
                    freshness: InventoryFreshnessPolicy::IncludeRemembered,
                },
            )
            .unwrap();
        assert_eq!(faction.len(), 1);
        assert!(matches!(faction[0].source, InventorySource::FactionStorage));
        assert_eq!(
            index.query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: None,
                    owner: None,
                    location: None,
                    sources: InventorySourceMask(0),
                    freshness: InventoryFreshnessPolicy::IncludeRemembered
                }
            ),
            Err(InventoryQueryError::EmptySourceMask)
        );
    }

    #[test]
    fn canonical_player_bucket_wins_over_legacy_at_same_location() {
        let actor = actor();
        let mut knowledge = knowledge();
        knowledge
            .storage_by_player
            .get_mut("LegacyName")
            .unwrap()
            .insert("poi-station".into(), HashMap::from([("ore".into(), 99)]));
        let index =
            InventoryIndex::project_canonical(&knowledge, &[(Uuid::nil(), 1, actor.clone())]);
        let lots = index
            .query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: Some("ore"),
                    owner: Some(InventoryOwnerSelector::Player("player-1")),
                    location: Some("poi-station"),
                    sources: InventorySourceMask::PERSONAL_STORAGE,
                    freshness: InventoryFreshnessPolicy::IncludeRemembered,
                },
            )
            .unwrap();
        assert_eq!(lots.iter().map(|lot| lot.quantity).sum::<i64>(), 7);
    }

    #[test]
    fn every_source_mask_and_all_union_are_selective() {
        let mut actor = actor();
        actor.cargo = Arc::new(HashMap::from([("cargo_item".into(), 1)]));
        let mut knowledge = knowledge();
        knowledge
            .storage_by_player
            .get_mut("player-1")
            .unwrap()
            .insert(
                "poi-station".into(),
                HashMap::from([("personal_item".into(), 2)]),
            );
        knowledge.station_markets.insert(
            "poi-station".into(),
            prayer_state::StationMarketData {
                sell_orders: HashMap::from([(
                    "market_item".into(),
                    vec![prayer_state::MarketOrder {
                        price_each: 3,
                        quantity: 4,
                        source: None,
                        my_quantity: None,
                    }],
                )]),
                ..Default::default()
            },
        );
        let index =
            InventoryIndex::project_canonical(&knowledge, &[(Uuid::nil(), 1, actor.clone())]);
        for (mask, predicate) in [
            (InventorySourceMask::CARGO, 0),
            (InventorySourceMask::PERSONAL_STORAGE, 1),
            (InventorySourceMask::FACTION_STORAGE, 2),
            (InventorySourceMask::MARKET, 3),
        ] {
            let lots = index
                .query_canonical(
                    &actor,
                    &knowledge.galaxy,
                    InventoryQuery {
                        item_id: None,
                        owner: None,
                        location: None,
                        sources: mask,
                        freshness: InventoryFreshnessPolicy::IncludeRemembered,
                    },
                )
                .unwrap();
            assert!(!lots.is_empty());
            assert!(lots.iter().all(|lot| match predicate {
                0 => matches!(lot.source, InventorySource::Cargo { .. }),
                1 => matches!(lot.source, InventorySource::PersonalStorage),
                2 => matches!(lot.source, InventorySource::FactionStorage),
                _ => matches!(lot.source, InventorySource::MarketAsk { .. }),
            }));
        }
        let all = index
            .query_canonical(
                &actor,
                &knowledge.galaxy,
                InventoryQuery {
                    item_id: None,
                    owner: None,
                    location: None,
                    sources: InventorySourceMask::ALL,
                    freshness: InventoryFreshnessPolicy::IncludeRemembered,
                },
            )
            .unwrap();
        assert!(all
            .iter()
            .any(|lot| matches!(lot.source, InventorySource::Cargo { .. })));
        assert!(all
            .iter()
            .any(|lot| matches!(lot.source, InventorySource::PersonalStorage)));
        assert!(all
            .iter()
            .any(|lot| matches!(lot.source, InventorySource::FactionStorage)));
        assert!(all
            .iter()
            .any(|lot| matches!(lot.source, InventorySource::MarketAsk { .. })));
    }

    #[test]
    fn availability_separates_stock_reservations_and_freshness() {
        let lot = InventoryLot {
            id: InventoryLotId("lot".into()),
            item_id: "ore".into(),
            quantity: 10,
            owner: InventoryOwner::Market,
            location: InventoryLocation {
                poi_id: "poi".into(),
                system_id: None,
                display_name: None,
            },
            source: InventorySource::MarketAsk {
                price_each: 2,
                order_source: None,
            },
            observation: InventoryObservation {
                provenance: InventoryProvenance::Remembered,
                observed_at_unix: None,
                state_version: None,
            },
        };
        let planning =
            InventoryIndex::availability(&lot, 4, InventoryFreshnessPolicy::IncludeRemembered);
        assert_eq!(
            (
                planning.observed,
                planning.reserved,
                planning.available,
                planning.executable
            ),
            (10, 4, 6, true)
        );
        let launch = InventoryIndex::availability(&lot, 4, InventoryFreshnessPolicy::LiveOnly);
        assert_eq!(
            (launch.available, launch.executable, launch.reason),
            (
                0,
                false,
                Some(InventoryAvailabilityReason::RememberedInventory)
            )
        );
    }

}
