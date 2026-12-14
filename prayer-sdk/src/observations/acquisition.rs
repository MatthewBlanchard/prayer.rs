//! Read procurement costs from the docked pilot's market and production services.
use crate::{BotHandle, SdkError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use spacemolt_lib_rs::commands as sm;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AcquisitionQuoteRequest {
    Buy {
        item: String,
        quantity: i64,
    },
    Craft {
        recipe: String,
        quantity: i64,
        facility: Option<String>,
    },
    Ship {
        class: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AcquisitionQuote {
    pub credits: i64,
    pub tax_bps: Option<i64>,
    pub available: bool,
    pub ticks: Option<i64>,
}
impl BotHandle {
    pub async fn acquisition_quote(
        &self,
        req: AcquisitionQuoteRequest,
    ) -> Result<AcquisitionQuote, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let commands = account.commands();
        let bad = |e: serde_json::Error| SdkError::Command(e.to_string());
        let (credits, tax_bps, available, ticks) = match req {
            AcquisitionQuoteRequest::Buy { item, quantity } => {
                let q = commands
                    .spacemolt_market()
                    .estimate_purchase(sm::SpacemoltMarketEstimatePurchaseParams {
                        item_id: item,
                        quantity,
                    })
                    .await?
                    .into_typed()
                    .map_err(bad)?;
                (
                    q.total_cost,
                    Some(q.sales_tax_rate_bps),
                    q.unfilled == 0,
                    None,
                )
            }
            AcquisitionQuoteRequest::Craft {
                recipe,
                quantity,
                facility,
            } => {
                let q = commands
                    .spacemolt()
                    .craft(Some(sm::SpacemoltCraftParams {
                        id: Some(recipe),
                        quantity: Some(quantity),
                        preset: facility.is_none().then(|| "workshop".into()),
                        facility_id: facility,
                        source: Some("storage".into()),
                        deliver_to: Some("storage".into()),
                        dry_run: Some(true),
                        count: None,
                        items: None,
                        job_id: None,
                        job_ids: None,
                        jobs: None,
                        label: None,
                        output_package_label: None,
                        package_id: None,
                        package_ids: None,
                        target: None,
                    }))
                    .await?;
                let Some(sm::CraftCommandResponse::CraftQuoteResponse(q)) = q.details else {
                    return Err(SdkError::BadRequest("craft quote unavailable".into()));
                };
                (
                    q.credits_total,
                    None,
                    q.have_credits && q.have_inputs && q.have_capacity != Some(false),
                    Some((q.effective_time_per_run * q.runs as f64).ceil() as i64),
                )
            }
            AcquisitionQuoteRequest::Ship { class } => {
                let q = commands
                    .spacemolt_ship()
                    .commission_quote(sm::SpacemoltShipCommissionQuoteParams {
                        id: class,
                        bare_hull: None,
                        source_missing_materials: None,
                    })
                    .await?
                    .into_typed()
                    .map_err(bad)?;
                (
                    q.provide_materials_total,
                    None,
                    q.can_commission && q.faction_funded_only != Some(true),
                    q.build_time,
                )
            }
        };
        Ok(AcquisitionQuote {
            credits,
            tax_bps,
            available,
            ticks,
        })
    }
}
