mod mock_socket;

use std::sync::Arc;
use std::time::{Duration, Instant};

use mock_socket::{base_account_options, connected_opts, connected_with, log_in, MockSocket, MockSocketFactory};
use serde_json::json;
use spacemolt_lib_rs::account::{Account, AccountOptions, LoginParams, ReconnectOptions};
use spacemolt_lib_rs::auth::AuthCredentials;
use spacemolt_lib_rs::errors::ClientError;

fn timeout_opts() -> AccountOptions {
    AccountOptions { query_timeout_ms: 20, mutation_timeout_ms: 60, fast_mutation_timeout_ms: 20, ..base_account_options() }
}

fn reconnect_account_options(base_delay_ms: u64) -> AccountOptions {
    AccountOptions {
        reconnect: Some(ReconnectOptions { max_retries: Some(3), base_delay_ms, max_delay_ms: 10_000 }),
        credentials: Some(AuthCredentials::Login { username: "Nova".into(), password: "pw".into() }),
        ..timeout_opts()
    }
}

async fn serve_reconnect(factory: &MockSocketFactory, index: usize) -> MockSocket {
    factory.wait_sockets(index + 1).await;
    let s = factory.get(index);
    s.send_welcome();
    s.wait_sent(1).await;
    s.send_frame("logged_in", Some(s.last_request_id()), json!({ "player": { "username": "Nova" } }));
    s
}

#[tokio::test]
async fn reconnects_and_reauthenticates_after_unexpected_close() {
    let factory = Arc::new(MockSocketFactory::new());
    let (account, socket) = connected_with(reconnect_account_options(1), factory.clone()).await;
    log_in(&account, &socket).await;
    let reconnected = Arc::new(tokio::sync::Notify::new());
    let r = Arc::clone(&reconnected);
    account.on_reconnected(move || r.notify_one());
    socket.close(1006, "abnormal");
    serve_reconnect(&factory, 1).await;
    tokio::time::timeout(Duration::from_millis(500), reconnected.notified()).await.expect("reconnected");
    assert!(account.authenticated() && factory.len() == 2);
}

#[tokio::test]
async fn does_not_reconnect_on_session_replaced_close() {
    let factory = Arc::new(MockSocketFactory::new());
    let (account, socket) = connected_with(reconnect_account_options(1), factory.clone()).await;
    log_in(&account, &socket).await;
    let disconnected = Arc::new(tokio::sync::Notify::new());
    let code_seen = Arc::new(std::sync::Mutex::new(None));
    let (d, c) = (Arc::clone(&disconnected), Arc::clone(&code_seen));
    account.on_disconnected(move |err| { *c.lock().unwrap() = err.code; d.notify_one(); });
    socket.close(4001, "session_replaced");
    tokio::time::timeout(Duration::from_millis(500), disconnected.notified()).await.expect("disconnected");
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!((*code_seen.lock().unwrap(), factory.len(), account.authenticated()), (Some(4001), 1, false));
}

#[tokio::test]
async fn connection_rate_limited_reconnect_honors_retry_after_hint() {
    let factory = Arc::new(MockSocketFactory::new());
    let (account, socket) = connected_with(reconnect_account_options(5_000), factory.clone()).await;
    log_in(&account, &socket).await;
    let reconnected = Arc::new(tokio::sync::Notify::new());
    let r = Arc::clone(&reconnected);
    account.on_reconnected(move || r.notify_one());
    let start = Instant::now();
    socket.close(4003, "connection_rate_limited retry_after=1");
    factory.wait_sockets(2).await;
    assert!(start.elapsed() >= Duration::from_millis(900) && start.elapsed() < Duration::from_millis(3_000));
    serve_reconnect(&factory, 1).await;
    tokio::time::timeout(Duration::from_millis(500), reconnected.notified()).await.expect("reconnected");
    assert!(account.authenticated());
}

#[tokio::test]
async fn welcome_timeout_closes_stalled_connection() {
    let factory = Arc::new(MockSocketFactory::default());
    let account = Account::with_socket_factory(AccountOptions { connect_timeout_ms: 10, ..timeout_opts() }, factory);
    account.connect().await.expect("connect");
    assert!(matches!(account.wait_for_welcome().await.expect_err("timeout"), ClientError::Timeout(_)));
}

#[tokio::test]
async fn auth_timeout_clears_pending_exchange_for_a_retry() {
    let (account, socket) = connected_opts(AccountOptions { connect_timeout_ms: 10, ..timeout_opts() }).await;
    let params = LoginParams { username: "Nova".into(), password: "secret".into() };
    assert!(matches!(account.login(params.clone()).await.expect_err("timeout"), ClientError::Timeout(_)));
    let second = account.login(params);
    socket.wait_sent(2).await;
    socket.send_push("logged_in", json!({"player": {"username": "Nova"}}));
    second.await.expect("second auth not blocked");
}

#[tokio::test]
async fn query_retries_after_rate_limited_error() {
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 2, ..timeout_opts() }).await;
    let a = account.clone();
    let query = tokio::spawn(async move { a.query("spacemolt", "get_status", None).await });
    socket.wait_sent(1).await;
    socket.reply_rate_limit(&socket.last_request_id());
    socket.wait_sent(2).await;
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "ok" }));
    assert_eq!((query.await.unwrap().unwrap().result, socket.sent().len()), (json!("ok"), 2));
}

#[tokio::test]
async fn query_retry_delay_uses_structured_retry_after_details() {
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 2, ..timeout_opts() }).await;
    let a = account.clone();
    let query = tokio::spawn(async move { a.query("spacemolt", "get_status", None).await });
    socket.wait_sent(1).await;
    let start = Instant::now();
    socket.send_frame("error", Some(socket.last_request_id()), json!({"code":"rate_limited","message":"Too many requests.","details":{"retry_after":0}}));
    socket.wait_sent(2).await;
    assert!(start.elapsed() < Duration::from_millis(800));
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "ok" }));
    assert_eq!(query.await.unwrap().unwrap().result, json!("ok"));
}

#[tokio::test]
async fn login_retries_after_rate_limited_error() {
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 2, ..timeout_opts() }).await;
    let a = account.clone();
    let login = tokio::spawn(async move { a.login(LoginParams { username: "Nova".into(), password: "pw".into() }).await });
    socket.wait_sent(1).await;
    socket.reply_rate_limit(&socket.last_request_id());
    socket.wait_sent(2).await;
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({ "player": { "username": "Nova" } }));
    login.await.unwrap().unwrap();
    assert!(account.authenticated() && socket.sent().len() == 2);
}

#[tokio::test]
async fn mutation_retries_after_rate_limited_error_without_releasing_lane() {
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 2, ..timeout_opts() }).await;
    let (a1, a2) = (account.clone(), account.clone());
    let first = tokio::spawn(async move { a1.mutate("spacemolt", "jump", Some(json!({ "target_system": "a" }))).await });
    let second = tokio::spawn(async move { a2.mutate("spacemolt", "jump", Some(json!({ "target_system": "b" }))).await });
    tokio::task::yield_now().await;
    assert_eq!(socket.sent().len(), 1);
    socket.reply_rate_limit(&socket.last_request_id());
    socket.wait_sent(2).await;
    assert_eq!(socket.sent()[1].payload, Some(json!({ "target_system": "a" })));
    socket.reply_mutation(&socket.last_request_id(), "jump", 1, json!({ "location": { "system_id": "a" } }));
    first.await.unwrap().expect("first");
    socket.wait_sent(3).await;
    socket.reply_mutation(&socket.last_request_id(), "jump", 2, json!({ "location": { "system_id": "b" } }));
    second.await.unwrap().expect("second");
}

#[tokio::test]
async fn rate_limited_error_stops_after_configured_retry_count() {
    let (account, socket) = connected_opts(AccountOptions { max_rate_limit_retries: 1, ..timeout_opts() }).await;
    let a = account.clone();
    let query = tokio::spawn(async move { a.query("spacemolt", "get_status", None).await });
    socket.wait_sent(1).await;
    socket.reply_rate_limit(&socket.last_request_id());
    socket.wait_sent(2).await;
    socket.reply_rate_limit(&socket.last_request_id());
    assert!(matches!(query.await.unwrap().expect_err("rate limited"), ClientError::Server(e) if e.code == "rate_limited"));
    assert_eq!(socket.sent().len(), 2);
}

#[tokio::test]
async fn query_times_out_and_cancels_late_response() {
    let (account, socket) = connected_opts(timeout_opts()).await;
    let result = tokio::time::timeout(Duration::from_millis(100), account.query("spacemolt", "get_status", None)).await.expect("self timeout");
    assert!(matches!(result.expect_err("timeout"), ClientError::Timeout(m) if m.contains("No response to spacemolt/get_status within 20ms")));
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "too late" }));
}

#[tokio::test]
async fn mutation_times_out_before_pending_ack_and_releases_later_mutations() {
    let (account, socket) = connected_opts(timeout_opts()).await;
    let first = tokio::time::timeout(Duration::from_millis(100), account.mutate("spacemolt", "jump", Some(json!({ "target_system": "a" })))).await.expect("self timeout");
    assert!(matches!(first.expect_err("timeout"), ClientError::Timeout(m) if m.contains("No response to mutation") && m.contains("within 20ms")));
    socket.reply_pending(&socket.last_request_id(), "jump", "late");
    let second = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "b" })));
    socket.reply_mutation(&socket.last_request_id(), "jump", 2, json!({ "location": { "system_id": "b" } }));
    assert_eq!(second.await.expect("second").delta["location"]["system_id"], json!("b"));
}

#[tokio::test]
async fn mutation_times_out_after_pending_ack_and_late_result_does_not_wedge_lane() {
    let (account, socket) = connected_opts(timeout_opts()).await;
    let first = account.mutate("spacemolt", "mine", None);
    let first_id = socket.last_request_id();
    socket.reply_pending(&first_id, "mine", "queued");
    let result = tokio::time::timeout(Duration::from_millis(100), first).await.expect("self timeout");
    assert!(matches!(result.expect_err("timeout"), ClientError::Timeout(m) if m.contains("No action_result for mutation") && m.contains("within 20ms of its ack")));
    socket.reply_action(&first_id, "mine", 5, json!({ "cargo": { "ore": 1 } }));
    let second = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "b" })));
    socket.reply_mutation(&socket.last_request_id(), "jump", 6, json!({ "location": { "system_id": "b" } }));
    assert_eq!(second.await.expect("second").delta["location"]["system_id"], json!("b"));
}

#[tokio::test]
async fn mutations_are_serialized_per_account() {
    let (account, socket) = connected_opts(timeout_opts()).await;
    let first = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "a" })));
    let a2 = account.clone();
    let second = tokio::spawn(async move { a2.mutate("spacemolt", "jump", Some(json!({ "target_system": "b" }))).await });
    tokio::task::yield_now().await;
    let jumps = || socket.sent().into_iter().filter(|f| f.action == "jump").collect::<Vec<_>>();
    assert_eq!(jumps().len(), 1);
    socket.reply_mutation(&jumps()[0].request_id.clone().unwrap(), "jump", 1, json!({ "location": { "system_id": "a" } }));
    first.await.expect("first");
    tokio::task::yield_now().await;
    assert_eq!(jumps().len(), 2);
    socket.reply_mutation(&jumps()[1].request_id.clone().unwrap(), "jump", 2, json!({ "location": { "system_id": "b" } }));
    assert_eq!(second.await.unwrap().expect("second").delta["location"]["system_id"], json!("b"));
}

#[tokio::test]
async fn cancelling_active_mutation_releases_next_waiter() {
    let (account, socket) = connected_opts(timeout_opts()).await;
    let first = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "a" })));
    assert_eq!(socket.sent().iter().filter(|f| f.action == "jump").count(), 1);
    let a2 = account.clone();
    let second = tokio::spawn(async move { a2.mutate("spacemolt", "jump", Some(json!({ "target_system": "b" }))).await });
    tokio::task::yield_now().await;
    drop(first);
    tokio::task::yield_now().await;
    let jumps: Vec<_> = socket.sent().into_iter().filter(|f| f.action == "jump").collect();
    assert_eq!(jumps.len(), 2, "the queued mutation should start after cancellation");
    socket.reply_mutation(&jumps[1].request_id.clone().unwrap(), "jump", 2, json!({ "location": { "system_id": "b" } }));
    assert_eq!(second.await.unwrap().expect("second").delta["location"]["system_id"], json!("b"));
}
