//! Shared galaxy, commander, fleet, tax, and storage projections.

use super::super::*;
use crate::state_mapping::map_shared_runtime_world_state;

fn format_memory_lines(snapshot: &RuntimeSnapshot) -> Vec<String> {
    snapshot.memory.iter().map(|m| {
        let action = if m.args.is_empty() { m.action.clone() } else { format!("{} {}", m.action, m.args.join(" ")) };
        m.result_message.as_ref().filter(|s| !s.is_empty()).map_or(action.clone(), |msg| format!("{action} -> {msg}"))
    }).collect()
}

impl RuntimeService {
    pub async fn commander_versions(&self) -> (u64, u64) {
        (self.commander_state_sequence.load(Ordering::Acquire), self.knowledge_state.read().knowledge_version)
    }

    pub fn knowledge_version(&self) -> u64 { self.knowledge_state.read().knowledge_version }

    pub async fn commander_roster_snapshot(&self) -> Value {
        let (roster_version, state_version) = (self.roster_sequence.load(Ordering::Acquire), self.commander_state_sequence.load(Ordering::Acquire));
        let entries: Vec<_> = self.sessions.read().iter().map(|(id, s)| (*id, Arc::clone(s))).collect();
        let mut sessions = Vec::with_capacity(entries.len());
        for (id, handle) in entries {
            let s = handle.lock().await;
            sessions.push(serde_json::json!({ "id": id, "playerName": s.label, "stateVersion": s.state_version, "connected": s.spacemolt_account.is_some() }));
        }
        sessions.sort_by(|a, b| a["playerName"].as_str().cmp(&b["playerName"].as_str()));
        serde_json::json!({ "rosterVersion": roster_version, "stateVersion": state_version, "sessions": sessions })
    }

    pub async fn commander_knowledge_snapshot(&self) -> Result<Value, SdkError> {
        let k = self.knowledge_state.read();
        let galaxy = map_shared_runtime_world_state(&k.catalog, &k.galaxy, &k.wildlife_by_poi)?;
        let mut sightings: Vec<_> = k.agent_sightings.values().cloned().collect();
        sightings.sort_by(|a, b| b.last_seen_unix.cmp(&a.last_seen_unix).then_with(|| a.contact.username.cmp(&b.contact.username)));
        Ok(serde_json::json!({ "knowledgeVersion": k.knowledge_version, "world": { "galaxy": galaxy }, "social": map_social_bots(sightings) }))
    }

    pub async fn commander_session_state_delta(&self, since: u64) -> Result<Value, SdkError> {
        let state_version = self.commander_state_sequence.load(Ordering::Acquire);
        let changed: HashSet<_> = self.session_change_sequences.lock().iter().filter_map(|(id, &seq)| (seq > since).then_some(*id)).collect();
        let entries: Vec<_> = self.sessions.read().iter().filter(|(id, _)| since == 0 || changed.contains(id)).map(|(id, s)| (*id, Arc::clone(s))).collect();
        let mut local = Vec::with_capacity(entries.len());
        for (id, handle) in entries {
            let s = handle.lock().await;
            let snap = s.engine.snapshot();
            local.push((id, s.label.clone(), s.state_version, s.has_state.then(|| s.actor.observed.clone()), format_memory_lines(&snap), s.execution_status_lines()));
        }
        let knowledge = self.knowledge_state.read();
        let kv = knowledge.knowledge_version;
        let mut sessions = Vec::with_capacity(local.len());
        for (id, label, sv, live, memory, lines) in local {
            let state = live.map(|l| map_commander_session_state(&l, &world_read_state_with_metadata(&knowledge, &self.knowledge_metadata.read(), &l))).transpose()?;
            sessions.push(serde_json::json!({
                "id": id, "playerName": label, "stateVersion": sv, "knowledgeVersion": kv,
                "state": state, "memory": memory, "executionStatusLines": lines,
            }));
        }
        sessions.sort_by(|a, b| a["playerName"].as_str().cmp(&b["playerName"].as_str()));
        let removed: Vec<_> = self.session_tombstones.lock().iter().filter_map(|(seq, h)| (*seq > since).then_some(h.clone())).collect();
        Ok(serde_json::json!({ "baseline": since == 0, "stateVersion": state_version, "knowledgeVersion": kv, "sessions": sessions, "removedSessionHandles": removed }))
    }

    pub async fn commander_state_snapshot(&self) -> Result<CommanderStateResponse, SdkError> {
        let started = Instant::now();
        let knowledge = self.knowledge_state.read().clone();
        let counts = WorldKnowledgeCounts::from_knowledge(&knowledge);
        let entries: Vec<_> = self.sessions.read().iter().map(|(id, s)| (*id, s.clone())).collect();
        let mut sessions = Vec::with_capacity(entries.len());
        let (mut observed, mut mapped, mut omitted, mut state_version, mut world) = (0usize, 0usize, 0usize, 0u64, None);
        let (mut live_bytes, mut snap_bytes, mut mem_bytes, mut status_bytes) = (0usize, 0usize, 0usize, 0usize);

        for (_, handle) in &entries {
            let s = handle.lock().await;
            state_version = state_version.max(s.state_version);
            let snap = s.engine.snapshot();
            let memory = format_memory_lines(&snap);
            let state = if s.has_state {
                observed += 1;
                if self.options.memory_size_breakdown {
                    live_bytes = live_bytes.saturating_add(serialized_len(&s.actor.observed));
                    snap_bytes = snap_bytes.saturating_add(serialized_len(&snap));
                    mem_bytes = mem_bytes.saturating_add(serialized_len(&memory));
                    status_bytes = status_bytes.saturating_add(serialized_len(&s.status_lines));
                }
                let world_read = world_read_state_with_metadata(&knowledge, &self.knowledge_metadata.read(), &s.actor.observed);
                match map_commander_session_state(&s.actor.observed, &world_read) {
                    Ok(m) => {
                        mapped += 1;
                        if world.is_none() {
                            world = Some(CommanderWorldStateResponse {
                                galaxy: map_shared_runtime_world_state(&knowledge.catalog, &knowledge.galaxy, &knowledge.wildlife_by_poi)?,
                            });
                        }
                        Some(m)
                    }
                    Err(error) => {
                        omitted += 1;
                        warn!(session = %s.label, state_version = s.state_version, %error, "commander session state omitted");
                        None
                    }
                }
            } else { None };
            sessions.push(CommanderSessionStateResponse {
                player_name: s.label.clone(), state_version: s.state_version,
                knowledge_version: knowledge.knowledge_version, state, memory,
                execution_status_lines: s.execution_status_lines(),
            });
        }
        sessions.sort_by(|a, b| a.player_name.cmp(&b.player_name));
        let social = map_social_bots(self.agent_sightings_snapshot());
        info!(sessions_total = entries.len(), observed, mapped, omitted, state_version, knowledge_version = knowledge.knowledge_version, galaxy_systems = counts.galaxy_systems, galaxy_pois = counts.galaxy_pois, elapsed_ms = started.elapsed().as_millis(), "commander state snapshot built");
        if self.options.memory_size_breakdown {
            let kb = WorldKnowledgeByteBreakdown::from_knowledge(&knowledge);
            info!(sessions_total = entries.len(), observed, catalog_bytes = kb.catalog_bytes, galaxy_bytes = kb.galaxy_bytes, live_bytes, snap_bytes, mem_bytes, status_bytes, "commander retained state size breakdown");
        }
        Ok(CommanderStateResponse {
            state_version: self.commander_state_sequence.load(Ordering::Acquire),
            knowledge_version: knowledge.knowledge_version, world, sessions, social,
        })
    }

    pub async fn commander_fleet_snapshot(&self) -> Result<CommanderFleetResponse, SdkError> {
        let knowledge = self.knowledge_state.read().clone();
        let entries: Vec<_> = self.sessions.read().iter().map(|(id, s)| (*id, s.clone())).collect();
        let (mut sessions_observed, mut state_version) = (0usize, 0u64);
        let (mut owned_ships, mut garage_by_id) = (Vec::<RuntimeOwnedShipProjectionDto>::new(), HashMap::<String, RuntimeFactionGarageShipProjectionDto>::new());

        for (_, handle) in &entries {
            let s = handle.lock().await;
            state_version = state_version.max(s.state_version);
            if !s.has_state { continue; }
            sessions_observed += 1;
            let actor = &s.actor.observed;
            let owner_handle = s.label.clone();
            let owner_name = actor.player.username.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| owner_handle.clone());
            let (owner_id, faction_id, faction_tag) = (actor.player.id.clone().unwrap_or_default(), actor.player.faction_id.clone().unwrap_or_default(), actor.player.clan_tag.clone().unwrap_or_default());

            for mut ship in map_actor_owned_ships(actor) {
                ship.owner_handle = owner_handle.clone();
                ship.owner_kind = "personal".into();
                ship.owner_id = owner_id.clone();
                ship.owner_name = owner_name.clone();
                ship.faction_id = faction_id.clone();
                ship.faction_tag = faction_tag.clone();
                owned_ships.push(ship);
            }
            let garage_value = [actor.player.faction_id.as_deref(), actor.player.clan_tag.as_deref()]
                .into_iter().flatten().map(str::trim).filter(|k| !k.is_empty())
                .find_map(|k| knowledge.faction_garage_by_faction.get(k)).cloned().unwrap_or_default();
            for mut ship in map_faction_garage_value(&garage_value).ships {
                let ship_id = ship.ship.ship_id.trim().to_string();
                if ship_id.is_empty() { continue; }
                ship.owner_handle = owner_handle.clone();
                ship.faction_id = faction_id.clone();
                ship.faction_tag = faction_tag.clone();
                match garage_by_id.get_mut(&ship_id) {
                    Some(ex) if ex.base_id.trim().is_empty() && !ship.base_id.trim().is_empty() => *ex = ship,
                    Some(_) => {}
                    None => { garage_by_id.insert(ship_id, ship); }
                }
            }
        }
        let mut faction_garage_ships: Vec<_> = garage_by_id.into_values().collect();
        owned_ships.sort_by(|a, b| a.owner_handle.cmp(&b.owner_handle).then_with(|| b.ship.is_active.cmp(&a.ship.is_active)).then_with(|| a.ship.location.cmp(&b.ship.location)).then_with(|| a.ship.class_name.cmp(&b.ship.class_name)).then_with(|| a.ship.ship_id.cmp(&b.ship.ship_id)));
        faction_garage_ships.sort_by(|a, b| a.faction_tag.cmp(&b.faction_tag).then_with(|| a.ship.class_name.cmp(&b.ship.class_name)).then_with(|| a.ship.custom_name.cmp(&b.ship.custom_name)).then_with(|| a.ship.ship_id.cmp(&b.ship.ship_id)));
        Ok(CommanderFleetResponse {
            state_version, knowledge_version: knowledge.knowledge_version,
            sessions_observed, sessions_total: entries.len(), owned_ships, faction_garage_ships,
        })
    }

    pub async fn cached_tax_estimate(&self, id: Uuid) -> Result<Option<spacemolt_lib_rs::schema::TaxEstimateResponse>, SdkError> {
        {
            let h = self.get_session(id).await?;
            let guard = h.lock().await;
            if let Some(c) = &guard.tax_estimate_cache {
                if c.fetched_at.elapsed() < self.options.tax_estimate_ttl { return Ok(Some(c.value.clone())); }
            }
        }
        let response = self.spacemolt_account(id).await?.commands().spacemolt().get_tax_estimate().await.map_err(SdkError::from)?.into_typed().map_err(SdkError::from)?;
        self.get_session(id).await?.lock().await.tax_estimate_cache = Some(CachedTaxEstimate { fetched_at: Instant::now(), value: response.clone() });
        Ok(Some(response))
    }

    pub async fn commander_storage_snapshot(&self) -> Result<CommanderStorageResponse, SdkError> {
        let knowledge = self.knowledge_state.read().clone();
        let entries: Vec<_> = self.sessions.read().iter().map(|(id, s)| (*id, s.clone())).collect();
        let (mut sessions_observed, mut state_version) = (0usize, 0u64);
        let mut rows_by_key = HashMap::new();
        let market_prices = storage_market_prices(&MarketData { station_markets: knowledge.station_markets.clone(), ..Default::default() });

        for (id, handle) in &entries {
            let s = handle.lock().await;
            let sv = s.state_version;
            state_version = state_version.max(sv);
            if !s.has_state { continue; }
            sessions_observed += 1;
            let label = s.label.clone();
            let mut actor = s.actor.observed.as_ref().clone();
            Self::seed_state_identity_from_session(&mut actor, &s);
            drop(s);
            let owner_id = actor.player.id.clone();
            let owner_name = actor.player.username.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| label.clone());

            insert_storage_row(&mut rows_by_key, StorageRowAccumulator {
                item_id: "credits".into(), quantity: actor.player.credits.unwrap_or_default(), source_kind: "financial".into(),
                owner_id: owner_id.clone(), owner_name: owner_name.clone(), location_id: "wallet".into(),
                location_name: Some("wallet".into()), system_id: None, observed_by: vec![label.clone()], state_version: sv,
                details: Some(serde_json::json!({"kind": "credits", "label": "Wallet credits"})),
            });
            if let Some(fid) = actor.player.faction_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(t) = knowledge.faction_treasury_by_faction.get(fid) {
                    insert_storage_row(&mut rows_by_key, StorageRowAccumulator {
                        item_id: "credits".into(), quantity: t.treasury, source_kind: "financial".into(),
                        owner_id: Some(fid.into()), owner_name: t.faction_name.clone(), location_id: "faction_treasury".into(),
                        location_name: Some("faction treasury".into()), system_id: None, observed_by: vec![label.clone()], state_version: sv,
                        details: Some(serde_json::json!({"kind": "faction_treasury", "label": "Faction treasury", "faction_id": fid})),
                    });
                }
            }
            match self.cached_tax_estimate(*id).await {
                Ok(Some(tax)) if tax_estimate_net_owed(&tax) > 0 => insert_storage_row(&mut rows_by_key, StorageRowAccumulator {
                    item_id: "tax_estimate".into(), quantity: tax_estimate_net_owed(&tax), source_kind: "financial".into(),
                    owner_id: owner_id.clone(), owner_name: owner_name.clone(), location_id: "tax".into(),
                    location_name: Some("next assessment".into()), system_id: None, observed_by: vec![label.clone()], state_version: sv,
                    details: Some(serde_json::json!({"kind": "tax_estimate", "estimate": tax})),
                }),
                Ok(_) => {}
                Err(error) => debug!(session = %label, %error, "commander storage: tax estimate unavailable"),
            }

            let inventory = InventoryLens::project_canonical(&knowledge, &[(*id, sv, actor.clone())]);
            let mask = inventory::InventorySourceMask::CARGO | inventory::InventorySourceMask::PERSONAL_STORAGE | inventory::InventorySourceMask::FACTION_STORAGE;
            for lot in inventory.query_canonical(&actor, &knowledge.galaxy, inventory::InventoryQuery {
                item_id: None, owner: None, location: None, sources: mask, freshness: inventory::InventoryFreshnessPolicy::IncludeRemembered,
            }).expect("non-empty inventory source mask") {
                if matches!(lot.source, inventory::InventorySource::FactionStorage) && !knowledge.galaxy.is_station_poi(&lot.location.poi_id) { continue; }
                let jumps = || Some(serde_json::json!({"jumps": storage_location_jumps(&actor, &knowledge.galaxy, lot.location.system_id.as_deref())}));
                let (source_kind, oid, oname, details) = match (&lot.source, &lot.owner) {
                    (inventory::InventorySource::Cargo { .. }, inventory::InventoryOwner::Player { canonical_id, display_name }) =>
                        ("cargo", Some(canonical_id.clone()), display_name.clone().unwrap_or_else(|| owner_name.clone()), None),
                    (inventory::InventorySource::PersonalStorage, inventory::InventoryOwner::Player { canonical_id, display_name }) =>
                        ("personal", Some(canonical_id.clone()), display_name.clone().unwrap_or_else(|| owner_name.clone()), jumps()),
                    (inventory::InventorySource::FactionStorage, inventory::InventoryOwner::Faction { faction_id }) =>
                        ("faction", Some(faction_id.clone()), faction_id.clone(), jumps()),
                    _ => continue,
                };
                insert_storage_row(&mut rows_by_key, StorageRowAccumulator {
                    item_id: lot.item_id.clone(), quantity: lot.quantity, source_kind: source_kind.into(),
                    owner_id: oid, owner_name: oname, location_id: lot.location.poi_id.clone(),
                    location_name: lot.location.display_name.clone().or_else(|| (source_kind == "cargo").then(|| "ship".into())),
                    system_id: lot.location.system_id.clone(), observed_by: vec![label.clone()],
                    state_version: lot.observation.state_version.unwrap_or(sv), details,
                });
            }
        }

        let mut rows: Vec<_> = rows_by_key.into_values()
            .filter(|r| r.quantity > 0 || r.source_kind == "financial")
            .map(|r| {
                let key = storage_row_key(&r.source_kind, r.owner_id.as_deref().unwrap_or(&r.owner_name), &r.location_id, &r.item_id);
                let price = market_prices.get(&r.item_id);
                let (buy, sell) = (price.and_then(|p| p.median_buy_price), price.and_then(|p| p.median_sell_price));
                let compat = sell.or(buy);
                let src = price.map(|_| if matches!(r.item_id.as_str(), "credits" | "tax_estimate") { "credits".into() } else { "globalMedianBuySell".into() });
                CommanderStorageRowDto {
                    key, item_id: r.item_id, quantity: r.quantity,
                    unit_market_price: compat, total_market_value: compat.map(|p| p * r.quantity as f64),
                    unit_median_buy_price: buy, unit_median_sell_price: sell,
                    total_median_buy_value: buy.map(|p| p * r.quantity as f64), total_median_sell_value: sell.map(|p| p * r.quantity as f64),
                    market_price_source: src, source_kind: r.source_kind, owner_id: r.owner_id, owner_name: r.owner_name,
                    location_id: r.location_id, location_name: r.location_name, system_id: r.system_id,
                    observed_by: r.observed_by, state_version: r.state_version, details: r.details,
                }
            }).collect();
        rows.sort_by(|a, b| a.item_id.cmp(&b.item_id).then_with(|| b.quantity.cmp(&a.quantity)).then_with(|| a.source_kind.cmp(&b.source_kind)).then_with(|| a.owner_name.cmp(&b.owner_name)).then_with(|| a.location_id.cmp(&b.location_id)));
        Ok(CommanderStorageResponse {
            state_version, knowledge_version: knowledge.knowledge_version,
            sessions_observed, sessions_total: entries.len(), rows,
        })
    }
}
