/// Engine errors.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("invalid runtime state: {0}")]
    InvalidState(String),
}

/// Serializable in-flight state for multi-turn commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveCommandState {
    Mine(MineState),
    Go(GoState),
    Refuel(RefuelState),
    Find(FindState),
    Wait(WaitState),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WaitState {
    pub total_ticks: u64,
    pub remaining_ticks: u64,
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CommandOrigin {
    pub args: Vec<String>,
    pub system: Option<String>,
    pub poi: Option<String>,
    pub docked: bool,
    pub in_transit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MineState {
    pub resource: Option<String>,
    pub target_poi: Option<String>,
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GoState {
    pub target: String,
    pub resolved_system: Option<String>,
    pub resolved_poi: Option<String>,
    pub did_move: bool,
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RefuelState {
    pub target_system: Option<String>,
    pub target_poi: Option<String>,
    pub completed: bool,
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FindState {
    pub target_system: Option<String>,
    pub unreachable_systems: Vec<String>,
    pub completed: bool,
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineExecutionResult {
    pub result_message: Option<String>,
    pub completed: bool,
    pub halt_script: bool,
}

impl Default for EngineExecutionResult {
    fn default() -> Self { Self { result_message: None, completed: true, halt_script: false } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMemory {
    pub action: String,
    pub args: Vec<String>,
    pub result_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuntimeEvent {
    Halted(String),
    Resumed(String),
    CommandSelected(ResolvedAction),
    CommandCompleted(ResolvedAction),
}

pub struct RuntimeEngine {
    scheduler: Scheduler,
    queue_claim: Option<QueueClaim>,
    action_run: Option<PersistedActionRun>,
    is_halted: bool,
    memory: VecDeque<ActionMemory>,
    events: Vec<RuntimeEvent>,
}

impl Default for RuntimeEngine {
    fn default() -> Self { Self::new() }
}

impl RuntimeEngine {
    pub fn new() -> Self {
        Self {
            scheduler: Scheduler::new(), queue_claim: None, action_run: None,
            is_halted: false, memory: VecDeque::new(), events: Vec::new(),
        }
    }

    pub fn execution_runtime_state(&self) -> ExecutionRuntimeState { ExecutionRuntimeState {} }

    pub fn decide_next(&mut self, _state: ExecutionReadContext<'_>) -> Result<Option<ResolvedAction>, EngineError> {
        if self.is_halted { return Ok(None); }
        if self.action_run.is_some() {
            if let Some(cmd) = self.scheduled_running_command()? { return Ok(Some(cmd)); }
            self.scheduler.start_next().map_err(|e| EngineError::InvalidState(e.to_string()))?;
            let cmd = self.scheduled_running_command()?;
            if let Some(c) = cmd.as_ref() { self.events.push(RuntimeEvent::CommandSelected(c.clone())); }
            return Ok(cmd);
        }
        self.scheduled_running_command()
    }

    fn scheduled_running_command(&self) -> Result<Option<ResolvedAction>, EngineError> {
        let Some(running) = self.scheduler.snapshot().running else { return Ok(None); };
        crate::action_resolution::resolve_action(running.envelope.action)
            .map(Some)
            .map_err(|e| EngineError::InvalidState(e.to_string()))
    }

    pub fn execute_result(&mut self, command: &ResolvedAction, result: EngineExecutionResult, state: ExecutionReadContext<'_>) {
        self.execute_result_with_receipt(command, result, state, None);
    }

    pub fn execute_result_with_receipt(
        &mut self,
        command: &ResolvedAction,
        result: EngineExecutionResult,
        _state: ExecutionReadContext<'_>,
        receipt: Option<Box<spacemolt_lib_rs::schema::CraftJobResponse>>,
    ) {
        if result.completed { let _ = self.scheduler.complete(prayer_actions::ActionOutcome::Succeeded); }
        if command.action.eq_ignore_ascii_case("halt") { self.halt("halt command"); }
        self.push_memory(ActionMemory {
            action: command.action.clone(), args: command.args_as_strings(), result_message: result.result_message.clone(),
        });
        if result.completed {
            self.events.push(RuntimeEvent::CommandCompleted(command.clone()));
            if self.action_run.is_some() && self.scheduler.snapshot().pending.is_empty() {
                if let Some(run) = self.action_run.as_mut() {
                    run.outcome = Some(match receipt {
                        Some(receipt) => ActionBatchOutcome::Queued { receipt },
                        None => ActionBatchOutcome::Succeeded,
                    });
                }
                if let Some(claim) = self.queue_claim.take() { let _ = self.scheduler.release(&claim); }
            }
        }
        if result.halt_script { self.halt("halted by command"); }
    }

    pub fn active_command_state(&self) -> Option<ActiveCommandState> {
        self.scheduler.snapshot().running
            .and_then(|r| r.continuation)
            .and_then(|c| serde_json::from_value(c.state).ok())
    }

    pub fn set_active_command_state(&mut self, state: Option<ActiveCommandState>) {
        if let Some(value) = state.as_ref().and_then(|s| serde_json::to_value(s).ok()) {
            let _ = self.scheduler.set_continuation(ContinuationEnvelope {
                schema_version: 1, executor: "prayer-runtime".into(), state: value,
            });
        } else {
            let _ = self.scheduler.clear_continuation();
        }
    }

    pub fn try_acquire_action_run(&mut self, run_id: RunId) -> Result<QueueClaim, EngineError> {
        let claim = self.scheduler.claim(QueueOwner::Manual { run_id: run_id.clone() })
            .map_err(|e| EngineError::InvalidState(e.to_string()))?;
        self.queue_claim = Some(claim.clone());
        self.action_run = Some(PersistedActionRun {
            run_id, actions: Vec::new(), local_buy_stop: None, facility_dispatch: None, outcome: None,
        });
        Ok(claim)
    }

    pub fn begin_facility_dispatch(&mut self, claim: &QueueClaim) -> bool {
        let Some(run) = self.action_run.as_mut() else { return false; };
        if self.queue_claim.as_ref() != Some(claim) || run.outcome.is_some() || run.facility_dispatch != Some(FacilityDispatch::Pending) {
            return false;
        }
        run.facility_dispatch = Some(FacilityDispatch::Started);
        true
    }

    pub fn submit_action_batch(&mut self, claim: &QueueClaim, actions: Vec<ActionEnvelope>) -> Result<(), EngineError> {
        if actions.is_empty() { return Err(EngineError::InvalidState("action batch must not be empty".into())); }
        let run = self.action_run.as_mut().ok_or_else(|| EngineError::InvalidState("manual action run is missing".into()))?;
        if !run.actions.is_empty() { return Err(EngineError::InvalidState("action batch was already submitted".into())); }
        self.scheduler.append(claim, actions.clone()).map_err(|e| EngineError::InvalidState(e.to_string()))?;
        if actions.len() == 1 && matches!(actions[0].action, prayer_actions::Action::FacilityJobAdd(_)) {
            run.facility_dispatch = Some(FacilityDispatch::Pending);
        }
        run.actions = actions;
        Ok(())
    }

    pub fn terminal_action_run(&self) -> Option<&PersistedActionRun> { self.action_run.as_ref().filter(|r| r.outcome.is_some()) }
    pub fn action_run(&self, run_id: &RunId) -> Option<PersistedActionRun> { self.action_run.as_ref().filter(|r| &r.run_id == run_id).cloned() }
    pub fn action_run_outcome(&self) -> Option<&ActionBatchOutcome> { self.action_run.as_ref().and_then(|r| r.outcome.as_ref()) }
    pub fn has_unfinished_action_run(&self) -> bool { self.action_run.as_ref().is_some_and(|r| r.outcome.is_none()) }

    pub fn cancel_action_run(&mut self, run_id: &RunId, reason: String) -> Result<PersistedActionRun, EngineError> {
        let run = self.action_run.as_mut().filter(|r| &r.run_id == run_id)
            .ok_or_else(|| EngineError::InvalidState("action run not found".into()))?;
        if run.outcome.is_none() {
            run.outcome = Some(ActionBatchOutcome::Cancelled { reason: reason.clone() });
            if let Some(claim) = self.queue_claim.take() {
                self.scheduler.cancel(&claim, reason).map_err(|e| EngineError::InvalidState(e.to_string()))?;
            }
        }
        Ok(run.clone())
    }

    pub fn fail_unsubmitted_buy(
        &mut self, id: &RunId, index: usize, reason: crate::execution::LocalBuyStop, message: String,
    ) -> Result<(), EngineError> {
        let run = self.action_run.as_mut().filter(|r| {
            &r.run_id == id && r.outcome.is_none()
                && r.actions.get(index).is_some_and(|s| matches!(s.action, prayer_actions::Action::Buy(_)))
        }).ok_or_else(|| EngineError::InvalidState("buy step changed".into()))?;
        run.local_buy_stop = Some(reason);
        run.outcome = Some(ActionBatchOutcome::Failed { action_index: index, message });
        self.clear("action batch failed");
        Ok(())
    }

    pub fn fail_action_run(&mut self, message: String) -> Result<Option<PersistedActionRun>, EngineError> {
        let Some(run) = self.action_run.as_mut() else { return Ok(None); };
        if run.outcome.is_none() {
            let action_index = self.scheduler.completed().iter()
                .filter(|c| matches!(c.outcome, prayer_actions::ActionOutcome::Succeeded)).count();
            run.outcome = Some(ActionBatchOutcome::Failed { action_index, message });
            self.clear("action batch failed");
        }
        Ok(self.action_run.clone())
    }

    pub fn reconcile_final_transfer(&mut self, id: &RunId, action: &prayer_actions::ActionEnvelope) -> Result<bool, EngineError> {
        if !matches!(action.action, prayer_actions::Action::Transfer(_) | prayer_actions::Action::TransferAt { .. }) {
            return Ok(false);
        }
        self.reconcile_final_receipt(id, action)
    }

    pub fn reconcile_final_receipt(&mut self, id: &RunId, action: &prayer_actions::ActionEnvelope) -> Result<bool, EngineError> {
        let Some(run) = self.action_run.as_mut().filter(|r| &r.run_id == id && r.actions.last() == Some(action)) else {
            return Ok(false);
        };
        if !matches!(action.action, prayer_actions::Action::Transfer(_) | prayer_actions::Action::TransferAt { .. })
            && !(action.action.is_shipment() && run.actions.len() == 1)
        {
            return Ok(false);
        }
        if run.outcome.is_none() {
            let lane = self.scheduler.snapshot();
            if !lane.pending.is_empty() || lane.running.as_ref().map(|r| &r.envelope) != Some(action) {
                return Ok(false);
            }
            self.scheduler.complete(prayer_actions::ActionOutcome::Succeeded).map_err(|e| EngineError::InvalidState(e.to_string()))?;
            if let Some(claim) = self.queue_claim.take() {
                self.scheduler.release(&claim).map_err(|e| EngineError::InvalidState(e.to_string()))?;
            }
        } else if !matches!(run.outcome, Some(ActionBatchOutcome::Failed { .. })) {
            return Ok(false);
        }
        run.outcome = Some(ActionBatchOutcome::Succeeded);
        Ok(true)
    }

    pub fn halt(&mut self, reason: &str) {
        self.is_halted = false;
        self.scheduler.halt(reason);
        self.queue_claim = None;
        self.events.push(RuntimeEvent::Halted(reason.to_string()));
    }

    pub fn clear(&mut self, reason: &str) { self.halt(reason); }
    pub fn scheduler_snapshot(&self) -> prayer_scheduler::SchedulerSnapshot { self.scheduler.snapshot() }
    pub fn normal_lane_claim(&self) -> Option<QueueClaim> { self.scheduler.snapshot().claim }

    pub fn producer_snapshot(&self) -> ProducerSnapshot {
        self.action_run.as_ref().map_or(ProducerSnapshot::Idle, |r| ProducerSnapshot::Manual { run_id: r.run_id.clone() })
    }

    pub fn execution_snapshot(&self) -> crate::execution::ExecutionSnapshot {
        crate::execution::ExecutionSnapshot {
            scheduler: self.scheduler_snapshot(),
            producer: self.producer_snapshot(),
            active_continuation: self.active_command_state().and_then(|s| serde_json::to_value(s).ok()),
        }
    }

    pub fn drain_events(&mut self) -> Vec<RuntimeEvent> { std::mem::take(&mut self.events) }

    fn push_memory(&mut self, memory: ActionMemory) {
        if self.memory.len() >= MAX_MEMORY { self.memory.pop_front(); }
        self.memory.push_back(memory);
    }
}

pub trait SingleTurnCommandHandler: Send + Sync {
    fn name(&self) -> &str;
    fn execute(&self, command: &ResolvedAction, state: ExecutionReadContext<'_>) -> Result<EngineExecutionResult, EngineError>;
}

pub trait MultiTurnCommandHandler: Send + Sync {
    fn name(&self) -> &str;
    fn start(&self, command: &ResolvedAction, state: ExecutionReadContext<'_>) -> Result<(bool, EngineExecutionResult), EngineError>;
    fn continue_run(&self, state: ExecutionReadContext<'_>) -> Result<(bool, EngineExecutionResult), EngineError>;
}
