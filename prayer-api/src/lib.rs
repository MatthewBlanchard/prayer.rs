#![recursion_limit = "512"]

//! Prayer HTTP API for runtime/session control.

mod contracts;
mod openapi;
pub mod owner;
mod process_telemetry;
mod v1;

pub use openapi::openapi_v1;
pub use process_telemetry::start_process_telemetry;
pub use v1::{build_v1_router, protect_extension_routes};

async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "service": "Prayer", "status": "ok", "utc": chrono::Utc::now() }))
}

pub fn build_router_with_sdk(sdk: std::sync::Arc<prayer_sdk::PrayerSdk>) -> axum::Router {
    axum::Router::new()
        .route("/health", axum::routing::get(health))
        .merge(build_v1_router(sdk))
        .layer(tower_http::cors::CorsLayer::permissive())
}

#[cfg(test)]
mod tests {
    use prayer_sdk::SdkError as ApiError;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("repo").to_path_buf()
    }

    fn sources_under(root: &Path, ext: &str) -> String {
        let mut out = String::new();
        for entry in std::fs::read_dir(root).expect("source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                out.push_str(&sources_under(&path, ext));
            } else if path.extension().is_some_and(|e| e == ext) {
                out.push_str(&std::fs::read_to_string(path).expect("source"));
            }
        }
        out
    }

    fn assert_none_present(haystack: &str, needles: &[&str], context: &str) {
        for needle in needles {
            assert!(!haystack.contains(needle), "{context}: {needle}");
        }
    }

    #[test]
    fn spacemolt_timeout_and_connection_close_are_transient_client_errors() {
        let timeout = ApiError::from(spacemolt_lib_rs::ClientError::Timeout("query timed out".into()));
        assert!(matches!(timeout, ApiError::Client(ref e) if e.is_retryable() && e.is_network()));

        let closed = ApiError::from(spacemolt_lib_rs::ClientError::ConnectionClosed(
            spacemolt_lib_rs::errors::ConnectionClosedError::new(
                "closed",
                Some(spacemolt_lib_rs::errors::CLOSE_CODE_CONNECTION_RATE_LIMITED),
                Some("connection_rate_limited retry_after=7".into()),
            ),
        ));
        assert!(matches!(
            closed,
            ApiError::Client(ref e) if e.is_retryable() && e.is_network() && e.retry_after() == Some(Duration::from_secs(7))
        ));
    }

    #[test]
    fn spacemolt_server_error_preserves_structured_retry_metadata() {
        let mut server = spacemolt_lib_rs::errors::SpacemoltError::new("rate_limited", "Too many requests");
        server.details = Some(serde_json::json!({ "retry_after": 2.5, "scope": "query" }));
        let ApiError::Client(error) = ApiError::from(spacemolt_lib_rs::ClientError::Server(server)) else {
            panic!("client error");
        };
        assert_eq!(error.server_code(), Some("rate_limited"));
        assert_eq!(error.retry_after(), Some(Duration::from_millis(2_500)));
        let details = error.details();
        assert_eq!(details.server_code.as_deref(), Some("rate_limited"));
        assert_eq!(details.retry_after_millis, Some(2_500));
    }

    #[test]
    fn spacemolt_catalog_errors_remain_non_transient_bad_requests() {
        assert!(matches!(ApiError::from(spacemolt_lib_rs::ClientError::UnknownAction("spacemolt/missing".into())), ApiError::Command(_)));
        assert!(matches!(ApiError::from(spacemolt_lib_rs::ClientError::NotImplemented("future action")), ApiError::Command(_)));
    }

    #[test]
    fn http_handlers_do_not_call_session_transport_directly() {
        let v1 = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/v1.rs")).expect("v1 handlers");
        let production = v1.split("#[cfg(test)]").next().unwrap();
        assert_none_present(production, &[".transport", "execute_api(", ".commands()", ".send(", "spacemolt_account(", "RuntimeService", ".service()"], "v1.rs prod");
    }

    #[test]
    fn prayer_does_not_duplicate_spacemolt_client_timeout_or_retry_policy() {
        let sdk = repo().join("prayer-sdk/src");
        let host = sources_under(&sdk.join("service"), "rs");
        assert_none_present(
            &host,
            &[
                "PRAYER_SCRIPT_STEP_IO_TIMEOUT_MS", "PRAYER_TRANSIENT_RETRY_BASE_MS",
                "PRAYER_TRANSIENT_RETRY_MAX_MS", "TRANSIENT_RETRY_MAX_ATTEMPTS", "await_step_io",
            ],
            "Prayer must leave SpaceMolt timeout/retry policy to spacemolt-lib-rs",
        );
        let sessions = std::fs::read_to_string(sdk.join("service/sessions.rs")).expect("sessions source");
        assert!(!sessions.contains("transient_error_attempts"));
    }

    #[test]
    fn prayer_runtime_has_no_live_spacemolt_transport_file() {
        let r = repo();
        for file in ["http.rs", "state_mapping.rs", "wire.rs", "golden_tests.rs"] {
            assert!(!r.join("prayer-runtime/src/transport").join(file).exists());
        }
    }

    #[test]
    fn service_has_no_runtime_transport_field() {
        let service = sources_under(&repo().join("prayer-sdk/src/service"), "rs");
        assert_none_present(
            &service,
            &[
                "transport: Arc<dyn RuntimeTransport>", "SpaceMoltTransport", "local_harness",
                "fetch_state_with_session_retry", "fetch_state_once", "fetch_state_request_for",
                "StateRefreshPlan", "FetchStateRequest", "execute_spacemolt_command",
            ],
            "service",
        );
    }

    #[test]
    fn sessions_cannot_retain_shared_world_projection() {
        let r = repo();
        let sessions = std::fs::read_to_string(r.join("prayer-sdk/src/service/sessions.rs")).expect("sessions source");
        let handle = sessions.split("pub struct SessionHandle").nth(1).and_then(|s| s.split("\n}").next()).expect("SessionHandle body");
        assert_none_present(handle, &["effective_state", "GameState", "GalaxyData", "MarketData", "SalvageData", "WorldState"], "SessionHandle");

        let state_source = std::fs::read_to_string(r.join("prayer-state/src/state.rs")).expect("shared state source");
        let actor_fields = state_source.split("pub struct BotState {").nth(1).and_then(|s| s.split("\n}").next()).expect("BotState field whitelist");
        assert_none_present(
            actor_fields,
            &[
                "galaxy:", "market:", "storage:", "faction_storage:", "faction_garage:",
                "salvage:", "wildlife_by_poi:", "system_agents:", "managed_players:", "nearest_station:",
            ],
            "BotState can retain shared field",
        );
    }

    #[test]
    fn execution_builds_borrowed_context_without_compatibility_materialization() {
        let sdk = repo().join("prayer-sdk/src");
        let service = sources_under(&sdk.join("service"), "rs");
        let execution = sources_under(&sdk.join("service/execution"), "rs");
        let adapter = std::fs::read_to_string(sdk.join("knowledge/execution_adapter.rs")).expect("adapter source");
        assert!(!service.contains("ExecutionStateAdapter") && !adapter.contains("ExecutionStateAdapter"));
        assert!(adapter.contains("world_read_state") && execution.contains("ExecutionReadContext") && execution.contains("world_read_state"));
    }

    #[test]
    fn operation_failure_module_cannot_fetch_state() {
        let failure = std::fs::read_to_string(repo().join("prayer-runtime/src/operation_failure.rs")).expect("operation failure module");
        assert!(!failure.contains("fetch_state"));
    }

    #[test]
    fn legacy_runtime_prefix_cannot_reappear_in_production_source() {
        let r = repo();
        let production: String = [
            ("prayer-api/src", "rs"), ("prayer-sdk/src", "rs"), ("prayer-sdk-ts/src", "ts"),
        ].into_iter().map(|(p, e)| sources_under(&r.join(p), e)).collect();
        assert!(!production.contains(concat!("/api/", "runtime")), "forbidden production prefix");
    }
}
