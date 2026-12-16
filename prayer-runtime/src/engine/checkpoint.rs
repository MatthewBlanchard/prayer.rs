const MAX_MEMORY: usize = 32;

/// Immutable runtime snapshot for UI/status display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub is_halted: bool,
    pub is_finished: bool,
    pub active_command: Option<ActiveCommandState>,
    pub memory: Vec<ActionMemory>,
}

impl RuntimeEngine {
    pub fn execution_checkpoint(&self) -> Result<PersistedExecutionRun, EngineError> {
        let scheduler = self.scheduler.checkpoint();
        let active_continuation = self.active_command_state().map(|state| {
            serde_json::to_value(state)
                .map(|state| ContinuationEnvelope { schema_version: 1, executor: "prayer-runtime".into(), state })
                .map_err(|e| EngineError::InvalidState(e.to_string()))
        }).transpose()?;
        let producer = match &self.action_run {
            Some(run) => PersistedProducer::Manual(ManualRunCheckpoint {
                schema_version: 1, run_id: run.run_id.clone(), claim: self.queue_claim.clone(),
            }),
            None => PersistedProducer::Idle,
        };
        Ok(PersistedExecutionRun {
            schema_version: EXECUTION_RUN_SCHEMA_VERSION,
            scheduler, producer, active_continuation, action_run: self.action_run.clone(),
        })
    }

    pub fn restore_execution_checkpoint(&mut self, run: PersistedExecutionRun) -> Result<(), EngineError> {
        if run.schema_version != EXECUTION_RUN_SCHEMA_VERSION {
            return Err(EngineError::InvalidState(format!(
                "execution checkpoint schema {} is incompatible with runtime schema {}",
                run.schema_version, EXECUTION_RUN_SCHEMA_VERSION
            )));
        }
        let scheduler = prayer_scheduler::Scheduler::from_checkpoint(run.scheduler.clone())
            .map_err(|e| EngineError::InvalidState(e.to_string()))?;
        match run.producer {
            PersistedProducer::Manual(producer) => {
                if producer.schema_version != 1 {
                    return Err(EngineError::InvalidState(format!("unsupported manual producer schema version {}", producer.schema_version)));
                }
                if run.scheduler.claim != producer.claim || run.action_run.as_ref().map(|r| &r.run_id) != Some(&producer.run_id) {
                    return Err(EngineError::InvalidState("scheduler, producer, and action run do not match".into()));
                }
                self.scheduler = scheduler;
                self.queue_claim = producer.claim;
                self.action_run = run.action_run;
                if let Some(cont) = run.active_continuation {
                    if cont.executor != "prayer-runtime" {
                        return Err(EngineError::InvalidState(format!("unsupported continuation executor {}", cont.executor)));
                    }
                    let state: ActiveCommandState = serde_json::from_value(cont.state)
                        .map_err(|e| EngineError::InvalidState(e.to_string()))?;
                    self.set_active_command_state(Some(state));
                }
                if let Some(action) = self.action_run.as_ref().filter(|a| a.outcome.is_none()) {
                    if action.facility_dispatch != Some(FacilityDispatch::Pending)
                        && action.actions.iter().any(|a| matches!(a.action, prayer_actions::Action::FacilityJobAdd(_)))
                    {
                        self.fail_action_run("Unconfirmed facility enqueue: check the queue before resubmitting".into())?;
                    } else if action.actions.is_empty() {
                        self.fail_action_run("Action submission interrupted before scheduling".into())?;
                    }
                }
                Ok(())
            }
            PersistedProducer::Idle => {
                self.scheduler = scheduler;
                self.queue_claim = None;
                self.action_run = None;
                self.is_halted = false;
                Ok(())
            }
            PersistedProducer::Controller(_) => Err(EngineError::InvalidState("controller producer is not enabled in this runtime".into())),
        }
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        RuntimeSnapshot {
            is_halted: self.is_halted,
            is_finished: !self.has_unfinished_action_run(),
            active_command: self.active_command_state(),
            memory: self.memory.iter().cloned().collect(),
        }
    }
}
