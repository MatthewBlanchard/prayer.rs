use super::*;
use crate::{MarketBookRequest, SdkError};
use spacemolt_lib_rs::Account;

fn state() -> Value {
    json!({"player": {"id": "reader", "username": "Reader"}, "location": {"system_id": "s", "poi_id": "p", "docked_at": "b"}})
}

fn request() -> MarketBookRequest {
    MarketBookRequest { poi_id: "p".into(), base_id: "b".into(), item_id: "sample".into(), eligible_bot_ids: vec!["reader".into()] }
}

fn book() -> Value {
    json!({"action": "view_market", "base": "Sample", "base_id": "b", "current_tick": 37,
        "items": [{"item_id": "sample", "item_name": "Sample", "category": "test",
            "best_buy": 0, "best_buy_qty": 0, "buy_price": 0, "buy_quantity": 0,
            "best_sell": 2, "best_sell_qty": 1, "sell_price": 2, "sell_quantity": 3,
            "buy_orders": [], "sell_orders": [{"price_each": 2, "quantity": 1, "source": "player", "my_quantity": 1},
                {"price_each": 3, "quantity": 2}]}]})
}

async fn setup() -> (RuntimeService, Uuid, Account, TestSocket) {
    let service = RuntimeService::default();
    let id = service.create_session_with_label(Some("Reader".into())).unwrap();
    let (account, socket) = seeded_test_account_with_socket(None, state()).await;
    let seed = account.subscribe_market();
    socket.send_ok(
        socket.wait_for_action("subscribe_market").await.request_id,
        json!({"action": "subscribe_market", "base_id": "b", "base_name": "Sample", "items": []}),
    );
    seed.await.unwrap();
    {
        let session = service.get_session(id).await.unwrap();
        let mut s = session.lock().await;
        s.spacemolt_account = Some(account.clone());
        s.bot_id = Some("reader".into());
        s.has_state = true;
        s.bot_state_mut().player.id = Some("reader".into());
        s.bot_state_mut().location.poi_id = Some("p".into());
        s.bot_state_mut().location.docked_at = Some("b".into());
    }
    service.market_watchers.lock().insert("p".into(), id);
    (service, id, account, socket)
}

#[tokio::test]
async fn exact_single_read_preserves_depth_and_leaves_subscription_untouched() {
    for absent in [false, true] {
        let (service, id, account, socket) = setup().await;
        let mut expected = book();
        if absent { expected["items"][0].as_object_mut().unwrap().remove("buy_orders"); }
        let req = request();
        let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
            let frame = socket.wait_for_action("view_market").await;
            assert_eq!((frame.tool.as_str(), &frame.payload), ("spacemolt_market", &Some(json!({"item_id": "sample"}))));
            assert!(matches!(service.watched_market_book(&req).await, Err(SdkError::MarketOwnerUnavailable)));
            socket.send_ok(frame.request_id, expected.clone());
        });
        assert_eq!(serde_json::to_value(result.unwrap()).unwrap(), json!({"poiId": "p", "botId": "reader", "book": expected}));
        assert_eq!((socket.sent().len(), service.market_watchers.lock()["p"]), (2, id));
        assert!(account.market_subscribed());
        let cached = account.market("b").unwrap();
        assert!(cached.items.is_empty() && cached.tick == 0);
    }
}

#[tokio::test]
async fn no_election_or_dispatch_for_ineligible_or_busy_owner() {
    let (service, id, account, socket) = setup().await;
    let mut req = request();
    req.eligible_bot_ids.clear();
    assert!(matches!(service.watched_market_book(&req).await, Err(SdkError::BadRequest(_))));
    req.eligible_bot_ids.push("other".into());
    assert!(service.watched_market_book(&req).await.is_err());
    let session = service.get_session(id).await.unwrap();
    let guard = session.lock().await;
    assert!(service.watched_market_book(&request()).await.is_err());
    drop(guard);
    let mut wrong = request();
    wrong.base_id = "other".into();
    assert!(service.watched_market_book(&wrong).await.is_err());
    session.lock().await.active_movement_id = Some(Uuid::new_v4());
    assert!(service.watched_market_book(&request()).await.is_err());
    session.lock().await.active_movement_id = None;
    service.market_watchers.lock().clear();
    assert!(service.watched_market_book(&request()).await.is_err());
    assert!(service.market_watchers.lock().is_empty());
    service.market_watchers.lock().insert("p".into(), id);
    account.close();
    assert!(service.watched_market_book(&request()).await.is_err());
    assert_eq!(socket.sent().len(), 1);
}

#[tokio::test]
async fn reject_changes_before_completion_and_mismatched_responses() {
    for case in ["watcher", "login", "handle", "busy", "transit", "station", "item", "incremental"] {
        let (service, id, _, socket) = setup().await;
        let req = request();
        let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
            let frame = socket.wait_for_action("view_market").await;
            let mut data = book();
            let session = service.get_session(id).await.unwrap();
            match case {
                "watcher" => { service.market_watchers.lock().insert("p".into(), Uuid::new_v4()); }
                "login" => socket.send_logged_in(state()),
                "handle" => session.lock().await.spacemolt_account = Some(setup().await.2),
                "busy" => session.lock().await.active_movement_id = Some(Uuid::new_v4()),
                "transit" => session.lock().await.bot_state_mut().location.in_transit = Some(true),
                "station" => data["base_id"] = json!("other"),
                "item" => data["items"][0]["item_id"] = json!("other"),
                "incremental" => data["incremental"] = json!(true),
                _ => unreachable!(),
            }
            socket.send_ok(frame.request_id, data);
        });
        assert!(result.is_err(), "{case}");
        assert_eq!(socket.sent().len(), 2);
    }
}

#[tokio::test]
async fn rate_limit_is_returned_without_retry() {
    let (service, _, _, socket) = setup().await;
    let req = request();
    let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
        let frame = socket.wait_for_action("view_market").await;
        service.market_watchers.lock().clear();
        socket.send_err(frame.request_id, json!({"code": "rate_limited", "message": "Wait", "details": {"retry_after": 0.125}}));
    });
    let Err(SdkError::Client(error)) = result else { panic!("expected upstream error") };
    assert_eq!((error.server_code(), error.details().retry_after_millis, socket.sent().len()), (Some("rate_limited"), Some(125), 2));
}

#[tokio::test]
async fn cancellation_does_not_strand_admission_and_login_requires_a_new_seed() {
    let (service, _, account, socket) = setup().await;
    let req = request();
    {
        let read = service.watched_market_book(&req);
        tokio::pin!(read);
        tokio::select! {
            biased;
            _ = &mut read => panic!("expected pending read"),
            _ = socket.wait_for_action("view_market") => {}
        }
    }
    assert!(account.watched_market_generation("reader", "p", "b").is_some());
    socket.send_logged_in(state());
    assert!(account.market_subscribed());
    assert!(matches!(service.watched_market_book(&req).await, Err(SdkError::MarketOwnerUnavailable)));
    assert_eq!(socket.sent().len(), 2);
}

#[tokio::test]
async fn existing_lane_and_script_ownership_are_respected() {
    let (service, id, _, socket) = setup().await;
    let script = service.begin_script_run(id, "test").await.unwrap();
    assert!(matches!(service.watched_market_book(&request()).await, Err(SdkError::MarketOwnerUnavailable)));
    drop(script);
    let session = service.get_session(id).await.unwrap();
    let claim = session.lock().await.engine.try_acquire_action_run(crate::RunId("sample-run".into())).unwrap();
    assert!(matches!(service.watched_market_book(&request()).await, Err(SdkError::MarketOwnerUnavailable)));
    assert_eq!(session.lock().await.engine.scheduler_snapshot().claim, Some(claim));
    assert_eq!(socket.sent().len(), 1);
}

#[tokio::test]
async fn same_handle_and_reseeded_station_cannot_hide_a_login_change() {
    let (service, _, account, socket) = setup().await;
    let req = request();
    let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
        let frame = socket.wait_for_action("view_market").await;
        socket.send_logged_in(state());
        let seed = account.subscribe_market();
        socket.send_ok(
            socket.sent().pop().unwrap().request_id,
            json!({"action": "subscribe_market", "base_id": "b", "base_name": "Sample", "items": []}),
        );
        seed.await.unwrap();
        socket.send_ok(frame.request_id, book());
    });
    assert!(account.watched_market_generation("reader", "p", "b").is_some());
    assert!(matches!(result, Err(SdkError::MarketOwnerUnavailable)));
    assert_eq!(socket.action_count("view_market"), 1);
}

#[tokio::test]
async fn remote_books_stream_independently_and_clear_empty_levels() {
    let (_, _, account, socket) = setup().await;
    let ids = vec!["remote".to_owned()];
    let (first, ()) = tokio::join!(account.market_feed("reader", &ids, "", 0, std::time::Duration::ZERO), async {
        tokio::time::timeout(std::time::Duration::from_secs(1), async { while socket.action_count("subscribe_market") < 2 { tokio::task::yield_now().await; } }).await.unwrap();
        let f = socket.sent().pop().unwrap();
        assert_eq!(f.payload, Some(json!({"base_id":"remote"})));
        socket.send_ok(f.request_id, json!({"action":"subscribe_market","base_id":"remote","base_name":"Remote","items":[
            {"item_id":"ore","buy_orders":[],"sell_orders":[{"price_each":1,"quantity":2}]}
        ]}));
    });
    let first = first.unwrap();
    assert_eq!(first.books[0].items.len(), 1);
    let push = |base: &str, tick: u64| socket.send_frame("market_update", None, json!({
        "base_id":base,"tick":tick,"items":[{"item_id":"ore","buy_orders":[],"sell_orders":[]}]
    }));
    push("unrelated", 8);
    let (second, ()) = tokio::join!(account.market_feed("reader", &ids, &first.epoch, first.cursor, std::time::Duration::from_secs(2)), async {
        tokio::task::yield_now().await;
        push("remote", 9);
    });
    let second = second.unwrap();
    assert!(second.books[0].items.is_empty());
    assert_eq!(second.books[0].tick, 9);
    push("remote", 8);
    assert!(account.market_feed("reader", &ids, &second.epoch, second.cursor, std::time::Duration::ZERO).await.unwrap().books.is_empty());
    assert!(account.market_feed("other", &ids, "", 0, std::time::Duration::ZERO).await.is_err());
    assert!(account.market_subscribed());
    assert!(account.market("remote").is_none());
    assert_eq!(socket.sent().len(), 2);
    socket.send_logged_in(state());
    let (fresh, ()) = tokio::join!(account.market_feed("reader", &ids, &second.epoch, second.cursor, std::time::Duration::ZERO), async {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while socket.action_count("subscribe_market") < 3 { tokio::task::yield_now().await; }
        }).await.unwrap();
        socket.send_ok(socket.sent().pop().unwrap().request_id, json!({
            "action":"subscribe_market","base_id":"remote","base_name":"Remote","items":[]
        }));
    });
    let fresh = fresh.unwrap();
    assert_ne!(fresh.epoch, second.epoch);
    assert_eq!(fresh.books[0].tick, 0);
}

#[tokio::test]
async fn shared_book_replaces_local_stream_preserves_reads_and_falls_back() {
    let (service, id, local, socket) = setup().await;
    let scout_id = service.create_session_with_label(Some("Scout".into())).unwrap();
    let scout_state = json!({"player":{"id":"scout","username":"Scout"},
        "location":{"system_id":"s","poi_id":"elsewhere","docked_at":"away"}});
    let (scout, remote) = seeded_test_account_with_socket(None, scout_state.clone()).await;
    service.get_session(scout_id).await.unwrap().lock().await.spacemolt_account = Some(scout.clone());
    let bases = vec!["b".to_string()];
    let snapshot = json!({"action":"subscribe_market","base_id":"b","base_name":"Sample","items":[]});
    service.reconcile_market_source(id, &local, "p", "b").await;
    assert!(local.market_subscribed());
    let (feed, ()) = tokio::join!(scout.market_feed("scout", &bases, "", 0, Duration::ZERO), async {
        remote.send_ok(remote.wait_for_action("subscribe_market").await.request_id, snapshot.clone());
    });
    assert!(feed.unwrap().shared_bases.is_empty());
    tokio::join!(service.reconcile_market_source(id, &local, "p", "b"), async {
        let frame = socket.wait_for_action("unsubscribe_market").await;
        assert_eq!(frame.payload, Some(json!({"base_id":"b"})));
        socket.send_ok(frame.request_id, json!({"action":"unsubscribe_market","message":"ok"}));
    });
    service.reconcile_market_source(id, &local, "p", "b").await;
    assert!(!local.market_subscribed());
    assert_eq!(socket.action_count("unsubscribe_market"), 1);
    assert_eq!(socket.action_count("subscribe_market"), 1);
    assert_eq!(scout.market_feed("scout", &bases, "", 0, Duration::ZERO).await.unwrap().shared_bases, bases);
    remote.send_frame("market_update", None, json!({"base_id":"b","tick":88,"items":[]}));
    service.flush_market_update_batch(std::collections::HashSet::from(["b".into()])).await;
    assert_eq!(service.knowledge_state.read().station_markets["p"].current_tick, Some(88));
    let req = request();
    let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
        socket.send_ok(socket.wait_for_action("view_market").await.request_id, book());
    });
    assert_eq!(result.unwrap().bot_id, "reader");
    assert_eq!(remote.action_count("view_market"), 0);
    remote.send_logged_in(scout_state);
    assert!(local.market("b").is_none());
    tokio::join!(service.reconcile_market_source(id, &local, "p", "b"), async {
        while socket.action_count("subscribe_market") < 2 { tokio::task::yield_now().await; }
        socket.send_ok(socket.sent().pop().unwrap().request_id, snapshot);
    });
    assert!(local.market_subscribed());
}

#[tokio::test]
async fn observer_reuses_its_own_station_without_unsubscribing() {
    let (service, id, account, socket) = setup().await;
    let feed = account.market_feed("reader", &["b".into()], "", 0, Duration::ZERO).await.unwrap();
    assert_eq!(feed.books.len(), 1);
    service.reconcile_market_source(id, &account, "p", "b").await;
    assert!(account.shares_market("b"));
    assert_eq!(socket.sent().len(), 1);
    socket.send_frame("market_update", None, json!({"base_id":"b","tick":98,"items":[]}));
    assert_eq!(account.market("b").unwrap().tick, 98);
}
