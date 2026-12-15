/// Engine errors.
#[derive(Debug, Error)]
pub enum EngineError {
    /// Invalid runtime operation.
    #[error("invalid runtime state: {0}")]
    InvalidState(String),
}

/// Serializable in-flight state for multi-turn commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveCommandState {
    /// `mine` command continuation state.
    Mine(MineState),
    /// `go` command continuation state.
    Go(GoState),
    /// `refuel` command continuation state.
    Refuel(RefuelState),
    /// `find` command continuation state.
    Find(FindState),
    /// `wait` command continuation state.
    Wait(WaitState),
}

/// Persisted state for `wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WaitState {
    /// Ticks requested by the action.
    pub total_ticks: u64,
    /// Ticks still to spend before the wait completes.
    pub remaining_ticks: u64,
    /// Location where the command started.
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

/// Where a command began executing. Diagnostic and resumability context
/// only — it never overrides fresh state, but lets a restored runtime detect
/// drift and explain resumed command behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CommandOrigin {
    /// Original command arguments as text.
    pub args: Vec<String>,
    /// System at command start.
    pub system: Option<String>,
    /// POI at command start.
    pub poi: Option<String>,
    /// Docked at command start.
    pub docked: bool,
    /// In transit at command start.
    pub in_transit: bool,
}

/// Persisted state for `mine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MineState {
    /// Optional resource id filter.
    pub resource: Option<String>,
    /// Selected mining target poi id.
    pub target_poi: Option<String>,
    /// Location where the command started.
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

/// Persisted state for `go`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GoState {
    /// User target token.
    pub target: String,
    /// Resolved system id if any.
    pub resolved_system: Option<String>,
    /// Resolved poi id if any.
    pub resolved_poi: Option<String>,
    /// Whether we moved during this run.
    pub did_move: bool,
    /// Location where the command started.
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

/// Persisted state for `refuel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RefuelState {
    /// Current destination system.
    pub target_system: Option<String>,
    /// Current destination poi.
    pub target_poi: Option<String>,
    /// Completion marker.
    pub completed: bool,
    /// Location where the command started.
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

/// Persisted state for `find`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FindState {
    /// Optional target system currently being explored.
    pub target_system: Option<String>,
    /// Unreachable system ids encountered.
    pub unreachable_systems: Vec<String>,
    /// Completion marker.
    pub completed: bool,
    /// Location where the command started.
    #[serde(default)]
    pub origin: Option<CommandOrigin>,
}

/// Result submitted back to engine after command execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineExecutionResult {
    /// Optional user-facing message.
    pub result_message: Option<String>,
    /// Whether command completed.
    pub completed: bool,
    /// Whether runtime should halt.
    pub halt_script: bool,
}

impl Default for EngineExecutionResult {
    fn default() -> Self {
        Self {
            result_message: None,
            completed: true,
            halt_script: false,
        }
    }
}

/// Lightweight action memory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMemory {
    /// Action name.
    pub action: String,
    /// Action args.
    pub args: Vec<String>,
    /// Optional result message.
    pub result_message: Option<String>,
}

/// Runtime status events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuntimeEvent {
    /// Runtime halted.
    Halted(String),
    /// Runtime resumed.
    Resumed(String),
    /// Command selected.
    CommandSelected(ResolvedAction),
    /// Command completed.
    CommandCompleted(ResolvedAction),
}

/// In-memory Prayer runtime execution engine for typed action batches.
pub struct RuntimeEngine {
    scheduler: Scheduler,
    queue_claim: Option<QueueClaim>,
    action_run: Option<PersistedActionRun>,
    is_halted: bool,
    memory: VecDeque<ActionMemory>,
    events: Vec<RuntimeEvent>,
}

impl Default for RuntimeEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeEngine {
    /// Create a new idle runtime engine.
    pub fn new() -> Self {
        Self {
            scheduler: Scheduler::new(),
            queue_claim: None,
            action_run: None,
            is_halted: false,
            memory: VecDeque::new(),
            events: Vec::new(),
        }
    }

    pub fn execution_runtime_state(&self) -> ExecutionRuntimeState {
        ExecutionRuntimeState {}
    }

    /// Decide next scheduled command. Returns `None` when halted or idle.
    pub fn decide_next(
        &mut self,
        _state: ExecutionReadContext<'_>,
    ) -> Result<Option<ResolvedAction>, EngineError> {
        if self.is_halted {
            return Ok(None);
        }
        if self.action_run.is_some() {
            if let Some(command) = self.scheduled_running_command()? {
                return Ok(Some(command));
            }
            self.scheduler
                .start_next()
                .map_err(|error| EngineError::InvalidState(error.to_string()))?;
            let command = self.scheduled_running_command()?;
            if let Some(cmd) = command.as_ref() {
                self.events.push(RuntimeEvent::CommandSelected(cmd.clone()));
            }
            return Ok(command);
        }
        self.scheduled_running_command()
    }

    fn scheduled_running_command(&self) -> Result<Option<ResolvedAction>, EngineError> {
        let snapshot = self.scheduler.snapshot();
        let Some(running) = snapshot.running.as_ref() else {
            return Ok(None);
        };
        let command = crate::action_resolution::resolve_action(running.envelope.action.clone())
            .map_err(|error| EngineError::InvalidState(error.to_string()))?;
        Ok(Some(command))
    }

    /// Submit command execution result back into runtime.
    pub fn execute_result(
        &mut self,
        command: &ResolvedAction,
        result: EngineExecutionResult,
        state: ExecutionReadContext<'_>,
    ) {
        self.execute_result_with_receipt(command, result, state, None);
    }

    pub fn execute_result_with_receipt(
        &mut self,
        command: &ResolvedAction,
        result: EngineExecutionResult,
        _state: ExecutionReadContext<'_>,
        receipt: Option<Box<spacemolt_lib_rs::schema::CraftJobResponse>>,
    ) {
        if result.completed {
            let _ = self
                .scheduler
                .complete(prayer_actions::ActionOutcome::Succeeded);
        }
        if command.action.eq_ignore_ascii_case("halt") {
            self.halt("halt command");
        }

        self.push_memory(ActionMemory {
            action: command.action.clone(),
            args: command.args_as_strings(),
            result_message: result.result_message.clone(),
        });
        if result.completed {
            self.events
                .push(RuntimeEvent::CommandCompleted(command.clone()));
            if self.action_run.is_some() {
                let drained = self.scheduler.snapshot().pending.is_empty();
                if drained {
                    if let Some(run) = self.action_run.as_mut() {
                        run.outcome = Some(match receipt {
                            Some(receipt) => ActionBatchOutcome::Queued { receipt },
                            None => ActionBatchOutcome::Succeeded,
                        });
                    }
                    if let Some(claim) = self.queue_claim.take() {
                        let _ = self.scheduler.release(&claim);
                    }
                }
            }
        }

        if result.halt_script {
            self.halt("halted by command");
        }
    }

    /// Continuation state of the currently-active multi-step command, if any.
    pub fn active_command_state(&self) -> Option<ActiveCommandState> {
        let scheduler = self.scheduler.snapshot();
        scheduler
            .running
            .as_ref()
            .and_then(|r| r.continuation.as_ref())
            .and_then(|continuation| serde_json::from_value(continuation.state.clone()).ok())
    }

    /// Replace the continuation state of the currently-active command.
    pub fn set_active_command_state(&mut self, state: Option<ActiveCommandState>) {
        if let Some(value) = state
            .as_ref()
            .and_then(|state| serde_json::to_value(state).ok())
        {
            let _ = self.scheduler.set_continuation(ContinuationEnvelope {
                schema_version: 1,
                executor: "prayer-runtime".into(),
                state: value,
            });
        } else {
            let _ = self.scheduler.clear_continuation();
        }
    }

    pub fn try_acquire_action_run(&mut self, run_id: RunId) -> Result<QueueClaim, EngineError> {
        let claim = self
            .scheduler
            .claim(QueueOwner::Manual {
                run_id: run_id.clone(),
            })
            .map_err(|error| EngineError::InvalidState(error.to_string()))?;
        self.queue_claim = Some(claim.clone());
        self.action_run = Some(PersistedActionRun {
            run_id,
            actions: Vec::new(),
            local_buy_stop: None,
            facility_dispatch: None,
            outcome: None,
        });
        Ok(claim)
    }

    /// Reserve this exact manual run before checkpointing its single send.
    pub fn begin_facility_dispatch(&mut self, claim: &QueueClaim) -> bool {
        let Some(run) = self.action_run.as_mut() else {
            return false;
        };
        if self.queue_claim.as_ref() != Some(claim)
            || run.outcome.is_some()
            || run.facility_dispatch != Some(FacilityDispatch::Pending)
        {
            return false;
        }
        run.facility_dispatch = Some(FacilityDispatch::Started);
        true
    }

    pub fn submit_action_batch(
        &mut self,
        claim: &QueueClaim,
        actions: Vec<ActionEnvelope>,
    ) -> Result<(), EngineError> {
        if actions.is_empty() {
            return Err(EngineError::InvalidState(
                "action batch must not be empty".into(),
            ));
        }
        let run = self
            .action_run
            .as_mut()
            .ok_or_else(|| EngineError::InvalidState("manual action run is missing".into()))?;
        if !run.actions.is_empty() {
            return Err(EngineError::InvalidState(
                "action batch was already submitted".into(),
            ));
        }
        self.scheduler
            .append(claim, actions.clone())
            .map_err(|error| EngineError::InvalidState(error.to_string()))?;
        if actions.len() == 1
            && matches!(actions[0].action, prayer_actions::Action::FacilityJobAdd(_))
        {
            run.facility_dispatch = Some(FacilityDispatch::Pending);
        }
        run.actions = actions;
        Ok(())
    }

    /// Retain a finished batch in the caller's history when changing producers.
    pub fn terminal_action_run(&self) -> Option<&PersistedActionRun> {
        self.action_run.as_ref().filter(|run| run.outcome.is_some())
    }

    pub fn action_run(&self, run_id: &RunId) -> Option<PersistedActionRun> {
        self.action_run
            .as_ref()
            .filter(|run| &run.run_id == run_id)
            .cloned()
    }

    /// Return the terminal outcome of the active typed-action run, if any.
    pub fn action_run_outcome(&self) -> Option<&ActionBatchOutcome> {
        self.action_run
            .as_ref()
            .and_then(|run| run.outcome.as_ref())
    }

    /// Whether a typed-action run still owns executable scheduler work.
    pub fn has_unfinished_action_run(&self) -> bool {
        self.action_run
            .as_ref()
            .is_some_and(|run| run.outcome.is_none())
    }

    pub fn cancel_action_run(
        &mut self,
        run_id: &RunId,
        reason: String,
    ) -> Result<PersistedActionRun, EngineError> {
        let run = self
            .action_run
            .as_mut()
            .filter(|run| &run.run_id == run_id)
            .ok_or_else(|| EngineError::InvalidState("action run not found".into()))?;
        if run.outcome.is_none() {
            run.outcome = Some(ActionBatchOutcome::Cancelled {
                reason: reason.clone(),
            });
            if let Some(claim) = self.queue_claim.take() {
                self.scheduler
                    .cancel(&claim, reason)
                    .map_err(|error| EngineError::InvalidState(error.to_string()))?;
            }
        }
        Ok(run.clone())
    }

    pub fn fail_unsubmitted_buy(
        &mut self,
        id: &RunId,
        index: usize,
        reason: crate::execution::LocalBuyStop,
        message: String,
    ) -> Result<(), EngineError> {
        let run = self
            .action_run
            .as_mut()
            .filter(|run| {
                &run.run_id == id
                    && run.outcome.is_none()
                    && run
                        .actions
                        .get(index)
                        .is_some_and(|step| matches!(step.action, prayer_actions::Action::Buy(_)))
            })
            .ok_or_else(|| EngineError::InvalidState("buy step changed".into()))?;
        run.local_buy_stop = Some(reason);
        run.outcome = Some(ActionBatchOutcome::Failed {
            action_index: index,
            message,
        });
        self.clear("action batch failed");
        Ok(())
    }

    pub fn fail_action_run(
        &mut self,
        message: String,
    ) -> Result<Option<PersistedActionRun>, EngineError> {
        let Some(run) = self.action_run.as_mut() else {
            return Ok(None);
        };
        if run.outcome.is_none() {
            let action_index = self
                .scheduler
                .completed()
                .iter()
                .filter(|completed| {
                    matches!(completed.outcome, prayer_actions::ActionOutcome::Succeeded)
                })
                .count();
            run.outcome = Some(ActionBatchOutcome::Failed {
                action_index,
                message,
            });
            self.clear("action batch failed");
        }
        Ok(self.action_run.clone())
    }

    /// Install a proven final storage receipt without re-running the planner.
    /// Only the exact final normal action can close the batch this way.
    pub fn reconcile_final_transfer(
        &mut self,
        id: &RunId,
        action: &prayer_actions::ActionEnvelope,
    ) -> Result<bool, EngineError> {
        if !matches!(
            action.action,
            prayer_actions::Action::Transfer(_) | prayer_actions::Action::TransferAt { .. }
        ) {
            return Ok(false);
        }
        self.reconcile_final_receipt(id, action)
    }

    /// Complete only a proven final transfer or a standalone shipment.
    pub fn reconcile_final_receipt(
        &mut self,
        id: &RunId,
        action: &prayer_actions::ActionEnvelope,
    ) -> Result<bool, EngineError> {
        let Some(run) = self
            .action_run
            .as_mut()
            .filter(|r| &r.run_id == id && r.actions.last() == Some(action))
        else {
            return Ok(false);
        };
        if !matches!(
            action.action,
            prayer_actions::Action::Transfer(_) | prayer_actions::Action::TransferAt { .. }
        ) && !(action.action.is_shipment() && run.actions.len() == 1)
        {
            return Ok(false);
        }
        if run.outcome.is_none() {
            let lane = self.scheduler.snapshot();
            if !lane.pending.is_empty()
                || lane.running.as_ref().map(|r| &r.envelope) != Some(action)
            {
                return Ok(false);
            }
            self.scheduler
                .complete(prayer_actions::ActionOutcome::Succeeded)
                .map_err(|err| EngineError::InvalidState(err.to_string()))?;
            if let Some(claim) = self.queue_claim.take() {
                self.scheduler
                    .release(&claim)
                    .map_err(|err| EngineError::InvalidState(err.to_string()))?;
            }
        } else if !matches!(run.outcome, Some(ActionBatchOutcome::Failed { .. })) {
            return Ok(false);
        }
        run.outcome = Some(ActionBatchOutcome::Succeeded);
        Ok(true)
    }

    /// Stop all runtime execution and leave the scheduler immediately reusable.
    pub fn halt(&mut self, reason: &str) {
        self.is_halted = false;
        self.scheduler.halt(reason);
        self.queue_claim = None;
        self.events.push(RuntimeEvent::Halted(reason.to_string()));
    }

    /// Cancel all work and leave the runtime idle and immediately reusable.
    pub fn clear(&mut self, reason: &str) {
        self.halt(reason);
    }

    /// Typed scheduler state for API and persistence projections.
    pub fn scheduler_snapshot(&self) -> prayer_scheduler::SchedulerSnapshot {
        self.scheduler.snapshot()
    }

    pub fn normal_lane_claim(&self) -> Option<QueueClaim> {
        self.scheduler.snapshot().claim
    }

    pub fn producer_snapshot(&self) -> ProducerSnapshot {
        if let Some(action_run) = &self.action_run {
            ProducerSnapshot::Manual {
                run_id: action_run.run_id.clone(),
            }
        } else {
            ProducerSnapshot::Idle
        }
    }

    /// Authoritative combined execution projection for every external surface.
    pub fn execution_snapshot(&self) -> crate::execution::ExecutionSnapshot {
        crate::execution::ExecutionSnapshot {
            scheduler: self.scheduler_snapshot(),
            producer: self.producer_snapshot(),
            active_continuation: self
                .active_command_state()
                .and_then(|state| serde_json::to_value(state).ok()),
        }
    }

    /// Drain emitted runtime events.
    pub fn drain_events(&mut self) -> Vec<RuntimeEvent> {
        std::mem::take(&mut self.events)
    }

    fn push_memory(&mut self, memory: ActionMemory) {
        if self.memory.len() >= MAX_MEMORY {
            let _ = self.memory.pop_front();
        }
        self.memory.push_back(memory);
    }
}

/// Command-handler trait for single-turn operations.
pub trait SingleTurnCommandHandler: Send + Sync {
    /// Command name.
    fn name(&self) -> &str;
    /// Execute command.
    fn execute(
        &self,
        command: &ResolvedAction,
        state: ExecutionReadContext<'_>,
    ) -> Result<EngineExecutionResult, EngineError>;
}

/// Command-handler trait for multi-turn operations.
pub trait MultiTurnCommandHandler: Send + Sync {
    /// Command name.
    fn name(&self) -> &str;
    /// Start command.
    fn start(
        &self,
        command: &ResolvedAction,
        state: ExecutionReadContext<'_>,
    ) -> Result<(bool, EngineExecutionResult), EngineError>;
    /// Continue command.
    fn continue_run(
        &self,
        state: ExecutionReadContext<'_>,
    ) -> Result<(bool, EngineExecutionResult), EngineError>;
}
