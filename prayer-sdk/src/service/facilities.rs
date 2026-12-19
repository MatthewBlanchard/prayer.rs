use super::*;

impl RuntimeService {
    /// Refresh state via upstream get_status.
    pub async fn refresh_state(&self, id: Uuid) -> Result<prayer_state::FleetEntry, SdkError> {
        self.refresh_state_for_host_loop(id, false).await?;
        self.bot_snapshot(id).await
    }

    pub async fn refresh_facilities_for_session(&self, id: Uuid) -> Result<(), SdkError> {
        let (player_id, player_faction_id, latest_poi) = {
            let session = self.get_session(id).await?;
            let session = session.lock().await;
            let state = &session.actor.observed;
            (state.player.id.clone(), state.player.faction_id.clone(), state.location.poi_id.clone())
        };
        let now_unix = Utc::now().timestamp();
        let cached = latest_poi.as_deref().is_some_and(|poi| {
            self.knowledge_state.read().facilities_by_poi.get(poi)
                .is_some_and(|snapshot| facility_snapshot_fresh(snapshot, now_unix))
        });
        if !cached {
            let current = self.facility_query(id, "list").await.ok();
            let faction_current = self.facility_query(id, "faction_list").await.ok();
            if let Some(poi) = latest_poi.as_deref() {
                if current.is_some() && faction_current.is_some() {
                    self.remember_facility_snapshot(poi, PoiFacilitiesSnapshot { observed_at_unix: now_unix, current, faction_current });
                }
            }
        }
        let owned = self.facility_query(id, "owned").await.ok();
        let faction_owned = self.facility_query(id, "faction_owned").await.ok();
        let faction_id = match faction_owned.as_ref() {
            Some(spacemolt_lib_rs::schema::FacilityResponse::FacilityFactionOwnedResponse(resp)) => Some(resp.faction_id.clone()),
            _ => None,
        };
        self.remember_owned_facility_snapshots(
            player_id.as_deref(),
            owned.as_ref(),
            faction_id.as_deref().or(player_faction_id.as_deref()),
            faction_owned.as_ref(),
        );
        Ok(())
    }

    fn remember_owned_facility_snapshots(
        &self,
        player_id: Option<&str>,
        owned: Option<&spacemolt_lib_rs::schema::FacilityResponse>,
        faction_id: Option<&str>,
        faction_owned: Option<&spacemolt_lib_rs::schema::FacilityResponse>,
    ) {
        let player_id = player_id.filter(|id| !id.is_empty());
        let faction_id = faction_id.filter(|id| !id.is_empty());
        let needs_write = {
            let knowledge = self.knowledge_state.read();
            player_id.zip(owned).is_some_and(|(id, r)| knowledge.owned_facilities_by_player.get(id) != Some(r))
                || faction_id.zip(faction_owned).is_some_and(|(id, r)| knowledge.owned_facilities_by_faction.get(id) != Some(r))
        };
        if !needs_write {
            return;
        }
        let changed = {
            let mut knowledge = self.knowledge_state.write();
            let mut changed = false;
            if let (Some(id), Some(response)) = (player_id, owned) {
                if knowledge.owned_facilities_by_player.get(id) != Some(response) {
                    knowledge
                        .owned_facilities_by_player
                        .insert(id.to_string(), response.clone());
                    changed = true;
                }
            }
            if let (Some(id), Some(response)) = (faction_id, faction_owned) {
                if knowledge.owned_facilities_by_faction.get(id) != Some(response) {
                    knowledge
                        .owned_facilities_by_faction
                        .insert(id.to_string(), response.clone());
                    changed = true;
                }
            }
            if changed {
                knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            }
            changed
        };
        if changed {
            self.knowledge_persistence
                .publish_shared(self.knowledge_state.snapshot(), "after owned facility snapshot");
        }
    }

    pub async fn facility_query(
        &self,
        id: Uuid,
        action: &str,
    ) -> Result<spacemolt_lib_rs::schema::FacilityResponse, SdkError> {
        let account = self.spacemolt_account(id).await?;
        let commands = account.commands().spacemolt_facility();
        let result: spacemolt_lib_rs::schema::FacilityResponse = match action {
            "list" => commands
                .list()
                .await
                .map_err(SdkError::from)?
                .into_typed()
                .map_err(SdkError::from)?
                .into(),
            "faction_list" => commands
                .faction_list()
                .await
                .map_err(SdkError::from)?
                .into_typed()
                .map_err(SdkError::from)?
                .into(),
            "owned" => commands
                .owned()
                .await
                .map_err(SdkError::from)?
                .into_typed()
                .map_err(SdkError::from)?
                .into(),
            "faction_owned" => commands
                .faction_owned()
                .await
                .map_err(SdkError::from)?
                .into_typed()
                .map_err(SdkError::from)?
                .into(),
            _ => {
                return Err(SdkError::BadRequest(format!(
                    "unsupported facility query '{action}'"
                )))
            }
        };
        warn!(%id, action = %action, "facilities upstream response decoded as generated type");
        Ok(result)
    }

    pub fn remember_facility_snapshot(&self, poi: &str, snapshot: PoiFacilitiesSnapshot) {
        if self.knowledge_state.read().facilities_by_poi.get(poi).map(Arc::as_ref) == Some(&snapshot) {
            return;
        }
        let changed = {
            let mut knowledge = self.knowledge_state.write();
            if knowledge.facilities_by_poi.get(poi).map(Arc::as_ref) == Some(&snapshot) {
                return;
            }
            Arc::make_mut(&mut knowledge.facilities_by_poi)
                .insert(poi.to_string(), Arc::new(snapshot.clone()));
            Arc::make_mut(&mut knowledge.galaxy)
                .facilities_by_poi
                .insert(poi.to_string(), snapshot);
            knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            true
        };
        if changed {
            self.knowledge_persistence
                .publish_shared(self.knowledge_state.snapshot(), "after facility snapshot");
        }
    }

    pub fn invalidate_facility_snapshot_for_poi(&self, poi: Option<&str>) {
        let Some(poi) = poi.filter(|poi| !poi.trim().is_empty()) else {
            return;
        };
        if !self.knowledge_state.read().facilities_by_poi.contains_key(poi) {
            return;
        }
        let changed = {
            let mut knowledge = self.knowledge_state.write();
            if Arc::make_mut(&mut knowledge.facilities_by_poi).remove(poi).is_none() {
                return;
            }
            Arc::make_mut(&mut knowledge.galaxy)
                .facilities_by_poi
                .remove(poi);
            knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            true
        };
        if changed {
            self.knowledge_persistence
                .publish_shared(self.knowledge_state.snapshot(), "after facility invalidation");
        }
    }

    pub fn invalidate_owned_facility_snapshots(
        &self,
        player_id: Option<&str>,
        faction_id: Option<&str>,
    ) {
        let has_any = {
            let knowledge = self.knowledge_state.read();
            player_id.is_some_and(|id| knowledge.owned_facilities_by_player.contains_key(id))
                || faction_id.is_some_and(|id| knowledge.owned_facilities_by_faction.contains_key(id))
        };
        if !has_any {
            return;
        }
        let changed = {
            let mut knowledge = self.knowledge_state.write();
            let player_removed = player_id
                .is_some_and(|id| knowledge.owned_facilities_by_player.remove(id).is_some());
            let faction_removed = faction_id
                .is_some_and(|id| knowledge.owned_facilities_by_faction.remove(id).is_some());
            if !player_removed && !faction_removed {
                return;
            }
            knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
            true
        };
        if changed {
            self.knowledge_persistence
                .publish_shared(self.knowledge_state.snapshot(), "after owned facility invalidation");
        }
    }

    pub fn invalidate_station_passengers_for_poi(&self, poi: Option<&str>) {
        let Some(poi) = poi.map(str::trim).filter(|poi| !poi.is_empty()) else {
            return;
        };
        let removed_freshness = self
            .knowledge_metadata
            .write()
            .station_passengers_fetched_at_by_station
            .remove(poi)
            .is_some();
        let has_board = self.knowledge_state.read().station_passengers.contains_key(poi);
        if !has_board && !removed_freshness {
            return;
        }
        let mut knowledge = self.knowledge_state.write();
        let removed_board = knowledge.station_passengers.remove(poi).is_some();
        if removed_board || removed_freshness {
            knowledge.knowledge_version = knowledge.knowledge_version.saturating_add(1);
        }
    }
}
