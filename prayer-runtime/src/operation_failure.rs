//! Planner failures and response projections at the SpaceMolt execution edge.

use std::time::Duration;
use serde_json::Value;
use spacemolt_lib_rs::errors::{retry_after_ms_from_close, ClientError};
use thiserror::Error;

/// Failure returned to Prayer's pure operation planner.
#[derive(Debug, Error)]
pub enum OperationFailure {
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("unsupported command '{0}'")]
    InvalidIntent(String),
    #[error("{0}")]
    Policy(String),
}

impl OperationFailure {
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Client(ClientError::Server(err)) => {
                err.retry_after().is_some()
                    || matches!(
                        err.code.as_str(),
                        "rate_limited" | "timeout" | "temporarily_unavailable"
                            | "service_unavailable" | "server_error" | "internal_error"
                    )
            }
            Self::Client(ClientError::ConnectionClosed(_) | ClientError::Timeout(_)) => true,
            _ => false,
        }
    }

    pub fn is_network(&self) -> bool {
        matches!(self, Self::Client(ClientError::ConnectionClosed(_) | ClientError::Timeout(_)))
    }

    pub fn server_code(&self) -> Option<&str> {
        match self { Self::Client(ClientError::Server(err)) => Some(&err.code), _ => None }
    }

    pub fn upstream_message(&self) -> Option<&str> {
        match self {
            Self::Client(ClientError::Server(err)) => Some(&err.message),
            Self::Client(ClientError::ConnectionClosed(err)) => Some(&err.message),
            Self::Client(ClientError::MutationBusy) => Some("mutation lane busy"),
            Self::Client(ClientError::NotImplemented(m)) => Some(m),
            Self::Client(
                ClientError::Timeout(m)
                | ClientError::UnknownAction(m)
                | ClientError::CredentialStore(m)
                | ClientError::PostRegistration { message: m, .. },
            )
            | Self::Policy(m)
            | Self::InvalidIntent(m) => Some(m),
        }
    }

    pub fn structured_error_payload(&self) -> Option<Value> {
        let Self::Client(ClientError::Server(e)) = self else { return None };
        Some(serde_json::json!({"error": {"code": e.code, "message": e.message, "details": e.details}}))
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Client(ClientError::Server(err)) => err.retry_after(),
            Self::Client(ClientError::ConnectionClosed(err)) => retry_after_ms_from_close(err).map(Duration::from_millis),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::command_map::{craft_payload, lower_passthrough};
    use prayer_actions::{Action, CraftRequest, ServiceTransferRequest};

    fn map(value: &Value) -> &serde_json::Map<String, Value> { value.as_object().expect("expected object") }
    fn s(v: &str) -> Option<Value> { Some(Value::String(v.into())) }
    fn n(v: i64) -> Option<Value> { Some(Value::Number(v.into())) }

    #[test]
    fn operation_failure_classifies_transient_client_failures() {
        assert!(OperationFailure::Client(ClientError::Timeout("query".into())).is_transient());
        let mut rl = spacemolt_lib_rs::SpacemoltError::new("rate_limited", "slow down");
        rl.details = Some(serde_json::json!({ "retry_after": 3 }));
        assert!(OperationFailure::Client(ClientError::Server(rl)).is_transient());
        let eq = spacemolt_lib_rs::SpacemoltError::new("no_equipment", "missing equipment");
        assert!(!OperationFailure::Client(ClientError::Server(eq)).is_transient());
        assert!(!OperationFailure::InvalidIntent("mine".into()).is_transient());
        assert!(!OperationFailure::Policy("no route".into()).is_transient());
    }

    #[test]
    fn client_error_supplies_retry_after() {
        let err = OperationFailure::Client(ClientError::Server(spacemolt_lib_rs::SpacemoltError::new(
            "rate_limited", "Too many requests. Try again in 27 seconds.",
        )));
        assert_eq!(err.retry_after(), Some(Duration::from_secs(27)));
    }

    #[test]
    fn lower_passthrough_uses_named_command_schema() {
        let lowered = lower_passthrough(&Action::AcceptMission { mission_id: "m_1".into() }).expect("lowered");
        let payload = lowered.payload.expect("payload");
        assert_eq!(map(&payload).get("mission_id").cloned(), s("m_1"));
    }

    #[test]
    fn lower_passthrough_encodes_integers_as_numbers() {
        let lowered = lower_passthrough(&Action::ListShipForSale { ship: "ship_1".into(), price: 1200 }).expect("lowered");
        let payload = lowered.payload.expect("payload");
        let m = map(&payload);
        assert_eq!(m.get("ship_id").cloned(), s("ship_1"));
        assert_eq!(m.get("price").cloned(), n(1200));
    }

    #[test]
    fn craft_payload_defaults_delivery_to_storage() {
        let payload = craft_payload(&CraftRequest { recipe_id: "iron_ingot".into(), quantity: 10, source: None, destination: None, facility_id: None, preset: None });
        let m = map(&payload);
        assert_eq!(m.get("recipe_id").cloned(), s("iron_ingot"));
        assert_eq!(m.get("quantity").cloned(), n(10));
        assert_eq!(m.get("deliver_to").cloned(), s("storage"));
    }

    #[test]
    fn craft_payload_maps_v2_routing_fields() {
        let payload = craft_payload(&CraftRequest {
            recipe_id: "steel_plate".into(), quantity: 6,
            source: Some("faction".into()), destination: Some("storage".into()),
            facility_id: Some("facility_123".into()), preset: Some("fast".into()),
        });
        let m = map(&payload);
        assert_eq!(m.get("source").cloned(), s("faction"));
        assert_eq!(m.get("deliver_to").cloned(), s("storage"));
        assert_eq!(m.get("facility_id").cloned(), s("facility_123"));
        assert_eq!(m.get("preset").cloned(), s("fast"));
    }

    #[test]
    fn generated_action_uses_csharp_api_name_for_survey() {
        assert_eq!(lower_passthrough(&Action::Survey).expect("spec").definition.action, "survey_system");
    }

    #[test]
    fn generated_action_maps_buy_ship_to_buy_listed_ship() {
        assert_eq!(lower_passthrough(&Action::BuyShip { listing: "l".into() }).expect("spec").definition.action, "buy_listed_ship");
    }

    #[test]
    fn passenger_commands_use_v2_payload_keys() {
        let load = lower_passthrough(&Action::LoadPassenger { destination: "sol_central".into() }).expect("load spec");
        assert_eq!(load.definition.action, "load_passenger");
        assert_eq!(map(&load.payload.unwrap()).get("destination").cloned(), s("sol_central"));

        let unload = lower_passthrough(&Action::UnloadPassenger { name: "all".into(), target: None }).expect("unload spec");
        assert_eq!(unload.definition.action, "unload_passenger");
        assert_eq!(map(&unload.payload.unwrap()).get("id").cloned(), s("all"));
    }

    #[test]
    fn generated_action_supports_remote_refuel() {
        let r = ServiceTransferRequest { target: Some("ally".into()), quantity: Some(5), item: None };
        assert_eq!(lower_passthrough(&Action::Refuel(r)).expect("remote refuel endpoint").definition.key, "spacemolt/refuel");
    }
}
