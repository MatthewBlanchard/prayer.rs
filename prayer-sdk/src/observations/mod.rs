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

/// Query parameters for [`BotHandle::game_action_log_query`].
///
/// Pass either `since_id` (recommended for incremental polling: returns entries
/// with greater IDs in ascending order plus `next_since_id`) or `page`
/// (newest-first pagination). When both are `None`, defaults to `page = 1`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionLogQuery {
    pub page: Option<i64>,
    pub since_id: Option<i64>,
    pub page_size: Option<i64>,
    pub event_type: Option<String>,
    pub category: Option<String>,
    pub faction_id: Option<String>,
}

fn action_log_params(
    query: ActionLogQuery,
) -> Result<sm::SpacemoltSocialGetActionLogParams, SdkError> {
    let (page, since_id) = match (query.page, query.since_id) {
        (None, None) => (Some(1), None),
        (Some(p), None) if p >= 1 => (Some(p), None),
        (None, Some(c)) if c >= 1 => (None, Some(c)),
        (Some(_), Some(_)) => {
            return Err(SdkError::BadRequest(
                "page and since_id are mutually exclusive".into(),
            ));
        }
        (Some(_), None) => {
            return Err(SdkError::BadRequest("page must be positive".into()));
        }
        (None, Some(_)) => {
            return Err(SdkError::BadRequest("since_id must be positive".into()));
        }
    };
    let page_size = query.page_size.unwrap_or(100);
    if !(1..=100).contains(&page_size) {
        return Err(SdkError::BadRequest(
            "page_size must be between 1 and 100".into(),
        ));
    }
    Ok(sm::SpacemoltSocialGetActionLogParams {
        page,
        page_size: Some(page_size),
        event_type: query.event_type,
        category: query.category,
        faction_id: query.faction_id,
        since_id,
    })
}

impl BotHandle {
    pub async fn game_action_log(
        &self,
        page: i64,
        event_type: Option<String>,
    ) -> Result<Value, SdkError> {
        self.game_action_log_query(ActionLogQuery {
            page: Some(page),
            event_type,
            ..Default::default()
        })
        .await
    }

    pub async fn game_action_log_since(
        &self,
        since_id: i64,
        event_type: Option<String>,
    ) -> Result<Value, SdkError> {
        self.game_action_log_query(ActionLogQuery {
            since_id: Some(since_id),
            event_type,
            ..Default::default()
        })
        .await
    }

    pub async fn game_action_log_query(
        &self,
        query: ActionLogQuery,
    ) -> Result<Value, SdkError> {
        let params = action_log_params(query)?;
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .get_action_log(Some(params))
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

#[cfg(test)]
mod action_log_tests {
    use super::*;

    #[test]
    fn action_log_params_supports_page_and_since_id() {
        let default_params = action_log_params(ActionLogQuery::default()).unwrap();
        assert_eq!(json!(default_params), json!({"page": 1, "page_size": 100}));

        let page_params = action_log_params(ActionLogQuery {
            page: Some(2),
            event_type: Some("trading.exchange_fill".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            json!(page_params),
            json!({"page": 2, "page_size": 100, "event_type": "trading.exchange_fill"})
        );

        let since_params = action_log_params(ActionLogQuery {
            since_id: Some(42),
            page_size: Some(50),
            event_type: Some("trading.gift_received".into()),
            category: Some("trading".into()),
            faction_id: Some("faction-1".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            json!(since_params),
            json!({
                "since_id": 42,
                "page_size": 50,
                "event_type": "trading.gift_received",
                "category": "trading",
                "faction_id": "faction-1"
            })
        );
    }

    #[test]
    fn action_log_params_rejects_invalid_bounds_and_conflicts() {
        for invalid in [
            ActionLogQuery {
                page: Some(0),
                ..Default::default()
            },
            ActionLogQuery {
                since_id: Some(0),
                ..Default::default()
            },
            ActionLogQuery {
                since_id: Some(-1),
                ..Default::default()
            },
            ActionLogQuery {
                page: Some(1),
                since_id: Some(10),
                ..Default::default()
            },
            ActionLogQuery {
                page: Some(1),
                page_size: Some(0),
                ..Default::default()
            },
            ActionLogQuery {
                page: Some(1),
                page_size: Some(101),
                ..Default::default()
            },
        ] {
            assert!(
                matches!(action_log_params(invalid), Err(SdkError::BadRequest(_))),
                "expected BadRequest"
            );
        }
    }
}
