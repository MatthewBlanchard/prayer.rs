use super::*;
use crate::{MarketBookRequest, SdkError};
use serde_json::json;
use spacemolt_lib_rs::Account;

fn state() -> Value {
    json!({"player":{"id":"reader","username":"Reader"},
           "location":{"system_id":"s","poi_id":"p","docked_at":"b"}})
}

fn request() -> MarketBookRequest {
    MarketBookRequest {
        poi_id: "p".into(),
        base_id: "b".into(),
        item_id: "sample".into(),
        eligible_bot_ids: vec!["reader".into()],
    }
}

fn book() -> Value {
    json!({"action":"view_market","base":"Sample","base_id":"b","current_tick":37,
        "items":[{"item_id":"sample","item_name":"Sample","category":"test",
           "best_buy":0,"best_buy_qty":0,"buy_price":0,"buy_quantity":0,
           "best_sell":2,"best_sell_qty":1,"sell_price":2,"sell_quantity":3,
           "buy_orders":[],"sell_orders":[{"price_each":2,"quantity":1,"source":"player","my_quantity":1},
                                        {"price_each":3,"quantity":2}]}]})
}

fn respond(socket: &TestSocket, frame: InboundFrame, data: Value) {
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: frame.request_id,
        payload: Some(json!({"result":"ok","structuredContent":data})),
    });
}

async fn setup() -> (RuntimeService, Uuid, Account, TestSocket) {
    let service = RuntimeService::default();
    let id = service
        .create_session_with_label(Some("Reader".into()))
        .unwrap();
    let (account, socket) = seeded_test_account_with_socket(None, state()).await;
    let seed = account.subscribe_market();
    respond(
        &socket,
        socket.wait_for_action("subscribe_market").await,
        json!({"action":"subscribe_market","base_id":"b","base_name":"Sample","items":[]}),
    );
    seed.await.unwrap();
    {
        let session = service.get_session(id).await.unwrap();
        let mut session = session.lock().await;
        session.spacemolt_account = Some(account.clone());
        session.bot_id = Some("reader".into());
        session.has_state = true;
        session.bot_state_mut().player.id = Some("reader".into());
        session.bot_state_mut().location.poi_id = Some("p".into());
        session.bot_state_mut().location.docked_at = Some("b".into());
    }
    service.market_watchers.lock().insert("p".into(), id);
    (service, id, account, socket)
}

#[tokio::test]
async fn exact_single_read_preserves_depth_and_leaves_subscription_untouched() {
    for absent in [false, true] {
        let (service, id, account, socket) = setup().await;
        let mut expected = book();
        if absent {
            expected["items"][0]
                .as_object_mut()
                .unwrap()
                .remove("buy_orders");
        }
        let req = request();
        let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
            let frame = socket.wait_for_action("view_market").await;
            assert_eq!(frame.tool, "spacemolt_market");
            assert_eq!(frame.payload, Some(json!({"item_id":"sample"})));
            assert!(matches!(
                service.watched_market_book(&req).await,
                Err(SdkError::MarketOwnerUnavailable)
            ));
            respond(&socket, frame, expected.clone());
        });
        assert_eq!(
            serde_json::to_value(result.unwrap()).unwrap(),
            json!({"poiId":"p","botId":"reader","book":expected})
        );
        assert_eq!(socket.sent().len(), 2);
        assert_eq!(service.market_watchers.lock()["p"], id);
        assert!(account.market_subscribed());
        let cached = account.market("b").unwrap();
        assert!(cached.items.is_empty());
        assert_eq!(cached.tick, 0);
    }
}

#[tokio::test]
async fn no_election_or_dispatch_for_ineligible_or_busy_owner() {
    let (service, id, account, socket) = setup().await;
    let mut req = request();
    req.eligible_bot_ids.clear();
    assert!(matches!(
        service.watched_market_book(&req).await,
        Err(SdkError::BadRequest(_))
    ));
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
    for case in [
        "watcher",
        "login",
        "handle",
        "busy",
        "transit",
        "station",
        "item",
        "incremental",
    ] {
        let (service, id, _, socket) = setup().await;
        let req = request();
        let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
            let frame = socket.wait_for_action("view_market").await;
            let mut data = book();
            let session = service.get_session(id).await.unwrap();
            match case {
                "watcher" => {
                    service
                        .market_watchers
                        .lock()
                        .insert("p".into(), Uuid::new_v4());
                }
                "login" => socket.server_send(RawFrame {
                    kind: "logged_in".into(),
                    request_id: None,
                    payload: Some(state()),
                }),
                "handle" => session.lock().await.spacemolt_account = Some(setup().await.2),
                "busy" => session.lock().await.active_movement_id = Some(Uuid::new_v4()),
                "transit" => session.lock().await.bot_state_mut().location.in_transit = Some(true),
                "station" => data["base_id"] = json!("other"),
                "item" => data["items"][0]["item_id"] = json!("other"),
                "incremental" => data["incremental"] = json!(true),
                _ => unreachable!(),
            }
            respond(&socket, frame, data);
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
        socket.server_send(RawFrame {
            kind: "error".into(),
            request_id: frame.request_id,
            payload: Some(
                json!({"code":"rate_limited","message":"Wait","details":{"retry_after":0.125}}),
            ),
        });
    });
    let Err(SdkError::Client(error)) = result else {
        panic!("expected upstream error")
    };
    assert_eq!(error.server_code(), Some("rate_limited"));
    assert_eq!(error.details().retry_after_millis, Some(125));
    assert_eq!(socket.sent().len(), 2);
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
    assert!(account
        .watched_market_generation("reader", "p", "b")
        .is_some());
    socket.server_send(RawFrame {
        kind: "logged_in".into(),
        request_id: None,
        payload: Some(state()),
    });
    assert!(account.market_subscribed());
    assert!(matches!(
        service.watched_market_book(&req).await,
        Err(SdkError::MarketOwnerUnavailable)
    ));
    assert_eq!(socket.sent().len(), 2);
}

#[tokio::test]
async fn existing_lane_and_script_ownership_are_respected() {
    let (service, id, _, socket) = setup().await;
    let script = service.begin_script_run(id, "test").await.unwrap();
    assert!(matches!(
        service.watched_market_book(&request()).await,
        Err(SdkError::MarketOwnerUnavailable)
    ));
    drop(script);
    let session = service.get_session(id).await.unwrap();
    let claim = session
        .lock()
        .await
        .engine
        .try_acquire_action_run(crate::RunId("sample-run".into()))
        .unwrap();
    assert!(matches!(
        service.watched_market_book(&request()).await,
        Err(SdkError::MarketOwnerUnavailable)
    ));
    assert_eq!(
        session.lock().await.engine.scheduler_snapshot().claim,
        Some(claim)
    );
    assert_eq!(socket.sent().len(), 1);
}

#[tokio::test]
async fn same_handle_and_reseeded_station_cannot_hide_a_login_change() {
    let (service, _, account, socket) = setup().await;
    let req = request();
    let (result, ()) = tokio::join!(service.watched_market_book(&req), async {
        let frame = socket.wait_for_action("view_market").await;
        socket.server_send(RawFrame {
            kind: "logged_in".into(),
            request_id: None,
            payload: Some(state()),
        });
        let seed = account.subscribe_market();
        respond(
            &socket,
            socket.sent().pop().unwrap(),
            json!({"action":"subscribe_market","base_id":"b","base_name":"Sample","items":[]}),
        );
        seed.await.unwrap();
        respond(&socket, frame, book());
    });
    assert!(account
        .watched_market_generation("reader", "p", "b")
        .is_some());
    assert!(matches!(result, Err(SdkError::MarketOwnerUnavailable)));
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "view_market")
            .count(),
        1
    );
}
