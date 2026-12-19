//! Step and script execution against the runtime planner facade.

use super::*;
mod depth;

fn combat_pause() -> StepResponse {
    StepResponse {
        executed: true, command_action: None,
        result_message: Some("Normal job waiting for combat to end".into()),
        halted: false, paused: true, resume_after_ms: Some(10_000), error: None,
    }
}

fn sdk_err_to_failure(err: SdkError) -> OperationFailure {
    match err {
        SdkError::Client(e) => e.into_inner(),
        SdkError::Command(m) => OperationFailure::InvalidIntent(m),
        e => OperationFailure::Policy(e.to_string()),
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
        prayer_runtime::read_context::ExecutionReadContext { bot: &self.bot, world: &self.world, runtime: &self.runtime }
    }
}

fn matches_job_recipe(requested: &str, recipe: &str, explicit: Option<&serde_json::Value>, catalog: &prayer_state::CatalogData) -> bool {
    if recipe.trim().is_empty() || explicit.is_some_and(|v| v.as_str() != Some(requested)) { return false; }
    if recipe == requested {
        return explicit.is_some() || !catalog.recipes.iter().any(|(id, e)| e.name == recipe && (id != requested || e.id != requested));
    }
    if catalog.recipes.contains_key(recipe) { return false; }
    let mut names = catalog.recipes.values().filter(|e| e.name == recipe);
    match catalog.recipes.get(requested) {
        Some(e) => e.id == requested && e.name == recipe && (explicit.is_some() || names.count() == 1),
        None => explicit.is_some() && names.next().is_none(),
    }
}

async fn enqueue_job(
    account: &Account,
    request: prayer_actions::FacilityJobAddRequest,
    catalog: &prayer_state::CatalogData,
    uncertain: &mut bool,
) -> Result<spacemolt_lib_rs::schema::CraftJobResponse, OperationFailure> {
    use spacemolt_lib_rs::commands::{CraftJobResponse, CraftJobResponseAction, CraftJobResponseMode, SpacemoltFacilityJobAddParams};
    use spacemolt_lib_rs::errors::ClientError;

    *uncertain = true;
    let ambiguous = || OperationFailure::Policy("Unconfirmed facility enqueue: check the queue before resubmitting".into());
    let result = account.without_rate_limit_retries().commands().spacemolt_facility().job_add(SpacemoltFacilityJobAddParams {
        facility_id: request.facility_id.clone(), recipe_id: request.recipe_id.clone(),
        direction: Some("forward".into()), quantity: Some(1), source: request.source, deliver_to: request.deliver_to,
        items: None, label: None, package_id: None, target: None,
    }).await.map_err(|error| match error {
        ClientError::Server(e) if e.request_id.is_some() && !e.code.trim().is_empty() && !e.message.trim().is_empty() && e.pending_command.is_none() && e.code != "action_pending" => {
            *uncertain = false;
            OperationFailure::Policy(format!("{}: {}", e.code, e.message))
        }
        _ => ambiguous(),
    })?;

    let mut details = result.details.ok_or_else(ambiguous)?;
    if !matches!(result.command.as_str(), "job_add" | "facility") { return Err(ambiguous()); }
    if let Some(inner) = details.get_mut("details") { details = inner.take(); }

    let fields = details.as_object_mut().ok_or_else(ambiguous)?;
    let explicit = fields.remove("recipe_id");
    let recipe = fields.get("recipe").and_then(|v| v.as_str()).ok_or_else(ambiguous)?;
    if !matches_job_recipe(&request.recipe_id, recipe, explicit.as_ref(), catalog) { return Err(ambiguous()); }
    let receipt: CraftJobResponse = serde_json::from_value(details).map_err(|_| ambiguous())?;
    if !matches!(receipt.action, CraftJobResponseAction::Craft | CraftJobResponseAction::JobAdd)
        || receipt.mode != CraftJobResponseMode::Craft || receipt.job_id.trim().is_empty()
        || receipt.facility_id != request.facility_id || receipt.runs != 1
    {
        return Err(ambiguous());
    }
    *uncertain = false;
    Ok(receipt)
}

impl RuntimeService {
    fn step_read_state(&self, session: &SessionHandle) -> StepReadState {
        let knowledge = self.knowledge_state.snapshot();
        StepReadState {
            bot: Arc::clone(&session.actor.observed),
            world: world_read_state_with_metadata(&knowledge, &self.knowledge_metadata.read(), &session.actor.observed),
            runtime: session.engine.execution_runtime_state(),
        }
    }

    async fn receipt_invalid(&self, id: Uuid, ok: bool) -> bool {
        let (effect, actor) = match self.get_session(id).await {
            Ok(h) => { let s = h.lock().await; (s.dispatch.clone(), s.bot_id.clone()) }
            Err(_) => return true,
        };
        let Some(effect) = effect else { return true };
        let outcome = match self.session_store.proof(id, &effect) {
            None => None,
            Some(f) if effect.action.action.is_shipment() => effect.shipment_proof(actor.as_ref(), &f),
            Some(f) => match effect.synchronous_storage_proof(&f) {
                Some(ok) => Some(ok),
                None => self.session_store.native_storage_receipt(&effect, actor.as_ref(), &f).await,
            },
        };
        outcome != Some(ok)
    }

    pub async fn execute_step(&self, id: Uuid) -> Result<StepResponse, SdkError> {
        self.execute_step_inner(id, None).await
    }

    pub async fn execute_step_inner(
        &self,
        id: Uuid,
        mut halt_rx: Option<&mut watch::Receiver<bool>>,
    ) -> Result<StepResponse, SdkError> {
        let _step = self.step_gate.read().await;
        if self.is_shutting_down() { return Err(SdkError::ShutdownInProgress); }
        let should_prefetch = {
            let h = self.get_session(id).await?;
            let s = h.lock().await;
            if s.combat.status.config.mode == crate::combat::CombatMode::Live && s.combat.status.battle.is_some() {
                return Ok(combat_pause());
            }
            !s.has_state || !s.engine.snapshot().is_halted
                || s.last_halted_state_refresh.is_none_or(|t| Instant::now().duration_since(t) >= Duration::from_secs(1))
        };
        if should_prefetch {
            match await_with_halt(&mut halt_rx, self.refresh_state_for_host_loop(id, false)).await {
                Ok(res) => { res?; }
                Err(()) => return Ok(halted_step_response()),
            }
        }
        self.refresh_managed_players_knowledge().await;

        let (command, command_text, current_state, active_command, job_claim) = {
            let h = self.get_session(id).await?;
            let mut s = h.lock().await;
            let current_state = self.step_read_state(&s);
            let Some(command) = s.engine.decide_next(current_state.context())? else {
                let halted = s.engine.snapshot().is_halted;
                drop(s);
                self.persist_required(id).await?;
                return Ok(StepResponse {
                    executed: false, command_action: None, result_message: None,
                    halted, paused: false, resume_after_ms: None, error: None,
                });
            };
            let command_text = command.action_name().to_string();
            info!(%id, bot = %s.label, command = %command_text, "{} - {command_text}", s.label);
            debug!(command = %command_text, system = current_state.bot.location.system_id.as_deref().unwrap_or("(unknown)"), poi = current_state.bot.location.poi_id.as_deref().unwrap_or("(none)"), in_transit = current_state.bot.location.in_transit.unwrap_or(false), docked = current_state.bot.location.docked_at.is_some(), "executing step");
            let active_command = s.engine.active_command_state();
            let job_claim = s.engine.normal_lane_claim();
            (command, command_text, current_state, active_command, job_claim)
        };

        enum CommandOutcome {
            Success { result: EngineExecutionResult, state_after: Box<StepReadState>, message: Option<String> },
            Paused { result: EngineExecutionResult, state_after: Box<StepReadState>, message: Option<String> },
            SoftError(OperationFailure),
        }
        let mut planner = CommandPlanner::new(command.clone(), active_command, std::collections::HashSet::new());
        let mut plan_state = current_state.clone();
        let (mut paused_step, mut sent_mutation, mut uncertain) = (false, false, false);
        let (mut resume_after_ms, mut queued_job, mut craft_enqueue_message, mut local_stop) = (None, None, None, None);

        let tick_result: Result<EngineExecutionResult, OperationFailure> = 'tick: {
            let mut last: Option<ApiOutcome> = None;
            let quote = match planner.immediate_buy() {
                Ok(intent) => intent.map(|(item, cap)| (item.to_owned(), cap)),
                Err(e) => break 'tick Err(e),
            };
            if let Some((item, cap)) = &quote {
                if plan_state.bot.location.docked_at.is_some() {
                    match await_with_halt(&mut halt_rx, self.buy_depth(id, &plan_state, item, *cap)).await {
                        Err(()) => return Ok(halted_step_response()),
                        Ok(Err(e)) => break 'tick Err(e),
                        Ok(Ok(Ok(market))) => plan_state.world.market = Arc::new(market),
                        Ok(Ok(Err(stop))) => {
                            local_stop = Some(stop);
                            break 'tick Err(OperationFailure::Policy(format!("Immediate buy stopped: {stop:?}")));
                        }
                    }
                }
            }
            loop {
                let read_ctx = prayer_runtime::read_context::RuntimeReadContext::from_execution(plan_state.context(), &command);
                match planner.next_with_context(&read_ctx, last.take()) {
                    Ok(RuntimeOperation::FacilityJobAdd(request)) => {
                        let account = match self.spacemolt_account(id).await {
                            Ok(a) => a, Err(e) => break 'tick Err(OperationFailure::Policy(e.to_string())),
                        };
                        let Some(claim) = job_claim.as_ref() else {
                            break 'tick Err(OperationFailure::Policy("Missing facility action claim".into()));
                        };
                        let account = match self.session_store.fence(id, &Some(claim.clone()), "spacemolt_facility/job_add", serde_json::to_value(&request).ok(), true).await {
                            Ok(Some(req)) => self.session_store.track(id, &account, req),
                            Ok(None) => return Ok(halted_step_response()),
                            Err(e) => break 'tick Err(OperationFailure::Policy(e.to_string())),
                        };
                        let receipt = match await_with_halt(&mut halt_rx, enqueue_job(&account, request, &current_state.world.catalog, &mut uncertain)).await {
                            Ok(Ok(r)) => r,
                            Ok(Err(e)) => break 'tick Err(e),
                            Err(()) => return Ok(halted_step_response()),
                        };
                        self.invalidate_facility_snapshot_for_poi(current_state.bot.location.poi_id.as_deref());
                        self.invalidate_owned_facility_snapshots(current_state.bot.player.id.as_deref(), current_state.bot.player.faction_id.as_deref());
                        let message = format!("Queued facility job {}: {}", receipt.job_id, receipt.message);
                        queued_job = Some(Box::new(receipt));
                        break 'tick Ok(EngineExecutionResult { completed: true, halt_script: false, result_message: Some(message) });
                    }
                    Ok(RuntimeOperation::SpaceMoltAction { action, mut payload }) => {
                        if sent_mutation && action == "spacemolt_market/create_buy_order" {
                            if let Some((item, cap)) = &quote {
                                let market = match await_with_halt(&mut halt_rx, self.buy_depth(id, &plan_state, item, *cap)).await {
                                    Err(()) => return Ok(halted_step_response()),
                                    Ok(Err(e)) => break 'tick Err(e),
                                    Ok(Ok(Ok(m))) => m,
                                    Ok(Ok(Err(_))) => break 'tick Err(OperationFailure::Policy("No matching depth after crossing".into())),
                                };
                                let Some(order) = payload.as_mut() else { break 'tick Err(OperationFailure::Policy("Missing order".into())) };
                                if let Err(e) = depth::trim_remaining(order, item, &market) { break 'tick Err(e); }
                            }
                        }
                        let Some(def) = spacemolt_lib_rs::actions::find_action(&action) else {
                            break 'tick Err(OperationFailure::InvalidIntent(format!("unknown generated action '{action}'")));
                        };
                        let (tool, api_action) = (def.tool, def.action);
                        let payload_preview = json_preview(&payload);
                        let payload_for_invalidation = payload.clone();
                        if matches!(command, prayer_actions::Action::Transfer(_)) {
                            info!(%id, api_action, cargo_used = plan_state.bot.cargo_used, cargo_capacity = plan_state.bot.cargo_capacity, payload = %payload_preview, "transfer: dispatch snapshot");
                        }
                        info!(%id, command = command.action_name(), api_tool = tool, api_action, payload = %payload_preview, "command lowered to upstream api call");
                        let mutation = def.kind == spacemolt_lib_rs::actions::ActionKind::Mutation;
                        if tool == "spacemolt_shipping" {
                            let account = self.spacemolt_account(id).await?;
                            let Some(base) = plan_state.bot.location.docked_at.as_deref() else {
                                break 'tick Err(OperationFailure::Policy("shipment requires docking".into()));
                            };
                            let Some(player) = plan_state.bot.player.id.as_deref() else {
                                break 'tick Err(OperationFailure::Policy("missing carrier".into()));
                            };
                            let intent = {
                                let h = self.get_session(id).await?;
                                let lane = h.lock().await.engine.scheduler_snapshot();
                                let Some(active) = lane.running.filter(|_| job_claim.is_some()) else { return Ok(halted_step_response()) };
                                active.envelope.action
                            };
                            if prayer_runtime::orchestration::shipment_call(&intent).as_ref().is_none_or(|(k, a)| *k != action || Some(a) != payload.as_ref()) {
                                break 'tick Err(OperationFailure::Policy("mismatched shipment intent".into()));
                            }
                            match await_with_halt(&mut halt_rx, shipments::preflight(&account, &intent, player, base)).await {
                                Ok(Ok(())) => {}
                                Ok(Err(e)) => break 'tick Err(OperationFailure::Policy(e.to_string())),
                                Err(()) => return Ok(halted_step_response()),
                            }
                        }
                        let request = if mutation {
                            match self.session_store.fence(id, &job_claim, &action, payload.clone(), false).await {
                                Ok(Some(req)) => { sent_mutation = true; Some(req) }
                                Ok(None) => return Ok(halted_step_response()),
                                Err(e) => break 'tick Err(OperationFailure::Policy(e.to_string())),
                            }
                        } else { None };
                        let started = Instant::now();
                        let api_result = match await_with_halt(&mut halt_rx, async {
                            let account = self.spacemolt_account(id).await?;
                            let account = request.map_or(account.clone(), |r| self.session_store.track(id, &account, r));
                            account.send_action(&action, payload).await
                                .map(|result| crate::spacemolt_projection::ExecutedSpacemoltCommand { tool: tool.into(), action: api_action.into(), result })
                                .map_err(SdkError::from)
                        }).await {
                            Ok(r) => r,
                            Err(()) => return Ok(halted_step_response()),
                        };
                        let ambiguous = matches!(&api_result, Err(SdkError::Client(e)) if e.is_network() || e.server_code() == Some("action_pending"));
                        let needs_receipt = mutation && matches!(action.as_str(),
                            "spacemolt_storage/deposit" | "spacemolt_storage/withdraw" | "spacemolt_shipping/accept" | "spacemolt_shipping/deliver");
                        if mutation && (ambiguous || (needs_receipt && self.receipt_invalid(id, api_result.is_ok()).await)) {
                            uncertain = true;
                            break 'tick Err(OperationFailure::Policy("Unconfirmed mutation: receipt unavailable".into()));
                        }
                        if let Ok(executed) = &api_result {
                            match crate::spacemolt_projection::project_executed_command(executed) {
                                Ok(obs) => { self.ingest_observations(obs, "after SpaceMolt command"); }
                                Err(error) => warn!(tool, api_action, %error, "could not project typed SpaceMolt observation"),
                            }
                        }
                        let api_result = api_result.map(crate::spacemolt_projection::ExecutedSpacemoltCommand::runtime_value);
                        if matches!(command, prayer_actions::Action::Transfer(_)) {
                            match &api_result {
                                Ok(_) => info!(%id, api_action, elapsed_ms = started.elapsed().as_millis(), "transfer: upstream api call success"),
                                Err(err) => info!(%id, api_action, elapsed_ms = started.elapsed().as_millis(), error = %err, "transfer: upstream api call error"),
                            }
                        }
                        let switch_already_active = matches!(&api_result, Err(SdkError::Client(e)) if switch_ship_related_api_action(&command, tool, api_action) && switch_ship_already_active_error(e.as_inner()));
                        let unload_all_no_passengers = matches!(&api_result, Err(SdkError::Client(e)) if unload_all_no_passengers_error(tool, api_action, payload_for_invalidation.as_ref(), e.as_inner()));
                        if let Ok(value) = &api_result {
                            let poi = current_state.bot.location.poi_id.as_deref();
                            if market_related_api_action(tool, api_action) {
                                if let Some(s) = poi {
                                    if self.knowledge_state.read().station_markets.contains_key(s) {
                                        Arc::make_mut(&mut self.knowledge_state.write().station_markets).remove(s);
                                    }
                                }
                            }
                            if crafting_queue_related_api_action(tool, api_action) {
                                if let Some(msg) = craft_enqueue_response_text(value) { craft_enqueue_message = Some(msg); }
                            }
                            if passenger_related_api_action(tool, api_action) { self.invalidate_station_passengers_for_poi(poi); }
                            if facility_mutating_api_action(tool, api_action) {
                                self.invalidate_facility_snapshot_for_poi(poi);
                                self.invalidate_owned_facility_snapshots(current_state.bot.player.id.as_deref(), current_state.bot.player.faction_id.as_deref());
                            }
                            if garage_related_passthrough_action(tool, api_action, payload_for_invalidation.as_ref()) {
                                clear_ship_and_garage_cache(Arc::make_mut(&mut plan_state.bot), &mut plan_state.world);
                            }
                        }
                        last = Some(match api_result {
                            Ok(v) => ApiOutcome::Success(v),
                            Err(SdkError::Client(e)) if switch_already_active => ApiOutcome::Success(serde_json::json!({"result": {"message": e.to_string(), "already_active": true}})),
                            Err(SdkError::Client(e)) if unload_all_no_passengers => ApiOutcome::Success(serde_json::json!({"result": {"message": e.to_string(), "already_empty": true}})),
                            Err(e) => ApiOutcome::Failure(sdk_err_to_failure(e)),
                        });
                    }
                    Ok(RuntimeOperation::RefreshState) => {
                        last = Some(match await_with_halt(&mut halt_rx, self.refresh_state_for_host_loop(id, true)).await {
                            Ok(Ok(_)) => {
                                let h = self.get_session(id).await?;
                                plan_state = self.step_read_state(&*h.lock().await);
                                ApiOutcome::Success(serde_json::Value::Null)
                            }
                            Ok(Err(e)) => ApiOutcome::Failure(sdk_err_to_failure(e)),
                            Err(()) => return Ok(halted_step_response()),
                        });
                    }
                    Ok(RuntimeOperation::WaitTick { message, resume_after }) => {
                        paused_step = true;
                        resume_after_ms = Some(duration_millis_u64(resume_after));
                        break 'tick Ok(EngineExecutionResult { result_message: Some(message), completed: false, halt_script: false });
                    }
                    Ok(RuntimeOperation::CompleteAfterWait { message, resume_after }) => {
                        paused_step = true;
                        resume_after_ms = Some(duration_millis_u64(resume_after));
                        break 'tick Ok(EngineExecutionResult { result_message: Some(message), completed: true, halt_script: false });
                    }
                    Ok(RuntimeOperation::Complete { result }) => break 'tick Ok(result),
                    Err(e) => break 'tick Err(e),
                }
            }
        };

        let outcome = match tick_result {
            Ok(result) => {
                let message = result.result_message.clone();
                if queued_job.is_some() {
                    CommandOutcome::Success { result, state_after: Box::new(current_state.clone()), message }
                } else if paused_step {
                    CommandOutcome::Paused { result, state_after: Box::new(current_state.clone()), message }
                } else {
                    match await_with_halt(&mut halt_rx, self.refresh_state_for_host_loop(id, true)).await {
                        Ok(Err(error)) if sent_mutation => warn!(%id, %error, "deferring refresh after confirmed mutation"),
                        Ok(res) => { res?; }
                        Err(()) => return Ok(halted_step_response()),
                    }
                    let h = self.get_session(id).await?;
                    let state_after = Box::new(self.step_read_state(&*h.lock().await));
                    CommandOutcome::Success { result, state_after, message }
                }
            }
            Err(err) => CommandOutcome::SoftError(err),
        };

        // Phase 3: re-acquire lock, apply results.
        let handle = self.get_session(id).await?;
        let mut session = handle.lock().await;
        if session.engine.normal_lane_claim() != job_claim { return Ok(halted_step_response()); }
        let (result, mut state_after, refreshed, message, step_error) = match outcome {
            CommandOutcome::Success { result, state_after, message } => (result, state_after, queued_job.is_none(), message, None),
            CommandOutcome::Paused { result, state_after, message } => (result, state_after, false, message, None),
            CommandOutcome::SoftError(err) => {
                let s = err.to_string();
                let msg = format!("error: {s}");
                debug!(error = %s, "step operation error");
                (EngineExecutionResult { result_message: Some(msg.clone()), completed: false, halt_script: true }, Box::new(current_state.clone()), false, Some(msg), Some(s))
            }
        };
        if let Some(msg) = craft_enqueue_message.as_deref() {
            preserve_craft_enqueue_as_queue(Arc::make_mut(&mut state_after.bot), msg);
        }
        let mine_deltas = if matches!(command, prayer_actions::Action::Mine { .. }) {
            diff_positive_item_deltas(current_state.bot.cargo.as_ref(), state_after.bot.cargo.as_ref())
        } else { HashMap::new() };
        let storage_deltas = if command_stores_to_personal_storage(&command) {
            diff_positive_item_deltas(&storage_totals_by_item(current_state.world.storage.as_ref()), &storage_totals_by_item(state_after.world.storage.as_ref()))
        } else { HashMap::new() };
        let after_bot = Arc::make_mut(&mut state_after.bot);
        after_bot.last_mined = Arc::new(mine_deltas);
        after_bot.last_stored = Arc::new(storage_deltas);
        {
            let knowledge_version = self.knowledge_state.snapshot().knowledge_version;
            let live = session.bot_state_mut();
            live.last_mined = Arc::clone(&state_after.bot.last_mined);
            live.last_stored = Arc::clone(&state_after.bot.last_stored);
            if craft_enqueue_message.is_some() { live.crafting_queue = Arc::clone(&state_after.bot.crafting_queue); }
            session.knowledge_version = knowledge_version;
            session.has_state = true;
            if refreshed { session.last_state_refresh_completed_at = Some(Instant::now()); }
        }
        let stopped_buy = local_stop.and_then(|stop| {
            let owner = queue_owner_run_id(&job_claim.as_ref()?.owner);
            let step = session.engine.scheduler_snapshot().running?.envelope;
            let index = session.engine.action_run(&owner)?.actions.iter().position(|a| *a == step)?;
            Some((owner, index, stop))
        });
        session.engine.set_active_command_state(planner.continuation());
        session.engine.execute_result_with_receipt(&command, result.clone(), state_after.context(), queued_job);
        if uncertain {
            self.session_store.mark_uncertain(id, &mut session);
        } else if let Some(effect) = session.dispatch.take() {
            if let Some(claim) = &effect.claim {
                if (result.completed && session.engine.terminal_action_run().is_some()) || step_error.is_some() {
                    self.session_store.archive(id, "last", &queue_owner_run_id(&claim.owner).0, &effect);
                }
            }
        }
        if job_claim.is_some() {
            if let Some(error) = &step_error {
                if let Some((owner, index, stop)) = stopped_buy {
                    session.engine.fail_unsubmitted_buy(&owner, index, stop, error.clone())?;
                } else {
                    session.engine.fail_action_run(error.clone())?;
                }
            }
        }
        session.push_status(format!("{command_text} - {}", message.as_deref().unwrap_or("done")));
        let halted = session.engine.snapshot().is_halted;
        session.touch_state();
        self.note_session_changed(id);
        let response = StepResponse {
            executed: true, command_action: Some(command.action_name().into()),
            result_message: message, halted, paused: paused_step, resume_after_ms, error: step_error,
        };
        if let Err(error) = self.session_store.commit(id, &session) {
            warn!(%id, %error, "session roster write failed after step");
        }
        Ok(response)
    }

    /// Run script loop until completion, halt, or error, sleeping through wait ticks.
    pub async fn execute_action_loop(&self, id: Uuid, poll_across_waits: bool) -> Result<ActionLoopSummary, SdkError> {
        let (mut steps_executed, mut error, mut halt_message) = (0usize, None, None);
        let mut halt_rx = self.script_halt_receiver(id).await;
        loop {
            let step = match self.execute_step_inner(id, halt_rx.as_mut()).await {
                Ok(step) => step,
                Err(SdkError::Engine(err)) => {
                    let msg = err.to_string();
                    self.get_session(id).await?.lock().await.engine.fail_action_run(msg.clone())?;
                    self.persist_required(id).await?;
                    error = Some(msg);
                    break;
                }
                Err(err) => return Err(err),
            };
            if !step.executed {
                if step.halted { halt_message = step.result_message; }
                break;
            }
            steps_executed += 1;
            if step.error.is_some() || step.halted {
                error = step.error.clone();
                halt_message = step.result_message.clone();
                if let Some(msg) = step.error.filter(|_| step.command_action.as_deref() != Some("facility_job_add")) {
                    self.get_session(id).await?.lock().await.engine.fail_action_run(msg)?;
                    self.persist_required(id).await?;
                }
                break;
            }
            if step.paused {
                if !poll_across_waits { break; }
                let delay = self.script_wait_delay(step.resume_after_ms);
                if let Some(rx) = halt_rx.as_mut() {
                    if *rx.borrow() { halt_message = Some("halt requested".into()); break; }
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        changed = rx.changed() => if changed.is_ok() && *rx.borrow() { halt_message = Some("halt requested".into()); break; }
                    }
                } else {
                    tokio::time::sleep(delay).await;
                }
            }
        }
        let h = self.get_session(id).await?;
        let s = h.lock().await;
        let snap = s.engine.snapshot();
        let completed = snap.is_finished || matches!(
            s.engine.action_run_outcome(),
            Some(prayer_runtime::execution::ActionBatchOutcome::Succeeded | prayer_runtime::execution::ActionBatchOutcome::Queued { .. })
        );
        Ok(ActionLoopSummary { steps_executed, halted: snap.is_halted, completed, error, halt_message })
    }
}

#[derive(Debug, Clone)]
pub struct ActionLoopSummary {
    pub steps_executed: usize,
    pub halted: bool,
    pub completed: bool,
    pub error: Option<String>,
    pub halt_message: Option<String>,
}
