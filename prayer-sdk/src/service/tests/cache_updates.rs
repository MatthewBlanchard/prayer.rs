use super::*;

fn pilot_seed(id: &str, ship: &str, fuel: i64, credits: Option<i64>) -> Value {
    let mut player = json!({"id": id});
    if let Some(c) = credits { player["credits"] = json!(c); }
    json!({"player": player, "ship": {"id": ship, "fuel": fuel}, "location": {"system_id": "sol"}})
}

async fn setup_refresh_session(
    id_str: &str,
    state: Value,
) -> (Arc<RuntimeService>, Uuid, Arc<tokio::sync::Mutex<SessionHandle>>, spacemolt_lib_rs::Account, TestSocket) {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let (account, socket) = seeded_test_account_with_socket(Some(id_str.into()), state).await;
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = Some(account.clone());
    (service, id, session, account, socket)
}

#[tokio::test]
async fn cache_push_passes_blocked_hydration_without_another_read() {
    let seed = |fuel| json!({
        "player": {"id": "p", "credits": fuel}, "ship": {"id": "s", "fuel": fuel},
        "location": {"system_id": "sol", "poi_id": "deep_space"}
    });
    let (service, id, session, account, socket) = setup_refresh_session("p", seed(80)).await;
    service.wire_spacemolt_account_events(id, &account);
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    let ships = socket.wait_for_action("list_ships").await;
    assert_eq!(session.lock().await.actor.observed.fuel, 80);
    let before = socket.sent().len();
    service.clone().start_idle_session_refresher();
    socket.send_action_result(None, json!({"command": "travel", "result": seed(61)}));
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
    }).await.expect("cached event blocked behind list_ships");
    assert_eq!(socket.sent().len(), before);
    let stamp = session.lock().await.actor.observation.observed_at_utc;
    service.request_shutdown();
    socket.send_ok(ships.request_id, ok_list_ships("s", "runner"));
    refresh.await.unwrap().unwrap();
    let revision = {
        let guard = session.lock().await;
        assert_eq!(guard.actor.observed.fuel, 61);
        assert_eq!(guard.actor.observation.observed_at_utc, stamp);
        let rev = guard.actor.observation.projection.revision;
        assert!(rev > 0);
        rev
    };
    let pilot = service.bot_snapshot(id).await.unwrap();
    let fleet = service.state_snapshot().await;
    let both = &fleet.fleet.bots[&pilot.id];
    assert_eq!((both.projection.revision, pilot.projection.revision), (revision, revision));
    for k in ["ship", "player", "location"] {
        assert!(both.projection.sections[k].observed_at.is_some());
        assert_eq!(both.projection.sections[k].observed_at, pilot.projection.sections[k].observed_at);
        assert!(pilot.projection.sections[k].source.is_some());
    }
}

#[tokio::test]
async fn early_cache_publication_does_not_skip_initial_frontier_chart() {
    let (service, id, session, _, socket) = setup_refresh_session("pilot", json!({
        "player": {"id": "pilot", "stats": {"frontier_systems_explored": 1}},
        "ship": {"id": "s", "fuel": 80}, "location": {"system_id": "sol"}
    })).await;
    service.publish_cached_actor(id).await;
    assert!(session.lock().await.has_state);
    let map_reply = async {
        let req = socket.wait_for_action("get_map").await;
        socket.send_ok(req.request_id, json!({
            "total_count": 1, "systems": [{"system_id": "remote", "name": "Remote", "frontier_tier": 1,
                "visited": true, "visited_at": "test", "connections": [], "poi_count": 0, "position": {"x": 12, "y": 34}}]
        }));
    };
    let (result, ()) = tokio::join!(service.refresh_state(id), map_reply);
    result.unwrap();
    let remote = &service.knowledge_state.snapshot().galaxy.system_records["remote"];
    assert_eq!(remote.coordinates, Some((12.0, 34.0)));
    assert!(remote.first_entered_unix.is_none());
    service.refresh_state(id).await.unwrap();
    assert_eq!(socket.action_count("get_map"), 1);
}

#[tokio::test]
async fn replaced_handle_cannot_commit_a_blocked_forced_refresh() {
    let (service, id, session, _, socket) = setup_refresh_session("pilot", pilot_seed("pilot", "s", 80, None)).await;
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    socket.wait_for_action("list_ships").await;
    let replacement = seeded_test_account(pilot_seed("pilot", "s", 61, None)).await;
    RuntimeService::install_spacemolt_account(&mut *session.lock().await, replacement, "pilot".into(), "ws://mock".into());
    service.publish_cached_actor(id).await;
    assert!(refresh.await.unwrap().is_err());
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.fuel, 61);
    assert!(guard.hydrated_scope.is_none() && guard.last_state_refresh_completed_at.is_none());
}

#[tokio::test]
async fn changed_ship_discards_delayed_owned_ship_enrichment() {
    let (service, id, session, _, socket) = setup_refresh_session("pilot", pilot_seed("pilot", "old", 80, None)).await;
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    let req = socket.wait_for_action("list_ships").await;
    socket.send_action_result(None, json!({"command": "switch_ship", "result": pilot_seed("pilot", "new", 80, None)}));
    socket.send_ok(req.request_id, ok_list_ships("old", "runner"));
    refresh.await.unwrap().unwrap();
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.ship.id.as_deref(), Some("new"));
    assert!(guard.actor.observed.owned_ship_details.is_empty());
    assert!(guard.hydrated_scope.is_none() && guard.last_state_refresh_completed_at.is_none());
}

#[tokio::test]
async fn unsolicited_login_reseed_notifies_existing_subscribers_once() {
    let (account, socket) = seeded_test_account_with_socket(None, json!({})).await;
    let changes = Arc::new(StdMutex::new(Vec::new()));
    let sink = changes.clone();
    account.on_state_change(move |keys| sink.lock().unwrap().push(keys.to_vec()));
    socket.send_logged_in(json!({"ship": {"fuel": 5}}));
    assert_eq!(*changes.lock().unwrap(), vec![vec![spacemolt_lib_rs::protocol::StateSection::Ship]]);
}

#[tokio::test]
async fn busy_pilot_does_not_mask_another_pilots_update() {
    let service = RuntimeService::new();
    let (busy, quiet) = (service.create_session(), service.create_session());
    for (id, name) in [(busy, "busy"), (quiet, "quiet")] {
        attach_account(&service, id, seeded_test_account(pilot_seed(name, "s", 88, None)).await).await;
        service.publish_cached_actor(id).await;
    }
    service.get_session(busy).await.unwrap().lock().await.state_version = 9000;
    let before = service.state_snapshot().await;
    assert_eq!(before.fleet.bots.len(), 2);
    assert_eq!(before.version, service.state_snapshot().await.version);
    service.publish_cached_actor(quiet).await;
    assert_ne!(service.state_snapshot().await.version, before.version);
}

#[tokio::test]
async fn a_new_login_invalidates_a_read_on_the_same_handle() {
    let (service, id, session, _, socket) = setup_refresh_session("pilot", pilot_seed("pilot", "s", 80, None)).await;
    let svc = service.clone();
    let refresh = tokio::spawn(async move { svc.refresh_state(id).await });
    socket.wait_for_action("list_ships").await;
    socket.send_logged_in(pilot_seed("pilot", "s", 31, None));
    service.publish_cached_actor(id).await;
    assert!(refresh.await.unwrap().is_err());
    let guard = session.lock().await;
    assert_eq!(guard.actor.observed.fuel, 31);
    assert!(guard.hydrated_scope.is_none() && guard.last_state_refresh_completed_at.is_none());
}

#[tokio::test]
async fn repeated_events_for_a_locked_session_leave_room_for_other_pushes() {
    let service = Arc::new(RuntimeService::new());
    let (busy, quiet) = (service.create_session(), service.create_session());
    let locked = service.get_session(busy).await.unwrap();
    let _guard = locked.lock().await;
    let slot = service.get_session(quiet).await.unwrap();
    slot.lock().await.spacemolt_account = Some(seeded_test_account(pilot_seed("quiet", "ship", 77, None)).await);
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
    }).await.expect("one session blocked other pushes");
    service.request_shutdown();
}
