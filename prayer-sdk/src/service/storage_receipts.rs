//! Native action results group deposits and withdrawals under "storage".
//! Bind that envelope to the original dispatch before trusting any delta.
use super::persistence::{load_runtime_sessions, Dispatch, SessionStore};
use prayer_actions::{Action, TransferEndpoint as Endpoint, TransferSubject};
use serde_json::{json, Value};
use spacemolt_lib_rs::protocol::RawFrame;
use spacemolt_lib_rs::schema::{SendGiftResponse, V2GameStateLocation};

impl SessionStore {
    // A gift takes a player ID but returns a username. Never use a session
    // label as a substitute. Cold restoration can precede account login.
    fn recipient_matches(&self, target: &str, name: &str) -> Option<()> {
        if target.len() != 32
            || !target.bytes().all(|b| b.is_ascii_hexdigit())
            || name.trim().is_empty()
        {
            return None;
        }
        let records = load_runtime_sessions(&self.session_state_path).ok()?;
        let mut candidates = records.iter().filter(|row| {
            row.bot_id.as_deref() == Some(target)
                || row
                    .spacemolt_account_selector
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
        });
        let row = candidates.next()?;
        if candidates.next().is_some()
            || row.bot_id.as_deref() != Some(target)
            || row.spacemolt_account_selector.as_deref() != Some(name)
        {
            return None;
        }
        let handle = self.sessions.read().get(&row.id).cloned();
        if let Some(handle) = handle {
            // The dispatch owner is already locked. Never wait on another lane.
            let session = handle.try_lock().ok()?;
            if session.bot_id.as_ref()?.to_string() != target
                || session.spacemolt_account_selector.as_deref() != Some(name)
            {
                return None;
            }
            if let Some(account) = &session.spacemolt_account {
                let player = account.state().player().ok()??;
                if player.id.as_deref() != Some(target) || player.username.as_deref() != Some(name)
                {
                    return None;
                }
            }
        }
        Some(())
    }

    fn credit_receipt(&self, effect: &Dispatch, command: &str, result: &Value) -> Option<bool> {
        let Action::Transfer(intent) = &effect.action.action else {
            return None;
        };
        let TransferSubject::Credits { quantity } = intent.subject else {
            return None;
        };
        let details = result.get("details")?;
        let player = result.get("player")?;
        let actor = effect.player_id.as_deref()?;
        let balance = player["credits"].as_u64()?;
        if quantity == 0
            || player["id"] != actor
            || result.as_object()?.len() != 4
            || !effect.valid_delta(result)
        {
            return None;
        }
        let args = effect.arguments.as_ref()?;
        let action = match (command, &intent.from, &intent.to) {
            ("deposit", Endpoint::Cargo, Endpoint::Player(target)) => {
                let name = details["recipient"].as_str()?;
                if target == actor
                    || *args
                        != json!({"source":"cargo","target":target,"item_id":"credits","quantity":quantity})
                    || *details
                        != json!({"action":"send_gift","recipient":name,"base_id":effect.base_id.as_deref()?,
                       "credits_sent":quantity,"wallet_remaining":balance})
                {
                    return None;
                }
                let _: SendGiftResponse = serde_json::from_value(details.clone()).ok()?;
                self.recipient_matches(target, name)?;
                return Some(true);
            }
            ("deposit", Endpoint::Cargo, Endpoint::Faction)
                if *args
                    == json!({"source":"cargo","target":"faction","item_id":"credits","quantity":quantity}) =>
            {
                "faction_deposit_credits"
            }
            ("withdraw", Endpoint::Faction, Endpoint::Cargo)
                if *args == json!({"target":"faction","item_id":"credits","quantity":quantity}) =>
            {
                "faction_withdraw_credits"
            }
            _ => return None,
        };
        if player["faction_id"].as_str()?.trim().is_empty()
            || *details
                != json!({"action":action,"amount":quantity,"player_credits":balance,
                "faction_credits":details["faction_credits"].as_u64()?})
        {
            return None;
        }
        effect.typed_transfer(command, details)
    }

    pub(super) fn native_storage_receipt(
        &self,
        effect: &Dispatch,
        actor: Option<&crate::BotId>,
        frame: &RawFrame,
    ) -> Option<bool> {
        let payload = frame.payload.as_ref()?;
        if effect.interrupt
            || frame.kind != "action_result"
            || payload["command"] != "storage"
            || payload.as_object()?.len() != 3
            || payload["tick"].as_u64().is_none()
            || frame.request_id.as_deref()? != effect.request_id.to_string()
        {
            return None;
        }
        // Validate the pinned destination before checking the underlying
        // transfer. Keep the original action in the scheduler and archive.
        let mut plain;
        let effect = if let Action::TransferAt { poi, transfer } = &effect.action.action {
            if poi.trim().is_empty() || payload["result"]["location"]["poi_id"] != *poi {
                return None;
            }
            plain = effect.clone();
            plain.action.action = Action::Transfer(transfer.clone());
            &plain
        } else {
            effect
        };
        let Action::Transfer(intent) = &effect.action.action else {
            return None;
        };
        let actor = actor?.to_string();
        let base = effect.base_id.as_deref()?;
        if actor.is_empty() || effect.player_id.as_deref()? != actor || base.is_empty() {
            return None;
        }
        let result = payload.get("result")?;
        let details = result.get("details")?;
        validate_location(result.get("location")?, base)?;
        let cargo = result.get("cargo")?.as_array()?;
        let volume = known_volume(cargo)?;
        let args = effect.arguments.as_ref()?;
        let command = match effect.operation.as_str() {
            "spacemolt_storage/deposit" => "deposit",
            "spacemolt_storage/withdraw" => "withdraw",
            _ => return None,
        };
        let (item, quantity) = match &intent.subject {
            TransferSubject::Credits { .. } => return self.credit_receipt(effect, command, result),
            TransferSubject::Item {
                id,
                quantity: Some(n),
            } => (&id.0, *n),
            TransferSubject::Items { items } if items.len() == 1 => {
                (&items[0].id.0, items[0].quantity)
            }
            _ => return None,
        };
        if quantity == 0
            || item.trim().is_empty()
            || item == "credits"
            || details["item_id"] != *item
            || details["quantity"] != quantity
        {
            return None;
        }

        if let (Endpoint::Storage, Endpoint::Player(target)) = (&intent.from, &intent.to) {
            let name = details["recipient"].as_str()?;
            let mut expected = json!({"action":"send_gift", "recipient":name, "base_id":base,
                "source":"storage", "item_id":item, "quantity":quantity});
            if let Some(left) = details.get("storage_remaining") {
                expected["storage_remaining"] = json!(left.as_u64()?);
            }
            if command != "deposit"
                || *target == actor
                || *args
                    != json!({"source":"storage","target":target,"item_id":item,"quantity":quantity})
                || *details != expected
                || result.as_object()?.len() != 4
                || result["player"]["id"] != actor
                || result["player"]["credits"].as_u64().is_none()
                || !effect.valid_delta(result)
            {
                return None;
            }
            let _: SendGiftResponse = serde_json::from_value(details.clone()).ok()?;
            self.recipient_matches(target, name)?;
            return Some(true);
        }

        let endpoint = match (command, &intent.from, &intent.to) {
            ("deposit", Endpoint::Cargo, to) => to,
            ("withdraw", from @ (Endpoint::Storage | Endpoint::Faction), Endpoint::Cargo) => from,
            _ => return None,
        };
        let ship = effect.ship_id.as_deref()?;
        if ship.is_empty() || result["ship"]["id"] != ship || !valid_ship_delta(effect, result) {
            return None;
        }
        let used = result["ship"]["cargo_used"].as_u64()?;
        let space = result["ship"]["cargo_capacity"]
            .as_u64()?
            .checked_sub(used)?;
        if volume > used {
            return None;
        }
        let mut matching = cargo.iter().filter(|c| c["item_id"] == *item);
        let remaining = match matching.next() {
            Some(stack) => stack["quantity"].as_u64()?,
            None => 0,
        };
        if matching.next().is_some() {
            return None;
        }
        if let Endpoint::Player(name) = endpoint {
            if name.trim().is_empty()
                || matches!(name.as_str(), "self" | "faction")
                || *args
                    != json!({"source":"cargo","target":name,"item_id":item,"quantity":quantity})
                || result.as_object()?.len() != 5
                || result["player"]["id"] != actor
                || *details
                    != json!({"action":"send_gift","recipient":name,"base_id":base,
                    "item_id":item,"quantity":quantity})
                || remaining != 0
            {
                return None;
            }
            let _: SendGiftResponse = serde_json::from_value(details.clone()).ok()?;
            return Some(true);
        }
        let target = match endpoint {
            Endpoint::Storage => "self",
            Endpoint::Faction => "faction",
            _ => return None,
        };
        let mut sent = json!({"target":target,"item_id":item,"quantity":quantity});
        if command == "deposit" {
            sent["source"] = json!("cargo");
        }
        if *args != sent
            || result.as_object()?.len() != 4
            || details.as_object()?.len() != 6
            || details["cargo_space"] != space
            || effect.typed_transfer(command, details) != Some(true)
        {
            return None;
        }
        if command == "deposit" {
            (details["storage_total"].as_u64()? >= quantity
                && details["cargo_remaining"] == remaining)
                .then_some(true)
        } else {
            (remaining >= quantity
                && details["cargo_total"] == remaining
                && details["storage_remaining"].as_u64().is_some())
            .then_some(true)
        }
    }
}

fn known_volume(cargo: &[Value]) -> Option<u64> {
    // The server can omit sizes. Count every reported stack without assuming
    // that quantities are units of space or that missing sizes are one.
    cargo.iter().try_fold(0_u64, |total, stack| {
        let count = stack["quantity"].as_u64()?;
        if stack["item_id"].as_str()?.trim().is_empty() || count == 0 {
            return None;
        }
        match stack.get("size") {
            Some(size) => total.checked_add(count.checked_mul(size.as_u64()?)?),
            None => Some(total),
        }
    })
}

fn validate_location(location: &Value, base: &str) -> Option<()> {
    let typed: V2GameStateLocation = serde_json::from_value(location.clone()).ok()?;
    if typed.docked_at.as_deref()? != base || typed.in_transit == Some(true) {
        return None;
    }
    // Generated vectors skip serialization when empty.
    let mut canonical = serde_json::to_value(typed).ok()?;
    for field in [
        "connections",
        "resources",
        "nearby_players",
        "nearby_pirates",
        "nearby_prizes",
        "nearby_empire_npcs",
        "nearby_leviathans",
        "nearby_repeaters",
    ] {
        if canonical.get(field).is_none() && location[field].as_array().is_some_and(Vec::is_empty) {
            canonical[field] = json!([]);
        }
    }
    (canonical == *location).then_some(())
}

fn valid_ship_delta(effect: &Dispatch, result: &Value) -> bool {
    let mut delta = result.clone();
    for key in ["crew_efficiency", "operational_speed"] {
        if let Some(value) = delta["ship"].get_mut(key) {
            if let Some(n) = value.as_u64().filter(|n| *n <= 1 << 53) {
                *value = json!(n as f64);
            }
        }
    }
    effect.valid_delta(&delta)
}

// A delayed first receipt can prove one transfer after the scheduler has
// already discarded the rest of a failed batch. Preserve the batch failure.
// Never turn an interrupted, cancelled or still active batch into a success.
pub(super) fn stopped_transfer_prefix(
    session: &super::sessions::SessionHandle,
    effect: &Dispatch,
    run: &prayer_actions::RunId,
) -> bool {
    use prayer_runtime::execution::ActionBatchOutcome;
    let Some(batch) = session.engine.action_run(run) else {
        return false;
    };
    let Some(ActionBatchOutcome::Failed {
        action_index: 0,
        ref message,
    }) = batch.outcome
    else {
        return false;
    };
    if !matches!(
        message.as_str(),
        "Unconfirmed mutation: receipt unavailable"
            | "Unconfirmed mutation after restart. Reconcile before resubmitting"
    ) || batch.actions.len() < 2
        || effect.index != Some(0)
        || batch.actions.first() != Some(&effect.action)
        || session.dispatch.is_some()
        || session.engine.normal_lane_claim().is_some()
    {
        return false;
    }
    for (index, action) in batch.actions.iter().enumerate() {
        if action.id.0 != format!("{}-{index}", run.0)
            || !matches!(&action.origin, prayer_actions::ActionOrigin::Manual { run_id } if run_id == run)
        {
            return false;
        }
    }
    let lane = session.engine.scheduler_snapshot();
    if lane.claim.is_some()
        || lane.running.is_some()
        || !lane.pending.is_empty()
        || lane.interrupt.is_some()
        || !lane.interrupt_pending.is_empty()
    {
        return false;
    }
    if batch.actions.iter().all(|a| {
        matches!(
            &a.action,
            Action::Transfer(prayer_actions::TransferRequest {
                from: Endpoint::Cargo,
                to: Endpoint::Storage,
                subject: TransferSubject::Item {
                    quantity: Some(_),
                    ..
                }
            })
        )
    }) {
        return true;
    }
    let [draw, gift] = batch.actions.as_slice() else {
        return false;
    };
    let (Action::Transfer(a), Action::Transfer(b)) = (&draw.action, &gift.action) else {
        return false;
    };
    matches!(a.subject, TransferSubject::Credits { .. })
        && a.subject == b.subject
        && a.from == Endpoint::Faction
        && a.to == Endpoint::Cargo
        && b.from == Endpoint::Cargo
        && matches!(&b.to, Endpoint::Player(name) if !name.trim().is_empty())
}
