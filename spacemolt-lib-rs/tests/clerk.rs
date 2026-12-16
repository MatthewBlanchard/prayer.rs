mod mock_socket;

use std::sync::{Arc, Mutex};
use async_trait::async_trait;
use mock_socket::{auto_serve_auth, base_account_options, connected_opts, MockSocketFactory};
use serde_json::{json, Value};
use spacemolt_lib_rs::account::{AccountOptions, ReconnectOptions};
use spacemolt_lib_rs::auth::{AuthCredentials, ClerkHttpClient, ClerkPlayer, ClerkSource, CredentialStore, MemoryCredentialStore};
use spacemolt_lib_rs::client::{ConnectOwnedOptions, SpacemoltClient, SpacemoltClientOptions};

#[derive(Default)]
struct MockClerkHttp { calls: Mutex<Vec<(String, String, Option<Value>)>> }

#[async_trait]
impl ClerkHttpClient for MockClerkHttp {
    async fn request_json(&self, method: &str, url: &str, api_key: &str, body: Option<Value>) -> Result<Value, String> {
        self.calls.lock().expect("calls").push((method.into(), url.into(), Some(json!(api_key))));
        if url.ends_with("/api/registration-code") {
            return Ok(json!({
                "registration_code": "rc",
                "players": [
                    { "id": "plr_1", "username": "Nova", "empire": "solarian", "hidden": false },
                    { "id": "plr_2", "username": "Ghost", "empire": "martian", "hidden": true }
                ]
            }));
        }
        if url.ends_with("/api/player/plr_1/ws-token") { return Ok(json!({ "token": "tok_1", "expires_in": 300 })); }
        if url.ends_with("/api/player/plr_2/ws-token") { return Ok(json!({ "token": "tok_2", "expires_in": 300 })); }
        body.ok_or_else(|| format!("unmatched {method} {url}"))
    }
}

impl MockClerkHttp {
    fn calls(&self) -> Vec<(String, String, Option<Value>)> { self.calls.lock().expect("calls").clone() }
    fn mint_calls(&self) -> usize { self.calls().iter().filter(|(_, u, _)| u.ends_with("/api/player/plr_1/ws-token")).count() }
}

fn clerk_creds() -> AuthCredentials {
    AuthCredentials::Clerk { player_id: "plr_1".into(), api_key: "sk_test".into(), http_base_url: "https://game.spacemolt.com".into() }
}

#[tokio::test]
async fn clerk_source_lists_players_and_mints_ws_tokens_with_bearer_key() {
    let http = Arc::new(MockClerkHttp::default());
    let source = ClerkSource::with_http_client("sk_test".into(), "https://game.spacemolt.com/".into(), http.clone());
    assert_eq!(source.http_base_url(), "https://game.spacemolt.com");
    let players = source.list_players().await.expect("players");
    assert_eq!((players.len(), players[0].username.as_str()), (2, "Nova"));
    assert_eq!(source.mint_ws_token("plr_1").await.expect("token"), "tok_1");
    let calls = http.calls();
    assert!(calls.iter().any(|(m, u, k)| m == "GET" && u.ends_with("/api/registration-code") && k.as_ref() == Some(&json!("sk_test"))));
    assert!(calls.iter().any(|(m, u, _)| m == "POST" && u.ends_with("/api/player/plr_1/ws-token")));
}

#[tokio::test]
async fn account_authenticates_via_clerk_by_minting_a_fresh_login_token() {
    let http = Arc::new(MockClerkHttp::default());
    let (account, socket) = connected_opts(AccountOptions { clerk_http_client: Some(http.clone()), ..base_account_options() }).await;
    let a = account.clone();
    let auth = tokio::spawn(async move { a.authenticate(clerk_creds()).await });
    socket.wait_sent(1).await;
    assert_eq!((socket.sent()[0].action.as_str(), &socket.sent()[0].payload.as_ref().unwrap()["token"]), ("login_token", &json!("tok_1")));
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({ "player": { "username": "Nova" } }));
    auth.await.expect("task").expect("auth");
    assert!(account.authenticated() && http.mint_calls() == 1);
}

#[tokio::test]
async fn clerk_auth_retries_rate_limit_by_minting_a_fresh_token() {
    let http = Arc::new(MockClerkHttp::default());
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 2, clerk_http_client: Some(http.clone()), ..base_account_options() }).await;
    let a = account.clone();
    let auth = tokio::spawn(async move { a.authenticate(clerk_creds()).await });
    socket.wait_sent(1).await;
    socket.reply_rate_limit(&socket.last_request_id());
    socket.wait_sent(2).await;
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({ "player": { "username": "Nova" } }));
    auth.await.expect("task").expect("auth");
    assert!(account.authenticated() && http.mint_calls() == 2);
    assert_eq!(socket.sent().iter().filter(|f| f.action == "login_token").count(), 2);
}

fn clerk_client(factory: Arc<MockSocketFactory>, http: Arc<MockClerkHttp>, retry: Option<ReconnectOptions>) -> SpacemoltClient<MemoryCredentialStore> {
    SpacemoltClient::new(SpacemoltClientOptions {
        url: "ws://mock/ws/v2".into(), seed_state: false, connect_stagger_ms: 0, connect_retry: retry,
        clerk_api_key: Some("sk_test".into()), socket_factory: Some(factory), clerk_http_client: Some(http), ..Default::default()
    }, MemoryCredentialStore::default())
}

#[tokio::test]
async fn connect_owned_filters_players_stores_clerk_credentials_and_connects_selected_accounts() {
    let (factory, http) = (Arc::new(MockSocketFactory::new()), Arc::new(MockClerkHttp::default()));
    let client = clerk_client(factory.clone(), http, None);
    let task = tokio::spawn(async move {
        let accounts = client.connect_owned(ConnectOwnedOptions::new(|p: &ClerkPlayer| !p.hidden)).await.expect("connect owned");
        (client, accounts)
    });
    factory.wait_sockets(1).await;
    auto_serve_auth(&factory.get(0), "login_token", "Nova").await;
    let (client, accounts) = task.await.expect("task");
    assert_eq!((accounts.len(), client.ids()), (1, vec!["Nova".to_string()]));
    let stored = client.credential_store().get("Nova").expect("stored").clone();
    assert_eq!((stored.player_id.as_deref(), stored.credentials), (Some("plr_Nova"), clerk_creds()));
}

#[tokio::test]
async fn connect_owned_retries_startup_failure_and_mints_a_fresh_token() {
    let (factory, http) = (Arc::new(MockSocketFactory::new()), Arc::new(MockClerkHttp::default()));
    let client = clerk_client(factory.clone(), http.clone(), Some(ReconnectOptions { max_retries: Some(2), base_delay_ms: 1, max_delay_ms: 1 }));
    let task = tokio::spawn(async move {
        let accounts = client.connect_owned(ConnectOwnedOptions::new(|p: &ClerkPlayer| !p.hidden)).await.expect("connect owned");
        (client, accounts)
    });
    factory.wait_sockets(1).await;
    let first = factory.get(0);
    first.send_welcome();
    first.wait_sent(1).await;
    assert_eq!(first.sent()[0].action, "login_token");
    first.close(4003, "connection_rate_limited retry_after=0");
    factory.wait_sockets(2).await;
    auto_serve_auth(&factory.get(1), "login_token", "Nova").await;
    let (_client, accounts) = task.await.expect("task");
    assert_eq!((accounts.len(), http.mint_calls()), (1, 2));
}

#[tokio::test]
async fn list_owned_players_requires_a_clerk_api_key() {
    let client = SpacemoltClient::new(SpacemoltClientOptions::default(), MemoryCredentialStore::default());
    assert!(client.list_owned_players().await.expect_err("missing key").to_string().contains("clerk_api_key"));
}
