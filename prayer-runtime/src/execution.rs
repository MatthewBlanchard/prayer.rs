//! Action run execution state and outcomes.

use prayer_actions::RunId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalBuyStop { EmptyBook, NoMatchingAsk }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedActionRun {
    pub run_id: RunId,
    pub actions: Vec<prayer_actions::ActionEnvelope>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub local_buy_stop: Option<LocalBuyStop>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub facility_dispatch: Option<FacilityDispatch>,
    pub outcome: Option<ActionBatchOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacilityDispatch { Pending, Started }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionBatchOutcome {
    Queued { receipt: Box<spacemolt_lib_rs::schema::CraftJobResponse> },
    Succeeded,
    Failed { action_index: usize, message: String },
    Cancelled { reason: String },
    Halted { reason: String },
}
