//! Buy, sell, and order-cancellation planning.

use super::*;

struct BuyOptions {
    cap: Option<i64>,
    resting: bool,
    destination: Option<&'static str>,
}

impl BuyOptions {
    fn parse(req: &prayer_actions::BuyRequest) -> Result<Self, OperationFailure> {
        let cap = match req.max_price {
            None => None,
            Some(0) => return Err(OperationFailure::InvalidIntent("invalid buy options".into())),
            Some(v) => Some(i64::try_from(v).map_err(|_| OperationFailure::InvalidIntent("invalid buy options".into()))?),
        };
        let destination = match req.deliver_to.as_deref() {
            None => None,
            Some("cargo") => Some("cargo"),
            Some("storage") => Some("storage"),
            Some(_) => return Err(OperationFailure::InvalidIntent("invalid buy options".into())),
        };
        Ok(Self { cap, resting: req.place_order, destination })
    }

    fn call(&self, item_id: &str, quantity: i64, price_each: i64) -> RuntimeOperation {
        let mut payload = serde_json::json!({ "item_id": item_id, "quantity": quantity, "price_each": price_each });
        if let Some(dest) = self.destination { payload["deliver_to"] = Value::String(dest.into()); }
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_market/create_buy_order".into(), payload: Some(payload) }
    }
}

impl CommandPlanner {
    /// Choose the price before counting volume. Unpriced buys cross only the
    /// best ask, including other levels tied at that price.
    pub fn immediate_limit(cap: Option<i64>, asks: &[prayer_state::MarketOrder]) -> Option<i64> {
        cap.or_else(|| asks.iter().filter(|a| a.quantity > 0 && a.price_each > 0).map(|a| a.price_each).min())
    }

    /// Explicit resting orders do not depend on currently crossing offers.
    pub fn immediate_buy(&self) -> Result<Option<(&str, Option<i64>)>, OperationFailure> {
        let Action::Buy(req) = &self.command else { return Ok(None); };
        let options = BuyOptions::parse(req)?;
        Ok((!options.resting).then_some((req.item.0.as_str(), options.cap)))
    }

    fn buy_options(&self) -> Result<BuyOptions, OperationFailure> {
        let Action::Buy(req) = &self.command else {
            return Err(OperationFailure::InvalidIntent("expected buy action".into()));
        };
        BuyOptions::parse(req)
    }

    pub(super) fn start_buy(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        if let Some(op) = self.ensure_docked_step(state, true) { return Ok(op); }
        let Action::Buy(req) = &self.command else {
            return Err(OperationFailure::InvalidIntent("expected buy action".into()));
        };
        let item_id = req.item.0.clone();
        let requested = i64::try_from(req.quantity).unwrap_or(i64::MAX).max(1);
        let options = BuyOptions::parse(req)?;
        if options.resting {
            let price_each = options.cap.ok_or_else(|| {
                OperationFailure::InvalidIntent("buy order mode requires a max price".into())
            })?.max(1);
            let quantity = requested.max(1);
            self.phase = Phase::AwaitBuyOrder { item_id: item_id.clone(), quantity, price_each };
            return Ok(options.call(&item_id, quantity, price_each));
        }
        let sell_orders = state.market.sell_orders.get(item_id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        let buy_orders = state.market.buy_orders.get(item_id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        if sell_orders.is_empty() && buy_orders.is_empty() {
            return Ok(complete(completed_with_message(format!("No market data for {item_id}."))));
        }
        let Some(price_each) = Self::immediate_limit(options.cap, sell_orders) else {
            return Ok(complete(completed_with_message(format!("No {item_id} sell orders."))));
        };
        let available = sell_orders.iter()
            .filter(|o| o.price_each > 0 && o.price_each <= price_each)
            .fold(0i64, |n, o| n.saturating_add(o.quantity.max(0)));
        if available == 0 {
            return Ok(complete(completed_with_message(format!("No {item_id} sell orders at or below {price_each}/unit."))));
        }
        let quantity = requested.min(available).max(1);
        self.phase = Phase::AwaitBuyOrder { item_id: item_id.clone(), quantity, price_each };
        Ok(options.call(&item_id, quantity, price_each))
    }

    pub(super) fn continue_buy_order(
        &mut self, state: &PlanningState, item_id: String, quantity: i64, price_each: i64, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let value = match buy_order_outcome(last)? {
            BuyOrderOutcome::Placed(v) => return Ok(complete(completed_with_api_message(&v))),
            BuyOrderOutcome::Crossing(v) => v,
        };
        let mut conflicting = extract_crossing_order_ids(&value);
        if conflicting.is_empty() {
            conflicting = state.own_sell_orders.iter()
                .filter(|o| o.item_id == item_id && o.price_each <= price_each && !o.order_id.trim().is_empty())
                .map(|o| o.order_id.clone()).collect();
        }
        if conflicting.is_empty() {
            self.phase = Phase::AwaitFinalCall;
            return Ok(self.buy_options()?.call(&item_id, quantity, price_each));
        }
        Ok(self.issue_crossing_cancel(conflicting, 0, item_id, quantity, price_each))
    }

    pub(super) fn issue_crossing_cancel(
        &mut self, order_ids: Vec<String>, idx: usize, item_id: String, quantity: i64, price_each: i64,
    ) -> RuntimeOperation {
        let payload = serde_json::json!({ "order_id": order_ids[idx] });
        self.phase = Phase::CancelThenRetryBuy { order_ids, issued_idx: idx, item_id, quantity, price_each };
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_market/cancel_order".into(), payload: Some(payload) }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_cancel_then_retry_buy(
        &mut self, order_ids: Vec<String>, issued_idx: usize, item_id: String, quantity: i64, price_each: i64, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        require_success(last)?;
        if issued_idx + 1 < order_ids.len() {
            return Ok(self.issue_crossing_cancel(order_ids, issued_idx + 1, item_id, quantity, price_each));
        }
        self.phase = Phase::AwaitCrossingBuyRefresh { item_id, quantity, price_each };
        Ok(RuntimeOperation::RefreshState)
    }

    pub(super) fn continue_crossing_buy_refresh(
        &mut self, state: &PlanningState, item_id: String, quantity: i64, price_each: i64, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        require_success(last)?;
        let options = self.buy_options()?;
        if options.destination == Some("storage") {
            self.phase = Phase::AwaitFinalCall;
            return Ok(options.call(&item_id, quantity, price_each));
        }
        let fittable = cargo_fittable_units(state, &item_id, (state.cargo_capacity - state.cargo_used).max(0));
        let storage_avail = state.storage_at_current_location().and_then(|s| s.get(&item_id)).copied().unwrap_or(0).max(0);
        let withdraw_qty = quantity.min(storage_avail).min(fittable).max(0);
        if withdraw_qty > 0 {
            self.phase = Phase::AwaitCrossingBuyWithdraw {
                item_id: item_id.clone(), remaining_quantity: quantity - withdraw_qty,
                price_each, withdrawn_quantity: withdraw_qty,
            };
            return Ok(RuntimeOperation::SpaceMoltAction {
                action: "spacemolt_storage/withdraw".into(),
                payload: Some(serde_json::json!({ "target": "self", "item_id": item_id, "quantity": withdraw_qty })),
            });
        }
        self.phase = Phase::AwaitFinalCall;
        Ok(options.call(&item_id, quantity, price_each))
    }

    pub(super) fn continue_crossing_buy_withdraw(
        &mut self, item_id: String, remaining_quantity: i64, price_each: i64, withdrawn_quantity: i64, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let value = require_success(last)?;
        if has_error_payload(&value) {
            return Ok(complete(completed_with_message(format!(
                "Storage withdrawal failed after canceling crossing sell order: {}",
                extract_result_message(&value).unwrap_or_else(|| "unknown upstream error".into())
            ))));
        }
        if remaining_quantity <= 0 {
            let msg = extract_result_message(&value)
                .unwrap_or_else(|| format!("Withdrew {withdrawn_quantity} {item_id} from canceled sell order."));
            return Ok(complete(completed_with_message(msg)));
        }
        self.phase = Phase::AwaitFinalCall;
        Ok(self.buy_options()?.call(&item_id, remaining_quantity, price_each))
    }

    pub(super) fn start_sell(&mut self, state: &PlanningState) -> Result<RuntimeOperation, OperationFailure> {
        if let Some(op) = self.ensure_docked_step(state, true) { return Ok(op); }
        let Action::Sell(req) = &self.command else {
            return Err(OperationFailure::InvalidIntent("expected sell action".into()));
        };
        let item = req.item.as_ref().map(|i| i.0.as_str());
        let max_qty = req.quantity.and_then(|v| i64::try_from(v).ok()).filter(|&v| v > 0);
        let min_price = req.min_price.and_then(|v| i64::try_from(v).ok()).filter(|&v| v > 0);
        if req.place_order {
            let price_each = min_price.ok_or_else(|| {
                OperationFailure::InvalidIntent("sell order mode requires a min price".into())
            })?.max(1);
            let targets: Vec<_> = sell_order_targets(state, item).into_iter()
                .filter_map(|(id, raw)| {
                    let qty = max_qty.map_or(raw, |c| raw.min(c));
                    (qty > 0).then_some((id, qty, price_each))
                }).collect();
            return Ok(if targets.is_empty() {
                complete(completed_with_message("No sellable cargo or storage."))
            } else {
                self.issue_sell(targets, 0)
            });
        }
        let targets: Vec<_> = sell_targets(state, item).into_iter().filter_map(|(id, raw)| {
            let qty = max_qty.map_or(raw, |c| raw.min(c));
            if qty <= 0 { return None; }
            let buy_orders = state.market.buy_orders.get(id.as_str());
            if let Some(floor) = min_price {
                let depth: i64 = buy_orders.into_iter().flatten()
                    .filter(|o| o.price_each >= floor).map(|o| o.quantity.max(0)).sum();
                return (depth > 0).then_some((id, qty.min(depth), floor.max(1)));
            }
            let highest_buy = buy_orders.into_iter().flatten().map(|o| o.price_each).max();
            let lowest_sell = state.market.sell_orders.get(id.as_str()).into_iter().flatten().map(|o| o.price_each).min();
            Some((id, qty, highest_buy.or(lowest_sell)?.max(1)))
        }).collect();
        if targets.is_empty() {
            let msg = min_price.map_or_else(
                || "No sellable cargo or storage.".into(),
                |floor| format!("No cargo with buy orders at or above {floor}/unit."),
            );
            return Ok(complete(completed_with_message(msg)));
        }
        Ok(self.issue_sell(targets, 0))
    }

    pub(super) fn issue_sell(&mut self, targets: Vec<(String, i64, i64)>, idx: usize) -> RuntimeOperation {
        let (item_id, quantity, price_each) = &targets[idx];
        let payload = serde_json::json!({ "item_id": item_id, "quantity": quantity, "price_each": price_each });
        self.phase = Phase::SellLoop { targets, issued_idx: idx };
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_market/create_sell_order".into(), payload: Some(payload) }
    }

    pub(super) fn continue_sell(
        &mut self, mut targets: Vec<(String, i64, i64)>, issued_idx: usize, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let value = match last {
            Some(ApiOutcome::Failure(err)) if err.server_code() == Some("insufficient_items") => {
                if let Some(avail) = err.upstream_message().and_then(available_quantity_from_insufficient_items)
                    .filter(|&q| q > 0 && q < targets[issued_idx].1)
                {
                    targets[issued_idx].1 = avail;
                    return Ok(self.issue_sell(targets, issued_idx));
                }
                return Err(err);
            }
            other => require_success(other)?,
        };
        if issued_idx + 1 < targets.len() {
            return Ok(self.issue_sell(targets, issued_idx + 1));
        }
        let sold = targets.len();
        Ok(complete(completed_with_message(
            extract_result_message(&value).unwrap_or_else(|| format!("Finished selling cargo/storage ({sold} item types).")),
        )))
    }

    pub(super) fn start_cancel_orders(&mut self, state: &PlanningState, side: OrderSide, item_id: &str) -> Result<RuntimeOperation, OperationFailure> {
        if let Some(op) = self.ensure_docked_step(state, true) { return Ok(op); }
        let orders = match side {
            OrderSide::Buy => state.own_buy_orders.as_ref(),
            OrderSide::Sell => state.own_sell_orders.as_ref(),
        };
        let item_id = item_id.to_string();
        let order_ids: Vec<String> = orders.iter()
            .filter(|o| o.item_id == item_id && !o.order_id.trim().is_empty())
            .map(|o| o.order_id.clone()).collect();
        if order_ids.is_empty() {
            return Ok(complete(completed_with_message(format!("No open orders for {item_id}."))));
        }
        Ok(self.issue_order_cancel(order_ids, 0, item_id, 0, Vec::new()))
    }

    pub(super) fn issue_order_cancel(
        &mut self, order_ids: Vec<String>, idx: usize, item_id: String, canceled: usize, errors: Vec<String>,
    ) -> RuntimeOperation {
        let payload = serde_json::json!({ "order_id": order_ids[idx] });
        self.phase = Phase::CancelOrdersLoop { order_ids, issued_idx: idx, item_id, canceled, errors };
        RuntimeOperation::SpaceMoltAction { action: "spacemolt_market/cancel_order".into(), payload: Some(payload) }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_cancel_orders(
        &mut self, order_ids: Vec<String>, issued_idx: usize, item_id: String,
        mut canceled: usize, mut errors: Vec<String>, last: Option<ApiOutcome>,
    ) -> Result<RuntimeOperation, OperationFailure> {
        let value = require_success(last)?;
        if has_error_payload(&value) {
            if let Some(msg) = extract_result_message(&value) { errors.push(msg); }
        } else {
            canceled += 1;
        }
        if issued_idx + 1 < order_ids.len() {
            return Ok(self.issue_order_cancel(order_ids, issued_idx + 1, item_id, canceled, errors));
        }
        let mut msg = format!("Canceled {canceled}/{} order(s) for {item_id}.", order_ids.len());
        if !errors.is_empty() { msg.push_str(" Errors: "); msg.push_str(&errors.join(" | ")); }
        Ok(complete(completed_with_message(msg)))
    }
}
