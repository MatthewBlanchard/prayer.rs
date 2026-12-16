//! Pure, claimable per-session action scheduler.

use prayer_actions::{ActionEnvelope, ActionOutcome, RunId, ACTION_SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use thiserror::Error;

pub const SCHEDULER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "owner_type", rename_all = "snake_case")]
pub enum QueueOwner {
    Manual { run_id: RunId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueClaim {
    pub owner: QueueOwner,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningAction {
    pub envelope: ActionEnvelope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedAction {
    pub envelope: ActionEnvelope,
    pub outcome: ActionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerSnapshot {
    pub schema_version: u32,
    pub generation: u64,
    pub claim: Option<QueueClaim>,
    pub running: Option<RunningAction>,
    pub pending: Vec<ActionEnvelope>,
    pub halted: bool,
    pub halt_reason: Option<String>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SchedulerError {
    #[error("unsupported queued action schema version {0}; expected {ACTION_SCHEMA_VERSION}")]
    InvalidActionSchema(u32),
    #[error("the requested lane is already claimed")]
    AlreadyClaimed,
    #[error("claim generation is stale or the caller is not the owner")]
    StaleClaim,
    #[error("scheduler is halted")]
    Halted,
    #[error("the requested lane has no running action")]
    NothingRunning,
    #[error("the requested lane already has a running action")]
    AlreadyRunning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scheduler {
    schema_version: u32,
    generation: u64,
    claim: Option<QueueClaim>,
    pending: VecDeque<ActionEnvelope>,
    running: Option<RunningAction>,
    completed: Vec<CompletedAction>,
    halted: bool,
    halt_reason: Option<String>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            schema_version: SCHEDULER_SCHEMA_VERSION,
            generation: 0,
            claim: None,
            pending: VecDeque::new(),
            running: None,
            completed: Vec::new(),
            halted: false,
            halt_reason: None,
        }
    }
}

impl Scheduler {
    pub fn new() -> Self { Self::default() }

    pub fn claim(&mut self, owner: QueueOwner) -> Result<QueueClaim, SchedulerError> {
        if self.claim.is_some() { return Err(SchedulerError::AlreadyClaimed); }
        self.halted = false;
        self.halt_reason = None;
        self.generation += 1;
        let claim = QueueClaim { owner, generation: self.generation };
        self.claim = Some(claim.clone());
        Ok(claim)
    }

    pub fn append(&mut self, claim: &QueueClaim, actions: Vec<ActionEnvelope>) -> Result<(), SchedulerError> {
        self.ensure_claim(claim)?;
        if self.halted { return Err(SchedulerError::Halted); }
        for action in &actions {
            if action.schema_version != ACTION_SCHEMA_VERSION {
                return Err(SchedulerError::InvalidActionSchema(action.schema_version));
            }
        }
        self.pending.extend(actions);
        Ok(())
    }

    pub fn start_next(&mut self) -> Result<Option<ActionEnvelope>, SchedulerError> {
        if self.halted { return Err(SchedulerError::Halted); }
        if self.running.is_some() { return Err(SchedulerError::AlreadyRunning); }
        let Some(envelope) = self.pending.pop_front() else { return Ok(None); };
        self.running = Some(RunningAction { envelope: envelope.clone() });
        Ok(Some(envelope))
    }

    pub fn complete(&mut self, outcome: ActionOutcome) -> Result<CompletedAction, SchedulerError> {
        let running = self.running.take().ok_or(SchedulerError::NothingRunning)?;
        let completed = CompletedAction { envelope: running.envelope, outcome };
        self.completed.push(completed.clone());
        Ok(completed)
    }

    pub fn release(&mut self, claim: &QueueClaim) -> Result<(), SchedulerError> {
        self.ensure_claim(claim)?;
        self.claim = None;
        Ok(())
    }

    pub fn cancel(&mut self, claim: &QueueClaim, reason: impl Into<String>) -> Result<(), SchedulerError> {
        self.ensure_claim(claim)?;
        let reason = reason.into();
        self.pending.clear();
        if let Some(running) = self.running.take() {
            self.completed.push(CompletedAction { envelope: running.envelope, outcome: ActionOutcome::Cancelled { reason } });
        }
        self.claim = None;
        Ok(())
    }

    pub fn halt(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        self.pending.clear();
        if let Some(running) = self.running.take() {
            self.completed.push(CompletedAction { envelope: running.envelope, outcome: ActionOutcome::Cancelled { reason: reason.clone() } });
        }
        self.claim = None;
        self.halted = false;
        self.halt_reason = None;
    }

    pub fn snapshot(&self) -> SchedulerSnapshot {
        SchedulerSnapshot {
            schema_version: self.schema_version,
            generation: self.generation,
            claim: self.claim.clone(),
            running: self.running.clone(),
            pending: self.pending.iter().cloned().collect(),
            halted: self.halted,
            halt_reason: self.halt_reason.clone(),
        }
    }

    pub fn completed(&self) -> &[CompletedAction] { &self.completed }

    fn ensure_claim(&self, claim: &QueueClaim) -> Result<(), SchedulerError> {
        (self.claim.as_ref() == Some(claim)).then_some(()).ok_or(SchedulerError::StaleClaim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prayer_actions::{Action, ActionOrigin};

    fn manual(id: &str) -> QueueOwner { QueueOwner::Manual { run_id: id.into() } }
    fn env(id: &str, action: Action, run: &str) -> ActionEnvelope {
        ActionEnvelope::new(id, action, ActionOrigin::Manual { run_id: run.into() })
    }

    #[test]
    fn ownership_is_exclusive_and_generation_fenced() {
        let mut s = Scheduler::new();
        let claim = s.claim(manual("run-1")).expect("claim");
        assert_eq!(s.claim(manual("run-2")), Err(SchedulerError::AlreadyClaimed));
        s.release(&claim).expect("release");
        assert_eq!(s.append(&claim, vec![env("a1", Action::Dock, "run-1")]), Err(SchedulerError::StaleClaim));
    }

    #[test]
    fn halt_clears_pending_and_releases_claim() {
        let mut s = Scheduler::new();
        let claim = s.claim(manual("run-1")).expect("claim");
        s.append(&claim, vec![env("a1", Action::Dock, "run-1"), env("a2", Action::Undock, "run-1")]).expect("append");
        s.start_next().expect("start");
        s.halt("operator stop");
        let snap = s.snapshot();
        assert!(snap.claim.is_none() && snap.running.is_none() && snap.pending.is_empty());
        assert_eq!(s.completed().len(), 1);
    }
}
