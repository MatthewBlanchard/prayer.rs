//! Typed, non-mutating observations for embedded hosts. These calls always
//! use the selected account; no upstream connection is exposed to a plugin.
pub mod acquisition;
pub mod facility_reads;
pub mod missions;
mod passenger_board;
mod personal_order;
mod sealed_shipping;

use crate::{BotHandle, SdkError};
use serde_json::{json, Value};
use spacemolt_lib_rs::commands as sm;

impl BotHandle {
    pub async fn game_action_log(
        &self,
        page: i64,
        event_type: Option<String>,
    ) -> Result<Value, SdkError> {
        if page < 1 {
            return Err(SdkError::BadRequest("page must be positive".into()));
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .get_action_log(Some(sm::SpacemoltSocialGetActionLogParams {
                page: Some(page),
                page_size: Some(100),
                event_type,
                category: None,
                faction_id: None,
                since_id: None,
            }))
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn tax_estimate(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt()
            .get_tax_estimate()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn nearby(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt()
            .get_nearby()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn wrecks(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_salvage()
            .wrecks()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn salvage_policies(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_salvage()
            .policies()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn salvage_quote(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_salvage()
            .quote()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn ship_list(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_ship()
            .list_ships()
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn ship_listings(
        &self,
        page: i64,
        max_price: Option<i64>,
    ) -> Result<Value, SdkError> {
        if page < 1 || max_price.is_some_and(|v| v < 0) {
            return Err(SdkError::BadRequest("invalid listing bounds".into()));
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_ship()
            .browse_ships(Some(sm::SpacemoltShipBrowseShipsParams {
                all_stations: Some(true),
                can_fly: Some(true),
                base_id: None,
                class_id: None,
                page: Some(page),
                page_size: Some(100),
                max_price,
            }))
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
    pub async fn current_faction(&self) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_faction()
            .info(Some(sm::SpacemoltFactionInfoParams {
                id: None,
                limit: Some(100),
                offset: None,
            }))
            .await?
            .into_typed()?;
        Ok(json!(result))
    }
}
