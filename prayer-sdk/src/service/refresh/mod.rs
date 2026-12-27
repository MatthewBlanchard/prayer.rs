//! Idle-session, faction-garage, market-watcher, and mobile-capital refresh loops.

use super::*;

impl RuntimeService {
    pub fn start_idle_session_refresher(self: Arc<Self>) {
        let intel_service = Arc::clone(&self);
        self.spawn_background(async move { intel_service.run_intel_refresh().await });
        let market_service = Arc::clone(&self);
        self.spawn_background(async move {
            let Some(mut market_rx) = market_service.market_update_rx.lock().take() else {
                warn!("market update batcher already started");
                return;
            };
            while let Some(first) = market_rx.recv().await {
                let mut dirty = HashSet::from([first]);
                tokio::time::sleep(MARKET_UPDATE_BATCH_WINDOW).await;
                while let Ok(id) = market_rx.try_recv() {
                    dirty.insert(id);
                }
                market_service.flush_market_update_batch(dirty).await;
                if market_service.is_shutting_down() {
                    break;
                }
            }
        });

        // A delayed remote enrichment must never prevent publication of
        // already received pushes. Coalesce the slow work once per account.
        let Some(mut events) = self.account_state_rx.lock().take() else {
            return;
        };
        let pending = Arc::new(ParkingMutex::new(HashSet::<Uuid>::new()));
        let wake = Arc::new(Notify::new());
        let fast = Arc::clone(&self);
        let dirty = pending.clone();
        let notify = wake.clone();
        self.spawn_background(async move {
            let mut tasks = tokio::task::JoinSet::new();
            let mut active = HashMap::new();
            let mut waiting = HashSet::new();
            loop {
                tokio::select! {
                    _ = fast.shutdown_requested() => break,
                    next = events.recv() => {
                        let Some(first) = next else { break };
                        let mut batch = HashSet::from([first]);
                        for _ in 0..1023 {
                            let Ok(id) = events.try_recv() else { break };
                            batch.insert(id);
                        }
                        dirty.lock().extend(batch.iter().copied());
                        notify.notify_one();
                        waiting.extend(batch);
                    }
                    Some(result) = tasks.join_next_with_id(), if !tasks.is_empty() => {
                        let key = match result {
                            Ok((key, ())) => key,
                            Err(err) => {
                                warn!(error = %err, "cached observation task failed");
                                err.id()
                            }
                        };
                        active.remove(&key);
                    }
                }
                // One locked session must not block other sessions or occupy
                // all workers when many events arrive for that same account.
                while tasks.len() < 4 {
                    let Some(id) = waiting
                        .iter()
                        .copied()
                        .find(|id| !active.values().any(|busy| busy == id))
                    else {
                        break;
                    };
                    waiting.remove(&id);
                    let svc = fast.clone();
                    let task = tasks.spawn(async move { svc.publish_cached_actor(id).await });
                    active.insert(task.id(), id);
                }
            }
        });

        let service = Arc::clone(&self);
        self.spawn_background(async move {
            let mut interval = tokio::time::interval(IDLE_SESSION_REFRESH_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                if service.is_shutting_down() {
                    break;
                }
                tokio::select! {
                    _ = service.shutdown_requested() => break,
                    _ = interval.tick() => service.refresh_idle_sessions_once().await,
                    _ = wake.notified() => {
                        let changed_ids = std::mem::take(&mut *pending.lock());
                        for id in changed_ids {
                            if let Err(err) = service.refresh_state_for_host_loop(id, false).await {
                                debug!(%id, error = %err, "account state event projection failed");
                            }
                        }
                    }
                }
            }
        });
    }

    pub(super) async fn flush_market_update_batch(&self, dirty: HashSet<String>) {
        let mut updates = HashMap::new();
        // A remote push names a base. Project it at the local owner's POI,
        // which need not equal either the base ID or the observer's POI.
        let owners: Vec<_> = self.market_watchers.lock().values().copied().collect();
        for id in owners {
            let Ok(session) = self.get_session(id).await else {
                continue;
            };
            let account = session.lock().await.spacemolt_account.clone();
            let Some(account) = account else { continue };
            if !account.location().and_then(|l| l.docked_at).is_some_and(|b| dirty.contains(&b)) { continue; }
            let mut projected =
                crate::spacemolt_projection::project_account_state(&account.state());
            let Some(base_id) = projected.market_base_id.clone() else {
                continue;
            };
            let Some(book) = account.market(&base_id) else {
                continue;
            };
            crate::spacemolt_projection::project_market_book_from_client(&mut projected, &book);
            for (k, v) in projected.world.market.station_markets.iter() {
                updates.insert(k.clone(), Arc::clone(v));
            }
        }
        if updates.is_empty() {
            return;
        }

        let needs_write = {
            let knowledge = self.knowledge_state.read();
            updates.iter().any(|(station_id, snapshot)| {
                !knowledge
                    .station_markets
                    .get(station_id)
                    .is_some_and(|known| {
                        prayer_runtime::knowledge::station_market_snapshot_eq(known, snapshot)
                    })
            })
        };
        if !needs_write {
            return;
        }
        let mut knowledge = self.knowledge_state.write();
        let mut changed = false;
        for (station_id, snapshot) in updates {
            if !knowledge
                .station_markets
                .get(&station_id)
                .is_some_and(|known| {
                    prayer_runtime::knowledge::station_market_snapshot_eq(known, &snapshot)
                })
            {
                Arc::make_mut(&mut knowledge.station_markets).insert(station_id, snapshot);
                changed = true;
            }
        }
        if changed {
            knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
        }
    }

    pub async fn refresh_idle_sessions_once(self: &Arc<Self>) {
        if let Err(err) = self.refresh_mobile_capital_location_once().await {
            warn!(error = %err, "mobile base location refresh failed");
        }
        self.reconcile_refresh_watchers().await;
        self.refresh_faction_garages_once().await;
        let ids: Vec<Uuid> = self.sessions.read().keys().copied().collect();
        for id in ids {
            let (connected, player_id, faction_id, poi_id) = match self.get_session(id).await {
                Ok(session) => {
                    let session = session.lock().await;
                    (
                        session.spacemolt_account.is_some(),
                        session.actor.observed.player.id.clone(),
                        session.actor.observed.player.faction_id.clone(),
                        session.actor.observed.location.poi_id.clone(),
                    )
                }
                Err(_) => (false, None, None, None),
            };
            if !connected {
                debug!(%id, "idle session refresh skipped: SpaceMolt account is not connected");
                continue;
            }
            if let Err(err) = self.refresh_idle_session(id).await {
                warn!(%id, error = %err, "idle session refresh failed");
            }
            if let Err(err) = self.refresh_chat_knowledge(id).await {
                debug!(%id, error = %err, "chat history hydration failed");
            }
            if let Err(err) = self.refresh_faction_knowledge(id).await {
                if faction_id.as_deref().is_some_and(|f| !f.trim().is_empty()) {
                    warn!(%id, error = %err, "faction hydration failed");
                } else {
                    debug!(%id, error = %err, "faction hydration failed");
                }
            }
            let facilities_missing = {
                let knowledge = self.knowledge_state.read();
                player_id
                    .as_ref()
                    .is_some_and(|key| !knowledge.owned_facilities_by_player.contains_key(key))
                    || faction_id
                        .as_ref()
                        .is_some_and(|key| !knowledge.owned_facilities_by_faction.contains_key(key))
                    || poi_id
                        .as_ref()
                        .is_some_and(|key| !knowledge.facilities_by_poi.contains_key(key))
            };
            if facilities_missing {
                if let Err(err) = self.refresh_facilities_for_session(id).await {
                    debug!(%id, error = %err, "initial facility hydration failed");
                }
            }
        }
    }

    pub async fn refresh_faction_garages_once(&self) {
        let watchers: Vec<(String, Uuid)> = self
            .faction_garage_watchers_by_key
            .lock()
            .iter()
            .map(|(key, id)| (key.clone(), *id))
            .collect();

        for (faction_key, id) in watchers {
            let fresh = {
                let metadata = self.knowledge_metadata.read();
                metadata
                    .faction_garage_fetched_at_by_key
                    .get(&faction_key)
                    .is_some_and(|at| at.elapsed() < IDLE_SESSION_REFRESH_INTERVAL)
            };
            if fresh {
                continue;
            }

            let Some(()) = ({
                match self.get_session(id).await {
                    Ok(session) => {
                        let session = session.lock().await;
                        if current_faction_key(&session).as_deref() == Some(faction_key.as_str()) {
                            Some(())
                        } else {
                            None
                        }
                    }
                    Err(err) => {
                        warn!(
                            %id,
                            faction_key,
                            error = %err,
                            "faction garage global refresh skipped; watcher session unavailable"
                        );
                        None
                    }
                }
            }) else {
                continue;
            };

            let account = match self.spacemolt_account(id).await {
                Ok(account) => account,
                Err(err) => {
                    warn!(%id, faction_key, error = %err, "faction garage global refresh failed");
                    continue;
                }
            };
            match account
                .commands()
                .spacemolt_faction()
                .garages()
                .await
                .map_err(SdkError::from)
            {
                Ok(result) => {
                    let Some(response) = result.structured_content else {
                        warn!(%id, faction_key, "faction garage response omitted structured content");
                        continue;
                    };
                    let garage = crate::spacemolt_projection::project_faction_garages(response);
                    let runner_count = garage
                        .ships
                        .iter()
                        .filter(|ship| {
                            ship.ship.class_id.eq_ignore_ascii_case("runner")
                                || ship
                                    .ship
                                    .class_name
                                    .as_deref()
                                    .is_some_and(|name| name.eq_ignore_ascii_case("runner"))
                        })
                        .count();
                    self.knowledge_metadata
                        .write()
                        .faction_garage_fetched_at_by_key
                        .insert(faction_key.clone(), Instant::now());
                    let changed = if self.knowledge_state.read().faction_garage_by_faction.get(&faction_key)
                        != Some(&garage)
                    {
                        let mut knowledge = self.knowledge_state.write();
                        let changed =
                            knowledge.faction_garage_by_faction.get(&faction_key) != Some(&garage);
                        if changed {
                            knowledge
                                .faction_garage_by_faction
                                .insert(faction_key.clone(), garage.clone());
                            knowledge.knowledge_version =
                                knowledge.knowledge_version.saturating_add(1);
                        }
                        changed
                    } else {
                        false
                    };
                    if changed {
                        self.knowledge_persistence
                            .publish_shared(self.knowledge_state.snapshot(), "after faction garage global refresh");
                    }
                    info!(
                        %id,
                        faction_key,
                        garage_ships = garage.ships.len(),
                        runner_count,
                        changed,
                        "faction garage global refresh parsed"
                    );
                }
                Err(err) => {
                    warn!(
                        %id,
                        faction_key,
                        error = %err,
                        "faction garage global refresh failed"
                    );
                }
            }
        }
    }

    pub async fn refresh_mobile_capital_location_once(&self) -> Result<(), SdkError> {
        let location = tokio::time::timeout(
            MOBILE_BASE_LOOKUP_TIMEOUT,
            self.spacemolt_client.mobile_base_location(),
        )
        .await
        .map_err(|_| SdkError::BadRequest("mobile base lookup timed out".to_string()))?
        .map_err(SdkError::from)?;

        let system = location.system.trim();
        if system.is_empty() {
            return Err(SdkError::BadRequest(
                "mobile base location response did not include a system".to_string(),
            ));
        }

        let changed = if mobile_capital_needs_update(&self.knowledge_state.read().galaxy, system) {
            let mut knowledge = self.knowledge_state.write();
            if mobile_capital_needs_update(&knowledge.galaxy, system) {
                let mut galaxy = knowledge.galaxy.as_ref().clone();
                let changed = apply_mobile_capital_location(&mut galaxy, system);
                if changed {
                    galaxy.precompute_routes();
                    knowledge.galaxy = Arc::new(galaxy);
                    knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
                }
                changed
            } else {
                false
            }
        } else {
            false
        };

        if changed {
            self.knowledge_persistence
                .publish_shared(self.knowledge_state.snapshot(), "after mobile base refresh");
        }
        if changed {
            info!(system, "mobile base location updated");
        }
        Ok(())
    }

    pub async fn reconcile_refresh_watchers(&self) {
        let sessions: Vec<(Uuid, Arc<Mutex<SessionHandle>>)> = self
            .sessions
            .read()
            .iter()
            .map(|(id, session)| (*id, Arc::clone(session)))
            .collect();
        let mut docked_by_station: HashMap<String, Vec<Uuid>> = HashMap::new();
        let mut observation_by_poi: HashMap<String, Vec<Uuid>> = HashMap::new();
        let mut faction_storage_by_key: HashMap<String, Vec<Uuid>> = HashMap::new();
        let mut faction_garage_by_key: HashMap<String, Vec<Uuid>> = HashMap::new();
        for (id, session) in sessions {
            let session = session.lock().await;
            if let Some(account) = session.spacemolt_account.as_ref() {
                if let Some(poi_id) = account
                    .state()
                    .location()
                    .ok()
                    .flatten()
                    .and_then(|loc| loc.poi_id)
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    observation_by_poi
                        .entry(poi_id.to_string())
                        .or_default()
                        .push(id);
                }
            }
            // Market snapshots, market watchers, and passenger boards are all
            // keyed by the docked POI id (the actor's canonical location).
            if let Some(station_id) = docked_station_key(&session) {
                docked_by_station.entry(station_id).or_default().push(id);
            }
            if let Some(key) = current_faction_station_storage_key(&session) {
                faction_storage_by_key.entry(key).or_default().push(id);
            }
            if let Some(key) = current_faction_key(&session) {
                faction_garage_by_key.entry(key).or_default().push(id);
            }
        }

        for candidates in docked_by_station.values_mut() {
            candidates.sort();
        }
        for candidates in observation_by_poi.values_mut() {
            candidates.sort();
        }
        for candidates in faction_storage_by_key.values_mut() {
            candidates.sort();
        }
        for candidates in faction_garage_by_key.values_mut() {
            candidates.sort();
        }
        let occupied_stations: HashSet<String> = docked_by_station.keys().cloned().collect();

        {
            let mut watchers = self.market_watchers.lock();
            watchers.retain(|station_id, watcher| {
                docked_by_station
                    .get(station_id)
                    .is_some_and(|candidates| candidates.contains(watcher))
            });
            for (station_id, candidates) in docked_by_station.clone() {
                if let Some(candidate) = candidates.first().copied() {
                    watchers.entry(station_id).or_insert(candidate);
                }
            }
        }
        {
            let mut watchers = self.faction_storage_watchers_by_key.lock();
            reconcile_watchers_for_key(&mut watchers, faction_storage_by_key);
        }
        {
            let mut watchers = self.observation_watchers_by_poi.lock();
            reconcile_watchers_for_key(&mut watchers, observation_by_poi);
        }
        {
            let mut watchers = self.faction_garage_watchers_by_key.lock();
            reconcile_watchers_for_key(&mut watchers, faction_garage_by_key);
        }

        self.knowledge_metadata
            .write()
            .station_passengers_fetched_at_by_station
            .retain(|station_id, _| occupied_stations.contains(station_id));
        let needs_prune = {
            let knowledge = self.knowledge_state.read();
            knowledge.station_markets.keys().any(|station_id| !occupied_stations.contains(station_id))
                || knowledge.station_passengers.keys().any(|station_id| !occupied_stations.contains(station_id))
        };
        if needs_prune {
            let mut knowledge = self.knowledge_state.write();
            let before = knowledge.station_markets.len();
            let mut pruned_market_stations = Vec::new();
            Arc::make_mut(&mut knowledge.station_markets).retain(|station_id, _| {
                if occupied_stations.contains(station_id) {
                    true
                } else {
                    pruned_market_stations.push(station_id.clone());
                    false
                }
            });
            let before_passengers = knowledge.station_passengers.len();
            knowledge
                .station_passengers
                .retain(|station_id, _| occupied_stations.contains(station_id));
            if knowledge.station_markets.len() != before
                || knowledge.station_passengers.len() != before_passengers
            {
                if !pruned_market_stations.is_empty() {
                    pruned_market_stations.sort();
                    warn!(
                        ?pruned_market_stations,
                        ?occupied_stations,
                        before_station_count = before,
                        after_station_count = knowledge.station_markets.len(),
                        "market lineage pruned station books during watcher reconciliation"
                    );
                }
                knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            }
        }
    }

    pub async fn refresh_idle_session(&self, id: Uuid) -> Result<(), SdkError> {
        if self.script_run_info(id).await.is_some() {
            return Ok(());
        }

        // A drift has no arrival tick. Refresh its coordinates even when
        // nothing else has changed in the account cache.
        let account = self.get_session(id).await?.lock().await.spacemolt_account.clone();
        if let Some(account) = account.filter(|a| a.location().is_some_and(|l| l.transit_type.as_deref() == Some("pathfinder"))) {
            account.refresh_sections(&[spacemolt_lib_rs::StateSection::Location]).await?;
        }
        self.refresh_state_for_host_loop(id, false).await?;

        if self.script_run_info(id).await.is_some() {
            return Ok(());
        }

        let session = self.get_session(id).await?;
        let session = session.lock().await;

        let should_run_combat = session.actor.observed.in_battle;
        drop(session);
        if should_run_combat && self.script_run_info(id).await.is_none() {
            let step = self.execute_step_inner(id, None).await?;
            if step.executed {
                debug!(
                    %id,
                    command = step.command_action.as_deref().unwrap_or("(unknown)"),
                    "idle combat interrupt step executed"
                );
            }
        }
        Ok(())
    }

}
