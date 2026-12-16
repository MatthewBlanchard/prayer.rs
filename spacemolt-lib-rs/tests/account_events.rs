mod mock_socket;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mock_socket::{base_account_options, connected_with, log_in, MockSocket, MockSocketFactory};
use serde_json::{json, Value};
use spacemolt_lib_rs::account::{Account, AccountOptions, ReconnectOptions, StorageTarget::Personal};
use spacemolt_lib_rs::auth::AuthCredentials;
use spacemolt_lib_rs::protocol::StateSection;
use spacemolt_lib_rs::schema::NotificationRefueledBy;
use spacemolt_lib_rs::state::MarketItem;

fn test_options() -> AccountOptions {
    AccountOptions { query_timeout_ms: 250, mutation_timeout_ms: 250, fast_mutation_timeout_ms: 250, ..base_account_options() }
}

async fn connected() -> (Account, MockSocket) { connected_with(test_options(), Arc::new(MockSocketFactory::new())).await }

fn market_snapshot() -> Value {
    json!({
        "action": "subscribe_market", "base_id": "earth_station", "base_name": "Earth Station",
        "items": [
            { "item_id": "iron_ore", "sell_orders": [{ "price_each": 10, "quantity": 5 }], "buy_orders": [] },
            { "item_id": "water", "sell_orders": [{ "price_each": 2, "quantity": 100 }], "buy_orders": [] }
        ]
    })
}

fn observation_snapshot() -> Value {
    json!({
        "action": "subscribe_observation", "poi_id": "earth_station", "system_id": "sol",
        "active_scan": false, "unknown_signature": false,
        "nearby": [{ "player_id": "p1", "username": "Nova", "in_combat": false }],
        "ship_counts": {"earth_station": 1}, "offline_collapsed": 4, "cloaked_contacts": []
    })
}

fn arrive(socket: &MockSocket, tick: u64, system: &str, poi: &str) {
    socket.send_push("action_result", json!({ "command": "travel", "tick": tick, "result": { "location": { "system_id": system, "poi_id": poi, "docked_at": poi } } }));
}

fn presence(socket: &MockSocket, tick: u64) {
    socket.send_push("observation_update", json!({
        "poi_id": "earth_station", "system_id": "sol", "tick": tick,
        "active_scan": false, "unknown_signature": false, "nearby_departed": ["p1"]
    }));
}

#[tokio::test]
async fn on_any_and_event_streams_receive_push_frames() {
    let (account, socket) = connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    account.on_any(move |f| s.lock().expect("seen").push(f.kind.clone()));
    let mut stream = account.events("chat_message");
    socket.send_push("chat_message", json!({ "content": "one" }));
    socket.send_push("mining_yield", json!({ "item_id": "iron_ore", "quantity": 3 }));
    let chat = tokio::time::timeout(Duration::from_millis(100), stream.recv()).await.expect("event").expect("open");
    assert_eq!(chat["content"], "one");
    assert_eq!(*seen.lock().expect("seen"), vec!["chat_message".to_string(), "mining_yield".to_string()]);
}

#[tokio::test]
async fn subscribe_market_seeds_the_book_and_updates_merge_changed_items() {
    let (account, socket) = connected().await;
    let pending = account.subscribe_market();
    socket.reply_structured(market_snapshot());
    assert_eq!(pending.await.expect("subscribe")["base_id"], "earth_station");
    assert!(account.market_subscribed() && account.market("earth_station").expect("market").items.len() == 2);
    socket.send_push("market_update", json!({
        "base_id": "earth_station", "tick": 1600,
        "items": [{ "item_id": "iron_ore", "sell_orders": [{ "price_each": 12, "quantity": 3 }], "buy_orders": [] }]
    }));
    let book = account.market("earth_station").expect("market");
    assert_eq!(book.tick, 1600);
    let MarketItem::Update(iron) = &book.items["iron_ore"] else { panic!("expected update"); };
    let MarketItem::Snapshot(water) = &book.items["water"] else { panic!("expected snapshot"); };
    assert_eq!((iron.sell_orders[0].price_each, water.sell_orders[0].quantity), (12, 100));
}

#[tokio::test]
async fn market_cache_drops_when_location_leaves_subscribed_base() {
    let (account, socket) = connected().await;
    let pending = account.subscribe_market();
    socket.reply_structured(market_snapshot());
    pending.await.expect("subscribe");
    assert!(account.market("earth_station").is_some());
    socket.reply_action("undock-1", "undock", 2, json!({ "location": { "poi_id": "earth_station", "docked_at": null } }));
    assert!(account.market("earth_station").is_none() && !account.market_subscribed());
}

#[tokio::test]
async fn subscribe_observation_bridges_presence_into_location() {
    let (account, socket) = connected().await;
    socket.reply_action("seed", "dock", 1, json!({ "location": { "poi_id": "earth_station", "docked_at": "earth_station" } }));
    let changed = Arc::new(Mutex::new(Vec::new()));
    let c = Arc::clone(&changed);
    account.on_state_change(move |s| c.lock().expect("changed").extend_from_slice(s));
    let pending = account.subscribe_observation(false);
    socket.reply_structured(observation_snapshot());
    pending.await.expect("subscribe");
    assert!(account.observation_subscribed());
    assert_eq!(account.state_snapshot()["location"]["nearby_players"][0]["username"], "Nova");
    assert_eq!(account.state_snapshot()["location"]["nearby_player_count"], json!(1));
    assert_eq!(*changed.lock().expect("changed"), vec![StateSection::Location]);
    socket.send_push("observation_update", json!({
        "poi_id": "earth_station", "system_id": "sol", "tick": 5, "active_scan": false,
        "unknown_signature": false, "nearby_changed": [{ "player_id": "p2", "username": "Rex", "in_combat": true }], "nearby_departed": ["p1"]
    }));
    assert_eq!(account.observation().expect("obs").ship_counts.get("earth_station"), Some(&1));
    assert_eq!(account.state_snapshot()["location"]["offline_collapsed"], 4);
    socket.send_push("observation_update", json!({ "poi_id": "earth_station", "system_id": "sol", "tick": 6, "active_scan": false, "unknown_signature": false, "ship_counts": {} }));
    assert!(account.observation().unwrap().ship_counts.is_empty());
    assert_eq!(account.state_snapshot()["location"]["nearby_players"][0]["username"], "Rex");
    assert_eq!(serde_json::to_value(account.observation().unwrap().nearby.get("p2").unwrap()).unwrap()["username"], "Rex");
    for poi in ["old_station", "earth_station"] {
        socket.send_push("observation_update", json!({ "poi_id": poi, "system_id": "sol", "tick": 7, "unknown_signature": false, "active_scan": false, "ended": true }));
        assert_eq!((account.observation_subscribed(), account.observation().is_some()), (poi != "earth_station", poi != "earth_station"));
    }
}

#[tokio::test]
async fn observation_cache_drops_when_location_leaves_subscribed_poi() {
    let (account, socket) = connected().await;
    socket.reply_action("seed", "dock", 1, json!({ "location": { "poi_id": "earth_station", "docked_at": "earth_station" } }));
    let pending = account.subscribe_observation(false);
    socket.reply_structured(observation_snapshot());
    pending.await.expect("subscribe");
    assert!(account.observation().is_some());
    socket.reply_action("travel-1", "travel", 2, json!({ "location": { "poi_id": "mars_station", "docked_at": null } }));
    assert!(account.observation().is_none() && !account.observation_subscribed());
}

#[tokio::test]
async fn reconnect_restores_active_market_subscription_before_reconnected_event() {
    let factory = Arc::new(MockSocketFactory::new());
    let opts = AccountOptions {
        reconnect: Some(ReconnectOptions { max_retries: Some(3), base_delay_ms: 1, max_delay_ms: 10 }),
        credentials: Some(AuthCredentials::Login { username: "Nova".into(), password: "pw".into() }),
        ..test_options()
    };
    let (account, socket) = connected_with(opts, factory.clone()).await;
    log_in(&account, &socket).await;
    let pending = account.subscribe_market();
    socket.reply_structured(market_snapshot());
    pending.await.expect("subscribe");
    let reconnected = Arc::new(tokio::sync::Notify::new());
    let r = Arc::clone(&reconnected);
    account.on_reconnected(move || r.notify_one());
    socket.close(1006, "abnormal");
    factory.wait_sockets(2).await;
    let s2 = factory.get(1);
    s2.send_welcome();
    s2.wait_sent(1).await;
    assert_eq!(s2.sent()[0].action, "login");
    s2.send_frame("logged_in", Some(s2.last_request_id()), json!({ "player": { "username": "Nova" } }));
    s2.wait_sent(2).await;
    assert_eq!(s2.sent()[1].action, "subscribe_market");
    s2.reply_structured(market_snapshot());
    tokio::time::timeout(Duration::from_millis(500), reconnected.notified()).await.expect("reconnected");
    assert!(account.market_subscribed() && account.market("earth_station").is_some());
}

#[tokio::test]
async fn recipient_refuel_updates_cached_ship_and_notifies_listeners() {
    let (account, socket) = connected().await;
    socket.send_push("action_result", json!({"result":{"ship":{"id":"ship-a","fuel":75,"max_fuel":100}}}));
    let changed = Arc::new(Mutex::new(Vec::new()));
    let c = Arc::clone(&changed);
    account.on_state_change(move |s| c.lock().unwrap().extend_from_slice(s));
    for _ in 0..2 {
        socket.send_push("refueled_by", json!({"source_player_id":"donor","source_username":"Donor","fuel":10,"fuel_now":85,"fuel_max":100}));
        assert_eq!(account.state_snapshot()["ship"], json!({"id":"ship-a","fuel":85,"max_fuel":100}));
    }
    assert!(changed.lock().unwrap().contains(&StateSection::Ship));
}

#[tokio::test]
async fn nearby_tick_does_not_fence_movement_or_inflight_location_reads() {
    for read in ["push", "lean", "full"] {
        let (account, socket) = connected().await;
        arrive(&socket, 10, "sol", "earth_station");
        let sub = account.subscribe_observation(false);
        socket.reply_structured(observation_snapshot());
        sub.await.unwrap();
        let revision = account.state().section_revision(StateSection::Location);
        let task = if read == "push" { None } else {
            let client = account.clone();
            let t = tokio::spawn(async move {
                if read == "lean" { client.refresh_sections(&[StateSection::Location]).await.unwrap(); }
                else { client.refresh().await.unwrap(); }
            });
            socket.wait_sent(2).await;
            Some(t)
        };
        presence(&socket, 12);
        assert_eq!((account.observation().unwrap().tick, account.state().section_tick(StateSection::Location), account.state().section_revision(StateSection::Location)), (12, Some(10), revision));
        if let Some(t) = task {
            socket.reply_structured(json!({"tick":11,"location":{"system_id":"next","poi_id":"new","docked_at":"new"}}));
            t.await.unwrap();
        } else { arrive(&socket, 11, "next", "new"); }
        let loc = account.state_snapshot()["location"].clone();
        assert_eq!((&loc["system_id"], &loc["docked_at"]), (&json!("next"), &json!("new")), "{read}");
        assert!(loc.get("nearby_players").is_none() && account.state().section_tick(StateSection::Location) == Some(11) && account.observation().is_none());
        presence(&socket, 13);
        assert!(account.observation().is_none());
    }
}

#[tokio::test]
async fn already_answered_subscriptions_require_current_scope_and_epoch() {
    for market in [true, false] {
        for mode in ["moved", "roundtrip", "reconnected", "updated", "wrong", "replaced"] {
            let factory = Arc::new(MockSocketFactory::new());
            let (account, socket) = connected_with(test_options(), factory.clone()).await;
            arrive(&socket, 10, "sol", "earth_station");
            let subscribe = || if market { account.subscribe_market() } else { account.subscribe_observation(false) };
            let snapshot = || if market { market_snapshot() } else { observation_snapshot() };
            if mode == "updated" {
                let first = subscribe();
                socket.reply_structured(snapshot());
                first.await.unwrap();
            }
            let delayed = subscribe();
            let mut reply = snapshot();
            if mode == "wrong" { reply[if market { "base_id" } else { "system_id" }] = "wrong".into(); }
            socket.reply_structured(reply);
            match mode {
                "moved" | "roundtrip" => { arrive(&socket, 11, "next", "new"); if mode == "roundtrip" { arrive(&socket, 12, "sol", "earth_station"); } }
                "reconnected" => { socket.close(1006, "maintenance"); account.connect().await.unwrap(); }
                "updated" if market => socket.send_push("market_update", json!({"base_id":"earth_station","tick":12,"items":[]})),
                "updated" => presence(&socket, 12),
                "replaced" => { let latest = subscribe(); socket.reply_structured(snapshot()); latest.await.unwrap(); }
                _ => {}
            }
            assert!(delayed.await.is_err(), "{mode} market={market}");
            match mode {
                "updated" if market => assert_eq!(account.market("earth_station").unwrap().tick, 12),
                "updated" => assert_eq!(account.observation().unwrap().tick, 12),
                "replaced" => assert!(account.market_subscribed() || account.observation_subscribed()),
                _ => assert!(account.market("earth_station").is_none() && account.market("wrong").is_none() && account.observation().is_none()),
            }
        }
    }
}

#[tokio::test]
async fn typed_refuel_accepts_numeric_metadata_and_rejects_stale_fuel() {
    let (account, socket) = connected().await;
    socket.send_push("action_result", json!({"tick":10,"result":{"ship":{"id":"s","fuel":5,"max_fuel":100}}}));
    let mut events = account.typed_events::<NotificationRefueledBy>("refueled_by");
    let seen = Arc::new(Mutex::new(vec![]));
    let r = seen.clone();
    account.on_typed::<NotificationRefueledBy, _>("refueled_by", move |e| r.lock().unwrap().push(e.fuel_now));
    let push = |tick: Value, fuel: i64| socket.send_push("refueled_by", json!({"tick":tick,"source_player_id":"p","source_username":"sample","fuel":5,"fuel_now":fuel,"fuel_max":100}));
    push(json!(12), 15);
    assert_eq!((&account.state_snapshot()["ship"]["fuel"], account.state().section_tick(StateSection::Ship)), (&json!(15), Some(12)));
    assert_eq!(tokio::time::timeout(Duration::from_secs(1), events.recv()).await.unwrap().unwrap().fuel_now, 15);
    assert_eq!(*seen.lock().unwrap(), [15]);
    push(json!(11), 10);
    push(json!("13"), 20);
    assert_eq!((&account.state_snapshot()["ship"]["fuel"], account.state().section_tick(StateSection::Ship)), (&json!(15), Some(12)));
}

#[tokio::test]
async fn dock_only_read_preserves_newer_presence_and_retires_answered_market() {
    let (account, socket) = connected().await;
    arrive(&socket, 10, "sol", "earth_station");
    let sub = account.subscribe_observation(false);
    socket.reply_structured(observation_snapshot());
    sub.await.unwrap();
    let market = account.subscribe_market();
    socket.reply_structured(market_snapshot());
    let client = account.clone();
    let read = tokio::spawn(async move { client.refresh_sections(&[StateSection::Location]).await.unwrap(); });
    socket.wait_sent(3).await;
    presence(&socket, 12);
    socket.reply_structured(json!({"tick":11,"location":{"system_id":"sol","poi_id":"earth_station","docked_at":"other","nearby_players":[{"player_id":"p1"}]}}));
    read.await.unwrap();
    let loc = account.state_snapshot()["location"].clone();
    assert_eq!((&loc["docked_at"], &loc["nearby_players"]), (&json!("other"), &json!([])));
    assert_eq!((account.observation().unwrap().tick, account.state().section_tick(StateSection::Location)), (12, Some(11)));
    assert!(market.await.is_err() && account.market("earth_station").is_none());
}

#[tokio::test]
async fn wallet_invalidation_survives_stale_and_wrong_player_reads() {
    for (tick, id) in [(9, "a"), (12, "b")] {
        let (account, socket) = connected().await;
        socket.send_push("logged_in", json!({"tick":10,"player":{"id":"a","credits":30}}));
        account.observe_exchange_fill(1);
        let c = account.clone();
        let stale = tokio::spawn(async move { c.refresh_sections(&[StateSection::Player]).await.unwrap() });
        socket.wait_sent(1).await;
        socket.reply_structured(json!({"tick":tick,"player":{"id":id,"credits":1}}));
        assert!(stale.await.unwrap().is_empty());
        assert_eq!((account.credits(), account.state().section_tick(StateSection::Player)), (Some(30), Some(10)));
        let c = account.clone();
        let reconcile = tokio::spawn(async move { c.reconcile_wallet().await.unwrap() });
        socket.wait_sent(2).await;
        socket.reply_structured(json!({"tick":11,"player":{"id":"a","credits":45}}));
        reconcile.await.unwrap();
        assert_eq!(account.credits(), Some(45));
    }
}

#[tokio::test]
async fn personal_storage_is_bound_to_authenticated_player_even_on_same_socket() {
    let (account, socket) = connected().await;
    let login = |id: &str| socket.send_push("logged_in", json!({"player":{"id":id}}));
    let view = json!({"action":"view_storage","base_id":"a","items":[],"ships":[],"locations":[],"hint":""});
    login("first");
    let read = tokio::spawn(account.refresh_storage(Personal, "a"));
    socket.wait_sent(1).await;
    socket.reply_structured(view.clone());
    read.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_some());
    let pending = tokio::spawn(account.refresh_storage(Personal, "a"));
    socket.wait_sent(2).await;
    let req_id = Some(socket.last_request_id());
    let logout = tokio::spawn(account.logout());
    socket.wait_sent(3).await;
    socket.reply_structured(json!({}));
    logout.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_none() && account.refresh_storage(Personal, "a").await.is_err());
    login("second");
    socket.send_frame("result", req_id, json!({"result":"ok","structuredContent":view}));
    assert!(pending.await.unwrap().is_err() && account.storage(Personal, "a").is_none());
    let read = tokio::spawn(account.refresh_storage(Personal, "a"));
    socket.wait_sent(4).await;
    socket.reply_structured(view);
    read.await.unwrap().unwrap();
    assert!(account.storage(Personal, "a").is_some());
    login("first");
    assert!(account.storage(Personal, "a").is_none());
}
