mod mock_socket;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mock_socket::{auto_serve_auth, wait_until, MockSocket, MockSocketFactory};
use serde_json::{json, Value};
use spacemolt_lib_rs::account::ReconnectOptions;
use spacemolt_lib_rs::auth::{AuthCredentials, CredentialStore, FileCredentialStore, MemoryCredentialStore, StoredAccount};
use spacemolt_lib_rs::client::{ConnectAllOptions, SpacemoltClient, SpacemoltClientOptions};
use spacemolt_lib_rs::{Account, ClientError, RegisterParams, RegisterResult};

fn client_options(factory: Arc<MockSocketFactory>) -> SpacemoltClientOptions {
    SpacemoltClientOptions {
        url: "ws://mock/ws/v2".into(), seed_state: false, connect_stagger_ms: 0,
        connect_batch_size: 100, connect_batch_wait_ms: 65_000, socket_factory: Some(factory), ..Default::default()
    }
}

async fn auto_serve_login(socket: &MockSocket, username: &str) { auto_serve_auth(socket, "login", username).await; }

async fn connect_single(factory: &MockSocketFactory, client: SpacemoltClient<MemoryCredentialStore>, id: &'static str) -> (SpacemoltClient<MemoryCredentialStore>, Account) {
    let task = tokio::spawn(async move { let a = client.connect(id).await.expect("connect"); (client, a) });
    factory.wait_sockets(1).await;
    auto_serve_login(&factory.get(0), id).await;
    task.await.expect("task")
}

async fn begin_registration(factory: &MockSocketFactory, client: SpacemoltClient<MemoryCredentialStore>) -> (tokio::task::JoinHandle<(SpacemoltClient<MemoryCredentialStore>, Result<(Account, RegisterResult), ClientError>)>, MockSocket) {
    let task = tokio::spawn(async move {
        let r = client.register(RegisterParams { username: "Nova".into(), empire: "solarian".into(), registration_code: "code".into() }).await;
        (client, r)
    });
    factory.wait_sockets(1).await;
    let socket = factory.get(0);
    socket.send_welcome();
    socket.wait_sent(1).await;
    assert_eq!(socket.sent()[0].action, "register");
    (task, socket)
}

fn finish_registration(socket: &MockSocket, state: Value) {
    socket.send_push("registered", json!({ "password": "generated", "player_id": "plr_1" }));
    socket.send_push("logged_in", state);
}

#[test]
fn memory_credential_store_put_get_list_remove() {
    let mut store = MemoryCredentialStore::default();
    let creds = AuthCredentials::Login { username: "Nova".into(), password: "pw".into() };
    store.put(StoredAccount { id: "Nova".into(), credentials: creds.clone(), player_id: None }).expect("put");
    assert_eq!((&store.get("Nova").expect("stored").credentials, store.list().len()), (&creds, 1));
    assert!(store.remove("Nova").is_some() && store.get("Nova").is_none());
}

#[test]
fn file_credential_store_round_trips_through_disk() {
    let path = std::env::temp_dir().join(format!("spacemolt-lib-rs-credentials-{}.json", uuid::Uuid::new_v4()));
    let mut store = FileCredentialStore::open(&path).expect("open");
    store.put(StoredAccount { id: "Nova".into(), credentials: AuthCredentials::Login { username: "Nova".into(), password: "pw".into() }, player_id: Some("plr_1".into()) }).unwrap();
    store.put(StoredAccount { id: "Clerked".into(), credentials: AuthCredentials::Clerk { player_id: "plr_2".into(), api_key: "sk_test".into(), http_base_url: "https://game.spacemolt.com".into() }, player_id: Some("plr_2".into()) }).unwrap();
    let mut reopened = FileCredentialStore::open(&path).expect("reopen");
    assert_eq!(reopened.list().into_iter().map(|a| a.id.clone()).collect::<Vec<_>>(), vec!["Nova".to_string(), "Clerked".to_string()]);
    assert_eq!(reopened.get("Nova").unwrap().credentials, AuthCredentials::Login { username: "Nova".into(), password: "pw".into() });
    assert!(reopened.remove("Nova").is_some());
    let reopened = FileCredentialStore::open(&path).expect("reopen after remove");
    assert!(reopened.get("Nova").is_none() && reopened.get("Clerked").is_some());
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn connect_retries_failed_startup_before_authenticating_stored_account() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    opts.connect_retry = Some(ReconnectOptions { max_retries: Some(2), base_delay_ms: 1, max_delay_ms: 1 });
    let client = SpacemoltClient::new(opts, MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let task = tokio::spawn(async move { let a = client.connect("Nova").await.expect("connect"); (client, a) });
    factory.wait_sockets(1).await;
    factory.get(0).close(4003, "connection_rate_limited retry_after=0");
    factory.wait_sockets(2).await;
    auto_serve_login(&factory.get(1), "Nova").await;
    let (client, account) = task.await.expect("task");
    assert!(account.authenticated() && client.account("Nova").unwrap().id() == Some("Nova") && factory.len() == 2);
}

#[tokio::test]
async fn connect_authenticates_a_stored_account_and_captures_player_id() {
    let factory = Arc::new(MockSocketFactory::new());
    let client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let (client, account) = connect_single(&factory, client, "Nova").await;
    assert!(account.authenticated() && account.id() == Some("Nova") && client.account("Nova").unwrap().id() == Some("Nova"));
    assert_eq!(client.credential_store().get("Nova").unwrap().player_id.as_deref(), Some("plr_Nova"));
}

#[tokio::test]
async fn connect_all_connects_every_stored_account_and_reports_incrementally() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    client.add_login("Rex", "pw");
    let (persistent, per_call) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let (p, pc) = (Arc::clone(&persistent), Arc::clone(&per_call));
    client.on_account_connected(move |a| p.lock().unwrap().push(a.id().unwrap_or_default().to_string()));
    let task = tokio::spawn(async move {
        let accounts = client.connect_all(ConnectAllOptions::new(move |a| pc.lock().unwrap().push(a.id().unwrap_or_default().to_string()))).await;
        (client, accounts)
    });
    factory.wait_sockets(1).await;
    auto_serve_login(&factory.get(0), "Nova").await;
    wait_until("per_call Nova", || per_call.lock().unwrap().as_slice() == ["Nova"]).await;
    factory.wait_sockets(2).await;
    auto_serve_login(&factory.get(1), "Rex").await;
    let (client, accounts) = task.await.expect("task");
    let mut ids = client.ids();
    ids.sort();
    assert_eq!((accounts.len(), ids), (2, vec!["Nova".to_string(), "Rex".to_string()]));
    assert_eq!((&*persistent.lock().unwrap(), &*per_call.lock().unwrap()), (&vec!["Nova".to_string(), "Rex".to_string()], &vec!["Nova".to_string(), "Rex".to_string()]));
}

#[tokio::test]
async fn connect_all_pauses_between_batches_only_after_batch_size_is_exceeded() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    (opts.connect_stagger_ms, opts.connect_batch_size, opts.connect_batch_wait_ms) = (1, 2, 150);
    let client = SpacemoltClient::new(opts, MemoryCredentialStore::default());
    for id in ["A", "B", "C"] { client.add_login(id, "pw"); }
    let task = tokio::spawn(async move { let accounts = client.connect_all(ConnectAllOptions::default()).await; (client, accounts) });
    let mut created_at = Vec::new();
    for i in 0..3 {
        factory.wait_sockets(i + 1).await;
        created_at.push(std::time::Instant::now());
        auto_serve_login(&factory.get(i), &format!("acct{i}")).await;
    }
    assert_eq!(task.await.expect("task").1.len(), 3);
    assert!(created_at[1].duration_since(created_at[0]) < Duration::from_millis(100));
    assert!(created_at[2].duration_since(created_at[1]) >= Duration::from_millis(140));
}

#[tokio::test]
async fn connect_all_skips_one_failed_account_without_aborting_the_fleet() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    opts.connect_retry = None;
    let client = SpacemoltClient::new(opts, MemoryCredentialStore::default());
    for id in ["Nova", "Bad", "Rex"] { client.add_login(id, "pw"); }
    let task = tokio::spawn(async move { let accounts = client.connect_all(ConnectAllOptions::default()).await; (client, accounts) });
    factory.wait_sockets(1).await;
    auto_serve_login(&factory.get(0), "Nova").await;
    factory.wait_sockets(2).await;
    factory.get(1).close(1006, "abnormal");
    factory.wait_sockets(3).await;
    auto_serve_login(&factory.get(2), "Rex").await;
    let (client, accounts) = task.await.expect("task");
    let mut ids = client.ids();
    ids.sort();
    assert!(accounts.len() == 2 && client.account("Bad").is_none() && ids == vec!["Nova", "Rex"]);
}

#[tokio::test]
async fn remove_closes_forgets_and_removes_credentials() {
    let factory = Arc::new(MockSocketFactory::new());
    let client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let (client, _account) = connect_single(&factory, client, "Nova").await;
    client.remove("Nova");
    assert!(client.account("Nova").is_none() && client.credential_store().get("Nova").is_none());
}

#[tokio::test]
async fn reconnect_after_unexpected_close_reuses_same_account_instance() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let reconnected = Arc::new(Mutex::new(Vec::new()));
    let r = Arc::clone(&reconnected);
    client.on_account_reconnected(move |a| r.lock().unwrap().push(a.id().unwrap_or_default().to_string()));
    let (client, account) = connect_single(&factory, client, "Nova").await;
    factory.get(0).close(1006, "abnormal");
    factory.wait_sockets(2).await;
    auto_serve_login(&factory.get(1), "Nova").await;
    wait_until("reconnected", || !reconnected.lock().unwrap().is_empty()).await;
    assert_eq!(*reconnected.lock().unwrap(), vec!["Nova".to_string()]);
    assert!(client.account("Nova").unwrap().id() == account.id() && account.authenticated());
}

#[tokio::test]
async fn reconnect_retries_when_reconnect_socket_drops_before_auth_completes() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    opts.connect_retry = Some(ReconnectOptions { max_retries: Some(2), base_delay_ms: 1, max_delay_ms: 1 });
    let client = SpacemoltClient::new(opts, MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let (client, account) = connect_single(&factory, client, "Nova").await;
    factory.get(0).close(1006, "abnormal");
    factory.wait_sockets(2).await;
    let first_reconnect = factory.get(1);
    first_reconnect.send_welcome();
    first_reconnect.wait_sent(1).await;
    assert_eq!(first_reconnect.sent()[0].action, "login");
    first_reconnect.close(1006, "abnormal");
    factory.wait_sockets(3).await;
    auto_serve_login(&factory.get(2), "Nova").await;
    wait_until("reconnected account", || account.authenticated()).await;
    assert_eq!((factory.len(), client.account("Nova").unwrap().id()), (3, account.id()));
}

#[tokio::test]
async fn terminal_close_removes_account_and_notifies_disconnected_without_reconnect() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    client.add_login("Nova", "pw");
    let disconnected = Arc::new(Mutex::new(Vec::new()));
    let d = Arc::clone(&disconnected);
    client.on_account_disconnected(move |id, err| d.lock().unwrap().push((id, err.code)));
    let (client, _account) = connect_single(&factory, client, "Nova").await;
    factory.get(0).close(4001, "session_replaced");
    wait_until("disconnected", || !disconnected.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(*disconnected.lock().unwrap(), vec![("Nova".to_string(), Some(4001))]);
    assert!(client.account("Nova").is_none() && factory.len() == 1);
}

#[tokio::test]
async fn mass_reconnects_are_paced_by_client_batch_settings() {
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    (opts.connect_stagger_ms, opts.connect_batch_size, opts.connect_batch_wait_ms) = (1, 2, 150);
    let client = SpacemoltClient::new(opts, MemoryCredentialStore::default());
    for id in ["A", "B", "C"] { client.add_login(id, "pw"); }
    let task = tokio::spawn(async move { let accounts = client.connect_all(ConnectAllOptions::default()).await; (client, accounts) });
    for i in 0..3 { factory.wait_sockets(i + 1).await; auto_serve_login(&factory.get(i), &format!("acct{i}")).await; }
    assert_eq!(task.await.expect("task").1.len(), 3);
    for i in 0..3 { factory.get(i).close(1006, "abnormal"); }
    factory.wait_sockets(5).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(factory.len(), 5);
    factory.wait_sockets(6).await;
    for i in 0..3 { auto_serve_login(&factory.get(3 + i), &format!("acct{i}")).await; }
}

#[tokio::test]
async fn registration_with_complete_login_state_is_ready_without_refresh() {
    let factory = Arc::new(MockSocketFactory::new());
    let client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    let (task, socket) = begin_registration(&factory, client).await;
    finish_registration(&socket, json!({"player":{"id":"plr_1","username":"Nova"},"ship":{"class_id":"shuttle"},"location":{"system_id":"sol","poi_id":"earth_station"}}));
    let (client, result) = task.await.expect("task");
    let (account, result) = result.expect("ready account");
    assert_eq!((socket.sent().len(), account.player().and_then(|p| p.id), account.location().and_then(|l| l.system_id)), (1, Some("plr_1".into()), Some("sol".into())));
    assert_eq!(result.state["location"]["poi_id"], json!("earth_station"));
    let store = client.credential_store();
    let stored = store.get("Nova").expect("credentials");
    assert_eq!(stored.player_id.as_deref(), Some("plr_1"));
    assert!(matches!(&stored.credentials, AuthCredentials::Login { username, password } if username == "Nova" && password == "generated"));
}

#[tokio::test]
async fn registration_hydrates_incomplete_login_state_before_returning() {
    let factory = Arc::new(MockSocketFactory::new());
    let client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    let (task, socket) = begin_registration(&factory, client).await;
    finish_registration(&socket, json!({"player":{"id":"plr_1","username":"Nova"},"ship":{"class_id":"shuttle"}}));
    socket.wait_sent(2).await;
    assert_eq!(socket.sent()[1].action, "get_status");
    socket.reply_structured(json!({"player":{"id":"plr_1","username":"Nova"},"ship":{"class_id":"shuttle"},"location":{"system_id":"sol","poi_id":"earth_station"}}));
    let (account, _) = task.await.expect("task").1.expect("hydrated");
    assert_eq!(account.location().and_then(|l| l.poi_id), Some("earth_station".into()));
}

#[tokio::test]
async fn registration_returns_recovery_credentials_when_hydration_has_no_location() {
    let factory = Arc::new(MockSocketFactory::new());
    let client = SpacemoltClient::new(client_options(factory.clone()), MemoryCredentialStore::default());
    let (task, socket) = begin_registration(&factory, client).await;
    finish_registration(&socket, json!({ "player": { "id": "plr_1", "username": "Nova" } }));
    socket.wait_sent(2).await;
    socket.reply_structured(json!({ "player": { "id": "plr_1", "username": "Nova" } }));
    let (client, result) = task.await.expect("task");
    match result.expect_err("not ready") {
        ClientError::PostRegistration { username, password, player_id, message } => {
            assert_eq!((username.as_str(), password.as_str(), player_id.as_str()), ("Nova", "generated", "plr_1"));
            assert!(message.contains("no system location"));
        }
        other => panic!("expected recoverable error, got {other:?}"),
    }
    assert!(client.account("Nova").is_none() && client.credential_store().get("Nova").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintenance_storm_recovers_one_socket_per_account_and_rejects_retired_frames() {
    const N: usize = 100;
    let factory = Arc::new(MockSocketFactory::new());
    let mut opts = client_options(factory.clone());
    (opts.connect_batch_size, opts.connect_batch_wait_ms) = (10, 10);
    let client = Arc::new(SpacemoltClient::new(opts, MemoryCredentialStore::default()));
    let mut callers = tokio::task::JoinSet::new();
    for i in 0..N {
        let name = format!("sample-{i}");
        client.add_login(&name, "sample");
        for _ in 0..2 {
            let (c, n) = (client.clone(), name.clone());
            callers.spawn(async move { c.connect(&n).await.unwrap() });
        }
    }
    let serve = |offset: usize| {
        let factory = factory.clone();
        async move {
            let mut tasks = tokio::task::JoinSet::new();
            for i in offset..offset + N {
                factory.wait_sockets(i + 1).await;
                let s = factory.get(i);
                tasks.spawn(async move {
                    s.send_welcome();
                    s.wait_sent(1).await;
                    let f = s.sent().remove(0);
                    assert_eq!(f.action, "login");
                    let name = f.payload.unwrap()["username"].as_str().unwrap().to_owned();
                    s.send_frame("logged_in", f.request_id, json!({"player":{"id":name,"username":name,"credits":80},"location":{"system_id":"current"},"cargo":[]}));
                });
            }
            while let Some(t) = tasks.join_next().await { t.unwrap(); }
        }
    };
    serve(0).await;
    while let Some(c) = callers.join_next().await { assert!(c.unwrap().ready()); }
    assert_eq!(factory.len(), N);
    let original = client.accounts();
    let start = std::time::Instant::now();
    for i in 0..N { factory.get(i).close(1006, "maintenance"); }
    assert!(original.iter().all(|a| !a.ready()));
    serve(N).await;
    wait_until("all restored", || original.iter().all(|a| a.ready())).await;
    for i in 0..N {
        factory.get(i).send_push("action_result", json!({"command":"deposit","tick":400,"result":{"credits":4,"location":{"system_id":"retired"},"cargo":[{}]}}));
    }
    for a in original {
        let st = a.state_snapshot();
        assert_eq!((&st["player"]["credits"], &st["location"]["system_id"], &st["cargo"]), (&json!(80), &json!("current"), &json!([])));
    }
    let frames: usize = (0..factory.len()).map(|i| factory.get(i).sent().len()).sum();
    assert_eq!((factory.len(), frames), (2 * N, 2 * N));
    eprintln!("{N} accounts, 200 concurrent callers, {frames} total login frames, 0 extra sockets, recovery {:?}", start.elapsed());
}
