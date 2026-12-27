//! RuntimeService observation ingestion and refresh-state application.

use super::super::*;

/// Oldest station pump quote reused for a docked pilot before a fresh `get_poi`.
const STATION_FUEL_MAX_AGE_SECS: i64 = 120;

fn system_scan_due(system: Option<&prayer_state::SystemKnowledge>, now: i64) -> bool {
    system.is_none_or(|s| !s.pois_complete ||
        s.last_scanned_unix.is_none_or(|at| now.saturating_sub(at) >= 3600))
}

#[test]
fn completed_system_scans_are_not_permanent() {
    let mut s = prayer_state::SystemKnowledge {
        pois_complete: true, last_scanned_unix: Some(100), ..Default::default()
    };
    assert!(!system_scan_due(Some(&s), 3699));
    assert!(system_scan_due(Some(&s), 3700));
    s.pois_complete = false;
    assert!(system_scan_due(Some(&s), 101));
}

pub(crate) fn should_refresh_owned_ships(
    has_state: bool,
    has_owned_ship_details: bool,
    previous_docked_at: Option<&str>,
    current_docked_at: Option<&str>,
) -> bool {
    !has_state || !has_owned_ship_details || (current_docked_at.is_some() && current_docked_at != previous_docked_at)
}

impl RuntimeService {
    /// Canonical entry point for query, mutation, refresh, status, and subscription observations.
    pub fn ingest_observations(&self, observations: impl IntoIterator<Item = StateObservation>, save_context: &'static str) -> Arc<WorldState> {
        for obs in observations { self.merge_observation_into_knowledge(&obs, save_context); }
        self.knowledge_state.snapshot()
    }

    /// Merge an observation into the shared knowledge store and publish for persistence when persisted facts change.
    pub fn merge_observation_into_knowledge(&self, observation: &StateObservation, save_context: &'static str) -> Arc<WorldState> {
        let incoming_markets: BTreeSet<_> = observation.world.market.station_markets.keys().cloned().collect();
        let needs_write = {
            let knowledge = self.knowledge_state.read();
            if self.knowledge_metadata.read().last_portal_cleanup.is_none_or(|t| t.elapsed().as_secs() >= 60)
                || observation_mutates_world(&knowledge, observation) {
                true
            } else {
                if observation_has_metadata_updates(observation) {
                    let mut metadata = self.knowledge_metadata.write();
                    apply_observation_metadata(&knowledge, &mut metadata, observation);
                }
                false
            }
        };
        let outcome = if needs_write {
            let mut knowledge = self.knowledge_state.write();
            let mut metadata = self.knowledge_metadata.write();
            let mut outcome = merge_knowledge_state_changes_with_metadata(&mut knowledge, &mut metadata, observation);
            if metadata.last_portal_cleanup.is_none_or(|t| t.elapsed().as_secs() >= 60) {
                metadata.last_portal_cleanup = Some(Instant::now());
                let now = crate::spacemolt_projection::observation_unix();
                let g = &knowledge.galaxy;
                let expired: Vec<_> = g.poi_records.iter().filter(|(_, p)| !g.current_poi(p, now))
                    .map(|(id, _)| id.clone()).collect();
                if !expired.is_empty() {
                    let g = Arc::make_mut(&mut knowledge.galaxy);
                    for id in expired { g.poi_records.remove(&id); }
                    outcome.world_changed = true;
                    outcome.persisted_changed = true;
                }
            }
            if outcome.world_changed {
                knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            }
            outcome
        } else {
            MergeOutcome::default()
        };
        let knowledge = self.knowledge_state.snapshot();
        if !incoming_markets.is_empty() {
            let retained: BTreeSet<_> = knowledge.station_markets.keys().cloned().collect();
            let missing: Vec<_> = incoming_markets.difference(&retained).cloned().collect();
            info!(save_context, incoming = incoming_markets.len(), retained = retained.len(), knowledge_version = knowledge.knowledge_version, "market lineage after knowledge merge");
            if !missing.is_empty() { warn!(?missing, "fresh market books disappeared during knowledge merge"); }
        }
        if outcome.persisted_changed {
            self.knowledge_persistence.publish_shared(Arc::clone(&knowledge), save_context);
        }
        knowledge
    }

    pub fn ingest_fetched_state(&self, session: &mut SessionHandle, obs: StateObservation, save_context: &'static str) {
        let knowledge = self.ingest_observations([obs.clone()], save_context);
        let preserve_core = obs.bot.state.location.system_id.is_none()
            && obs.bot.state.location.poi_id.is_none()
            && (obs.agents_fetched || obs.nearby_fetched || obs.wrecks_fetched || obs.missions_fetched
                || obs.ships_fetched || obs.commission_status_fetched || obs.docked_missions_fetched
                || obs.docked_storage_fetched || obs.docked_faction_storage_fetched
                || obs.docked_crafting_queue_fetched || obs.passengers_fetched || obs.docked_passengers_fetched);
        apply_live_state_inner(
            session, obs.bot.state, &knowledge, obs.docked_crafting_queue_fetched,
            obs.commission_status_fetched, obs.passengers_fetched, obs.docked_passengers_fetched, preserve_core,
        );
    }

    pub fn apply_refreshed_state(&self, id: Uuid, session: &mut SessionHandle, obs: StateObservation, is_halted: bool) {
        self.ingest_fetched_state(session, obs, "during refresh");
        if session.bot_id.is_none() {
            session.bot_id = session.actor.observed.player.id.as_deref()
                .or(session.actor.observed.player.username.as_deref())
                .map(str::trim).filter(|v| !v.is_empty()).map(BotId::from);
        }
        if let Some(bot_id) = session.bot_id.as_ref() {
            self.index_bot_id(id, bot_id);
        }
        if is_halted { session.last_halted_state_refresh = Some(Instant::now()); }
        session.last_state_refresh_completed_at = Some(Instant::now());
        session.touch_state();
        self.note_session_changed(id);
    }

    pub async fn refresh_state_for_host_loop(&self, id: Uuid, force: bool) -> Result<prayer_state::FleetEntry, SdkError> {
        let requested_at = Instant::now();
        let refresh_lock = Arc::clone(&self.get_session(id).await?.lock().await.state_refresh_lock);
        let _refresh_guard = refresh_lock.lock().await;

        let (account, cached, had_state, had_ships, scope) = {
            let h = self.get_session(id).await?;
            let s = h.lock().await;
            if !force && s.has_state && s.engine.snapshot().is_halted && s.last_halted_state_refresh.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                drop(s);
                return self.bot_snapshot(id).await;
            }
            (
                s.spacemolt_account.clone(),
                force && s.has_state && s.last_state_refresh_completed_at.is_some_and(|t| t >= requested_at),
                s.has_state,
                !s.actor.observed.owned_ship_details.is_empty(),
                s.hydrated_scope.clone(),
            )
        };
        if cached { return self.bot_snapshot(id).await; }
        let account = account.ok_or_else(|| SdkError::BadRequest("SpaceMolt account is not connected".into()))?;
        let identity = account.authenticated_player().map(|(_, v)| v);
        let scope = scope.filter(|s| s.0 == identity);
        let prev_docked = scope.as_ref().and_then(|s| s.1.clone());
        if scope.is_none() || force { self.publish_cached_actor(id).await; }

        if let Err(error) = account.reconcile_wallet().await { tracing::debug!(%id, %error, "wallet refresh deferred"); }
        let account_state = account.state();
        let location = account_state.location().ok().flatten().unwrap_or_default();
        info!(%id, account_id = account.id().unwrap_or("(none)"), sections = account_state.section_count(), system = location.system_id.as_deref().unwrap_or("(none)"), poi = location.poi_id.as_deref().unwrap_or("(none)"), "owned account refresh snapshot received");

        let mut projected = crate::spacemolt_projection::project_account_state(&account_state);
        let ships_fetched = if should_refresh_owned_ships(had_state, had_ships, prev_docked.as_deref(), projected.bot.location.docked_at.as_deref()) {
            match account.commands().spacemolt_ship().list_ships().await {
                Ok(res) => match res.into_typed() {
                    Ok(r) => { info!(%id, ships = r.ships.len(), "owned ships refreshed"); projected.bot.owned_ship_details = Arc::new(r.ships); true }
                    Err(error) => { warn!(%id, %error, "owned ship response could not be decoded"); false }
                },
                Err(error) => { warn!(%id, %error, "owned ship refresh failed"); false }
            }
        } else { false };

        if projected.bot.location.docked_at.is_some() {
            if let Some(poi_id) = projected.bot.location.poi_id.clone() {
                let base = projected.market_base_id.clone();
                let is_owner = self.market_subscription_owner_for_station(&poi_id).await == Some(id);
                if is_owner && !base.as_deref().is_some_and(|b| account.market(b).is_some()) {
                    match account.subscribe_market().await {
                        Ok(_) => info!(%id, %poi_id, "owned account market subscription seeded"),
                        Err(error) => warn!(%id, %poi_id, %error, "owned account market subscription failed"),
                    }
                }
                if let Some(book) = base.as_deref().and_then(|b| account.market(b)) {
                    crate::spacemolt_projection::project_market_book_from_client(&mut projected, &book);
                }
            }
        }
        if let Some(poi_id) = projected.bot.location.poi_id.clone() {
            let owns = self.observation_subscription_owner_for_poi(&poi_id).await == Some(id);
            if owns && !account.observation_subscribed() {
                if let Err(error) = account.subscribe_observation(false).await { warn!(%id, %poi_id, %error, "owned account observation subscription failed"); }
            } else if !owns && account.observation_subscribed() {
                if let Err(error) = account.unsubscribe_observation().await { warn!(%id, %poi_id, %error, "non-owner account observation unsubscribe failed"); }
            }
        } else if account.observation_subscribed() {
            if let Err(error) = account.unsubscribe_observation().await { warn!(%id, %error, "account observation unsubscribe failed"); }
        }
        if let Some(obs) = account.observation().as_ref() {
            crate::spacemolt_projection::project_observation_view_from_client(&mut projected, obs);
        }
        let docked_storage_fetched = self.refresh_docked_personal_storage_from_account(id, &mut projected).await;
        let docked_faction_storage_fetched = self.refresh_docked_faction_storage_from_account(id, &mut projected).await;
        let commands = account.commands().spacemolt();
        let (current_system, current_poi) = (projected.bot.location.system_id.clone(), projected.bot.location.poi_id.clone());

        let first_chart = scope.is_none() && account_state.player().ok().flatten().and_then(|p| p.stats).and_then(|s| s["frontier_systems_explored"].as_u64()).is_some_and(|n| n > 0);
        let missing_chart = location.frontier_tier.is_some() && scope.as_ref().is_none_or(|s| s.2 != current_poi)
            && current_system.as_ref().is_some_and(|sys| self.knowledge_state.read().galaxy.system_records.get(sys).is_none_or(|r| r.coordinates.is_none()));
        if first_chart || missing_chart {
            if let Err(error) = self.load_account_map(&account, true).await { warn!(%id, %error, "frontier chart refresh failed"); }
        }

        let prior_poi = current_poi.as_ref().and_then(|p| self.knowledge_state.read().galaxy.poi_records.get(p).cloned());
        let stale_fuel = projected.bot.location.docked_at.is_some() && prior_poi.as_ref().is_some_and(|poi| {
            (poi.info.has_base || poi.info.base_id.is_some())
                && poi.station_fuel.as_ref().is_none_or(|q| crate::spacemolt_projection::observation_unix() - q.observed_at_unix >= STATION_FUEL_MAX_AGE_SECS)
        });
        let needs_poi = current_poi.is_some() && (stale_fuel || prior_poi.as_ref().is_none_or(|poi| {
            !poi.info_complete || poi.info.name.trim().is_empty()
                || (poi.info.poi_type == "wormhole_entrance" && (poi.wormhole_inspected_unix.is_none() || scope.as_ref().is_none_or(|s| s.2 != current_poi)))
        }));
        if needs_poi {
            match commands.get_poi().await.map_err(|e| e.to_string()).and_then(|r| r.into_value().map_err(|e| e.to_string())) {
                Ok(val) => if let Some(galaxy) = crate::spacemolt_projection::project_get_poi_json(&val).filter(|g| {
                    let Some(pid) = current_poi.as_ref() else { return false };
                    let Some(poi) = g.poi_records.get(pid) else { return false };
                    current_system.as_ref() == Some(&poi.system_id)
                        && (poi.info.poi_type != "wormhole_entrance" || self.knowledge_state.read().galaxy.poi_records.get(pid) == prior_poi.as_ref())
                }) {
                    self.ingest_observations([StateObservation { world: prayer_runtime::snapshot::WorldObservation { galaxy: Arc::new(galaxy), ..Default::default() }, ..Default::default() }], "canonical current-POI hydration");
                } else {
                    warn!(%id, poi = current_poi.as_deref().unwrap_or("(none)"), "get_poi returned no projectable galaxy facts");
                },
                Err(error) => warn!(%id, poi = current_poi.as_deref().unwrap_or("(none)"), %error, "canonical current-POI hydration failed"),
            }
        }
        let now = crate::spacemolt_projection::observation_unix();
        let needs_system = current_system.as_deref().is_some_and(|sys| {
            system_scan_due(self.knowledge_state.read().galaxy.system_records.get(sys), now)
        });
        if needs_system {
            match commands.get_system().await.map_err(|e| e.to_string()).and_then(|r| r.into_value().map_err(|e| e.to_string())) {
                Ok(val) => if let Some(galaxy) = serde_json::from_value(val).ok().and_then(crate::spacemolt_projection::project_get_system_galaxy) {
                    self.ingest_observations([StateObservation { world: prayer_runtime::snapshot::WorldObservation { galaxy: Arc::new(galaxy), ..Default::default() }, ..Default::default() }], "canonical current-system hydration");
                } else {
                    warn!(%id, system = current_system.as_deref().unwrap_or("(none)"), "get_system returned no projectable galaxy facts");
                },
                Err(error) => warn!(%id, system = current_system.as_deref().unwrap_or("(none)"), %error, "canonical current-system hydration failed"),
            }
        }
        let passengers_fetched = match commands.list_passengers().await {
            Ok(r) => r.structured_content.map(|p| { crate::spacemolt_projection::project_aboard_passengers(&mut projected, p); true })
                .unwrap_or_else(|| { warn!(%id, "aboard passenger query returned no structured content"); false }),
            Err(error) => { warn!(%id, %error, "aboard passenger refresh failed"); false }
        };
        let docked_passengers_fetched = if projected.bot.location.docked_at.is_some() {
            match commands.list_station_passengers(None).await {
                Ok(r) => r.structured_content.map(|p| { crate::spacemolt_projection::project_station_passengers(&mut projected, p); true })
                    .unwrap_or_else(|| { warn!(%id, "station passenger query returned no structured content"); false }),
                Err(error) => { warn!(%id, %error, "station passenger refresh failed"); false }
            }
        } else { false };

        let mut observation = projected.into_observation();
        observation.ships_fetched = ships_fetched;
        observation.docked_storage_fetched = docked_storage_fetched;
        observation.docked_faction_storage_fetched = docked_faction_storage_fetched;
        observation.passengers_fetched = passengers_fetched;
        observation.docked_passengers_fetched = docked_passengers_fetched;

        let handle = self.get_session(id).await?;
        let mut s = handle.lock().await;
        if !s.spacemolt_account.as_ref().is_some_and(|a| a.same_handle(&account)) {
            return Err(SdkError::BadRequest("account changed during refresh".into()));
        }
        let latest = account.state();
        if account.authenticated_player().map(|(_, v)| v) != identity {
            return Err(SdkError::BadRequest("login changed during refresh".into()));
        }
        if latest.revision() != account_state.revision() {
            if !Self::usable_core(&latest) { return Err(SdkError::BadRequest("incomplete account during refresh".into())); }
            let mut cur = crate::spacemolt_projection::project_account_state(&latest).bot;
            let old = &observation.bot.state;
            if cur.location.system_id != old.location.system_id || cur.location.poi_id != old.location.poi_id
                || cur.location.docked_at != old.location.docked_at || cur.ship.id != old.ship.id || cur.player.id != old.player.id
            {
                drop(s);
                self.publish_cached_actor(id).await;
                return self.bot_snapshot(id).await;
            }
            cur.observation_nearby = old.observation_nearby.clone();
            cur.owned_ship_details = old.owned_ship_details.clone();
            cur.passengers = old.passengers.clone();
            observation.bot.state = cur;
        }
        s.hydrated_scope = Some((identity, observation.bot.state.location.docked_at.clone(), observation.bot.state.location.poi_id.clone()));
        let projection = Self::source_projection(&latest);
        let is_halted = s.engine.snapshot().is_halted;
        self.apply_refreshed_state(id, &mut s, observation, is_halted);
        s.actor.observation.observed_at_utc = Self::core_time(&latest);
        s.actor.observation.projection = projection;
        drop(s);
        self.bot_snapshot(id).await
    }

    pub(crate) fn source_projection(latest: &spacemolt_lib_rs::state::StateCache) -> prayer_state::Projection {
        let mut projection = prayer_state::Projection { revision: latest.revision(), tick: latest.tick(), ..Default::default() };
        for sec in spacemolt_lib_rs::protocol::StateSection::ALL {
            if let Some(info) = latest.freshness(sec) {
                projection.sections.insert(sec.as_str().into(), prayer_state::SectionObservation {
                    revision: latest.section_revision(sec), tick: latest.section_tick(sec),
                    observed_at: info.fresh_at.map(Into::into), dirty_since: info.dirty_since.map(Into::into),
                    source: info.source_query.clone(),
                });
            }
        }
        projection
    }
}
