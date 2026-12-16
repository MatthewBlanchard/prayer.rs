//! Prayer runtime engine.

use std::collections::VecDeque;

use crate::execution::{ActionBatchOutcome, FacilityDispatch, PersistedActionRun};
use crate::read_context::{ExecutionReadContext, ExecutionRuntimeState};
use prayer_actions::{ActionEnvelope, ResolvedAction, RunId};
use crate::scheduler::{QueueClaim, QueueOwner, Scheduler};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::state::{
    ActiveCommissionInfo, AgentSightingData, BotState, CatalogData, FactionGarageInfo,
    FactionGarageShipObservation, GalaxyData, GlobalPriceAggregates, MarketData, MarketOrder,
    MissionData, PoiInfoData, PoiResourceData, SalvageData, ShipState, SpaceLootInfo,
    StationMarketData,
};

include!("evaluation.rs");
