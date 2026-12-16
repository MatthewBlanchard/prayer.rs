//! Pure, claimable per-session action scheduler.

use prayer_actions::{
    ActionEnvelope, ActionOutcome, ContinuationEnvelope, RunId, ACTION_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use thiserror::Error;

pub const SCHEDULER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "owner_type", rename_all = "snake_case")]
pub enum QueueOwner {
    Controller { run_id: RunId, kind: String },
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
    pub continuation: Option<ContinuationEnvelope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedAction {
    pub envelope: ActionEnvelope,
    pub outcome: ActionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SchedulerEvent {
    Claimed { claim: QueueClaim },
    Appended { generation: u64, count: usize },
    Started { action: ActionEnvelope },
    Continued,
    Completed { completed: CompletedAction },
    Halted { reason: String },
    Cancelled { generation: u64, reason: String },
    Released { generation: u64 },
    Drained,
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
    #[error("unsupported scheduler checkpoint schema version {0}")]
    InvalidCheckpointSchema(u32),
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
    #[error("expected scheduler generation does not match")]
    GenerationMismatch,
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
    events: Vec<SchedulerEvent>,
}

/// Intentional durable scheduler representation. Transient events are not
/// checkpointed and internal queue containers are kept out of the wire format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerCheckpoint {
    pub schema_version: u32,
    pub generation: u64,
    pub claim: Option<QueueClaim>,
    pub pending: Vec<ActionEnvelope>,
    pub running: Option<RunningAction>,
    pub completed: Vec<CompletedAction>,
    pub halted: bool,
    pub halt_reason: Option<String>,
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
            events: Vec::new(),
        }
    }
}

impl Scheduler {
    pub fn new() -> Self { Self::default() }

    pub fn checkpoint(&self) -> SchedulerCheckpoint {
        SchedulerCheckpoint {
            schema_version: self.schema_version,
            generation: self.generation,
            claim: self.claim.clone(),
            pending: self.pending.iter().cloned().collect(),
            running: self.running.clone(),
            completed: self.completed.clone(),
            halted: self.halted,
            halt_reason: self.halt_reason.clone(),
        }
    }

    pub fn from_checkpoint(cp: SchedulerCheckpoint) -> Result<Self, SchedulerError> {
        if cp.schema_version != SCHEDULER_SCHEMA_VERSION {
            return Err(SchedulerError::InvalidCheckpointSchema(cp.schema_version));
        }
        let bad = cp.pending.iter()
            .chain(cp.running.iter().map(|r| &r.envelope))
            .chain(cp.completed.iter().map(|c| &c.envelope))
            .find_map(|e| (e.schema_version != ACTION_SCHEMA_VERSION).then_some(e.schema_version));
        if let Some(version) = bad {
            return Err(SchedulerError::InvalidActionSchema(version));
        }
        Ok(Self {
            schema_version: cp.schema_version,
            generation: cp.generation,
            claim: cp.claim,
            pending: cp.pending.into(),
            running: cp.running,
            completed: cp.completed,
            // Halt is a terminal clear operation, not a persisted scheduler mode.
            halted: false,
            halt_reason: None,
            events: Vec::new(),
        })
    }

    pub fn claim(&mut self, owner: QueueOwner) -> Result<QueueClaim, SchedulerError> {
        if self.halted { return Err(SchedulerError::Halted); }
        if self.claim.is_some() { return Err(SchedulerError::AlreadyClaimed); }
        self.generation = self.generation.saturating_add(1);
        let claim = QueueClaim { owner, generation: self.generation };
        self.claim = Some(claim.clone());
        self.events.push(SchedulerEvent::Claimed { claim: claim.clone() });
        Ok(claim)
    }

    /// Acquire an unowned scheduler only if its generation is still the one observed.
    pub fn reclaim(&mut self, expected_generation: u64, owner: QueueOwner) -> Result<QueueClaim, SchedulerError> {
        if self.generation != expected_generation {
            return Err(SchedulerError::GenerationMismatch);
        }
        self.claim(owner)
    }

    pub fn append(
        &mut self,
        claim: &QueueClaim,
        actions: impl IntoIterator<Item = ActionEnvelope>,
    ) -> Result<(), SchedulerError> {
        self.authorize(claim)?;
        let before = self.pending.len();
        self.pending.extend(actions);
        self.events.push(SchedulerEvent::Appended {
            generation: claim.generation,
            count: self.pending.len() - before,
        });
        Ok(())
    }

    pub fn start_next(&mut self) -> Result<Option<ActionEnvelope>, SchedulerError> {
        if self.halted { return Err(SchedulerError::Halted); }
        if self.running.is_some() { return Err(SchedulerError::AlreadyRunning); }
        let Some(envelope) = self.pending.pop_front() else {
            self.events.push(SchedulerEvent::Drained);
            return Ok(None);
        };
        self.running = Some(RunningAction { envelope: envelope.clone(), continuation: None });
        self.events.push(SchedulerEvent::Started { action: envelope.clone() });
        Ok(Some(envelope))
    }

    pub fn set_continuation(&mut self, continuation: ContinuationEnvelope) -> Result<(), SchedulerError> {
        self.running.as_mut().ok_or(SchedulerError::NothingRunning)?.continuation = Some(continuation);
        self.events.push(SchedulerEvent::Continued);
        Ok(())
    }

    pub fn clear_continuation(&mut self) -> Result<(), SchedulerError> {
        self.running.as_mut().ok_or(SchedulerError::NothingRunning)?.continuation = None;
        Ok(())
    }

    pub fn complete(&mut self, outcome: ActionOutcome) -> Result<CompletedAction, SchedulerError> {
        let running = self.running.take().ok_or(SchedulerError::NothingRunning)?;
        let completed = CompletedAction { envelope: running.envelope, outcome };
        self.completed.push(completed.clone());
        self.events.push(SchedulerEvent::Completed { completed: completed.clone() });
        Ok(completed)
    }

    pub fn release(&mut self, claim: &QueueClaim) -> Result<(), SchedulerError> {
        self.authorize(claim)?;
        self.invalidate();
        self.events.push(SchedulerEvent::Released { generation: self.generation });
        Ok(())
    }

    pub fn cancel(&mut self, claim: &QueueClaim, reason: impl Into<String>) -> Result<(), SchedulerError> {
        self.authorize(claim)?;
        let reason = reason.into();
        self.clear_active(&reason);
        self.events.push(SchedulerEvent::Cancelled { generation: self.generation, reason });
        Ok(())
    }

    pub fn halt(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        self.halted = false;
        self.halt_reason = None;
        self.clear_active(&reason);
        self.events.push(SchedulerEvent::Halted { reason });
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
    pub fn take_events(&mut self) -> Vec<SchedulerEvent> { std::mem::take(&mut self.events) }

    fn clear_active(&mut self, reason: &str) {
        self.pending.clear();
        if let Some(running) = self.running.take() {
            self.completed.push(CompletedAction {
                envelope: running.envelope,
                outcome: ActionOutcome::Cancelled { reason: reason.to_owned() },
            });
        }
        self.invalidate();
    }

    fn authorize(&self, claim: &QueueClaim) -> Result<(), SchedulerError> {
        if self.halted { return Err(SchedulerError::Halted); }
        if self.claim.as_ref() == Some(claim) { Ok(()) } else { Err(SchedulerError::StaleClaim) }
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.claim = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prayer_actions::{Action, ActionOrigin};

    fn manual(id: &str) -> QueueOwner { QueueOwner::Manual { run_id: id.into() } }
    fn action(id: &str) -> ActionEnvelope {
        ActionEnvelope::new(id, Action::Wait { ticks: 1 }, ActionOrigin::Manual { run_id: "test".into() })
    }
    fn claimed(id: &str) -> (Scheduler, QueueClaim) {
        let mut s = Scheduler::new();
        let c = s.claim(manual(id)).expect("claim");
        (s, c)
    }

    #[test]
    fn stale_writer_is_rejected_after_release() {
        let (mut s, claim) = claimed("one");
        s.release(&claim).expect("release");
        assert_eq!(s.append(&claim, [action("late")]), Err(SchedulerError::StaleClaim));
    }

    #[test]
    fn continuation_survives_serialization() {
        let (mut s, claim) = claimed("one");
        s.append(&claim, [action("go")]).expect("append");
        s.start_next().expect("start");
        s.set_continuation(ContinuationEnvelope {
            schema_version: 1,
            executor: "go".into(),
            state: serde_json::json!({"hop": 2}),
        }).expect("continuation");
        let restored: Scheduler = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(restored.snapshot(), s.snapshot());
    }

    #[test]
    fn restore_rejects_incompatible_action_schema_before_mutation() {
        let (mut s, claim) = claimed("request-1");
        s.append(&claim, [action("old-action")]).expect("append");
        let mut cp = s.checkpoint();
        cp.pending[0].schema_version = 1;
        assert!(matches!(Scheduler::from_checkpoint(cp), Err(SchedulerError::InvalidActionSchema(1))));
    }

    #[test]
    fn drained_does_not_release_the_producer() {
        let (mut s, claim) = claimed("one");
        assert_eq!(s.start_next().expect("drained"), None);
        assert_eq!(s.snapshot().claim, Some(claim));
    }

    #[test]
    fn reclaim_is_compare_and_swap() {
        let (mut s, first) = claimed("one");
        s.release(&first).expect("release");
        let gen = s.snapshot().generation;
        assert_eq!(s.reclaim(gen - 1, manual("stale")), Err(SchedulerError::GenerationMismatch));
        assert!(s.reclaim(gen, manual("next")).expect("reclaim").generation > gen);
    }

    #[test]
    fn halt_clears_running_and_pending_actions() {
        let (mut s, claim) = claimed("one");
        s.append(&claim, [action("normal"), action("pending")]).expect("append");
        s.start_next().expect("start normal");
        s.halt("stop everything");
        let snap = s.snapshot();
        assert!(snap.claim.is_none() && snap.running.is_none() && snap.pending.is_empty());
        assert!(!snap.halted && snap.halt_reason.is_none());
        assert_eq!(s.completed().len(), 1);
        assert!(matches!(&s.completed()[0].outcome, ActionOutcome::Cancelled { reason } if reason == "stop everything"));
    }
}
