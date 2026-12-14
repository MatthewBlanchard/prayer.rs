use crate::{BotHandle, SdkError};
use serde_json::{json, Value};
use spacemolt_lib_rs::commands as sm;

fn request(
    station: &str,
    item: &str,
    side: &str,
    page: i64,
) -> sm::SpacemoltMarketViewOrdersParams {
    sm::SpacemoltMarketViewOrdersParams {
        station_id: Some(station.into()),
        item_id: Some(item.into()),
        scope: Some("personal".into()),
        order_type: Some(side.into()),
        page: Some(page),
        page_size: Some(50),
        sort_by: Some("oldest".into()),
        search: None,
    }
}
impl BotHandle {
    pub async fn personal_order(
        &self,
        station: &str,
        item: &str,
        side: &str,
        order: &str,
    ) -> Result<Value, SdkError> {
        if !matches!(side, "sell" | "buy")
            || [station, item, order]
                .iter()
                .any(|s| s.is_empty() || s.len() > 128)
        {
            return Err(SdkError::BadRequest("Invalid personal order lookup".into()));
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let mut seen = std::collections::HashSet::new();
        let mut found = None;
        let mut total = None;
        for page in 1..=20 {
            let result = account
                .commands()
                .spacemolt_market()
                .view_orders(Some(request(station, item, side, page)))
                .await?
                .into_typed()?;
            if result.scope != "personal"
                || result.page != page
                || total
                    .replace(result.total)
                    .is_some_and(|n| n != result.total)
            {
                break;
            }
            for row in result.orders {
                if !seen.insert(row.order_id.clone())
                    || row.faction_order == Some(true)
                    || row.item_id != item
                    || row.order_type != side
                {
                    return Err(SdkError::Command("Conflicting personal order page".into()));
                }
                if row.order_id == order {
                    found = Some(row)
                }
            }
            if !result.has_more {
                if result.total != seen.len() as i64 {
                    break;
                }
                return Ok(json!({"station":station,"scope":"personal","order":found,"id":order}));
            }
        }
        Err(SdkError::Command("Incomplete personal order page".into()))
    }
}
#[test]
fn personal_order_exact_scope() {
    let p = request("base", "item", "sell", 2);
    assert_eq!(
        json!(p),
        json!({"scope":"personal","station_id":"base","item_id":"item","order_type":"sell","page":2,"page_size":50,"sort_by":"oldest"})
    );
}
