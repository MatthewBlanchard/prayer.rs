use crate::{BotHandle, SdkError};
use serde_json::{json, Value};
use spacemolt_lib_rs::commands as sm;

fn reject() -> SdkError {
    SdkError::BadRequest("Sealed freight operation or terms invalid".into())
}

impl BotHandle {
    pub async fn freight_read(&self, op: &str, key: &str) -> Result<Value, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let cmd = account.commands().spacemolt_shipping();
        match op {
            "galaxy" => {
                let page = key.parse::<i64>().map_err(|_| reject())?;
                if !(1..=10).contains(&page) {
                    return Err(reject());
                }
                let data = cmd
                    .list_all(Some(sm::SpacemoltShippingListAllParams {
                        filter_origin: None,
                        eligible_as: Some("player".into()),
                        include_ineligible: Some(true),
                        page: Some(page),
                        per_page: Some(50),
                        sort: Some("reward".into()),
                        filter_destination: None,
                        filter_service_level: None,
                        filter_shipper: None,
                    }))
                    .await?
                    .into_typed()?;
                Ok(json!(data))
            }
            "board" => {
                let page = key.parse::<i64>().map_err(|_| reject())?;
                if !(1..=10).contains(&page) {
                    return Err(reject());
                }
                let data = cmd
                    .list(Some(sm::SpacemoltShippingListParams {
                        eligible_as: Some("player".into()),
                        include_ineligible: Some(false),
                        page: Some(page),
                        per_page: Some(50),
                        sort: Some("reward".into()),
                        filter_destination: None,
                        filter_service_level: None,
                        filter_shipper: None,
                    }))
                    .await?
                    .into_typed()?;
                Ok(json!(data))
            }
            "active" => Ok(json!(cmd.active().await?.into_typed()?)),
            "contract" => Ok(json!(
                cmd.get(Some(sm::SpacemoltShippingGetParams {
                    shipment_id: Some(key.into()),
                    package_id: None
                }))
                .await?
                .into_typed()?
                .contract
            )),
            _ => Err(reject()),
        }
    }
}
