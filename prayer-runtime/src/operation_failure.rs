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
    use crate::orchestration::command_map::{args_to_generated_payload, craft_args_to_payload, resolve_command};
    use prayer_actions::ActionArg;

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
    fn args_to_payload_uses_named_command_schema() {
        let action = resolve_command("accept_mission").expect("action");
        let payload = args_to_generated_payload("accept_mission", &[ActionArg::MissionId("m_1".into())], action.definition).expect("payload");
        assert_eq!(map(&payload).get("mission_id").cloned(), s("m_1"));
    }

    #[test]
    fn args_to_payload_encodes_integers_as_numbers() {
        let action = resolve_command("list_ship_for_sale").expect("action");
        let payload = args_to_generated_payload("list_ship_for_sale", &[ActionArg::ShipId("ship_1".into()), ActionArg::Integer(1200)], action.definition).expect("payload");
        let m = map(&payload);
        assert_eq!(m.get("ship_id").cloned(), s("ship_1"));
        assert_eq!(m.get("price").cloned(), n(1200));
    }

    #[test]
    fn craft_args_to_payload_defaults_delivery_to_storage() {
        let payload = craft_args_to_payload(&[ActionArg::RecipeId("iron_ingot".into()), ActionArg::Integer(10)]).expect("payload");
        let m = map(&payload);
        assert_eq!(m.get("recipe_id").cloned(), s("iron_ingot"));
        assert_eq!(m.get("quantity").cloned(), n(10));
        assert_eq!(m.get("deliver_to").cloned(), s("storage"));
    }

    #[test]
    fn craft_args_to_payload_maps_v2_routing_fields() {
        let payload = craft_args_to_payload(&[
            ActionArg::RecipeId("steel_plate".into()), ActionArg::Integer(6),
            ActionArg::Any("source=faction".into()), ActionArg::Any("deliver_to=storage".into()),
            ActionArg::Any("facility_id=facility_123".into()), ActionArg::Any("preset=fast".into()),
        ]).expect("payload");
        let m = map(&payload);
        assert_eq!(m.get("source").cloned(), s("faction"));
        assert_eq!(m.get("deliver_to").cloned(), s("storage"));
        assert_eq!(m.get("facility_id").cloned(), s("facility_123"));
        assert_eq!(m.get("preset").cloned(), s("fast"));
    }

    #[test]
    fn generated_action_uses_csharp_api_name_for_survey() {
        assert_eq!(resolve_command("survey").expect("spec").action, "survey_system");
    }

    #[test]
    fn generated_action_maps_buy_ship_to_buy_listed_ship() {
        assert_eq!(resolve_command("buy_ship").expect("spec").action, "buy_listed_ship");
    }

    #[test]
    fn passenger_commands_use_v2_payload_keys() {
        let load = resolve_command("load_passenger").expect("load spec");
        assert_eq!(load.action, "load_passenger");
        let lp = args_to_generated_payload("load_passenger", &[ActionArg::PoiId("sol_central".into())], load.definition).expect("load payload");
        assert_eq!(map(&lp).get("destination").cloned(), s("sol_central"));

        let unload = resolve_command("unload_passenger").expect("unload spec");
        assert_eq!(unload.action, "unload_passenger");
        let up = args_to_generated_payload("unload_passenger", &[ActionArg::Any("all".into())], unload.definition).expect("unload payload");
        assert_eq!(map(&up).get("id").cloned(), s("all"));
    }

    #[test]
    fn generated_action_rejects_high_level_go() {
        assert!(resolve_command("go").expect_err("expected unsupported").to_string().contains("unsupported command"));
    }

    #[test]
    fn generated_action_supports_remote_refuel() {
        assert_eq!(resolve_command("refuel").expect("remote refuel endpoint").key, "spacemolt/refuel");
    }
}
