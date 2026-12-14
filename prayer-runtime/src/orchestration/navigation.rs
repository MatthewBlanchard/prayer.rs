//! Navigation, refueling, and discovery command planning.

use super::*;

impl CommandPlanner {
    // The explicit itinerary has no edges to the fuel-stop or alternate-route planners.
    // Each tick validates the remaining path and fuel before emitting a single operation.
    pub(super) fn direct_go(
        &mut self,
        state: &PlanningState,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let invalid = || {
            OperationFailure::InvalidIntent("unapproved route or insufficient onboard fuel".into())
        };
        let [ActionArg::PoiId(poi), ActionArg::Integer(reserve), ActionArg::Integer(round_trip), ActionArg::Integer(dock), path @ ..] =
            self.command.args.as_slice()
        else {
            return Err(invalid());
        };
        let route = path
            .iter()
            .map(ActionArg::as_str)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid)?;
        let current = state.system.as_deref().ok_or_else(invalid)?;
        let i = route
            .iter()
            .position(|s| *s == current)
            .ok_or_else(invalid)?;
        let destination = state.galaxy.poi_records.get(poi).ok_or_else(invalid)?;
        let linked = |from: &str, to: &str| {
            state
                .galaxy
                .system_records
                .get(from)
                .is_some_and(|s| s.connections.iter().any(|c| c == to))
        };
        if route.last().copied() != Some(destination.system_id.as_str())
            || route.windows(2).any(|pair| {
                !linked(pair[0], pair[1]) || (*round_trip == 1 && !linked(pair[1], pair[0]))
            })
        {
            return Err(invalid());
        }
        let arrived = state.current_poi.as_ref() == Some(poi) && current == destination.system_id;
        let legs = if arrived { 0 } else { route.len() - i };
        let legs = legs + if *round_trip == 1 { route.len() } else { 0 };
        let burn = state.jump_burn.filter(|n| *n > 0).ok_or_else(invalid)?;
        let required = burn
            .checked_mul(legs as i64)
            .and_then(|n| n.checked_add(*reserve))
            .ok_or_else(invalid)?;
        if state.tank < required || state.tank > state.tank_capacity {
            return Err(invalid());
        }
        if arrived && (*dock == 0 || state.docked) {
            return Ok(complete(completed_with_message(
                "Approved destination reached.",
            )));
        }
        if arrived || state.docked {
            self.phase = Phase::AwaitPositioning {
                message: "Positioning at approved POI".into(),
            };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: if arrived {
                    "spacemolt/dock"
                } else {
                    "spacemolt/undock"
                }
                .into(),
                payload: None,
            });
        }
        if let Some(next) = route.get(i + 1) {
            let id = next.to_string();
            return Ok(self.transit_call(
                "jump",
                &id,
                format!("Jumping to {id}"),
            ));
        }
        let id = poi.clone();
        Ok(self.transit_call(
            "travel",
            &id,
            format!("Traveling to {id}"),
        ))
    }

    pub(super) fn start_go(
        &mut self,
        state: &PlanningState,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let target_token = required_text_arg(&self.command, 0, "go")?.to_string();
        if let Some(id) = target_token.strip_prefix("wormhole:") {
            // Crossing is one explicit operation. Its exit is not the entrance
            // and cannot be inferred from ordinary system connections.
            let local = !id.trim().is_empty()
                && state.current_poi.as_deref() == Some(id)
                && state.galaxy.poi_records.get(id).is_some_and(|poi| {
                    poi.info.poi_type == "wormhole_entrance"
                        && !poi.system_id.is_empty()
                        && state.system.as_deref() == Some(poi.system_id.as_str())
                });
            if !local || state.in_transit || state.docked {
                return Err(OperationFailure::InvalidIntent(
                    "Crossing requires an undocked ship at the specified entrance".into(),
                ));
            }
            self.phase = Phase::AwaitFinalCall;
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/jump".into(),
                payload: Some(serde_json::json!(
                    spacemolt_lib_rs::commands::SpacemoltJumpParams { id: id.into() }
                )),
            });
        }
        // A restricted tow can leave less than the ordinary exploration reserve.
        // Bind a rescue step to its origin. Never reroute or chain another jump.
        if let Some(step) = target_token.strip_prefix("rescue:") {
            let (origin, dest) = step.split_once(':').ok_or_else(|| {
                OperationFailure::InvalidIntent("Expected rescue:origin:destination".into())
            })?;
            let target = resolve_go_target(state, dest).map_err(OperationFailure::InvalidIntent)?;
            let here = state.system.as_deref();
            let local = target.poi.as_deref();
            if here == Some(target.system.as_str())
                && (local.is_none() || local == state.current_poi.as_deref())
            {
                return Ok(complete(completed_with_message("Rescue leg complete.")));
            }
            let direct = match local {
                None => state
                    .galaxy
                    .system_records
                    .get(origin)
                    .is_some_and(|s| s.connections.iter().any(|id| id == dest)),
                Some(id) => state.galaxy.poi_records.get(id).is_some_and(|p| {
                    p.system_id == origin && p.info.poi_type == "wormhole_entrance"
                }),
            };
            let funded = state.jump_burn.is_some_and(|burn| {
                burn > 0 && state.tank / burn >= 5 && state.tank <= state.tank_capacity
            });
            if here != Some(origin) || !direct || !funded || state.in_transit {
                return Err(OperationFailure::InvalidIntent(
                    "Rescue needs a direct lane or local entrance and four burns in reserve".into(),
                ));
            }
            return self.step_toward_target(state, dest, &target.system, local);
        }
        let exploration = target_token.strip_prefix("explore:");
        let target = resolve_go_target(state, exploration.unwrap_or(&target_token))
            .map_err(OperationFailure::InvalidIntent)?;

        let mut go = match self.continuation.take() {
            Some(ActiveCommandState::Go(go)) if go.target == target_token => go,
            other => {
                self.continuation = other;
                GoState {
                    target: target_token.clone(),
                    ..GoState::default()
                }
            }
        };
        go.resolved_system = Some(target.system.clone());
        go.resolved_poi = target.poi.clone();

        let arrived = if let Some(poi_id) = target.poi.as_deref() {
            state.current_poi.as_deref() == Some(poi_id)
        } else {
            state.system.as_deref() == Some(target.system.as_str())
        };
        if arrived {
            self.continuation = Some(ActiveCommandState::Go(go));
            return Ok(complete(completed_with_message(format!(
                "Already at {}.",
                target.label
            ))));
        }

        if exploration.is_some() {
            let enough = state.system.as_deref().zip(state.jump_burn).is_some_and(|(here, burn)| {
                let mut network = crate::navigation::fuel::FuelNetwork::new(state, burn, state.tank_capacity);
                network.exploration_funded(
                    here, state.current_poi.as_deref(), state.tank, &target.system, target.poi.as_deref()
                )
            });
            if !enough {
                return Err(OperationFailure::InvalidIntent(
                    "Exploration needs fuel for the outbound leg and a safe return".into(),
                ));
            }
        }
        go.did_move = true;
        self.continuation = Some(ActiveCommandState::Go(go));
        self.step_toward_target(state, &target.label, &target.system, target.poi.as_deref())
    }

    pub(super) fn start_refuel(
        &mut self,
        state: &PlanningState,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if state.fuel_pct >= 100 {
            return Ok(complete(completed_with_message("Fuel already full.")));
        }

        let mut refuel = match self.continuation.take() {
            Some(ActiveCommandState::Refuel(refuel)) => refuel,
            other => {
                self.continuation = other;
                RefuelState::default()
            }
        };

        // Pin the first selected station for the lifetime of this command.
        // Recomputing "nearest" after every jump can make the destination
        // oscillate as a different station becomes closer en route.
        let target = refuel
            .target_system
            .clone()
            .zip(refuel.target_poi.clone())
            .or_else(|| nearest_refuel_station(state));
        let Some((target_system, target_poi)) = target else {
            self.phase = Phase::AwaitFinalCall;
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/refuel".to_string(),
                payload: Some(serde_json::json!({})),
            });
        };
        refuel
            .target_system
            .get_or_insert_with(|| target_system.clone());
        refuel.target_poi.get_or_insert_with(|| target_poi.clone());
        self.continuation = Some(ActiveCommandState::Refuel(refuel));

        if state.system.as_deref() != Some(target_system.as_str())
            || state.current_poi.as_deref() != Some(target_poi.as_str())
        {
            return self.step_toward_target(
                state,
                target_poi.as_str(),
                target_system.as_str(),
                Some(target_poi.as_str()),
            );
        }

        if !state.docked {
            self.phase = Phase::AwaitPositioning {
                message: format!("Docking at `{target_poi}` to refuel..."),
            };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/dock".to_string(),
                payload: None,
            });
        }

        self.phase = Phase::AwaitFinalCall;
        Ok(RuntimeOperation::SpaceMoltAction {
            action: "spacemolt/refuel".to_string(),
            payload: Some(serde_json::json!({})),
        })
    }

    pub(super) fn start_find(
        &mut self,
        state: &PlanningState,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let targets = self
            .command
            .args
            .iter()
            .map(|a| a.as_text())
            .filter(|target| !target.trim().is_empty())
            .collect::<Vec<_>>();
        if let Some(found) = known_find_target(state, &targets) {
            return Ok(complete(completed_with_message(found)));
        }

        if let Some(msg) = unknown_find_target_message(state, &targets) {
            return Ok(complete(EngineExecutionResult {
                result_message: Some(msg),
                completed: true,
                halt_script: true,
            }));
        }

        self.find_anywhere(state, targets)
    }

    pub(super) fn find_anywhere(
        &mut self,
        state: &PlanningState,
        targets: Vec<String>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        debug!(
            current_poi = state.current_poi.as_deref().unwrap_or("(none)"),
            docked = state.docked,
            system = state.system.as_deref().unwrap_or("(unknown)"),
            "find_anywhere: entry"
        );

        if state.docked {
            self.phase = Phase::AwaitPositioning {
                message: "Undocking to find...".to_string(),
            };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/undock".to_string(),
                payload: None,
            });
        }

        let Some(current_system) = state.system.as_deref() else {
            return Err(OperationFailure::InvalidIntent(
                "Can't find: current system is unknown.".to_string(),
            ));
        };

        if let Some(target) = nearest_find_navigation_target(state)
            .filter(|target| target.system == current_system && target.poi.is_some())
        {
            let target_poi = target.poi.as_deref().unwrap_or_default();
            if state.current_poi.as_deref() != Some(target_poi) {
                debug!(target_poi, "find_anywhere: traveling to unvisited poi");
                self.record_find_target(&target.system);
                return self.step_toward_target(
                    state,
                    target.label.as_str(),
                    target.system.as_str(),
                    target.poi.as_deref(),
                );
            }
        }

        if !state
            .galaxy
            .system_records
            .get(current_system)
            .is_some_and(|system| system.last_surveyed_unix.is_some())
        {
            debug!(current_system, "find_anywhere: calling survey_system");
            self.phase = Phase::AwaitSurveyThenExplore { targets };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/survey_system".to_string(),
                payload: None,
            });
        }

        self.find_explore(state, targets)
    }

    pub(super) fn find_explore(
        &mut self,
        state: &PlanningState,
        targets: Vec<String>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let Some(current_system) = state.system.as_deref() else {
            return Err(OperationFailure::InvalidIntent(
                "Can't find: current system is unknown.".to_string(),
            ));
        };

        let candidate_systems = ordered_find_target_systems(state, current_system);
        debug!(
            ?candidate_systems,
            "find_explore: candidate systems for exploration"
        );

        if candidate_systems.is_empty() {
            return Ok(complete(find_exhausted_result(&targets)));
        }

        if let Some(target) = nearest_find_navigation_target(state).filter(|target| {
            target.system != current_system && candidate_systems.contains(&target.system)
        }) {
            debug!(
                target_system = target.system,
                "find_explore: jumping toward target system"
            );
            self.record_find_target(&target.system);
            return self.step_toward_target(
                state,
                target.label.as_str(),
                target.system.as_str(),
                target.poi.as_deref(),
            );
        }

        if candidate_systems.iter().all(|s| s == current_system) {
            return Ok(complete(incomplete_with_message(format!(
                "Finding in `{current_system}`..."
            ))));
        }

        Ok(complete(find_exhausted_result(&targets)))
    }

    pub(super) fn record_find_target(&mut self, target_system: &str) {
        if let Some(ActiveCommandState::Find(find)) = self.continuation.as_mut() {
            find.target_system = Some(target_system.to_string());
        }
    }

    /// Plan one movement toward the target: undock, in-system travel, or a
    /// jump along the next hop. The tick ends incomplete after the call.
    pub(super) fn step_toward_target(
        &mut self,
        state: &PlanningState,
        target_label: &str,
        target_system: &str,
        target_poi: Option<&str>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        if state.docked {
            self.phase = Phase::AwaitPositioning {
                message: "Undocking...".to_string(),
            };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt/undock".to_string(),
                payload: None,
            });
        }

        if state.system.as_deref() == Some(target_system) {
            if let Some(poi_id) = target_poi {
                return Ok(self.transit_call(
                    "travel",
                    poi_id,
                    format!("Traveling to {target_label}..."),
                ));
            }
            return Ok(complete(completed_with_message(format!(
                "Arrived at {target_label}."
            ))));
        }

        let Some(next_hop) = state
            .system
            .as_deref()
            .and_then(|s| state.galaxy.next_hop_toward(s, target_system))
        else {
            return Err(OperationFailure::InvalidIntent(format!(
                "Can't reach {target_label} — no known route from current system."
            )));
        };
        Ok(self.transit_call(
            "jump",
            &next_hop,
            format!("Jumping toward {target_label}..."),
        ))
    }

    pub(super) fn transit_call(
        &mut self,
        api_action: &str,
        destination: &str,
        message: String,
    ) -> RuntimeOperation {
        self.phase = Phase::AwaitTransitCall {
            destination: destination.to_string(),
            message,
        };
        RuntimeOperation::SpaceMoltAction {
            action: format!("spacemolt/{api_action}"),
            payload: Some(match api_action {
                "jump" => serde_json::json!(spacemolt_lib_rs::commands::SpacemoltJumpParams { id: destination.into() }),
                "travel" => serde_json::json!(spacemolt_lib_rs::commands::SpacemoltTravelParams { id: destination.into() }),
                _ => unreachable!("only jump and travel are transit actions"),
            }),
        }
    }

    pub(super) fn continue_transit_call(
        &mut self,
        destination: String,
        message: String,
        last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        match last {
            Some(ApiOutcome::Success(_)) => Ok(complete(incomplete_with_message(message))),
            Some(ApiOutcome::Failure(error)) if error.is_network() || error.is_transient() => {
                // The request may have timed out after the transit started —
                // confirm against fresh state before surfacing the error.
                self.phase = Phase::AwaitTransitConfirm {
                    destination,
                    message,
                    original_error: error,
                };
                Ok(RuntimeOperation::RefreshState)
            }
            Some(ApiOutcome::Failure(error)) => Err(error),
            None => Err(OperationFailure::Policy(
                "planner expected an API response".to_string(),
            )),
        }
    }
}
