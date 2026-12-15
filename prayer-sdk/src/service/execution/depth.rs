use super::*;
use prayer_runtime::execution::LocalBuyStop;
use spacemolt_lib_rs::schema::MarketDepthResponse;

fn invalid() -> OperationFailure {
    OperationFailure::Policy("Immediate buy requires a complete current station book".into())
}

fn scoped_book(
    book: MarketDepthResponse,
    base: &str,
    item: &str,
    cap: Option<i64>,
) -> Result<Result<MarketData, LocalBuyStop>, OperationFailure> {
    if book.action != "view_market"
        || book.base_id != base
        || book.incremental == Some(true)
        || book.current_tick < 0
        || book.items.len() > 1
    {
        return Err(invalid());
    }
    let Some(row) = book.items.into_iter().next() else {
        return Ok(Err(LocalBuyStop::EmptyBook));
    };
    if row.item_id != item
        || (row.sell_quantity > 0 && row.sell_orders.as_ref().is_none_or(Vec::is_empty))
    {
        return Err(invalid());
    }
    let mut asks = row.sell_orders.unwrap_or_default();
    if asks.is_empty() && row.buy_orders.as_ref().is_none_or(Vec::is_empty) && row.buy_quantity == 0
    {
        return Ok(Err(LocalBuyStop::EmptyBook));
    }
    for level in &mut asks {
        let own = level.my_quantity.unwrap_or(0);
        if level.price_each <= 0 || level.quantity <= 0 || !(0..=level.quantity).contains(&own) {
            return Err(invalid());
        }
        level.quantity -= own;
    }
    let limit = CommandPlanner::immediate_limit(cap, &asks);
    asks.retain(|l| l.quantity > 0 && limit.is_some_and(|price| l.price_each <= price));
    if asks.is_empty() {
        return Ok(Err(LocalBuyStop::NoMatchingAsk));
    }
    asks.iter()
        .try_fold(0i64, |total, l| total.checked_add(l.quantity))
        .ok_or_else(invalid)?;
    let mut market = MarketData::default();
    market.sell_orders.insert(item.into(), asks);
    Ok(Ok(market))
}

impl RuntimeService {
    pub(super) async fn buy_depth(
        &self,
        id: Uuid,
        state: &StepReadState,
        item: &str,
        cap: Option<i64>,
    ) -> Result<Result<MarketData, LocalBuyStop>, OperationFailure> {
        let location = &state.bot.location;
        let base = location.docked_at.as_deref().ok_or_else(invalid)?;
        let bot = state.bot.player.id.as_deref().ok_or_else(invalid)?;
        let session = self.get_session(id).await.map_err(|_| invalid())?;
        let (account, _permit) = {
            let s = session.lock().await;
            let account = s.spacemolt_account.clone().ok_or_else(invalid)?;
            let permit = s
                .market_read_lock
                .clone()
                .try_lock_owned()
                .map_err(|_| invalid())?;
            (account, permit)
        };
        let (player, version) = account.authenticated_player().ok_or_else(invalid)?;
        if player.id.as_deref() != Some(bot) {
            return Err(invalid());
        }
        let result = account.local_depth_once(version, item.into()).await?;
        let book = result.into_typed().map_err(|_| invalid())?;
        let s = session.lock().await;
        if !s
            .spacemolt_account
            .as_ref()
            .is_some_and(|live| live.same_handle(&account))
            || s.actor.observed.location.docked_at != location.docked_at
            || s.actor.observed.location.poi_id != location.poi_id
            || s.actor.observed.location.in_transit == Some(true)
            || account.authenticated_player().map(|a| a.1) != Some(version)
        {
            return Err(invalid());
        }
        scoped_book(book, base, item, cap)
    }
}

// A confirmed crossing refusal may reach a later order after cancellation.
// Never use the first quote for that later submission.
pub(super) fn trim_remaining(
    order: &mut Value,
    item: &str,
    market: &MarketData,
) -> Result<(), OperationFailure> {
    let price = order["price_each"].as_i64().ok_or_else(invalid)?;
    let requested = order["quantity"].as_i64().ok_or_else(invalid)?;
    let available = market
        .sell_orders
        .get(item)
        .ok_or_else(invalid)?
        .iter()
        .filter(|row| row.price_each <= price)
        .try_fold(0i64, |n, row| n.checked_add(row.quantity))
        .ok_or_else(invalid)?;
    if order["item_id"] != item || requested <= 0 || available <= 0 {
        return Err(invalid());
    }
    order["quantity"] = requested.min(available).into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stale_or_foreign_depth_is_not_an_empty_book() {
        for (base, incremental, tick) in
            [("wrong", false, 1), ("base", true, 1), ("base", false, -1)]
        {
            let book = serde_json::from_value(json!({
                "action":"view_market","base":"Example","base_id":base,"current_tick":tick,
                "incremental":incremental,"items":[]
            }))
            .unwrap();
            assert!(scoped_book(book, "base", "sample", Some(5)).is_err());
        }
    }

    #[test]
    fn crossing_rechecks_remaining_depth_without_raising_the_cap() {
        let mut market = MarketData::default();
        market.sell_orders.insert(
            "sample".into(),
            vec![
                serde_json::from_value(json!({"price_each":4,"quantity":2})).unwrap(),
                serde_json::from_value(json!({"price_each":6,"quantity":9})).unwrap(),
            ],
        );
        let mut order =
            json!({"item_id":"sample","price_each":5,"quantity":7,"deliver_to":"storage"});
        trim_remaining(&mut order, "sample", &market).unwrap();
        assert_eq!(
            order,
            json!({"item_id":"sample","price_each":5,"quantity":2,"deliver_to":"storage"})
        );
        market.sell_orders.get_mut("sample").unwrap().remove(0);
        assert!(trim_remaining(&mut order, "sample", &market).is_err());
    }
}
