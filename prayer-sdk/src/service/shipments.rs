//! Personal carrier actions. Only an exact native receipt can close an uncertain dispatch.
use super::{persistence::Dispatch, Account, SdkError};
use prayer_actions::{Action, ShipmentAcceptance};
use prayer_runtime::orchestration::shipment_call;
use spacemolt_lib_rs::{
    commands::{SpacemoltShippingGetParams, SpacemoltShippingListParams},
    protocol::RawFrame,
    schema::{ShipmentContract, ShippingListing},
};

fn same_terms(r: &ShipmentAcceptance, c: &ShipmentContract) -> bool {
    c.id == r.shipment_id
        && c.package_id == r.package_id
        && c.origin_base_id == r.origin_base_id
        && c.destination_base_id == r.destination_base_id
        && c.shipper.id == r.shipper_id
        && c.shipper.kind.to_string() == r.shipper_kind
        && c.base_reward == r.base_reward
        && c.failure_debt == r.failure_debt
        && c.requires_hazmat.unwrap_or(false) == r.requires_hazmat
}

fn eligible(r: &ShipmentAcceptance, row: &ShippingListing) -> bool {
    let c = &row.contract;
    same_terms(r, c)
        && c.status.to_string() == "posted"
        && c.contractor.is_none()
        && c.reward_escrow >= r.base_reward
        && row.deadline_ticks >= r.minimum_deadline_ticks
        && row.eligible
        && row.ineligible_reason.is_none()
        && row.warning.is_none()
}

fn personal(c: &ShipmentContract, player: &str) -> bool {
    c.contractor
        .as_ref()
        .is_some_and(|actor| actor.kind.to_string() == "player" && actor.id == player)
}

pub(super) async fn preflight(
    account: &Account,
    intent: &Action,
    player: &str,
    base: &str,
) -> Result<(), SdkError> {
    let reject =
        || SdkError::BadRequest("shipment terms, carrier, eligibility or location changed".into());
    let commands = account.commands().spacemolt_shipping();
    match intent {
        Action::AcceptShipment(r) if base == r.origin_base_id => {
            // Eligibility and duration are listing fields, not contract fields.
            let board = commands
                .list(Some(SpacemoltShippingListParams {
                    eligible_as: Some("player".into()),
                    include_ineligible: Some(false),
                    page: Some(1),
                    per_page: Some(50),
                    sort: Some("reward".into()),
                    filter_destination: Some(r.destination_base_id.clone()),
                    filter_service_level: None,
                    filter_shipper: None,
                }))
                .await?
                .into_typed()
                .map_err(|_| reject())?;
            let mut rows = board
                .shipments
                .iter()
                .filter(|row| row.contract.id == r.shipment_id);
            if board.action.to_string() != "list"
                || !eligible(r, rows.next().ok_or_else(reject)?)
                || rows.next().is_some()
            {
                return Err(reject());
            }
        }
        Action::DeliverShipment(r) => {
            let reply = commands
                .get(Some(SpacemoltShippingGetParams {
                    shipment_id: Some(r.shipment_id.clone()),
                    package_id: None,
                }))
                .await?
                .into_typed()
                .map_err(|_| reject())?;
            let c = &reply.contract;
            if reply.action.to_string() != "get"
                || c.id != r.shipment_id
                || c.package_id != r.package_id
                || c.destination_base_id != base
                || c.status.to_string() != "in_transit"
                || !personal(c, player)
            {
                return Err(reject());
            }
        }
        _ => return Err(reject()),
    }
    if player.is_empty()
        || base.is_empty()
        || account.player().and_then(|p| p.id).as_deref() != Some(player)
        || !account
            .location()
            .is_some_and(|l| l.docked_at.as_deref() == Some(base) && l.in_transit != Some(true))
    {
        return Err(reject());
    }
    Ok(())
}

fn conflicting(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map.iter().any(|(key, item)| {
            matches!(
                key.as_str(),
                "error"
                    | "pending"
                    | "pending_command"
                    | "is_error"
                    | "isError"
                    | "action_error"
                    | "success"
                    | "structuredContent"
                    | "structured_content"
            ) || conflicting(item)
        }),
        serde_json::Value::Array(items) => items.iter().any(conflicting),
        _ => false,
    }
}

impl Dispatch {
    pub(super) fn shipment_proof(
        &self,
        actor: Option<&crate::BotId>,
        frame: &RawFrame,
    ) -> Option<bool> {
        let intent = &self.action.action;
        let (key, args) = shipment_call(intent)?;
        let base = self.base_id.as_deref().filter(|s| !s.is_empty())?;
        let player = self.player_id.as_deref().filter(|s| !s.is_empty())?;
        let (verb, status) = match intent {
            Action::AcceptShipment(_) => ("accept", "in_transit"),
            Action::DeliverShipment(_) => ("deliver", "delivered"),
            _ => return None,
        };
        let payload = frame.payload.as_ref()?;
        if self.interrupt
            || self.index != Some(0)
            || self.operation != key
            || self.arguments.as_ref() != Some(&args)
            || actor?.to_string() != player
            || frame.request_id.as_deref() != Some(&self.request_id.to_string())
        {
            return None;
        }
        match (&self.action.origin, &self.claim) {
            (prayer_actions::ActionOrigin::Manual { run_id }, Some(claim))
                if super::queue_owner_run_id(&claim.owner) == *run_id => {}
            _ => return None,
        }
        if matches!(frame.kind.as_str(), "error" | "action_error")
            && payload
                .as_object()?
                .keys()
                .all(|k| matches!(k.as_str(), "command" | "tick" | "code" | "message"))
            && payload
                .get("command")
                .is_none_or(|v| v == "shipping" || v == verb)
            && (frame.kind == "error"
                || payload.get("command").is_some() && payload["tick"].as_u64().is_some())
            && !payload["message"].as_str()?.trim().is_empty()
            && ((verb == "accept"
                && frame.kind == "action_error"
                && payload["command"] == "shipping"
                && payload["tick"].as_u64()? > 0
                && payload["code"] == "shipment_unavailable")
                || matches!(
                    payload["code"].as_str()?,
                    "invalid_request"
                        | "invalid_params"
                        | "not_docked"
                        | "permission_denied"
                        | "insufficient_credits"
                        | "rate_limited"
                ))
        {
            return Some(false);
        }
        let result = &payload["result"];
        if frame.kind != "action_result"
            || payload.as_object()?.len() != 3
            || payload["tick"].as_u64()? == 0
            || (payload["command"] != "shipping" && payload["command"] != verb)
            || conflicting(result)
            || result.get("code").is_some()
            || result.get("status").is_some()
            || result
                .get("command")
                .is_some_and(|c| c != verb && c != "shipping")
            || result.pointer("/player/id").is_some_and(|id| id != player)
            || result
                .pointer("/location/docked_at")
                .is_some_and(|id| id != base)
        {
            return None;
        }
        let details = &result["details"];
        let response: crate::ShipmentReceipt = serde_json::from_value(details.clone()).ok()?;
        let contract = match (intent, &response) {
            (Action::AcceptShipment(r), crate::ShipmentReceipt::Accepted(reply))
                if same_terms(r, &reply.contract) && r.origin_base_id == base =>
            {
                &reply.contract
            }
            (Action::DeliverShipment(r), crate::ShipmentReceipt::Delivered(reply))
                if reply.contract.id == r.shipment_id
                    && reply.contract.package_id == r.package_id
                    && reply.contract.destination_base_id == base
                    && reply.carrier_payout.is_none_or(|p| {
                        p >= 0 && reply.contract.carrier_payout.is_none_or(|v| v == p)
                    }) =>
            {
                &reply.contract
            }
            _ => return None,
        };
        (details["action"] == verb
            && contract.status.to_string() == status
            && personal(contract, player))
        .then_some(true)
    }
}
