mod mock_socket;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mock_socket::{MockSocket, MockSocketFactory};
use serde_json::{json, Value};
use spacemolt_lib_rs::account::{Account, AccountOptions, LoginParams, ReconnectOptions};
use spacemolt_lib_rs::auth::AuthCredentials;
use spacemolt_lib_rs::protocol::{RawFrame, StateSection, WelcomePayload};
use spacemolt_lib_rs::state::MarketItem;

fn welcome_payload() -> WelcomePayload {
    WelcomePayload {
        version: "0.452.0".to_string(),
        release_date: "2026-06-20".to_string(),
        release_notes: Vec::new(),
        tick_rate: 5,
        current_tick: 1,
        server_time: 1,
        motd: None,
        game_info: String::new(),
        website: String::new(),
        help_text: String::new(),
        terms: String::new(),
    }
}

fn test_options() -> AccountOptions {
    AccountOptions {
        url: "ws://mock/ws/v2".to_string(),
        seed_state: false,
        query_timeout_ms: 250,
        mutation_timeout_ms: 250,
        fast_mutation_timeout_ms: 250,
        ..AccountOptions::default()
    }
}

async fn connected() -> (Account, MockSocket) {
    let factory = Arc::new(MockSocketFactory::new());
    connected_with_factory(test_options(), factory).await
}

async fn connected_with_factory(
    opts: AccountOptions,
    factory: Arc<MockSocketFactory>,
) -> (Account, MockSocket) {
    let account = Account::with_socket_factory(opts, factory.clone());
    account.connect().await.expect("connect");
    let socket = factory.latest();
    socket.server_send(RawFrame {
        kind: "welcome".to_string(),
        request_id: None,
        payload: Some(serde_json::to_value(welcome_payload()).expect("welcome")),
    });
    account.wait_for_welcome().await.expect("welcome");
    (account, socket)
}

async fn wait_for_sent_len(socket: &MockSocket, len: usize) {
    for _ in 0..100 {
        if socket.sent().len() >= len {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "timed out waiting for {len} sent frames; saw {}",
        socket.sent().len()
    );
}

async fn wait_for_socket_count(factory: &MockSocketFactory, len: usize) {
    for _ in 0..200 {
        if factory.len() >= len {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for {len} sockets; saw {}", factory.len());
}

async fn log_in(account: &Account, socket: &MockSocket) {
    let login = account.login(LoginParams {
        username: "Nova".to_string(),
        password: "pw".to_string(),
    });
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "logged_in".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({ "player": { "username": "Nova" } })),
    });
    login.await.expect("login");
}

fn market_snapshot() -> Value {
    json!({
        "action": "subscribe_market",
        "base_id": "earth_station",
        "base_name": "Earth Station",
        "items": [
            { "item_id": "iron_ore", "sell_orders": [{ "price_each": 10, "quantity": 5 }], "buy_orders": [] },
            { "item_id": "water", "sell_orders": [{ "price_each": 2, "quantity": 100 }], "buy_orders": [] }
        ]
    })
}

fn observation_snapshot() -> Value {
    json!({
        "action": "subscribe_observation",
        "poi_id": "earth_station",
        "system_id": "sol",
        "active_scan": false,
        "unknown_signature": false,
        "nearby": [{ "player_id": "p1", "username": "Nova", "in_combat": false }],
        "ship_counts": {"earth_station": 1},
        "offline_collapsed": 4,
        "cloaked_contacts": []
    })
}

#[tokio::test]
async fn on_any_and_event_streams_receive_push_frames() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_for_handler = Arc::clone(&seen);
    account.on_any(move |frame| {
        seen_for_handler
            .lock()
            .expect("seen")
            .push(frame.kind.clone());
    });
    let mut stream = account.events("chat_message");

    socket.server_send(RawFrame {
        kind: "chat_message".to_string(),
        request_id: None,
        payload: Some(json!({ "content": "one" })),
    });
    socket.server_send(RawFrame {
        kind: "mining_yield".to_string(),
        request_id: None,
        payload: Some(json!({ "item_id": "iron_ore", "quantity": 3 })),
    });

    let chat = tokio::time::timeout(Duration::from_millis(100), stream.recv())
        .await
        .expect("stream event")
        .expect("stream still open");
    assert_eq!(chat["content"], "one");
    assert_eq!(
        *seen.lock().expect("seen"),
        vec!["chat_message".to_string(), "mining_yield".to_string()]
    );
}

#[tokio::test]
async fn subscribe_market_seeds_the_book_and_updates_merge_changed_items() {
    let (account, socket) = connected().await;

    let pending = account.subscribe_market();
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": market_snapshot()
        })),
    });

    let baseline = pending.await.expect("subscribe market");
    assert_eq!(baseline["base_id"], "earth_station");
    assert!(account.market_subscribed());
    assert_eq!(
        account.market("earth_station").expect("market").items.len(),
        2
    );

    socket.server_send(RawFrame {
        kind: "market_update".to_string(),
        request_id: None,
        payload: Some(json!({
            "base_id": "earth_station",
            "tick": 1600,
            "items": [
                { "item_id": "iron_ore", "sell_orders": [{ "price_each": 12, "quantity": 3 }], "buy_orders": [] }
            ]
        })),
    });

    let book = account.market("earth_station").expect("market");
    assert_eq!(book.tick, 1600);
    let MarketItem::Update(iron_ore) = &book.items["iron_ore"] else {
        panic!("iron ore should contain the latest market update");
    };
    assert_eq!(iron_ore.sell_orders[0].price_each, 12);
    let MarketItem::Snapshot(water) = &book.items["water"] else {
        panic!("water should retain its market snapshot");
    };
    assert_eq!(water.sell_orders[0].quantity, 100);
}

#[tokio::test]
async fn market_cache_drops_when_location_leaves_subscribed_base() {
    let (account, socket) = connected().await;
    let pending = account.subscribe_market();
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": market_snapshot()
        })),
    });
    pending.await.expect("subscribe market");
    assert!(account.market("earth_station").is_some());

    socket.server_send(RawFrame {
        kind: "action_result".to_string(),
        request_id: Some("undock-1".to_string()),
        payload: Some(json!({
            "command": "undock",
            "tick": 2,
            "result": { "location": { "poi_id": "earth_station", "docked_at": null } }
        })),
    });

    assert!(account.market("earth_station").is_none());
    assert!(!account.market_subscribed());
}

#[tokio::test]
async fn subscribe_observation_bridges_presence_into_location() {
    let (account, socket) = connected().await;
    socket.server_send(RawFrame {
        kind: "action_result".to_string(),
        request_id: Some("seed".to_string()),
        payload: Some(json!({
            "command": "dock",
            "tick": 1,
            "result": { "location": { "poi_id": "earth_station", "docked_at": "earth_station" } }
        })),
    });
    let changed = Arc::new(Mutex::new(Vec::new()));
    let changed_for_handler = Arc::clone(&changed);
    account.on_state_change(move |sections| {
        changed_for_handler
            .lock()
            .expect("changed")
            .extend_from_slice(sections);
    });

    let pending = account.subscribe_observation(false);
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": observation_snapshot()
        })),
    });

    pending.await.expect("subscribe observation");
    assert!(account.observation_subscribed());
    assert_eq!(
        account.state_snapshot()["location"]["nearby_players"][0]["username"],
        "Nova"
    );
    assert_eq!(
        account.state_snapshot()["location"]["nearby_player_count"],
        json!(1)
    );
    assert_eq!(
        *changed.lock().expect("changed"),
        vec![StateSection::Location]
    );

    socket.server_send(RawFrame {
        kind: "observation_update".to_string(),
        request_id: None,
        payload: Some(json!({
            "poi_id": "earth_station",
            "system_id": "sol",
            "tick": 5,
            "active_scan": false,
            "unknown_signature": false,
            "nearby_changed": [{ "player_id": "p2", "username": "Rex", "in_combat": true }],
            "nearby_departed": ["p1"]
        })),
    });

    let view = account.observation().expect("observation");
    assert_eq!(view.ship_counts.get("earth_station"), Some(&1));
    assert_eq!(account.state_snapshot()["location"]["offline_collapsed"], 4);
    socket.server_send(RawFrame {
        kind: "observation_update".into(),
        request_id: None,
        payload: Some(json!({
            "poi_id": "earth_station", "system_id": "sol", "tick": 6,
            "active_scan": false, "unknown_signature": false, "ship_counts": {}
        })),
    });
    assert!(account.observation().unwrap().ship_counts.is_empty());
    assert_eq!(
        account.state_snapshot()["location"]["nearby_players"][0]["username"],
        "Rex"
    );
    assert_eq!(
        serde_json::to_value(
            account
                .observation()
                .expect("observation")
                .nearby
                .get("p2")
                .expect("p2"),
        )
        .expect("serialize observed player")["username"],
        "Rex"
    );
    for poi in ["old_station", "earth_station"] {
        socket.server_send(RawFrame {
            kind: "observation_update".into(),
            request_id: None,
            payload: Some(json!({
                "poi_id": poi, "system_id": "sol", "tick": 7,
                "unknown_signature": false, "active_scan": false, "ended": true
            })),
        });
        assert_eq!(account.observation_subscribed(), poi != "earth_station");
        assert_eq!(account.observation().is_some(), poi != "earth_station");
    }
}

#[tokio::test]
async fn observation_cache_drops_when_location_leaves_subscribed_poi() {
    let (account, socket) = connected().await;
    socket.server_send(RawFrame {
        kind: "action_result".to_string(),
        request_id: Some("seed".to_string()),
        payload: Some(json!({
            "command": "dock",
            "tick": 1,
            "result": { "location": { "poi_id": "earth_station", "docked_at": "earth_station" } }
        })),
    });
    let pending = account.subscribe_observation(false);
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": observation_snapshot()
        })),
    });
    pending.await.expect("subscribe observation");
    assert!(account.observation().is_some());

    socket.server_send(RawFrame {
        kind: "action_result".to_string(),
        request_id: Some("travel-1".to_string()),
        payload: Some(json!({
            "command": "travel",
            "tick": 2,
            "result": { "location": { "poi_id": "mars_station", "docked_at": null } }
        })),
    });

    assert!(account.observation().is_none());
    assert!(!account.observation_subscribed());
}

#[tokio::test]
async fn reconnect_restores_active_market_subscription_before_reconnected_event() {
    let factory = Arc::new(MockSocketFactory::new());
    let (account, socket) = connected_with_factory(
        AccountOptions {
            reconnect: Some(ReconnectOptions {
                max_retries: Some(3),
                base_delay_ms: 1,
                max_delay_ms: 10,
            }),
            credentials: Some(AuthCredentials::Login {
                username: "Nova".to_string(),
                password: "pw".to_string(),
            }),
            ..test_options()
        },
        factory.clone(),
    )
    .await;
    log_in(&account, &socket).await;
    let pending = account.subscribe_market();
    let request_id = socket.last_request_id();
    socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(request_id),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": market_snapshot()
        })),
    });
    pending.await.expect("subscribe market");
    let reconnected = Arc::new(tokio::sync::Notify::new());
    let reconnected_for_handler = Arc::clone(&reconnected);
    account.on_reconnected(move || reconnected_for_handler.notify_one());

    socket.close(1006, "abnormal");
    wait_for_socket_count(&factory, 2).await;
    let reconnect_socket = factory.get(1);
    reconnect_socket.server_send(RawFrame {
        kind: "welcome".to_string(),
        request_id: None,
        payload: Some(serde_json::to_value(welcome_payload()).expect("welcome")),
    });
    wait_for_sent_len(&reconnect_socket, 1).await;
    assert_eq!(reconnect_socket.sent()[0].action, "login");
    let login_request = reconnect_socket.last_request_id();
    reconnect_socket.server_send(RawFrame {
        kind: "logged_in".to_string(),
        request_id: Some(login_request),
        payload: Some(json!({ "player": { "username": "Nova" } })),
    });
    wait_for_sent_len(&reconnect_socket, 2).await;
    assert_eq!(reconnect_socket.sent()[1].action, "subscribe_market");
    let market_request = reconnect_socket.last_request_id();
    reconnect_socket.server_send(RawFrame {
        kind: "result".to_string(),
        request_id: Some(market_request),
        payload: Some(json!({
            "result": "ok",
            "structuredContent": market_snapshot()
        })),
    });

    tokio::time::timeout(Duration::from_millis(500), reconnected.notified())
        .await
        .expect("reconnected notification");
    assert!(account.market_subscribed());
    assert!(account.market("earth_station").is_some());
}

#[tokio::test]
async fn recipient_refuel_updates_cached_ship_and_notifies_listeners() {
    let (account, socket) = connected().await;
    socket.server_send(RawFrame {
        kind: "action_result".into(),
        request_id: None,
        payload: Some(json!({"result":{"ship":{"id":"ship-a","fuel":75,"max_fuel":100}}})),
    });
    let changed = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&changed);
    account.on_state_change(move |sections| recorded.lock().unwrap().extend_from_slice(sections));
    for _ in 0..2 {
        socket.server_send(RawFrame {
            kind: "refueled_by".into(),
            request_id: None,
            payload: Some(json!({"source_player_id":"donor","source_username":"Donor",
                                 "fuel":10,"fuel_now":85,"fuel_max":100})),
        });
        assert_eq!(
            account.state_snapshot()["ship"],
            json!({"id":"ship-a","fuel":85,"max_fuel":100})
        );
    }
    assert!(changed.lock().unwrap().contains(&StateSection::Ship));
}

fn arrive(socket: &MockSocket, tick: u64, system: &str, poi: &str) {
    socket.server_send(RawFrame{kind:"action_result".into(),request_id:None,payload:Some(json!({
        "command":"travel","tick":tick,"result":{"location":{"system_id":system,"poi_id":poi,"docked_at":poi}}
    }))});
}

fn answer(socket: &MockSocket, body: Value) {
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: Some(socket.last_request_id()),
        payload: Some(json!({"result":"ok","structuredContent":body})),
    });
}

fn presence(socket: &MockSocket, tick: u64) {
    socket.server_send(RawFrame{kind:"observation_update".into(),request_id:None,payload:Some(json!({
        "poi_id":"earth_station","system_id":"sol","tick":tick,"active_scan":false,"unknown_signature":false,
        "nearby_departed":["p1"]
    }))});
}

#[tokio::test]
async fn nearby_tick_does_not_fence_movement_or_inflight_location_reads() {
    for read in ["push", "lean", "full"] {
        let (account, socket) = connected().await;
        arrive(&socket, 10, "sol", "earth_station");
        let sub = account.subscribe_observation(false);
        answer(&socket, observation_snapshot());
        sub.await.unwrap();
        let revision = account.state().section_revision(StateSection::Location);
        let task = if read == "push" {
            None
        } else {
            let client = account.clone();
            let task = tokio::spawn(async move {
                if read == "lean" {
                    client
                        .refresh_sections(&[StateSection::Location])
                        .await
                        .unwrap();
                } else {
                    client.refresh().await.unwrap();
                }
            });
            wait_for_sent_len(&socket, 2).await;
            Some(task)
        };
        presence(&socket, 12);
        assert_eq!(account.observation().unwrap().tick, 12);
        assert_eq!(
            account.state().section_tick(StateSection::Location),
            Some(10)
        );
        assert_eq!(
            account.state().section_revision(StateSection::Location),
            revision
        );
        if let Some(task) = task {
            answer(
                &socket,
                json!({"tick":11,"location":{"system_id":"next","poi_id":"new","docked_at":"new"}}),
            );
            task.await.unwrap();
        } else {
            arrive(&socket, 11, "next", "new");
        }
        let location = account.state_snapshot()["location"].clone();
        assert_eq!(location["system_id"], "next", "{read}");
        assert_eq!(location["docked_at"], "new");
        assert!(location.get("nearby_players").is_none());
        assert_eq!(
            account.state().section_tick(StateSection::Location),
            Some(11)
        );
        assert!(account.observation().is_none());
        presence(&socket, 13);
        assert!(account.observation().is_none());
    }
}

#[tokio::test]
async fn already_answered_subscriptions_require_current_scope_and_epoch() {
    for market in [true, false] {
        for mode in [
            "moved",
            "roundtrip",
            "reconnected",
            "updated",
            "wrong",
            "replaced",
        ] {
            let factory = Arc::new(MockSocketFactory::new());
            let (account, socket) = connected_with_factory(test_options(), factory.clone()).await;
            arrive(&socket, 10, "sol", "earth_station");
            let subscribe = || {
                if market {
                    account.subscribe_market()
                } else {
                    account.subscribe_observation(false)
                }
            };
            let snapshot = || {
                if market {
                    market_snapshot()
                } else {
                    observation_snapshot()
                }
            };
            if mode == "updated" {
                let first = subscribe();
                answer(&socket, snapshot());
                first.await.unwrap();
            }
            let delayed = subscribe();
            let mut reply = snapshot();
            if mode == "wrong" {
                reply[if market { "base_id" } else { "system_id" }] = "wrong".into();
            }
            answer(&socket, reply);
            match mode {
                "moved" | "roundtrip" => {
                    arrive(&socket, 11, "next", "new");
                    if mode == "roundtrip" {
                        arrive(&socket, 12, "sol", "earth_station")
                    }
                }
                "reconnected" => {
                    socket.close(1006, "maintenance");
                    account.connect().await.unwrap();
                }
                "updated" if market => socket.server_send(RawFrame {
                    kind: "market_update".into(),
                    request_id: None,
                    payload: Some(json!({"base_id":"earth_station","tick":12,"items":[]})),
                }),
                "updated" => presence(&socket, 12),
                "replaced" => {
                    let latest = subscribe();
                    answer(&socket, snapshot());
                    latest.await.unwrap();
                }
                _ => {}
            }
            assert!(delayed.await.is_err(), "{mode} market={market}");
            match mode {
                "updated" if market => {
                    assert_eq!(account.market("earth_station").unwrap().tick, 12)
                }
                "updated" => assert_eq!(account.observation().unwrap().tick, 12),
                "replaced" => {
                    assert!(account.market_subscribed() || account.observation_subscribed())
                }
                _ => {
                    assert!(account.market("earth_station").is_none());
                    assert!(account.market("wrong").is_none());
                    assert!(account.observation().is_none());
                }
            }
        }
    }
}

#[tokio::test]
async fn typed_refuel_accepts_numeric_metadata_and_rejects_stale_fuel() {
    use spacemolt_lib_rs::schema::NotificationRefueledBy;
    let (account, socket) = connected().await;
    socket.server_send(RawFrame {
        kind: "action_result".into(),
        request_id: None,
        payload: Some(json!({"tick":10,"result":{"ship":{"id":"s","fuel":5,"max_fuel":100}}})),
    });
    let mut events = account.typed_events::<NotificationRefueledBy>("refueled_by");
    let seen = Arc::new(Mutex::new(vec![]));
    let record = seen.clone();
    account.on_typed::<NotificationRefueledBy, _>("refueled_by", move |event| {
        record.lock().unwrap().push(event.fuel_now)
    });
    let push = |tick: Value, fuel: i64| {
        socket.server_send(RawFrame{kind:"refueled_by".into(),request_id:None,payload:Some(json!({"tick":tick,"source_player_id":"p","source_username":"sample","fuel":5,"fuel_now":fuel,"fuel_max":100}))})
    };
    push(json!(12), 15);
    assert_eq!(account.state_snapshot()["ship"]["fuel"], 15);
    assert_eq!(account.state().section_tick(StateSection::Ship), Some(12));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap()
            .fuel_now,
        15
    );
    assert_eq!(*seen.lock().unwrap(), [15]);
    push(json!(11), 10);
    push(json!("13"), 20);
    assert_eq!(account.state_snapshot()["ship"]["fuel"], 15);
    assert_eq!(account.state().section_tick(StateSection::Ship), Some(12));
}

#[tokio::test]
async fn dock_only_read_preserves_newer_presence_and_retires_answered_market() {
    let (account, socket) = connected().await;
    arrive(&socket, 10, "sol", "earth_station");
    let sub = account.subscribe_observation(false);
    answer(&socket, observation_snapshot());
    sub.await.unwrap();
    let market = account.subscribe_market();
    answer(&socket, market_snapshot());
    let client = account.clone();
    let read = tokio::spawn(async move {
        client
            .refresh_sections(&[StateSection::Location])
            .await
            .unwrap();
    });
    wait_for_sent_len(&socket, 3).await;
    presence(&socket, 12);
    answer(
        &socket,
        json!({"tick":11,"location":{
            "system_id":"sol","poi_id":"earth_station","docked_at":"other",
            "nearby_players":[{"player_id":"p1"}]
        }}),
    );
    read.await.unwrap();
    let location = account.state_snapshot()["location"].clone();
    assert_eq!(location["docked_at"], "other");
    assert_eq!(location["nearby_players"], json!([]));
    assert_eq!(account.observation().unwrap().tick, 12);
    assert_eq!(
        account.state().section_tick(StateSection::Location),
        Some(11)
    );
    assert!(market.await.is_err());
    assert!(account.market("earth_station").is_none());
}

#[tokio::test]
async fn wallet_invalidation_survives_stale_and_wrong_player_reads() {
    for (tick, id) in [(9, "a"), (12, "b")] {
        let (account, socket) = connected().await;
        socket.server_send(RawFrame {
            kind: "logged_in".into(),
            request_id: None,
            payload: Some(json!({"tick":10,"player":{"id":"a","credits":30}})),
        });
        account.observe_exchange_fill(1);
        let client = account.clone();
        let stale = tokio::spawn(async move {
            client
                .refresh_sections(&[StateSection::Player])
                .await
                .unwrap()
        });
        wait_for_sent_len(&socket, 1).await;
        answer(&socket, json!({"tick":tick,"player":{"id":id,"credits":1}}));
        assert!(stale.await.unwrap().is_empty());
        assert_eq!(account.credits(), Some(30));
        assert_eq!(account.state().section_tick(StateSection::Player), Some(10));
        let client = account.clone();
        let reconcile = tokio::spawn(async move { client.reconcile_wallet().await.unwrap() });
        wait_for_sent_len(&socket, 2).await;
        answer(&socket, json!({"tick":11,"player":{"id":"a","credits":45}}));
        reconcile.await.unwrap();
        assert_eq!(account.credits(), Some(45));
    }
}

#[tokio::test]
async fn personal_storage_is_bound_to_authenticated_player_even_on_same_socket() {
    use spacemolt_lib_rs::account::StorageTarget::Personal;
    let (account, socket) = connected().await;
    let login = |id: &str| {
        socket.server_send(RawFrame {
            kind: "logged_in".into(),
            request_id: None,
            payload: Some(json!({"player":{"id":id}})),
        })
    };
    let view = json!({"action":"view_storage","base_id":"a","items":[],"ships":[],"locations":[],"hint":""});
    login("first");
    let read = tokio::spawn(account.refresh_storage(Personal, "a"));
    wait_for_sent_len(&socket, 1).await;
    answer(&socket, view.clone());
    read.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_some());
    let pending = tokio::spawn(account.refresh_storage(Personal, "a"));
    wait_for_sent_len(&socket, 2).await;
    let request_id = Some(socket.last_request_id());
    let logout = tokio::spawn(account.logout());
    wait_for_sent_len(&socket, 3).await;
    answer(&socket, json!({}));
    logout.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_none());
    assert!(account.refresh_storage(Personal, "a").await.is_err());
    login("second");
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id,
        payload: Some(json!({"result":"ok","structuredContent":view})),
    });
    assert!(pending.await.unwrap().is_err());
    assert!(account.storage(Personal, "a").is_none());
    let read = tokio::spawn(account.refresh_storage(Personal, "a"));
    wait_for_sent_len(&socket, 4).await;
    answer(&socket, view);
    read.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_some());
    login("first");
    assert!(account.storage(Personal, "a").is_none());
}
