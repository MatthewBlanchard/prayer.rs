//! Clerk-backed owned-account discovery and token minting.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClerkPlayer {
    pub id: String,
    pub username: String,
    pub empire: String,
    #[serde(default)]
    pub hidden: bool,
}

#[async_trait]
pub trait ClerkHttpClient: Send + Sync {
    async fn request_json(&self, method: &str, url: &str, api_key: &str, body: Option<Value>) -> Result<Value, String>;
}

#[derive(Debug, Clone, Default)]
pub struct ReqwestClerkHttpClient {
    client: reqwest::Client,
}

#[async_trait]
impl ClerkHttpClient for ReqwestClerkHttpClient {
    async fn request_json(&self, method: &str, url: &str, api_key: &str, body: Option<Value>) -> Result<Value, String> {
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| format!("invalid HTTP method {method}: {e}"))?;
        let mut req = self.client.request(method.clone(), url).bearer_auth(api_key).header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body { req = req.json(&body); }
        let resp = req.send().await.map_err(|e| format!("{method} {url} failed: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("{method} {url} -> {status}: {}", resp.text().await.unwrap_or_default()));
        }
        resp.json::<Value>().await.map_err(|e| format!("{method} {url} returned invalid JSON: {e}"))
    }
}

#[derive(Clone)]
pub struct ClerkSource {
    api_key: String,
    http_base_url: String,
    http: Arc<dyn ClerkHttpClient>,
}

impl ClerkSource {
    pub fn new(api_key: impl Into<String>, http_base_url: impl Into<String>) -> Self {
        Self::with_http_client(api_key.into(), http_base_url.into(), Arc::new(ReqwestClerkHttpClient::default()))
    }

    pub fn with_http_client(api_key: String, http_base_url: String, http: Arc<dyn ClerkHttpClient>) -> Self {
        Self { api_key, http_base_url: http_base_url.trim_end_matches('/').to_string(), http }
    }

    pub fn api_key(&self) -> &str { &self.api_key }
    pub fn http_base_url(&self) -> &str { &self.http_base_url }

    pub async fn list_players(&self) -> Result<Vec<ClerkPlayer>, String> {
        let data = self.http.request_json("GET", &format!("{}/api/registration-code", self.http_base_url), &self.api_key, None).await?;
        serde_json::from_value(data.get("players").cloned().unwrap_or_else(|| Value::Array(Vec::new())))
            .map_err(|e| format!("registration-code response had invalid players: {e}"))
    }

    pub async fn mint_ws_token(&self, player_id: &str) -> Result<String, String> {
        let url = format!("{}/api/player/{}/ws-token", self.http_base_url, encode_path_segment(player_id));
        let data = self.http.request_json("POST", &url, &self.api_key, None).await?;
        data.get("token").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "ws-token response had no token".into())
    }
}

pub async fn mint_ws_token(http_base_url: &str, api_key: &str, player_id: &str, http: Arc<dyn ClerkHttpClient>) -> Result<String, String> {
    ClerkSource::with_http_client(api_key.to_string(), http_base_url.to_string(), http).mint_ws_token(player_id).await
}

fn encode_path_segment(value: &str) -> String {
    value.bytes().flat_map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => vec![b as char],
        _ => format!("%{b:02X}").chars().collect(),
    }).collect()
}
