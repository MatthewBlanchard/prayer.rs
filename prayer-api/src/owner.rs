//! One long-lived host. A revision owns request handling, never sessions or workers.

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use parking_lot::RwLock;
use prayer_sdk::{PrayerSdk, SdkError};
use std::sync::{atomic::{AtomicBool, AtomicU8, Ordering}, Arc};
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

pub const HANDLER_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Revision {
    pub owner: Uuid,
    pub schema: u32,
    pub generation: u64,
    pub name: String,
}

#[derive(Clone)]
pub struct ApiOwner(Arc<Host>);

struct Host {
    sdk: Arc<PrayerSdk>,
    core: Router,
    serving: RwLock<(Revision, Router)>,
    phase: AtomicU8,
}

impl ApiOwner {
    pub fn new(sdk: Arc<PrayerSdk>, name: String) -> Self {
        let core = crate::build_router_with_sdk(sdk.clone());
        Self::with_core(sdk, core, name)
    }

    pub fn with_core(sdk: Arc<PrayerSdk>, core: Router, name: String) -> Self {
        let revision = Revision { owner: Uuid::new_v4(), schema: HANDLER_SCHEMA, generation: 1, name };
        Self(Arc::new(Host {
            sdk,
            core: core.clone(),
            serving: RwLock::new((revision, core)),
            phase: AtomicU8::new(0),
        }))
    }

    pub fn revision(&self) -> Revision { self.0.serving.read().0.clone() }

    pub async fn restore(&self) -> Result<(), SdkError> {
        self.initialize(async {
            prayer_sdk::restore(&self.0.sdk).await?;
            prayer_sdk::start_background_workers(&self.0.sdk);
            Ok(())
        }).await
    }

    pub async fn initialize(
        &self,
        restore: impl std::future::Future<Output = Result<(), SdkError>>,
    ) -> Result<(), SdkError> {
        self.0.phase.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| SdkError::InvalidRuntimeState("owner already initialized".into()))?;
        let result = if self.stores_ready().await {
            restore.await
        } else {
            Err(SdkError::InvalidRuntimeState("admission store unavailable".into()))
        };
        self.0.phase.store(if result.is_ok() { 2 } else { 3 }, Ordering::Release);
        result
    }

    pub async fn replace<F, Fut>(
        &self,
        expected: &Revision,
        name: String,
        schema: u32,
        budget: Duration,
        prepare: F,
    ) -> Result<Revision, &'static str>
    where
        F: FnOnce(Router) -> Fut,
        Fut: std::future::Future<Output = Result<Router, &'static str>>,
    {
        if schema != HANDLER_SCHEMA || expected != &self.revision() || self.0.phase.load(Ordering::Acquire) != 2 {
            return Err("incompatible or stale predecessor");
        }
        let deadline = tokio::time::Instant::now() + budget;
        let published = Arc::new(AtomicBool::new(false));
        let gate = published.clone();
        let base = self.0.core.clone().layer(axum::middleware::from_fn(
            move |req: Request, next: axum::middleware::Next| {
                let enabled = gate.load(Ordering::Acquire);
                async move {
                    if enabled || (req.method() == axum::http::Method::GET && req.uri().path() == "/health") {
                        next.run(req).await
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    }
                }
            },
        ));
        let candidate = tokio::time::timeout_at(deadline, async {
            let candidate = prepare(base).await?;
            let resp = candidate.clone().oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap()).await.unwrap();
            if !resp.status().is_success() { return Err("probe failed"); }
            let bytes = axum::body::to_bytes(resp.into_body(), 8192).await.map_err(|_| "invalid probe")?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| "invalid probe")?;
            if body["service"] != "Prayer" || body["status"] != "ok" { return Err("invalid probe"); }
            Ok(candidate)
        }).await.map_err(|_| "preparation timed out")??;
        let mut serving = self.0.serving.write();
        if &serving.0 != expected || tokio::time::Instant::now() >= deadline {
            return Err("stale or late candidate");
        }
        let revision = Revision { name, generation: expected.generation + 1, ..expected.clone() };
        published.store(true, Ordering::Release);
        *serving = (revision.clone(), candidate);
        Ok(revision)
    }

    pub async fn profile(&self, expected: &Revision, compact: bool) -> Result<Revision, &'static str> {
        self.replace(
            expected,
            if compact { "compact" } else { "standard" }.into(),
            HANDLER_SCHEMA,
            Duration::from_secs(2),
            move |base| async move {
                if !compact { return Ok(base); }
                Ok(base.layer(axum::middleware::from_fn(|req: Request, next: axum::middleware::Next| async move {
                    let minimal = req.method() == axum::http::Method::GET
                        && req.uri().path() == "/api/v1/meta"
                        && req.headers().get("prefer").is_some_and(|v| v == "return=minimal");
                    let resp = next.run(req).await;
                    if minimal && resp.status().is_success() {
                        let (mut parts, _) = resp.into_parts();
                        parts.status = StatusCode::NO_CONTENT;
                        parts.headers.remove("content-length");
                        Response::from_parts(parts, Body::empty())
                    } else {
                        resp
                    }
                })))
            },
        ).await
    }

    async fn stores_ready(&self) -> bool {
        let admin = self.0.sdk.administration();
        matches!(tokio::task::spawn_blocking(move || admin.validate_journals()).await, Ok(Ok(())))
    }

    pub fn router(&self) -> Router {
        let owner = self.clone();
        Router::new().fallback(move |req: Request| {
            let owner = owner.clone();
            async move { owner.serve(req).await }
        })
    }

    async fn serve(&self, request: Request) -> Response {
        let (revision, router) = self.0.serving.read().clone();
        let phase = self.0.phase.load(Ordering::Acquire);
        let ready = phase == 2;
        let mut response = match request.uri().path() {
            "/ready" => {
                let ok = ready && self.stores_ready().await;
                let status = if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
                (status, Json(serde_json::json!({"ready": ok, "revision": revision, "failed": phase == 3}))).into_response()
            }
            "/health" => router.oneshot(request).await.unwrap(),
            _ if !ready => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "requestId": Uuid::new_v4(),
                    "error": {
                        "code": "not_ready",
                        "message": "runtime unavailable",
                        "retryable": phase != 3,
                        "disposition": if phase == 3 { "stop" } else { "retry_same_key" }
                    }
                })),
            ).into_response(),
            _ => router.oneshot(request).await.unwrap(),
        };
        response.headers_mut().insert("x-prayer-generation", HeaderValue::from(revision.generation));
        if let Ok(name) = HeaderValue::from_str(&revision.name) {
            response.headers_mut().insert("x-prayer-revision", name);
        }
        response
    }
}

pub struct OwnerLease(std::fs::File);
impl OwnerLease {
    pub fn acquire(sessions: &std::path::Path) -> std::io::Result<Self> {
        let path = sessions.with_extension("owner.lock");
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        fs2::FileExt::try_lock_exclusive(&file)?;
        Ok(Self(file))
    }
}
impl Drop for OwnerLease {
    fn drop(&mut self) { let _ = fs2::FileExt::unlock(&self.0); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_competing_owners() {
        let path = std::env::temp_dir().join(Uuid::new_v4().to_string()).join("sessions.json");
        let lease = OwnerLease::acquire(&path).unwrap();
        assert!(OwnerLease::acquire(&path).is_err());
        drop(lease);
        OwnerLease::acquire(&path).unwrap();
    }
}
