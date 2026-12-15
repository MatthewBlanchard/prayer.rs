//! Prayer runtime engine and checkpoint model.

use std::collections::VecDeque;

use crate::execution::{
    ActionBatchOutcome, FacilityDispatch, ManualRunCheckpoint, PersistedActionRun,
    PersistedExecutionRun, PersistedProducer, ProducerSnapshot, EXECUTION_RUN_SCHEMA_VERSION,
};
use crate::read_context::{ExecutionReadContext, ExecutionRuntimeState};
use prayer_actions::{ActionEnvelope, ContinuationEnvelope, ResolvedAction, RunId};
use prayer_scheduler::{QueueClaim, QueueOwner, Scheduler};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::state::{
    ActiveCommissionInfo, AgentSightingData, BotState, CatalogData, FactionGarageInfo,
    FactionGarageShipObservation, GalaxyData, GlobalPriceAggregates, MarketData, MarketOrder,
    MissionData, PoiInfoData, PoiResourceData, SalvageData, ShipState, SpaceLootInfo,
    StationMarketData,
};

// Keep the historical `engine::*` API while locating implementation details
// beside the responsibility that owns them.
include!("checkpoint.rs");
include!("evaluation.rs");
