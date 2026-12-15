//! Narrow operations used by HTTP administration and planning adapters.
//!
//! This handle deliberately exposes operations, not the runtime service itself.

use std::collections::HashMap;
use std::sync::Arc;

use prayer_runtime::economy::EconomyReadState;
use prayer_state::{CatalogData, PassengerState};

use crate::*;

#[derive(Clone)]
pub struct PrayerAdministration {
    pub(crate) service: Arc<RuntimeService>,
}

#[cfg(feature = "test-support")]
impl Default for PrayerAdministration {
    fn default() -> Self {
        Self {
            service: Arc::new(RuntimeService::default()),
        }
    }
}

impl PrayerAdministration {
    pub fn validate_journals(&self) -> std::io::Result<()> {
        self.service.validate_journals()
    }

    pub async fn economy_read_snapshot(
        &self,
        selector: impl Into<BotSelector>,
    ) -> Result<Option<EconomyReadState>, SdkError> {
        let id = self
            .service
            .session_for_bot_selector(selector.into().as_str())
            .await?;
        self.service.economy_read_snapshot(id).await
    }

    pub async fn craft_planning_snapshot(
        &self,
        selector: impl Into<BotSelector>,
    ) -> Result<
        Option<(
            Arc<CatalogData>,
            HashMap<String, HashMap<String, i64>>,
            Arc<HashMap<String, i64>>,
        )>,
        SdkError,
    > {
        let id = self
            .service
            .session_for_bot_selector(selector.into().as_str())
            .await?;
        self.service.craft_planning_snapshot(id).await
    }

    pub fn arbitrage_passenger_boards(
        &self,
        state: &EconomyReadState,
        include_origin_jump: bool,
    ) -> Vec<PassengerState> {
        self.service
            .arbitrage_passenger_boards(state, include_origin_jump)
    }

    pub fn economy_market_ask_candidates(
        &self,
        state: &EconomyReadState,
        item: &str,
        max_price: i64,
    ) -> Vec<(String, i64, i64, Option<String>)> {
        self.service
            .economy_market_ask_candidates(state, item, max_price)
    }

    pub fn economy_personal_storage_quantity_at(
        &self,
        state: &EconomyReadState,
        location: &str,
        item: &str,
    ) -> i64 {
        self.service
            .economy_personal_storage_quantity_at(state, location, item)
    }
}
