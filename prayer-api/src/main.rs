use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use prayer_api::{owner::ApiOwner, start_process_telemetry};
use prayer_sdk::RuntimeServiceOptions;
use spacemolt_lib_rs::auth::MemoryCredentialStore;
use spacemolt_lib_rs::{SpacemoltClient, SpacemoltClientOptions};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

const DEFAULT_BIND: &str = "127.0.0.1:7777";

#[cfg(feature = "heap-profile")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[tokio::main]
async fn main() {
    #[cfg(feature = "heap-profile")]
    let _heap_profiler = dhat::Profiler::new_heap();

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
    start_process_telemetry("prayer-api");

    let spacemolt_origin = env_trimmed("PRAYER_SPACEMOLT_BASE_URL")
        .map(|v| v.trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "https://game.spacemolt.com".into());
    let mut spacemolt_options = SpacemoltClientOptions::from_origin(spacemolt_origin.clone());
    spacemolt_options.clerk_api_key = env_trimmed("SPACEMOLT_CLERK_API_KEY");
    let spacemolt_client = Arc::new(SpacemoltClient::new(spacemolt_options, MemoryCredentialStore::default()));
    let runtime = runtime_service_options();
    let _lease = prayer_api::owner::OwnerLease::acquire(&runtime.session_state_path)
        .expect("acquire exclusive runtime ownership");
    let sdk = Arc::new(prayer_sdk::sdk_from_options(prayer_sdk::with_runtime_options(
        prayer_sdk::options_from_client(spacemolt_client, spacemolt_origin),
        runtime,
    )));
    let owner = ApiOwner::new(sdk.clone(), env!("CARGO_PKG_VERSION").into());
    let app = owner.router();

    #[cfg(unix)]
    if let Some(path) = std::env::var_os("PRAYER_LOCAL_PROFILE") {
        let host = owner.clone();
        let mut signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
            .expect("profile listener");
        tokio::spawn(async move {
            while signal.recv().await.is_some() {
                let expected = host.revision();
                let file = path.clone();
                let Ok(Ok(cfg)) = tokio::task::spawn_blocking(move || std::fs::read_to_string(file)).await else { continue };
                let Some((gen, mode)) = cfg.trim().split_once(' ') else { continue };
                if gen.parse::<u64>().ok() != Some(expected.generation) || !matches!(mode, "standard" | "compact") {
                    continue;
                }
                let result = host.profile(&expected, mode == "compact").await;
                tracing::info!(?result, "local read policy");
            }
        });
    }

    let addr: SocketAddr = std::env::var("PRAYER_RS_BIND").ok().and_then(|v| v.parse().ok())
        .unwrap_or_else(|| DEFAULT_BIND.parse().expect("DEFAULT_BIND must be valid"));
    if !addr.ip().is_loopback() && env_trimmed("PRAYER_API_TOKEN").is_none() {
        panic!("non-loopback PRAYER_RS_BIND requires PRAYER_API_TOKEN");
    }

    let listener = TcpListener::bind(addr).await.expect("bind listener");
    tracing::info!(%addr, "prayer-api listening");
    tokio::spawn(async move {
        if let Err(error) = owner.restore().await {
            tracing::warn!(%error, "Prayer SDK restore failed");
        }
    });

    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await.expect("serve app");
    if let Err(error) = sdk.shutdown().await {
        tracing::warn!(%error, "Prayer SDK shutdown failed");
    }
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "failed to install Ctrl-C handler");
        std::future::pending::<()>().await;
    }
    tracing::info!("shutdown signal received");
}

fn runtime_service_options() -> RuntimeServiceOptions {
    let mut options = RuntimeServiceOptions::default();
    if let Some(p) = env_trimmed("PRAYER_KNOWLEDGE_STATE_PATH") { options.knowledge_state_path = p.into(); }
    if let Some(p) = env_trimmed("PRAYER_SESSION_STATE_PATH") { options.session_state_path = p.into(); }
    options.local_auth_bypass = env_bool("PRAYER_LOCAL_AUTH_BYPASS");
    options.memory_size_breakdown = env_bool("PRAYER_MEMORY_SIZE_BREAKDOWN");
    if let Some(secs) = env_u64("PRAYER_TAX_ESTIMATE_TTL_SECS").filter(|&v| v > 0) {
        options.tax_estimate_ttl = Duration::from_secs(secs);
    }
    options.script_wait_override = env_u64("PRAYER_SCRIPT_WAIT_MS").map(Duration::from_millis);
    options
}

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}
fn env_bool(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
}
fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}
