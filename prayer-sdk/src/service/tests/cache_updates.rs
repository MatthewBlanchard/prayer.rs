use super::*;
#[tokio::test]
async fn cache_push_passes_blocked_hydration_without_another_read() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let seed = |fuel| {
        serde_json::json!({
            "player":{"id":"p", "credits":fuel},
            "ship":{"id":"s", "fuel":fuel},
            "location":{"system_id":"sol","poi_id":"deep_space"}
        })
    };
    let (account, socket) = seeded_test_account_with_socket(Some("p".into()), seed(80)).await;
    service.wire_spacemolt_account_events(id, &account);
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account);
    let refresh_service = service.clone();
    let refresh = tokio::spawn(async move { refresh_service.refresh_state(id).await });
    let ships = socket.wait_for_action("list_ships").await;
    assert_eq!(session.lock().await.actor.observed.fuel, 80);
    let before = socket.sent().len();
    service.clone().start_idle_session_refresher();
    socket.server_send(RawFrame {
        kind: "action_result".into(),
        request_id: None,
        payload: Some(serde_json::json!({"command":"travel","result":seed(61)})),
    });
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let guard = session.lock().await;
            if guard.actor.observed.fuel == 61 {
                assert_eq!(guard.actor.observed.player.credits, Some(61));
                assert!(guard.last_state_refresh_completed_at.is_none());
                break;
            }
            drop(guard);
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cached event blocked behind list_ships");
    assert_eq!(socket.sent().len(), before);
    let stamp = session.lock().await.actor.observation.observed_at_utc;
    service.request_shutdown();
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: ships.request_id,
        payload: Some(serde_json::json!({"result":"ok","structuredContent":{
            "active_ship_class":"runner","active_ship_id":"s","count":1,
            "ships":[{"ship_id":"s","class_id":"runner","is_active":true}]
        }})),
    });
    refresh.await.unwrap().unwrap();
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.fuel, 61);
    assert_eq!(guard.actor.observation.observed_at_utc, stamp);
    let revision = guard.actor.observation.projection.revision;
    assert!(revision > 0);
    drop(guard);
    let pilot = service.bot_snapshot(id).await.unwrap();
    let fleet = service.state_snapshot().await;
    let both = &fleet.fleet.bots[&pilot.id];
    assert_eq!(both.projection.revision, revision);
    assert_eq!(pilot.projection.revision, revision);
    for k in ["ship", "player", "location"] {
        assert!(both.projection.sections[k].observed_at.is_some());
        assert_eq!(
            both.projection.sections[k].observed_at,
            pilot.projection.sections[k].observed_at
        );
        assert!(pilot.projection.sections[k].source.is_some());
    }
}
#[tokio::test]
async fn early_cache_publication_does_not_skip_initial_frontier_chart() {
    let service = RuntimeService::new();
    let id = service.create_session();
    let (account, socket) = seeded_test_account_with_socket(
        Some("pilot".into()),
        serde_json::json!({
            "player":{"id":"pilot", "stats":{"frontier_systems_explored":1}},
            "ship":{"id":"s", "fuel":80},
            "location":{"system_id":"sol"}
        }),
    )
    .await;
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account);
    service.publish_cached_actor(id).await;
    assert!(session.lock().await.has_state);
    let map_reply = async {
        let req = socket.wait_for_action("get_map").await;
        socket.server_send(RawFrame {
            kind: "result".into(),
            request_id: req.request_id,
            payload: Some(serde_json::json!({"result":"ok","structuredContent":{
                "total_count":1, "systems":[{"system_id":"remote","name":"Remote",
                "frontier_tier":1,"visited":true,"visited_at":"test","connections":[],
                "poi_count":0,"position":{"x":12,"y":34}}]
            }})),
        });
    };
    let (result, ()) = tokio::join!(service.refresh_state(id), map_reply);
    result.unwrap();
    let knowledge = service.knowledge_state.snapshot();
    let remote = &knowledge.galaxy.system_records["remote"];
    assert_eq!(remote.coordinates, Some((12.0, 34.0)));
    assert!(remote.first_entered_unix.is_none());
    {
        service.refresh_state(id).await.unwrap();
        assert_eq!(
            socket
                .sent()
                .iter()
                .filter(|frame| frame.action == "get_map")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn replaced_handle_cannot_commit_a_blocked_forced_refresh() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let seed = |fuel| {
        serde_json::json!({
            "player":{"id":"pilot"}, "ship":{"id":"s", "fuel":fuel},
            "location":{"system_id":"sol"}
        })
    };
    let (account, socket) = seeded_test_account_with_socket(Some("pilot".into()), seed(80)).await;
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account);
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    socket.wait_for_action("list_ships").await;
    let replacement = seeded_test_account(seed(61)).await;
    RuntimeService::install_spacemolt_account(
        &mut *session.lock().await,
        replacement,
        "pilot".into(),
        "ws://mock".into(),
    );
    service.publish_cached_actor(id).await;
    assert!(refresh.await.unwrap().is_err());
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.fuel, 61);
    assert!(guard.hydrated_scope.is_none());
    assert!(guard.last_state_refresh_completed_at.is_none());
}

#[tokio::test]
async fn changed_ship_discards_delayed_owned_ship_enrichment() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let seed = |ship| {
        serde_json::json!({
            "player":{"id":"pilot"}, "ship":{"id":ship, "fuel":80},
            "location":{"system_id":"sol"}
        })
    };
    let (account, socket) =
        seeded_test_account_with_socket(Some("pilot".into()), seed("old")).await;
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account);
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    let request = socket.wait_for_action("list_ships").await;
    socket.server_send(RawFrame {
        kind: "action_result".into(),
        request_id: None,
        payload: Some(serde_json::json!({"command":"switch_ship","result":seed("new")})),
    });
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: request.request_id,
        payload: Some(serde_json::json!({"result":"ok","structuredContent":{
            "active_ship_class":"runner","active_ship_id":"old","count":1,
            "ships":[{"ship_id":"old","class_id":"runner","is_active":true}]
        }})),
    });
    refresh.await.unwrap().unwrap();
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.ship.id.as_deref(), Some("new"));
    assert!(guard.actor.observed.owned_ship_details.is_empty());
    assert!(guard.hydrated_scope.is_none());
    assert!(guard.last_state_refresh_completed_at.is_none());
}
#[tokio::test]
async fn unsolicited_login_reseed_notifies_existing_subscribers_once() {
    let (account, socket) = seeded_test_account_with_socket(None, serde_json::json!({})).await;
    let changes = Arc::new(StdMutex::new(Vec::new()));
    let sink = changes.clone();
    account.on_state_change(move |keys| sink.lock().unwrap().push(keys.to_vec()));
    socket.server_send(RawFrame {
        kind: "logged_in".into(),
        request_id: None,
        payload: Some(serde_json::json!({"ship":{"fuel":5}})),
    });
    assert_eq!(
        *changes.lock().unwrap(),
        vec![vec![spacemolt_lib_rs::protocol::StateSection::Ship]]
    );
}

#[tokio::test]
async fn busy_pilot_does_not_mask_another_pilots_update() {
    let service = RuntimeService::new();
    let busy = service.create_session();
    let quiet = service.create_session();
    for (id, name) in [(busy, "busy"), (quiet, "quiet")] {
        let account = seeded_test_account(serde_json::json!({
            "player":{"id":name}, "ship":{"fuel":88},
            "location":{"system_id":"sol"}
        }))
        .await;
        service
            .get_session(id)
            .await
            .unwrap()
            .lock()
            .await
            .spacemolt_account = Some(account);
        service.publish_cached_actor(id).await;
    }
    service
        .get_session(busy)
        .await
        .unwrap()
        .lock()
        .await
        .state_version = 9000;
    let before = service.state_snapshot().await;
    assert_eq!(before.fleet.bots.len(), 2);
    assert_eq!(before.version, service.state_snapshot().await.version);
    service.publish_cached_actor(quiet).await;
    assert!(service.state_snapshot().await.version != before.version);
}

#[tokio::test]
async fn a_new_login_invalidates_a_read_on_the_same_handle() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let seed = |fuel| {
        serde_json::json!({
            "player":{"id":"pilot"}, "ship":{"id":"s", "fuel":fuel}, "location":{"system_id":"sol"}
        })
    };
    let (account, socket) = seeded_test_account_with_socket(Some("pilot".into()), seed(80)).await;
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account);
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    socket.wait_for_action("list_ships").await;
    socket.server_send(RawFrame {
        kind: "logged_in".into(),
        request_id: None,
        payload: Some(seed(31)),
    });
    service.publish_cached_actor(id).await;
    assert!(refresh.await.unwrap().is_err());
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.fuel, 31);
    assert!(guard.hydrated_scope.is_none());
    assert!(guard.last_state_refresh_completed_at.is_none());
}

#[tokio::test]
async fn repeated_events_for_a_locked_session_leave_room_for_other_pushes() {
    let service = Arc::new(RuntimeService::new());
    let busy = service.create_session();
    let quiet = service.create_session();
    let locked = service.get_session(busy).await.unwrap();
    let _guard = locked.lock().await;
    let slot = service.get_session(quiet).await.unwrap();
    slot.lock().await.spacemolt_account = Some(
        seeded_test_account(serde_json::json!({
            "player":{"id":"quiet"}, "ship":{"id":"ship","fuel":77}, "location":{"system_id":"sol"}
        }))
        .await,
    );
    service.clone().start_idle_session_refresher();
    for _ in 0..8 {
        service.account_state_tx.send(busy).unwrap();
        tokio::task::yield_now().await;
    }
    service.account_state_tx.send(quiet).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while slot.lock().await.actor.observed.fuel != 77 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("one session blocked other pushes");
    service.request_shutdown();
}
