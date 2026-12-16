mod mock_socket;

use std::sync::{Arc, Mutex};

use mock_socket::{base_account_options, connected, connected_opts};
use serde_json::{json, Value};
use spacemolt_lib_rs::account::{AccountOptions, CommandResult, LoginParams, RegisterParams, StorageTarget::*};
use spacemolt_lib_rs::auth::AuthCredentials;
use spacemolt_lib_rs::errors::ClientError;
use spacemolt_lib_rs::events::ListenerId;
use spacemolt_lib_rs::protocol::{RawFrame, StateSection};

fn json_frame(kind: &str, payload: Value) -> String {
    serde_json::to_string(&RawFrame { kind: kind.into(), request_id: None, payload: Some(payload) }).expect("frame")
}

#[tokio::test]
async fn connect_records_welcome_payload() {
    let (account, socket) = connected().await;
    assert_eq!(socket.url(), "ws://mock/ws/v2");
    let w = account.welcome().expect("welcome");
    assert_eq!((w.version.as_str(), w.tick_rate), ("0.452.0", 5));
}

#[tokio::test]
async fn query_sends_frame_and_resolves_on_result() {
    let (account, socket) = connected().await;
    let pending = account.query("spacemolt", "get_status", None);
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "You are in Sol.", "structuredContent": { "credits": 5000 } }));
    let res = pending.await.expect("query");
    let sent = socket.sent();
    assert_eq!((sent[0].tool.as_str(), sent[0].action.as_str()), ("spacemolt", "get_status"));
    assert_eq!((res.result, res.structured_content), (json!("You are in Sol."), Some(json!({ "credits": 5000 }))));
}

#[tokio::test]
async fn mutation_fires_ack_applies_delta_before_resolving() {
    let (account, socket) = connected().await;
    let ack_seen = Arc::new(Mutex::new(None));
    let a = Arc::clone(&ack_seen);
    let pending = account.mutate_with_ack("spacemolt", "jump", Some(json!({ "target_system": "sol" })), move |ack| *a.lock().unwrap() = Some(ack));
    socket.reply_mutation(&socket.last_request_id(), "jump", 1523, json!({ "ship": { "fuel": 60 }, "queue": { "has_pending": false } }));
    let res = pending.await.expect("mutation");
    assert_eq!((ack_seen.lock().unwrap().as_ref().unwrap().command.as_str(), res.tick), ("jump", 1523));
    assert_eq!((&res.delta["ship"]["fuel"], &account.state_snapshot()["ship"]["fuel"], &account.state_snapshot()["queue"]["has_pending"]), (&json!(60), &json!(60), &json!(false)));
}

#[tokio::test]
async fn automatic_dock_transition_refreshes_authoritative_location() {
    let (account, socket) = connected().await;
    let pending = account.mutate("spacemolt", "repair", None);
    let id = socket.last_request_id();
    socket.reply_pending(&id, "repair", "queued");
    socket.send_frame("action_result", Some(id), json!({ "command": "repair", "tick": 1524, "auto_docked": true, "result": { "details": { "repaired": true } } }));
    let task = tokio::spawn(pending);
    socket.wait_sent(2).await;
    let sent = socket.sent();
    assert_eq!((sent[1].tool.as_str(), sent[1].action.as_str()), ("spacemolt", "get_location"));
    socket.reply_structured(json!({ "system_id": "sol", "poi_id": "earth_station", "docked_at": "earth_station" }));
    assert!(task.await.unwrap().expect("mutation").auto_docked);
    assert_eq!(account.state_snapshot()["location"]["docked_at"], json!("earth_station"));
}

#[tokio::test]
async fn state_change_listeners_receive_action_result_sections_with_isolation() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    account.on_state_change(|_| panic!("listener failed"));
    account.on_state_change(move |c| s.lock().unwrap().extend_from_slice(c));
    let pending = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "sol" })));
    socket.reply_mutation(&socket.last_request_id(), "jump", 1523, json!({ "ship": { "fuel": 60 }, "queue": { "has_pending": false } }));
    pending.await.expect("mutation");
    assert_eq!(*seen.lock().unwrap(), vec![StateSection::Ship, StateSection::Queue]);
}

#[tokio::test]
async fn mutation_rejects_on_action_error_with_command_and_tick() {
    let (account, socket) = connected().await;
    let pending = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "nowhere" })));
    let id = socket.last_request_id();
    socket.reply_pending(&id, "jump", "queued");
    socket.send_frame("action_error", Some(id), json!({ "command": "jump", "tick": 1530, "code": "invalid_target", "message": "unreachable" }));
    match pending.await.expect_err("action error") {
        ClientError::Server(e) => assert_eq!((e.code.as_str(), e.command.as_deref(), e.tick), ("invalid_target", Some("jump"), Some(1530))),
        other => panic!("expected server error, got {other:?}"),
    }
}

#[tokio::test]
async fn generic_error_rejects_query_and_preserves_pending_command() {
    let (account, socket) = connected().await;
    let pending = account.query("spacemolt", "get_status", None);
    socket.send_frame("error", Some(socket.last_request_id()), json!({ "code": "action_pending", "message": "already queued", "pending_command": "jump" }));
    match pending.await.expect_err("error") {
        ClientError::Server(e) => assert_eq!((e.code.as_str(), e.pending_command.as_deref()), ("action_pending", Some("jump"))),
        other => panic!("expected server error, got {other:?}"),
    }
}

#[tokio::test]
async fn unknown_push_frames_bypass_correlator_and_emit_events() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    let _id: ListenerId = account.on("chat_message", move |p| s.lock().unwrap().push(p["content"].as_str().unwrap_or_default().to_string()));
    socket.send_push("chat_message", json!({ "content": "still alive" }));
    assert_eq!(*seen.lock().unwrap(), vec!["still alive".to_string()]);
}

#[tokio::test]
async fn push_with_unknown_request_id_still_emits_event() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    account.on("chat_message", move |p| s.lock().unwrap().push(p["content"].as_str().unwrap_or_default().to_string()));
    socket.send_frame("chat_message", Some("not-pending".into()), json!({ "content": "push" }));
    assert_eq!(*seen.lock().unwrap(), vec!["push".to_string()]);
}

#[tokio::test]
async fn nested_pending_ack_waits_for_action_result() {
    let (account, socket) = connected().await;
    let ack_seen = Arc::new(Mutex::new(None));
    let a = Arc::clone(&ack_seen);
    let pending = account.mutate_with_ack("spacemolt", "jump", Some(json!({ "target_system": "sol" })), move |ack| *a.lock().unwrap() = Some(ack));
    let id = socket.last_request_id();
    socket.send_frame("result", Some(id.clone()), json!({ "result": "pending", "structuredContent": { "details": { "pending": true, "command": "jump", "message": "queued nested" }, "location": {} } }));
    assert_eq!(ack_seen.lock().unwrap().as_ref().unwrap().message, "queued nested");
    socket.reply_action(&id, "jump", 8, json!({ "location": { "system_id": "sol" } }));
    let res = pending.await.expect("mutation");
    assert_eq!((res.command.as_str(), &res.delta["location"]["system_id"]), ("jump", &json!("sol")));
}

#[tokio::test]
async fn mutation_result_without_pending_resolves_synchronously() {
    let (account, socket) = connected().await;
    let pending = account.mutate("spacemolt", "jump", Some(json!({ "target_system": "sol" })));
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "quote", "structuredContent": { "dry_run": true, "command": "jump" } }));
    let res = pending.await.expect("sync mutation");
    assert_eq!((res.command.as_str(), res.tick, res.delta), ("jump", 0, json!({ "details": { "dry_run": true, "command": "jump" } })));
}

#[tokio::test]
async fn logged_in_seeds_state_and_marks_authenticated() {
    let (account, socket) = connected().await;
    socket.send_push("logged_in", json!({ "player": { "username": "Nova", "credits": 42 }, "ship": { "class_id": "shuttle" } }));
    assert!(account.authenticated() && account.state_snapshot()["player"]["username"] == "Nova" && account.state().credits() == Some(42));
}

#[tokio::test]
async fn login_sends_auth_frame_and_resolves_on_logged_in() {
    let (account, socket) = connected().await;
    let pending = account.login(LoginParams { username: "Nova".into(), password: "pw".into() });
    let sent = socket.sent();
    assert_eq!((sent[0].tool.as_str(), sent[0].action.as_str(), &sent[0].payload), ("spacemolt_auth", "login", &Some(json!({ "username": "Nova", "password": "pw" }))));
    socket.send_frame("logged_in", sent[0].request_id.clone(), json!({ "player": { "username": "Nova", "credits": 5000 }, "ship": { "class_id": "shuttle" } }));
    assert_eq!(pending.await.expect("login")["player"]["username"], json!("Nova"));
    assert!(account.authenticated() && account.state().credits() == Some(5000));
}

#[tokio::test]
async fn authenticate_with_seed_state_fetches_status_before_resolving() {
    let (account, socket) = connected_opts(AccountOptions { seed_state: true, ..base_account_options() }).await;
    let task = tokio::spawn(account.authenticate(AuthCredentials::LoginToken { token: "tok_1".into() }));
    assert_eq!(socket.sent()[0].action, "login_token");
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({ "player": { "id": "player_1", "username": "Nova" } }));
    socket.wait_sent(2).await;
    assert_eq!((socket.sent()[1].tool.as_str(), socket.sent()[1].action.as_str()), ("spacemolt", "get_status"));
    socket.reply_structured(json!({ "player": { "id": "player_1", "username": "Nova", "credits": 42 }, "ship": { "fuel": 80, "max_fuel": 100 }, "location": { "system_id": "sol", "poi_id": "earth_station" } }));
    task.await.unwrap().expect("auth");
    assert_eq!((&account.state_snapshot()["location"]["system_id"], &account.state_snapshot()["ship"]["fuel"]), (&json!("sol"), &json!(80)));
}

#[tokio::test]
async fn login_rejects_with_typed_error_on_auth_failure() {
    let (account, socket) = connected().await;
    let pending = account.login(LoginParams { username: "Nova".into(), password: "wrong".into() });
    socket.send_frame("error", Some(socket.last_request_id()), json!({ "code": "invalid_credentials", "message": "bad password" }));
    match pending.await.expect_err("auth error") {
        ClientError::Server(e) => assert_eq!((e.code.as_str(), e.message.as_str()), ("invalid_credentials", "bad password")),
        other => panic!("expected server error, got {other:?}"),
    }
    assert!(!account.authenticated());
}

#[tokio::test]
async fn register_resolves_with_generated_credentials_and_state() {
    let (account, socket) = connected().await;
    let pending = account.register(RegisterParams { username: "Nova".into(), empire: "solarian".into(), registration_code: "code".into() });
    let sent = socket.sent();
    assert_eq!((sent[0].tool.as_str(), sent[0].action.as_str(), &sent[0].payload), ("spacemolt_auth", "register", &Some(json!({ "username": "Nova", "empire": "solarian", "registration_code": "code" }))));
    socket.send_push("registered", json!({ "password": "deadbeef", "player_id": "plr_1" }));
    socket.send_push("logged_in", json!({ "ship": { "class_id": "shuttle" } }));
    let r = pending.await.expect("register");
    assert_eq!((r.password.as_str(), r.player_id.as_str(), &r.state["ship"]["class_id"], account.authenticated()), ("deadbeef", "plr_1", &json!("shuttle"), true));
}

#[tokio::test]
async fn register_rejects_if_logged_in_arrives_without_credentials() {
    let (account, socket) = connected().await;
    let pending = account.register(RegisterParams { username: "Nova".into(), empire: "solarian".into(), registration_code: "code".into() });
    socket.send_push("logged_in", json!({ "ship": { "class_id": "shuttle" } }));
    assert!(matches!(pending.await.expect_err("missing"), ClientError::Server(e) if e.code == "missing_credentials"));
}

#[tokio::test]
async fn register_rejects_blank_required_fields_without_sending_a_frame() {
    let (account, socket) = connected().await;
    let err = account.register(RegisterParams { username: "Nova".into(), empire: "solarian".into(), registration_code: "  ".into() }).await.expect_err("blank");
    assert!(matches!(err, ClientError::Server(e) if e.code == "invalid_registration") && socket.sent().is_empty());
}

#[tokio::test]
async fn socket_close_rejects_pending_auth() {
    let (account, socket) = connected().await;
    let pending = account.login(LoginParams { username: "Nova".into(), password: "pw".into() });
    socket.close(1006, "rejected");
    assert!(matches!(pending.await.expect_err("closed"), ClientError::ConnectionClosed(e) if e.code == Some(1006) && e.reason.as_deref() == Some("rejected")));
}

#[tokio::test]
async fn auth_rejects_when_another_auth_exchange_is_pending() {
    let (account, socket) = connected().await;
    let _pending = account.login(LoginParams { username: "Nova".into(), password: "pw".into() });
    let err = account.register(RegisterParams { username: "Alt".into(), empire: "solarian".into(), registration_code: "code".into() }).await.expect_err("pending");
    assert!(matches!(err, ClientError::Server(e) if e.code == "auth_in_progress") && socket.sent().len() == 1);
}

#[tokio::test]
async fn auth_rejects_when_already_authenticated() {
    let (account, socket) = connected().await;
    socket.send_push("logged_in", json!({ "player": { "username": "Nova" } }));
    let err = account.login(LoginParams { username: "Nova".into(), password: "pw".into() }).await.expect_err("already auth");
    assert!(matches!(err, ClientError::Server(e) if e.code == "already_authenticated") && socket.sent().is_empty());
}

#[tokio::test]
async fn validation_errors_do_not_send_frames() {
    let (account, socket) = connected().await;
    assert!(matches!(account.query("spacemolt", "jump", Some(json!({ "target_system": "sol" }))).await.expect_err("k"), ClientError::UnknownAction(_)));
    assert!(matches!(account.mutate("spacemolt", "get_status", None).await.expect_err("k"), ClientError::UnknownAction(_)));
    assert!(matches!(account.send("spacemolt", "definitely_not_real", None).await.expect_err("k"), ClientError::UnknownAction(_)));
    assert!(socket.sent().is_empty());
}

#[tokio::test]
async fn in_flight_requests_reject_when_socket_closes() {
    let (account, socket) = connected().await;
    let pending = account.query("spacemolt", "get_status", None);
    socket.close(1006, "rejected");
    assert!(matches!(pending.await.expect_err("closed"), ClientError::ConnectionClosed(e) if e.code == Some(1006) && e.reason.as_deref() == Some("rejected")));
}

#[tokio::test]
async fn newline_delimited_raw_message_routes_each_frame_and_drops_bad_lines() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    account.on("chat_message", move |p| s.lock().unwrap().push(p["content"].as_str().unwrap_or_default().to_string()));
    socket.server_send_raw(&[json_frame("chat_message", json!({ "content": "before" })), "not valid json{{{".into(), json_frame("chat_message", json!({ "content": "after" }))].join("\n"));
    assert_eq!(*seen.lock().unwrap(), vec!["before".to_string(), "after".to_string()]);
}

#[tokio::test]
async fn malformed_unicode_raw_message_is_dropped_without_panicking() {
    let (_account, socket) = connected().await;
    let malformed = format!("{}{{{{", "a".to_string() + &"😀".repeat(100));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| socket.server_send_raw(&malformed))).is_ok());
}

#[tokio::test]
async fn send_dispatches_by_generated_action_kind() {
    let (account, socket) = connected().await;
    let mutation = account.send("spacemolt", "jump", Some(json!({ "target_system": "sol" })));
    socket.reply_mutation(&socket.last_request_id(), "jump", 7, json!({ "location": { "system_id": "sol" } }));
    assert!(matches!(mutation.await.expect("mut"), CommandResult::Mutation(r) if r.delta["location"]["system_id"] == json!("sol")));
    let query = account.send("spacemolt", "get_status", None);
    socket.send_frame("result", Some(socket.last_request_id()), json!({ "result": "ok" }));
    assert!(matches!(query.await.expect("q"), CommandResult::Query(r) if r.result == json!("ok")));
}

#[tokio::test]
async fn station_and_storage_family_are_bound_to_request() {
    let (account, socket) = connected().await;
    socket.send_push("logged_in", json!({"player":{"id":"p","faction_id":"team"}}));
    let personal = json!({"action":"view_storage","base_id":"a","items":[],"ships":[],"locations":[],"hint":""});
    let faction = json!({"action":"view_faction_storage","base_id":"a","buckets":[],"faction_id":"other","faction_name":"other","faction_tag":"tag","credits":0,"items":[],"recent_activity":[],"hint":""});
    let mut matching = faction.clone();
    matching["faction_id"] = "team".into();
    for (target, station, reply, ok) in [
        (Personal, "b", personal.clone(), false), (Personal, "a", faction.clone(), false),
        (Faction, "a", personal.clone(), false), (Faction, "a", faction, false),
        (Personal, "a", personal, true), (Faction, "b", matching.clone(), false), (Faction, "a", matching, true),
    ] {
        let n = socket.sent().len();
        let task = tokio::spawn(account.refresh_storage(target, station));
        socket.wait_sent(n + 1).await;
        socket.reply_structured(reply);
        let result = task.await.unwrap();
        assert_eq!((result.is_ok(), account.storage(target, station).is_some()), (ok, ok), "{result:?}");
    }
}
