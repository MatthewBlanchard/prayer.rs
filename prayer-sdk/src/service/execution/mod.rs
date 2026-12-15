//! Step and script execution against the runtime planner facade.

use super::*;
mod depth;
fn combat_pause() -> StepResponse {
    StepResponse {
        executed: true,
        command_action: None,
        command_args: None,
        result_message: Some("Normal job waiting for combat to end".into()),
        halted: false,
        paused: true,
        resume_after_ms: Some(10_000),
        error: None,
    }
}



#[derive(Clone)]
struct StepReadState {
    bot: Arc<BotState>,
    world: prayer_runtime::read_context::WorldReadState,
    runtime: prayer_runtime::read_context::ExecutionRuntimeState,
}

impl StepReadState {
    fn context(&self) -> prayer_runtime::read_context::ExecutionReadContext<'_> {
        prayer_runtime::read_context::ExecutionReadContext {
            bot: &self.bot,
            world: &self.world,
            runtime: &self.runtime,
        }
    }
}

fn matches_job_recipe(
    requested: &str,
    recipe: &str,
    explicit: Option<&serde_json::Value>,
    catalog: &prayer_state::CatalogData,
) -> bool {
    if recipe.trim().is_empty() || explicit.is_some_and(|v| v.as_str() != Some(requested)) {
        return false;
    }
    if recipe == requested {
        // JobView can render a display name or a raw ID.
        return explicit.is_some()
            || !catalog.recipes.iter().any(|(id, entry)| {
                entry.name == recipe && (id != requested || entry.id != requested)
            });
    }

    // An explicit ID distinguishes duplicate display names, but cannot
    // override a known conflicting name or a different canonical ID.
    if catalog.recipes.contains_key(recipe) {
        return false;
    }
    let mut names = catalog
        .recipes
        .values()
        .filter(|entry| entry.name == recipe);
    match catalog.recipes.get(requested) {
        Some(entry) => {
            entry.id == requested
                && entry.name == recipe
                && (explicit.is_some() || names.count() == 1)
        }
        None => explicit.is_some() && names.next().is_none(),
    }
}

async fn enqueue_job(
    account: &Account,
    request: prayer_actions::FacilityJobAddRequest,
    catalog: &prayer_state::CatalogData,
    uncertain: &mut bool,
) -> Result<spacemolt_lib_rs::schema::CraftJobResponse, OperationFailure> {
    use spacemolt_lib_rs::commands::{
        CraftJobResponse, CraftJobResponseAction, CraftJobResponseMode,
        SpacemoltFacilityJobAddParams,
    };
    use spacemolt_lib_rs::errors::ClientError;

    *uncertain = true;
    let ambiguous = || {
        OperationFailure::Policy(
            "Unconfirmed facility enqueue: check the queue before resubmitting".into(),
        )
    };
    let result = account
        .without_rate_limit_retries()
        .commands()
        .spacemolt_facility()
        .job_add(SpacemoltFacilityJobAddParams {
            facility_id: request.facility_id.clone(),
            recipe_id: request.recipe_id.clone(),
            direction: Some("forward".into()),
            quantity: Some(1),
            source: request.source,
            deliver_to: request.deliver_to,
            items: None,
            label: None,
            package_id: None,
            target: None,
        })
        .await
        .map_err(|error| match error {
            ClientError::Server(e)
                if e.request_id.is_some()
                    && !e.code.trim().is_empty()
                    && !e.message.trim().is_empty()
                    && e.pending_command.is_none()
                    && e.code != "action_pending" =>
            {
                *uncertain = false;
                OperationFailure::Policy(format!("{}: {}", e.code, e.message))
            }
            _ => ambiguous(),
        })?;

    // The generated method leaves details untyped. The pinned schema permits
    // both craft and job_add for a forward job, including craft in its example.
    let mut details = result.details.ok_or_else(ambiguous)?;
    if !matches!(result.command.as_str(), "job_add" | "facility") {
        return Err(ambiguous());
    }
    // A synchronous result wraps structuredContent in delta.details.
    // The correlator excludes nested details on action_result.
    if let Some(inner) = details.get_mut("details") {
        details = inner.take();
    }

    // CraftJobResponse denies unknown fields. Validate the ID extension
    // before projecting to that schema. Preserve the wire recipe and message.
    let fields = details.as_object_mut().ok_or_else(ambiguous)?;
    let explicit = fields.remove("recipe_id");
    if !matches_job_recipe(
        &request.recipe_id,
        fields
            .get("recipe")
            .and_then(|v| v.as_str())
            .ok_or_else(ambiguous)?,
        explicit.as_ref(),
        catalog,
    ) {
        return Err(ambiguous());
    }
    let receipt: CraftJobResponse = serde_json::from_value(details).map_err(|_| ambiguous())?;
    if !matches!(
        receipt.action,
        CraftJobResponseAction::Craft | CraftJobResponseAction::JobAdd
    ) || receipt.mode != CraftJobResponseMode::Craft
        || receipt.job_id.trim().is_empty()
        || receipt.facility_id != request.facility_id
        || receipt.runs != 1
    {
        return Err(ambiguous());
    }
    *uncertain = false;
    Ok(receipt)
}

impl RuntimeService {
    pub async fn execute_step(&self, id: Uuid) -> Result<StepResponse, SdkError> {
        self.execute_step_inner(id, None).await
    }

    pub async fn execute_step_inner(
        &self,
        id: Uuid,
        mut halt_rx: Option<&mut watch::Receiver<bool>>,
    ) -> Result<StepResponse, SdkError> {
        // A queued writer prevents a runner from starting another hop while
        // other sessions finish their current steps and persist the results.
        let _step = self.step_gate.read().await;
        if self.is_shutting_down() {
            return Err(SdkError::ShutdownInProgress);
        }
        // Phase 1a: brief lock to check whether a state prefetch is needed.
        let should_prefetch = {
            let session = self.get_session(id).await?;
            let session = session.lock().await;
            if session.combat.status.config.mode == crate::combat::CombatMode::Live
                && session.combat.status.battle.is_some()
            {
                return Ok(combat_pause());
            }
            let is_halted = session.engine.snapshot().is_halted;
            !session.has_state || !is_halted || {
                let now = Instant::now();
                session
                    .last_halted_state_refresh
                    .map_or(true, |t| now.duration_since(t) >= Duration::from_secs(1))
            }
        };

        // Phase 1b: fetch current game state without holding the session lock.
        let prefetched_state = if should_prefetch {
            Some(
                match await_with_halt(&mut halt_rx, self.refresh_state_for_host_loop(id, false))
                    .await
                {
                    Ok(result) => result?,
                    Err(()) => return Ok(halted_step_response()),
                },
            )
        } else {
            None
        };

        // Phase 1c: apply prefetched state, then decide the next command.
        self.refresh_managed_players_knowledge().await;

        let (command, current_state, active_command, mining_blacklist, job_claim) = {
            let session = self.get_session(id).await?;
            let mut session = session.lock().await;
            drop(prefetched_state);

            let knowledge = self.knowledge_state.snapshot();
            let current_state = StepReadState {
                bot: Arc::clone(&session.actor.observed),
                world: world_read_state_with_metadata(
                    &knowledge,
                    &self.knowledge_metadata.read(),
                    &session.actor.observed,
                ),
                runtime: session.engine.execution_runtime_state(),
            };
            let command = session.engine.decide_next(current_state.context())?;
            let Some(command) = command else {
                let halted = session.engine.snapshot().is_halted;
                let response = StepResponse {
                    executed: false,
                    command_action: None,
                    command_args: None,
                    result_message: None,
                    halted,
                    paused: false,
                    resume_after_ms: None,
                    error: None,
                };
                drop(session);
                self.persist_required(id).await?;
                return Ok(response);
            };

            let command_text = if command.args.is_empty() {
                command.action.clone()
            } else {
                format!("{} {}", command.action, command.args_as_strings().join(" "))
            };
            let session_label = session.label.clone();
            info!(%id, bot = %session_label, command = %command_text, "{session_label} - {command_text}");
            debug!(
                command = %command_text,
                system = current_state.bot.location.system_id.as_deref().unwrap_or("(unknown)"),
                poi = current_state.bot.location.poi_id.as_deref().unwrap_or("(none)"),
                in_transit = current_state.bot.location.in_transit.unwrap_or(false),
                docked = current_state.bot.location.docked_at.is_some(),
                "executing step"
            );

            let active_command = session.engine.active_command_state();
            let mining_blacklist = std::collections::HashSet::new();
            let job_claim = session.engine.normal_lane_claim();
            (
                command,
                current_state,
                active_command,
                mining_blacklist,
                job_claim,
            )
        }; // lock released — snapshot reads can proceed during command I/O

        // Phase 2: plan and execute the command tick without holding the
        // session lock. The planner emits one operation at a time; API
        // responses are fed back until the tick yields a result.
        enum CommandOutcome {
            Success {
                result: EngineExecutionResult,
                state_after: Box<StepReadState>,
                message: Option<String>,
            },
            Paused {
                result: EngineExecutionResult,
                state_after: Box<StepReadState>,
                message: Option<String>,
            },
            SoftError(OperationFailure),
        }
        let mut planner = CommandPlanner::new(command.clone(), active_command, mining_blacklist);
        // Planning state may be refreshed mid-tick (RefreshState); keep
        // `current_state` pristine for the before/after delta diffs below.
        let mut plan_state = current_state.clone();
        let mut paused_step = false;
        let mut resume_after_ms: Option<u64> = None;
        let mut mission_refresh_forced = false;
        let mut queued_job = None;
        let mut sent_mutation = false;
        let mut uncertain = false;
        let mut craft_enqueue_message: Option<String> = None;
        let mut local_stop = None;
        let tick_result: Result<EngineExecutionResult, OperationFailure> = 'tick: {
            let mut last: Option<ApiOutcome> = None;
            let quote = match planner.immediate_buy() {
                Ok(intent) => intent.map(|(item, cap)| (item.to_owned(), cap)),
                Err(error) => break 'tick Err(error),
            };
            if let Some((item, cap)) = &quote {
                if plan_state.bot.location.docked_at.is_some() {
                    let query = self.buy_depth(id, &plan_state, item, *cap);
                    match await_with_halt(&mut halt_rx, query).await {
                        Err(()) => return Ok(halted_step_response()),
                        Ok(Err(error)) => break 'tick Err(error),
                        Ok(Ok(Ok(market))) => plan_state.world.market = Arc::new(market),
                        Ok(Ok(Err(stop))) => {
                            local_stop = Some(stop);
                            break 'tick Err(OperationFailure::Policy(format!("Immediate buy stopped: {stop:?}")));
                        }
                    }
                }
            }
            loop {
                let read_context = prayer_runtime::read_context::RuntimeReadContext::from_execution(
                    plan_state.context(),
                    &command.action,
                );
                match planner.next_with_context(&read_context, last.take()) {
                    Ok(RuntimeOperation::FacilityJobAdd(request)) => {
                        let account = match self.spacemolt_account(id).await {
                            Ok(account) => account,
                            Err(error) => {
                                break 'tick Err(OperationFailure::Policy(error.to_string()))
                            }
                        };
                        let Some(claim) = job_claim.as_ref() else {
                            break 'tick Err(OperationFailure::Policy(
                                "Missing facility action claim".into(),
                            ));
                        };
                        let account = match self
                            .session_store
                            .fence(
                                id,
                                &Some(claim.clone()),
                                "spacemolt_facility/job_add",
                                serde_json::to_value(&request).ok(),
                                true,
                            )
                            .await
                        {
                            Ok(Some(request)) => self.session_store.track(id, &account, request),
                            Ok(None) => return Ok(halted_step_response()),
                            Err(error) => {
                                break 'tick Err(OperationFailure::Policy(error.to_string()))
                            }
                        };
                        let enqueue = enqueue_job(
                            &account,
                            request,
                            &current_state.world.catalog,
                            &mut uncertain,
                        );
                        let receipt = match await_with_halt(&mut halt_rx, enqueue).await {
                            Ok(Ok(receipt)) => receipt,
                            Ok(Err(error)) => break 'tick Err(error),
                            Err(()) => return Ok(halted_step_response()),
                        };
                        self.invalidate_facility_snapshot_for_poi(
                            current_state.bot.location.poi_id.as_deref(),
                        );
                        self.invalidate_owned_facility_snapshots(
                            current_state.bot.player.id.as_deref(),
                            current_state.bot.player.faction_id.as_deref(),
                        );
                        let message = format!(
                            "Queued facility job {}: {}",
                            receipt.job_id, receipt.message
                        );
                        queued_job = Some(Box::new(receipt));
                        break 'tick Ok(EngineExecutionResult {
                            completed: true,
                            halt_script: false,
                            result_message: Some(message),
                        });
                    }
                    Ok(RuntimeOperation::SpaceMoltAction { action, mut payload }) => {
                        if sent_mutation && action == "spacemolt_market/create_buy_order" {
                            if let Some((item, cap)) = &quote {
                                let query = self.buy_depth(id, &plan_state, item, *cap);
                                let market = match await_with_halt(&mut halt_rx, query).await {
                                    Err(()) => return Ok(halted_step_response()),
                                    Ok(Err(error)) => break 'tick Err(error),
                                    Ok(Ok(Ok(market))) => market,
                                    Ok(Ok(Err(_))) => break 'tick Err(OperationFailure::Policy(
                                        "No matching depth after crossing".into(),
                                    )),
                                };
                                let Some(order) = payload.as_mut() else {
                                    break 'tick Err(OperationFailure::Policy("Missing order".into()));
                                };
                                if let Err(error) = depth::trim_remaining(order, item, &market) {
                                    break 'tick Err(error);
                                }
                            }
                        }
                        let Some(definition) = spacemolt_lib_rs::actions::find_action(&action)
                        else {
                            break 'tick Err(OperationFailure::InvalidIntent(format!(
                                "unknown generated action '{action}'"
                            )));
                        };
                        let tool = definition.tool;
                        let api_action = definition.action;
                        let trace_transfer = command.action == "transfer";
                        let payload_preview = json_preview(&payload);
                        let payload_for_invalidation = payload.clone();
                        if trace_transfer {
                            info!(
                                %id,
                                api_action,
                                current_system = plan_state.bot.location.system_id.as_deref().unwrap_or("(unknown)"),
                                current_poi = plan_state.bot.location.poi_id.as_deref().unwrap_or("(unknown)"),
                                cargo_used = plan_state.bot.cargo_used,
                                cargo_capacity = plan_state.bot.cargo_capacity,
                                cargo = ?plan_state.bot.cargo,
                                payload = %payload_preview,
                                "transfer: dispatch snapshot"
                            );
                        }
                        info!(
                            %id,
                            command = %command.action,
                            api_tool = tool,
                            api_action,
                            payload = %payload_preview,
                            "command lowered to upstream api call"
                        );
                        let mutation =
                            definition.kind == spacemolt_lib_rs::actions::ActionKind::Mutation;
                        if tool == "spacemolt_shipping" {
                            let account = self.spacemolt_account(id).await?;
                            let Some(base) = plan_state.bot.location.docked_at.as_deref() else {
                                break 'tick Err(OperationFailure::Policy("shipment requires docking".into()));
                            };
                            let Some(player) = plan_state.bot.player.id.as_deref() else {
                                break 'tick Err(OperationFailure::Policy("missing carrier".into()));
                            };
                            let intent = {
                                let handle = self.get_session(id).await?;
                                let session = handle.lock().await;
                                let lane = session.engine.scheduler_snapshot();
                                let Some(active) = lane.running.filter(|_| lane.interrupt.is_none() && job_claim.is_some()) else {
                                    return Ok(halted_step_response());
                                };
                                active.envelope.action
                            };
                            if prayer_runtime::orchestration::shipment_call(&intent).as_ref()
                                .is_none_or(|(key, args)| *key != action || Some(args) != payload.as_ref()) {
                                break 'tick Err(OperationFailure::Policy("mismatched shipment intent".into()));
                            }
                            match await_with_halt(&mut halt_rx, shipments::preflight(&account, &intent, player, base)).await {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => break 'tick Err(OperationFailure::Policy(error.to_string())),
                                Err(()) => return Ok(halted_step_response()),
                            }
                        }
                        let request = if mutation {
                            let request = match self
                                .session_store
                                .fence(id, &job_claim, &action, payload.clone(), false)
                                .await
                            {
                                Ok(Some(request)) => request,
                                Ok(None) => return Ok(halted_step_response()),
                                Err(error) => {
                                    break 'tick Err(OperationFailure::Policy(error.to_string()))
                                }
                            };
                            sent_mutation = true;
                            Some(request)
                        } else {
                            None
                        };
                        let started = Instant::now();
                        let api_result = match await_with_halt(&mut halt_rx, async {
                            let account = self.spacemolt_account(id).await?;
                            let account = if let Some(request) = request {
                                self.session_store.track(id, &account, request)
                            } else {
                                account
                            };
                            account
                                .send_action(&action, payload)
                                .await
                                .map(|result| {
                                    crate::spacemolt_projection::ExecutedSpacemoltCommand {
                                        tool: tool.to_string(),
                                        action: api_action.to_string(),
                                        result,
                                    }
                                })
                                .map_err(SdkError::from)
                        })
                        .await
                        {
                            Ok(result) => result,
                            Err(()) => return Ok(halted_step_response()),
                        };
                        let ambiguous = match &api_result {
                            Err(SdkError::Client(error)) => {
                                error.is_network() || error.server_code() == Some("action_pending")
                            }
                            _ => false,
                        };
                        let invalid_receipt = if mutation
                            && matches!(
                                action.as_str(),
                                "spacemolt_storage/deposit" | "spacemolt_storage/withdraw"
                                    | "spacemolt_shipping/accept" | "spacemolt_shipping/deliver"
                            ) {
                            let handle = self.get_session(id).await?;
                            let session = handle.lock().await;
                            session.dispatch.as_ref().is_none_or(|effect| {
                                self.session_store
                                    .proof(id, effect)
                                    .ok()
                                    .flatten()
                                    .and_then(|frame| {
                                        if effect.action.action.is_shipment() {
                                            return effect.shipment_proof(session.bot_id.as_ref(), &frame);
                                        }
                                        effect.synchronous_storage_proof(&frame).or_else(|| {
                                            self.session_store.native_storage_receipt(
                                                effect,
                                                session.bot_id.as_ref(),
                                                &frame,
                                            )
                                        })
                                    })
                                    != Some(api_result.is_ok())
                            })
                        } else {
                            false
                        };
                        if mutation && (ambiguous || invalid_receipt) {
                            uncertain = true;
                            break 'tick Err(OperationFailure::Policy(
                                "Unconfirmed mutation: receipt unavailable".into(),
                            ));
                        }
                        if let Ok(executed) = &api_result {
                            match crate::spacemolt_projection::project_executed_command(executed) {
                                Ok(observations) => {
                                    self.ingest_observations(
                                        observations,
                                        "after SpaceMolt command",
                                    );
                                }
                                Err(error) => {
                                    warn!(tool, api_action, %error, "could not project typed SpaceMolt observation")
                                }
                            }
                        }
                        let api_result = api_result.map(
                            crate::spacemolt_projection::ExecutedSpacemoltCommand::runtime_value,
                        );
                        if trace_transfer {
                            match &api_result {
                                Ok(_) => info!(
                                    %id,
                                    command = %command.action,
                                    api_action,
                                    elapsed_ms = started.elapsed().as_millis(),
                                    "transfer: upstream api call success"
                                ),
                                Err(err) => info!(
                                    %id,
                                    command = %command.action,
                                    api_action,
                                    elapsed_ms = started.elapsed().as_millis(),
                                    planned_cargo = ?plan_state.bot.cargo,
                                    dispatched_payload = %payload_preview,
                                    error = %err,
                                    "transfer: upstream api call error"
                                ),
                            }
                        }
                        let switch_already_active = matches!(
                            &api_result,
                            Err(SdkError::Client(err))
                                if switch_ship_related_api_action(&command, tool, api_action)
                                    && switch_ship_already_active_error(err.as_inner())
                        );
                        let unload_all_no_passengers = matches!(
                            &api_result,
                            Err(SdkError::Client(err))
                                if unload_all_no_passengers_error(
                                    tool,
                                    api_action,
                                    payload_for_invalidation.as_ref(),
                                        err.as_inner()
                                )
                        );
                        if api_result.is_ok() {
                            if mission_related_api_action(tool, api_action) {
                                mission_refresh_forced = true;
                            }
                            if market_related_api_action(tool, api_action) {
                                if let Some(station_id) =
                                    current_state.bot.location.poi_id.as_deref()
                                {
                                    self.knowledge_state
                                        .write()
                                        .station_markets
                                        .remove(station_id);
                                }
                            }
                            if commission_related_api_action(tool, api_action) {}
                            if crafting_queue_related_api_action(tool, api_action) {
                                if let Ok(value) = &api_result {
                                    if let Some(message) = craft_enqueue_response_text(value) {
                                        craft_enqueue_message = Some(message);
                                    }
                                }
                            }
                            if passenger_related_api_action(tool, api_action) {
                                self.invalidate_station_passengers_for_poi(
                                    current_state.bot.location.poi_id.as_deref(),
                                );
                            }
                            if facility_mutating_api_action(tool, api_action) {
                                self.invalidate_facility_snapshot_for_poi(
                                    current_state.bot.location.poi_id.as_deref(),
                                );
                                self.invalidate_owned_facility_snapshots(
                                    current_state.bot.player.id.as_deref(),
                                    current_state.bot.player.faction_id.as_deref(),
                                );
                            }
                            if garage_related_passthrough_action(
                                tool,
                                api_action,
                                payload_for_invalidation.as_ref(),
                            ) {
                                clear_ship_and_garage_cache(
                                    Arc::make_mut(&mut plan_state.bot),
                                    &mut plan_state.world,
                                );
                            }
                        }
                        last = Some(match api_result {
                            Ok(value) => ApiOutcome::Success(value),
                            Err(SdkError::Client(err)) if switch_already_active => {
                                ApiOutcome::Success(serde_json::json!({
                                    "result": {
                                        "message": err.to_string(),
                                        "already_active": true,
                                    }
                                }))
                            }
                            Err(SdkError::Client(err)) if unload_all_no_passengers => {
                                ApiOutcome::Success(serde_json::json!({
                                    "result": {
                                        "message": err.to_string(),
                                        "already_empty": true,
                                    }
                                }))
                            }
                            Err(SdkError::Client(err)) => ApiOutcome::Failure(err.into_inner()),
                            Err(SdkError::Command(message)) => {
                                ApiOutcome::Failure(OperationFailure::InvalidIntent(message))
                            }
                            Err(err) => {
                                ApiOutcome::Failure(OperationFailure::Policy(err.to_string()))
                            }
                        });
                    }
                    Ok(RuntimeOperation::RefreshState) => {
                        last = Some(
                            match await_with_halt(
                                &mut halt_rx,
                                self.refresh_state_for_host_loop(id, true),
                            )
                            .await
                            {
                                Ok(Ok(_)) => {
                                    let session = self.get_session(id).await?;
                                    let session = session.lock().await;
                                    let knowledge = self.knowledge_state.snapshot();
                                    plan_state = StepReadState {
                                        bot: Arc::clone(&session.actor.observed),
                                        world: world_read_state_with_metadata(
                                            &knowledge,
                                            &self.knowledge_metadata.read(),
                                            &session.actor.observed,
                                        ),
                                        runtime: session.engine.execution_runtime_state(),
                                    };
                                    ApiOutcome::Success(serde_json::Value::Null)
                                }
                                Ok(Err(SdkError::Client(err))) => {
                                    ApiOutcome::Failure(err.into_inner())
                                }
                                Ok(Err(SdkError::Command(message))) => {
                                    ApiOutcome::Failure(OperationFailure::InvalidIntent(message))
                                }
                                Ok(Err(err)) => {
                                    ApiOutcome::Failure(OperationFailure::Policy(err.to_string()))
                                }
                                Err(()) => return Ok(halted_step_response()),
                            },
                        );
                    }
                    Ok(RuntimeOperation::WaitTick {
                        message,
                        resume_after,
                    }) => {
                        paused_step = true;
                        resume_after_ms = Some(duration_millis_u64(resume_after));
                        break 'tick Ok(EngineExecutionResult {
                            result_message: Some(message),
                            completed: false,
                            halt_script: false,
                        });
                    }
                    Ok(RuntimeOperation::CompleteAfterWait {
                        message,
                        resume_after,
                    }) => {
                        paused_step = true;
                        resume_after_ms = Some(duration_millis_u64(resume_after));
                        break 'tick Ok(EngineExecutionResult {
                            result_message: Some(message),
                            completed: true,
                            halt_script: false,
                        });
                    }
                    Ok(RuntimeOperation::Complete { result }) => break 'tick Ok(result),
                    Err(err) => break 'tick Err(err),
                }
            }
        };
        let outcome = match tick_result {
            Ok(result) => {
                let message = result.result_message.clone();
                // Commit the native receipt before any further fallible reads.
                if queued_job.is_some() {
                    CommandOutcome::Success {
                        result,
                        state_after: Box::new(current_state.clone()),
                        message,
                    }
                } else if paused_step {
                    CommandOutcome::Paused {
                        result,
                        state_after: Box::new(current_state.clone()),
                        message,
                    }
                } else {
                    match await_with_halt(&mut halt_rx, self.refresh_state_for_host_loop(id, true))
                        .await
                    {
                        Ok(Err(error)) if sent_mutation => {
                            warn!(%id,%error,"deferring refresh after confirmed mutation");
                        }
                        Ok(result) => {
                            result?;
                        }
                        Err(()) => return Ok(halted_step_response()),
                    }
                    let refreshed_session = self.get_session(id).await?;
                    let refreshed_session = refreshed_session.lock().await;
                    let knowledge = self.knowledge_state.snapshot();
                    let state_after = Box::new(StepReadState {
                        bot: Arc::clone(&refreshed_session.actor.observed),
                        world: world_read_state_with_metadata(
                            &knowledge,
                            &self.knowledge_metadata.read(),
                            &refreshed_session.actor.observed,
                        ),
                        runtime: refreshed_session.engine.execution_runtime_state(),
                    });
                    drop(refreshed_session);
                    CommandOutcome::Success {
                        result,
                        state_after,
                        message,
                    }
                }
            }
            Err(err) => CommandOutcome::SoftError(err),
        };

        // Phase 3: re-acquire lock, apply results.
        let session = self.get_session(id).await?;
        let mut session = session.lock().await;
        // A cancellation can release the lane during I/O. Never attribute a
        // late receipt or rejection to a replacement run.
        if session.engine.normal_lane_claim() != job_claim {
            return Ok(halted_step_response());
        }
        if mission_refresh_forced {}
        let command_text = if command.args.is_empty() {
            command.action.clone()
        } else {
            format!("{} {}", command.action, command.args_as_strings().join(" "))
        };
        let restoration_step = session.engine.scheduler_snapshot().interrupt.as_ref().is_some_and(|running| {
            matches!(&running.envelope.origin, prayer_actions::ActionOrigin::Interrupt { policy } if policy == "client_return_to_origin_ready")
        });
        let (result, mut state_after, refreshed, message, step_error) = match outcome {
            CommandOutcome::Success {
                result,
                state_after,
                message,
            } => (result, state_after, queued_job.is_none(), message, None),
            CommandOutcome::Paused {
                result,
                state_after,
                message,
            } => (result, state_after, false, message, None),
            CommandOutcome::SoftError(err) => {
                let err_string = err.to_string();
                let message = session
                    .engine
                    .render_runtime_error(if restoration_step {
                        format!("return-to-origin failed; resuming normal execution from the current location: {err_string}")
                    } else {
                        format!("error: {err_string}")
                    });
                debug!(error = %err_string, "step operation error");
                (
                    EngineExecutionResult {
                        result_message: Some(message.clone()),
                        // Restoration is best effort: report its failure, finish
                        // the override lane, and resume normal work in place.
                        completed: restoration_step,
                        halt_script: !restoration_step,
                    },
                    Box::new(current_state.clone()),
                    false,
                    Some(message),
                    (!restoration_step).then_some(err_string),
                )
            }
        };
        if let Some(message) = craft_enqueue_message.as_deref() {
            preserve_craft_enqueue_as_queue(Arc::make_mut(&mut state_after.bot), message);
        }

        let mine_deltas = if command.action.eq_ignore_ascii_case("mine") {
            diff_positive_item_deltas(
                current_state.bot.cargo.as_ref(),
                state_after.bot.cargo.as_ref(),
            )
        } else {
            HashMap::new()
        };
        let storage_deltas = if command_stores_to_personal_storage(&command) {
            let before_storage = storage_totals_by_item(current_state.world.storage.as_ref());
            let after_storage = storage_totals_by_item(state_after.world.storage.as_ref());
            diff_positive_item_deltas(&before_storage, &after_storage)
        } else {
            HashMap::new()
        };
        Arc::make_mut(&mut state_after.bot).last_mined = Arc::new(mine_deltas);
        Arc::make_mut(&mut state_after.bot).last_stored = Arc::new(storage_deltas);

        {
            let knowledge = self.knowledge_state.snapshot();
            // Refresh and push handlers own the live snapshot. A command can
            // finish after a newer projection has already been installed.
            let live = session.bot_state_mut();
            live.last_mined = Arc::clone(&state_after.bot.last_mined);
            live.last_stored = Arc::clone(&state_after.bot.last_stored);
            if craft_enqueue_message.is_some() {
                live.crafting_queue = Arc::clone(&state_after.bot.crafting_queue);
            }
            session.knowledge_version = knowledge.knowledge_version;
            session.has_state = true;
            if refreshed {
                session.last_state_refresh_completed_at = Some(Instant::now());
            }
        }
        // Keep the pre-publication cursor until both the receipt and the
        // new lane head are durable. A failed disk write must not expose a
        // reusable terminal lane to the next caller.
        let fence = session
            .dispatch
            .clone()
            .map(|effect| {
                session
                    .engine
                    .execution_checkpoint()
                    .map(|cursor| (effect, cursor))
            })
            .transpose()?;
        let stopped_buy = local_stop.and_then(|stop| {
            let claim = job_claim.as_ref()?;
            let owner = queue_owner_run_id(&claim.owner);
            let snapshot = session.engine.scheduler_snapshot();
            if snapshot.interrupt.is_some() { return None; }
            let step = snapshot.running?.envelope;
            let run = session.engine.action_run(&owner)?;
            let index = run.actions.iter().position(|a| *a == step)?;
            Some((owner, index, stop))
        });
        session
            .engine
            .set_active_command_state(planner.continuation());
        session.engine.execute_result_with_receipt(
            &command,
            result.clone(),
            state_after.context(),
            queued_job,
        );
        // Publish the rejection with the lane release. A replacement run can
        // take the lane as soon as this lock drops.
        let receipt_write = if uncertain {
            self.session_store.quarantine(id, &mut session)
        } else if let Some(effect) = session.dispatch.take() {
            if let Some(claim) = &effect.claim {
                if (result.completed && session.engine.terminal_action_run().is_some())
                    || step_error.is_some()
                {
                    self.session_store.archive(
                        id,
                        "last",
                        &queue_owner_run_id(&claim.owner).0,
                        &effect,
                    )
                } else {
                    Ok(())
                }
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };
        if job_claim.is_some() {
            if let Some(error) = &step_error {
                if let Some((owner, index, stop)) = stopped_buy {
                    session.engine.fail_unsubmitted_buy(&owner, index, stop, error.clone())?;
                } else {
                    session.engine.fail_action_run(error.clone())?;
                }
            }
        }
        session.push_status(format!(
            "{command_text} - {}",
            message.clone().unwrap_or_else(|| "done".to_string())
        ));
        let halted = session.engine.snapshot().is_halted;
        debug!(
            message = message.as_deref().unwrap_or("(none)"),
            completed = result.completed,
            halted,
            system = state_after
                .bot
                .location
                .system_id
                .as_deref()
                .unwrap_or("(unknown)"),
            poi = state_after
                .bot
                .location
                .poi_id
                .as_deref()
                .unwrap_or("(none)"),
            in_transit = state_after.bot.location.in_transit.unwrap_or(false),
            "step result"
        );
        session.touch_state();
        self.note_session_changed(id);
        let command_action = command.action.clone();
        let command_args = command.args_as_strings();
        let response = StepResponse {
            executed: true,
            command_action: Some(command_action),
            command_args: Some(command_args),
            result_message: message,
            halted,
            paused: paused_step,
            resume_after_ms,
            error: step_error,
        };
        if let Err(error) = receipt_write.and_then(|_| self.session_store.commit(id, &session)) {
            if let Some((effect, cursor)) = fence {
                session.hold = Some(effect);
                session.engine.restore_execution_checkpoint(cursor)?;
                session
                    .engine
                    .fail_action_run("Mutation receipt checkpoint failed".into())?;
            }
            return Err(error);
        }
        drop(session);
        Ok(response)
    }

    /// Run script loop until completion, halt, or error, sleeping through wait ticks.
    pub async fn execute_script(&self, id: Uuid) -> Result<ExecuteScriptResponse, SdkError> {
        self.execute_registered_script_run(id, "api execute", true)
            .await
    }

    /// Run script loop until completion, halt, error, or a paused tick.
    pub async fn execute_script_until_pause(
        &self,
        id: Uuid,
    ) -> Result<ExecuteScriptResponse, SdkError> {
        self.execute_registered_script_run(id, "api execute until pause", false)
            .await
    }

    pub async fn execute_script_with_wait_policy(
        &self,
        id: Uuid,
        poll_across_waits: bool,
    ) -> Result<ExecuteScriptResponse, SdkError> {
        let mut steps_executed = 0usize;
        let mut error: Option<String> = None;
        let mut halt_message: Option<String> = None;
        let mut halt_rx = self.script_halt_receiver(id).await;
        debug!("script run started");

        let (state_before, script_claim) = {
            let session = self.get_session(id).await?;
            let session = session.lock().await;
            let script_claim = session.engine.normal_lane_claim().filter(|claim| {
                matches!(claim.owner, prayer_scheduler::QueueOwner::PrayerLang { .. })
            });
            let state = if session.has_state {
                let knowledge = self.knowledge_state.read();
                Some(ScriptDiffSnapshot::from_scopes(
                    &session.actor.observed,
                    &knowledge,
                ))
            } else {
                None
            };
            (state, script_claim)
        };

        loop {
            let step = match self.execute_step_inner(id, halt_rx.as_mut()).await {
                Ok(step) => step,
                Err(SdkError::Engine(err)) => {
                    let msg = err.to_string();
                    let session = self.get_session(id).await?;
                    session.lock().await.engine.fail_action_run(msg.clone())?;
                    self.persist_required(id).await?;
                    debug!(step = steps_executed, error = %msg, "script loop engine error");
                    error = Some(msg);
                    break;
                }
                Err(err) => return Err(err),
            };
            if !step.executed {
                if step.halted {
                    halt_message = step.result_message;
                }
                debug!(
                    step = steps_executed,
                    halted = step.halted,
                    "script loop finished: no command to execute"
                );
                break;
            }
            steps_executed += 1;
            if step.error.is_some() || step.halted {
                error = step.error.clone();
                halt_message = step.result_message.clone();
                if let Some(message) = step
                    .error
                    .clone()
                    .filter(|_| step.command_action.as_deref() != Some("facility_job_add"))
                {
                    let session = self.get_session(id).await?;
                    session.lock().await.engine.fail_action_run(message)?;
                    self.persist_required(id).await?;
                }
                debug!(
                    step = steps_executed,
                    error = step.error.as_deref().unwrap_or("(none)"),
                    message = step.result_message.as_deref().unwrap_or("(no message)"),
                    "script loop stopped"
                );
                break;
            }
            if step.paused {
                if !poll_across_waits {
                    debug!(
                        step = steps_executed,
                        message = step.result_message.as_deref().unwrap_or("(no message)"),
                        "script loop paused"
                    );
                    break;
                }
                let delay = self.script_wait_delay(step.resume_after_ms);
                debug!(
                    step = steps_executed,
                    delay_ms = delay.as_millis(),
                    message = step.result_message.as_deref().unwrap_or("(no message)"),
                    "script loop waiting"
                );
                if let Some(rx) = halt_rx.as_mut() {
                    if *rx.borrow() {
                        halt_message = Some("halt requested".to_string());
                        break;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        changed = rx.changed() => {
                            if changed.is_ok() && *rx.borrow() {
                                halt_message = Some("halt requested".to_string());
                                break;
                            }
                        }
                    }
                } else {
                    tokio::time::sleep(delay).await;
                }
                continue;
            }
        }
        debug!(
            steps_executed,
            had_error = error.is_some(),
            halted = halt_message.is_some(),
            "script run finished"
        );

        let (snapshot, completed) = {
            let session = self.get_session(id).await?;
            let session = session.lock().await;
            let snapshot = session.engine.snapshot();
            // A script produces work lazily. An idle scheduler or another
            // batch's receipt says nothing about its terminal state.
            let completed = if let Some(claim) = script_claim {
                snapshot.is_finished && session.engine.normal_lane_claim().as_ref() != Some(&claim)
            } else {
                snapshot.is_finished
                    || matches!(
                        session.engine.action_run_outcome(),
                        Some(
                            prayer_runtime::execution::ActionBatchOutcome::Succeeded
                                | prayer_runtime::execution::ActionBatchOutcome::Queued { .. }
                        )
                    )
            };
            (snapshot, completed)
        };
        let diff = {
            let session = self.get_session(id).await?;
            let session = session.lock().await;
            if session.has_state {
                state_before.as_ref().map(|before| {
                    let knowledge = self.knowledge_state.read();
                    let after =
                        ScriptDiffSnapshot::from_scopes(&session.actor.observed, &knowledge);
                    compute_script_diff(before, &after, snapshot.is_halted)
                })
            } else {
                None
            }
        };
        Ok(ExecuteScriptResponse {
            steps_executed,
            halted: snapshot.is_halted,
            completed,
            error,
            halt_message,
            diff,
        })
    }
}
