use super::*;
use crate::intel::{Charts, Reading};
use serde_json::json;
use spacemolt_lib_rs::schema::{FactionInfoResponse, IntelPage};

fn report(id: &str, target: &str, tick: i64) -> Value {
    json!({"system_id":id,"name":id,"police_level":1,"submitted_by":"scout",
        "submitter_name":"Scout","submitted_at_tick":99,
        "connections":[{"system_id":target},{"system_id":target}],
        "pois":[{"id":"belt","name":"Belt","type":"asteroid_belt","position":{"x":1,"y":2},
        "read_at_tick":tick,"hazard":{"type":"radiation","severity":2},"resources":[
            {"resource_id":"ore","richness":3,"remaining":0},
            {"resource_id":"gas","richness":2,"remaining":4}]},
            {"id":"mouth","name":"Mouth","type":"wormhole","position":{"x":2,"y":3}}]})
}

fn page(entries: Vec<Value>, offset: i64, total: i64) -> IntelPage {
    serde_json::from_value(
        json!({"entries":entries,"count":entries.len(),"offset":offset,
        "total":total,"current_tick":100,"intel_level":1,"message":"","live_systems":["a"]}),
    )
    .unwrap()
}

#[test]
fn intel_readings_and_private_routes_follow_changed_charts() {
    let direct = GalaxyData::default();
    direct.precompute_routes();
    let mut charts = Charts::default();
    assert!(charts.ingest(page(vec![report("a", "b", 7)], 0, 1)));
    let view = charts.project("p".into(), "f".into(), &direct);
    let entry = &view.reports["a"].entry;
    assert_eq!(view.poi_reading("a", "belt"), Reading::Stale(7));
    assert_eq!(view.resource_reading("a", "belt", "ore"), Reading::Stale(7));
    assert_eq!(view.resource_reading("a", "belt", "gas"), Reading::Stale(7));
    let hazard = entry.pois[0].hazard.as_ref().unwrap();
    assert_eq!(hazard.type_, "radiation");
    assert_eq!(hazard.severity, 2);
    assert_eq!(entry.pois[0].resources[0].remaining, 0);
    assert_eq!(view.galaxy.poi_records["belt"].resources[0].remaining, None);
    assert!(view.galaxy.system_records["b"].connections.is_empty());
    assert_eq!(entry.submitted_by, "scout");
    assert!(view.galaxy.system_records["a"].last_entered_unix.is_none());
    assert!(view.galaxy.poi_records["belt"].last_visited_unix.is_none());
    assert!(!view.galaxy.poi_records.contains_key("mouth"));
    assert_eq!(view.galaxy.hop_distance("a", "b"), Some(1));
    assert_eq!(view.galaxy.hop_distance("b", "a"), None);
    assert_eq!(direct.hop_distance("a", "b"), None);
    assert!(charts.ingest(page(vec![report("a", "c", 100)], 0, 1)));
    let changed = charts.project("p".into(), "f".into(), &direct);
    assert_eq!(changed.galaxy.hop_distance("a", "b"), None);
    assert_eq!(changed.galaxy.hop_distance("a", "c"), Some(1));
    assert_eq!(view.galaxy.hop_distance("a", "b"), Some(1));
}

#[test]
fn intel_paging_deduplicates_and_prunes_after_complete_sweep() {
    let mut charts = Charts::default();
    let view = |c: &Charts| c.project("p".into(), "f".into(), &GalaxyData::default());
    let mut older = report("a", "c", 7);
    older["submitted_at_tick"] = json!(90);
    assert!(charts.ingest(page(vec![report("a", "b", 8), older], 0, 3)));
    assert_eq!(view(&charts).next_offset, Some(2));
    assert_eq!(view(&charts).galaxy.system_records["a"].connections, ["b"]);
    assert!(charts.ingest(page(vec![report("d", "e", 9)], 2, 3)));
    assert_eq!(charts.offset, 0);
    assert!(charts.ingest(page(vec![report("a", "b", 9)], 0, 2)));
    assert_eq!(view(&charts).reports.len(), 2);
    assert!(charts.ingest(page(vec![report("a", "b", 9)], 1, 2)));
    assert_eq!(view(&charts).reports.len(), 1);
    assert!(charts.ingest(page(vec![], 0, 0)));
    assert!(view(&charts).reports.is_empty());
    for invalid in [
        page(vec![], 0, 1),
        page(vec![], 1, 1),
        page(vec![report("a", "b", 1); 51], 0, 51),
    ] {
        assert!(!charts.ingest(invalid));
    }
}

#[test]
fn intel_cannot_override_direct_absence_or_safety() {
    let mut direct = GalaxyData::default();
    direct.system_records.insert(
        "a".into(),
        prayer_state::SystemKnowledge {
            id: "a".into(),
            name: Some("Direct".into()),
            connections_complete: true,
            is_stronghold: true,
            stronghold_observed: true,
            pois_complete: true,
            ..Default::default()
        },
    );
    direct.poi_records.insert(
        "belt".into(),
        prayer_state::PoiKnowledge {
            id: "belt".into(),
            system_id: "a".into(),
            resources_complete: true,
            ..Default::default()
        },
    );
    let mut charts = Charts::default();
    assert!(charts.ingest(page(vec![report("a", "b", 100)], 0, 1)));
    let view = charts.project("p".into(), "f".into(), &direct);
    assert_eq!(view.galaxy, direct);
}

fn info() -> FactionInfoResponse {
    serde_json::from_value(json!({"id":"f","is_member":true,"facilities":[
        {"active":true,"base_id":"station","facility_id":"terminal","type":"example","faction_service":"intel","name":"Terminal"}],
        "at_war":false,"charter":"","created_at":"","description":"","is_ally":false,
        "is_enemy":false,"leader_id":"p","leader_username":"P","member_count":1,"name":"F",
        "owned_bases":0,"primary_color":"","secondary_color":"","tag":"F",
        "total_fuel_capacity":0,"total_fuel_reserve":0})).unwrap()
}

fn restore_player(socket: &TestSocket, change: &str) {
    let mut player = json!({"id":"p","faction_id":"f"});
    let original = player.clone();
    let field = match change {
        "rank_restored" | "info_rank_restored" => "faction_rank",
        "faction_restored" | "info_faction_restored" => "faction_id",
        "unrelated" => "username",
        _ => unreachable!(),
    };
    player[field] = json!("other");
    // Both frames arrive before the actor reads the latest snapshot.
    for value in [player, original] {
        socket.server_send(RawFrame {
            kind: "action_result".into(),
            request_id: None,
            payload: Some(json!({"result":{"player":value}})),
        });
    }
}

async fn intel_fixture() -> (RuntimeService, Uuid, spacemolt_lib_rs::Account, TestSocket) {
    let path = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let service = RuntimeService::with_spacemolt_client(
        Arc::new(spacemolt_lib_rs::SpacemoltClient::default()),
        "ws://mock".into(),
        crate::RuntimeServiceOptions {
            knowledge_state_path: path.join("knowledge.json"),
            session_state_path: path.join("sessions.json"),
            ..Default::default()
        },
    );
    let id = service
        .create_session_with_label(Some("Pilot".into()))
        .unwrap();
    let (account, socket) =
        seeded_test_account_with_socket(None, json!({"player":{"id":"p","faction_id":"f"}})).await;
    let handle = service.get_session(id).await.unwrap();
    {
        let mut session = handle.lock().await;
        session.has_state = true;
        session.bot_id = Some("p".into());
        session.spacemolt_account = Some(account.clone());
        session.bot_state_mut().player.id = Some("p".into());
        session.bot_state_mut().player.faction_id = Some("f".into());
    }
    (service, id, account, socket)
}

#[tokio::test]
async fn intel_rate_limit_never_retries_even_after_faction_change() {
    for (action, revoke) in [
        ("query_intel", true),
        ("info", true),
        ("query_intel", false),
        ("info", false),
    ] {
        let (service, id, account, socket) = intel_fixture().await;
        if action == "query_intel" {
            let requested = account.authenticated_player().map(|(_, version)| version);
            service
                .get_session(id)
                .await
                .unwrap()
                .lock()
                .await
                .observe_intel_access(&account, requested, Some(&info()));
        }
        tokio::join!(
            async {
                if action == "query_intel" {
                    assert!(service.refresh_intel_page(id).await.unwrap());
                } else {
                    assert!(service.refresh_faction_knowledge(id).await.is_err());
                }
            },
            async {
                let frame = socket.wait_for_action(action).await;
                socket.server_send(RawFrame {
                    kind: "error".into(),
                    request_id: frame.request_id,
                    payload: Some(json!({"code":"rate_limited","message":"Retry in 0 seconds."})),
                });
                if !revoke {
                    return;
                }
                // Change identity before the query future can process the error.
                socket.server_send(RawFrame {
                    kind: "action_result".into(),
                    request_id: None,
                    payload: Some(json!({"result":{"player":{"id":"p","faction_id":"other"}}})),
                });
                assert_eq!(
                    account
                        .authenticated_player()
                        .unwrap()
                        .0
                        .faction_id
                        .as_deref(),
                    Some("other")
                );
            }
        );
        assert!(!service.refresh_intel_page(id).await.unwrap());
        assert_eq!(
            socket.sent().len(),
            1,
            "{action} retried (revoked: {revoke})"
        );
    }
}

#[tokio::test]
async fn intel_stale_identity_cannot_send_even_after_faction_is_restored() {
    let (_, _, account, socket) = intel_fixture().await;
    let (_, version) = account.authenticated_player().unwrap();
    restore_player(&socket, "faction_restored");
    assert!(account.own_faction_info_once(version).await.is_err());
    assert!(account
        .query_intel_page_once(
            version,
            &spacemolt_lib_rs::account::IntelGrant::new(Instant::now() + Duration::from_secs(60)),
            spacemolt_lib_rs::commands::SpacemoltIntelQueryIntelParams {
                limit: Some(1),
                offset: Some(0),
                source_faction_id: None,
                poi_type: None,
                resource_type: None,
                system_id: None,
                system_name: None,
            }
        )
        .await
        .is_err());
    assert!(socket.sent().is_empty());
}

#[tokio::test]
async fn intel_typed_read_is_single_flight_and_revocation_discards_results() {
    for change in [
        "none",
        "unrelated",
        "expired",
        "info_rank_restored",
        "info_faction_restored",
        "rank_restored",
        "faction_restored",
        "empty_facilities",
        "membership",
        "inactive",
        "construction",
        "switch",
        "regrant",
        "denied",
        "rank",
        "leave_and_return",
        "wrong_faction",
        "wrong_service",
        "no_service",
        "missing_id",
    ] {
        let (service, id, account, socket) = intel_fixture().await;
        let handle = service.get_session(id).await.unwrap();
        let mut access = info();
        let requested = account.authenticated_player().map(|(_, version)| version);
        assert!(!service.refresh_intel_page(id).await.unwrap());
        let during_info = matches!(change, "info_rank_restored" | "info_faction_restored");
        let (hydrated, ()) = tokio::join!(service.refresh_faction_knowledge(id), async {
            let frame = socket.wait_for_action("info").await;
            assert_eq!(frame.tool, "spacemolt_faction");
            if during_info {
                restore_player(&socket, change);
            }
            socket.server_send(RawFrame {
                kind: "result".into(),
                request_id: frame.request_id,
                payload: Some(json!({"result":"ok","structuredContent":access})),
            });
        });
        hydrated.unwrap();
        if during_info {
            assert!(!service.refresh_intel_page(id).await.unwrap(), "{change}");
            assert_eq!(socket.sent().len(), 1);
            continue;
        }
        let (result, ()) = tokio::join!(service.refresh_intel_page(id), async {
            let frame = socket.wait_for_action("query_intel").await;
            assert_eq!(frame.tool, "spacemolt_intel");
            assert_eq!(frame.payload, Some(json!({"offset":0,"limit":50})));
            service.refresh_intel_page(id).await.unwrap();
            let mut session = handle.lock().await;
            match change {
                "rank_restored" | "faction_restored" | "unrelated" => {
                    restore_player(&socket, change);
                }
                "expired" => session.expire_intel_access(),
                "empty_facilities" => access.facilities.clear(),
                "no_service" => access.facilities[0].faction_service = None,
                "missing_id" => access.facilities[0].facility_id.clear(),
                "membership" => access.is_member = false,
                "inactive" => access.facilities[0].active = false,
                "construction" => access.facilities[0].under_construction = Some(true),
                "switch" => session.bot_state_mut().player.faction_id = Some("other".into()),
                "wrong_faction" => access.id = "other".into(),
                "wrong_service" => {
                    access.facilities[0].faction_service = Some("trade_intel".into())
                }
                "rank" => session.bot_state_mut().player.faction_rank = Some("other".into()),
                "leave_and_return" => {
                    let original = session.actor.observed.clone();
                    session.replace_observed(Arc::new(BotState::default()));
                    session.replace_observed(original);
                }
                "regrant" => session.observe_intel_access(&account, requested, None),
                _ => (),
            }
            if !matches!(
                change,
                "expired" | "rank_restored" | "faction_restored" | "unrelated"
            ) {
                session.observe_intel_access(&account, requested, Some(&access));
            }
            let mut payload = page(vec![report("a", "b", 100)], 0, 1);
            if change == "denied" {
                payload.intel_level = 0;
            }
            socket.server_send(RawFrame {
                kind: "result".into(),
                request_id: frame.request_id,
                payload: Some(json!({"result":"ok","structuredContent":payload})),
            });
        });
        result.unwrap();
        assert_eq!(socket.sent().len(), 2);
        assert_eq!(
            service.faction_intel(id, "p").await.unwrap().is_some(),
            matches!(change, "none" | "unrelated"),
            "{change}"
        );
        assert!(service.faction_intel(id, "other").await.unwrap().is_none());
        assert!(service
            .cached_galaxy_snapshot()
            .await
            .system_records
            .is_empty());
        access.is_member = false;
        handle
            .lock()
            .await
            .observe_intel_access(&account, requested, Some(&access));
        assert!(service.faction_intel(id, "p").await.unwrap().is_none());
    }
}

#[test]
fn intel_live_zero_is_not_missing_and_ages_on_the_next_page() {
    let mut charts = Charts::default();
    let a = report("a", "b", 100);
    assert!(charts.ingest(page(vec![a], 0, 2)));
    let view = |c: &Charts| c.project("p".into(), "f".into(), &GalaxyData::default());
    assert_eq!(
        view(&charts).resource_reading("a", "belt", "ore"),
        Reading::Live(100)
    );
    assert_eq!(
        view(&charts).galaxy.poi_records["belt"].resources[0].remaining,
        Some(0)
    );
    assert_eq!(
        view(&charts).galaxy.poi_records["belt"].resources[1].remaining,
        Some(4)
    );
    assert_eq!(
        view(&charts).resource_reading("a", "belt", "gas"),
        Reading::Live(100)
    );
    assert_eq!(
        view(&charts).resource_reading("a", "belt", "absent"),
        Reading::Missing
    );
    let mut next = page(vec![report("b", "c", 101)], 1, 2);
    next.current_tick = 101;
    assert!(charts.ingest(next));
    assert_eq!(
        view(&charts).resource_reading("a", "belt", "ore"),
        Reading::Stale(100)
    );
    assert_eq!(
        view(&charts).galaxy.poi_records["belt"].resources[0].remaining,
        None
    );
    assert_eq!(view(&charts).poi_reading("b", "belt"), Reading::Stale(101));
    assert_eq!(
        view(&charts).poi_reading("absent", "belt"),
        Reading::Missing
    );
}

#[test]
fn intel_changed_total_or_level_cannot_mix_sweeps() {
    for (total, level) in [(3, 2), (2, 1)] {
        let mut charts = Charts::default();
        let mut start = page(vec![report("a", "b", 5)], 0, 2);
        start.intel_level = 2;
        assert!(charts.ingest(start));
        let mut next = page(vec![report("b", "c", 6)], 1, total);
        next.intel_level = level;
        assert!(!charts.ingest(next));
    }
}

#[test]
fn intel_zero_and_omitted_ticks_are_unverified_even_at_tick_zero() {
    for tick in [0, 100] {
        for omitted in [true, false] {
            let mut charts = Charts::default();
            let mut entry = report("a", "b", 0);
            entry["submitted_at_tick"] = json!(tick);
            if omitted {
                entry["pois"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("read_at_tick");
            }
            let mut data = page(vec![entry], 0, 1);
            data.current_tick = tick;
            assert!(charts.ingest(data));
            let view = charts.project("p".into(), "f".into(), &GalaxyData::default());
            assert_eq!(view.poi_reading("a", "belt"), Reading::Missing);
            for resource in ["ore", "gas"] {
                assert_eq!(
                    view.resource_reading("a", "belt", resource),
                    Reading::Missing
                );
            }
            assert!(view.galaxy.poi_records["belt"]
                .resources
                .iter()
                .all(|r| r.remaining.is_none()));
            assert!(view.reports["a"].entry.pois[0].hazard.is_some());
        }
    }
}

#[test]
fn intel_rejects_invalid_submission_ticks_before_merging() {
    for submitted in [999, -1] {
        let mut charts = Charts::default();
        assert!(charts.ingest(page(vec![report("a", "b", 98)], 0, 1)));

        let mut invalid = page(vec![report("a", "wrong", 100)], 0, 1);
        invalid.entries[0].submitted_at_tick = submitted;
        assert!(
            !charts.ingest(invalid),
            "accepted submission tick {submitted}"
        );

        let mut replacement = page(vec![report("a", "c", 99)], 0, 1);
        replacement.current_tick = 101;
        replacement.entries[0].submitted_at_tick = 101;
        assert!(charts.ingest(replacement));
        let view = charts.project("p".into(), "f".into(), &GalaxyData::default());
        assert_eq!(view.galaxy.system_records["a"].connections, ["c"]);
        assert_eq!(view.poi_reading("a", "belt"), Reading::Stale(99));
    }
}

#[test]
fn intel_orders_chart_and_poi_updates_independently() {
    let mut charts = Charts::default();
    assert!(charts.ingest(page(vec![report("a", "b", 98)], 0, 1)));
    for tick in [Some(7), Some(0), None] {
        let mut update = page(vec![report("a", "c", 0)], 0, 1);
        let entry = &mut update.entries[0];
        entry.submitted_at_tick = 100;
        entry.pois[0].read_at_tick = tick;
        entry.pois[0].hazard = None;
        entry.pois[0].resources.clear();
        entry.pois[1].read_at_tick = Some(99);
        assert!(charts.ingest(update));
        let view = charts.project("p".into(), "f".into(), &GalaxyData::default());
        assert_eq!(view.galaxy.system_records["a"].connections, ["c"]);
        assert_eq!(
            view.resource_reading("a", "belt", "gas"),
            Reading::Stale(98)
        );
        assert!(view.reports["a"].entry.pois[0].hazard.is_some());
        assert_eq!(view.poi_reading("a", "mouth"), Reading::Stale(99));
    }
    let mut update = page(vec![report("a", "b", 100)], 0, 1);
    update.entries[0].pois[0].resources.clear();
    assert!(charts.ingest(update));
    let view = charts.project("p".into(), "f".into(), &GalaxyData::default());
    assert_eq!(view.galaxy.system_records["a"].connections, ["c"]);
    assert_eq!(view.poi_reading("a", "belt"), Reading::Live(100));
    assert_eq!(view.resource_reading("a", "belt", "gas"), Reading::Missing);
}

#[test]
fn intel_rejects_invalid_hazards() {
    for hazard in [
        json!("storm"),
        json!({"kind":"storm","severity":1}),
        json!({"type":"storm"}),
        json!({"type":"storm","severity":0}),
        json!({"type":"storm","severity":5}),
        json!({"type":"storm","severity":1.5}),
    ] {
        let mut entry = report("a", "b", 100);
        entry["pois"][0]["hazard"] = hazard;
        assert!(serde_json::from_value::<spacemolt_lib_rs::schema::IntelPageEntry>(entry).is_err());
    }
}

#[tokio::test]
async fn intel_background_refresh_uses_installed_account_and_idle_hydration() {
    let path = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let service = Arc::new(RuntimeService::with_spacemolt_client(
        Arc::new(spacemolt_lib_rs::SpacemoltClient::default()),
        "ws://mock".into(),
        crate::RuntimeServiceOptions {
            knowledge_state_path: path.join("knowledge.json"),
            session_state_path: path.join("sessions.json"),
            ..Default::default()
        },
    ));
    let id = service
        .create_session_with_label(Some("Pilot".into()))
        .unwrap();
    let (account, socket) = seeded_test_account_with_socket(
        None,
        json!({"player":{"id":"p","faction_id":"f","faction_rank":"member"}}),
    )
    .await;
    let handle = service.get_session(id).await.unwrap();
    RuntimeService::install_spacemolt_account(
        &mut *handle.lock().await,
        account,
        "p".into(),
        "ws://mock".into(),
    );
    Arc::clone(&service).start_idle_session_refresher();
    let mut sent = 0;
    let mut hydrated = false;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            for frame in socket.sent().into_iter().skip(sent) {
                sent += 1;
                let content = match (frame.tool.as_str(), frame.action.as_str()) {
                    ("spacemolt_faction", "info") => {
                        hydrated = true;
                        json!(info())
                    }
                    ("spacemolt_intel", "query_intel") => {
                        assert!(hydrated);
                        assert_eq!(frame.payload, Some(json!({"limit":50,"offset":0})));
                        json!(page(vec![report("a", "b", 100)], 0, 1))
                    }
                    _ => json!({}),
                };
                socket.server_send(RawFrame {
                    kind: "result".into(),
                    request_id: frame.request_id,
                    payload: Some(json!({"result":"ok","structuredContent":content})),
                });
            }
            if let Some(view) = service.faction_intel(id, "p").await.unwrap() {
                break view;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    service.stop_background_workers().await;
    let view = result.unwrap_or_else(|_| panic!("idle refresh sent {:?}", socket.sent()));
    assert_eq!(
        view.resource_reading("a", "belt", "ore"),
        Reading::Live(100)
    );
    assert_eq!(
        view.reports["a"].entry.pois[0]
            .hazard
            .as_ref()
            .unwrap()
            .severity,
        2
    );
    assert!(!service
        .cached_galaxy_snapshot()
        .await
        .system_records
        .contains_key("a"));
}

#[test]
fn intel_coverage_loss_at_the_same_tick_hides_live_stock() {
    let mut charts = Charts::default();
    assert!(charts.ingest(page(vec![report("a", "b", 100)], 0, 2)));
    let mut next = page(vec![report("b", "c", 100)], 1, 2);
    next.live_systems.clear();
    assert!(charts.ingest(next));
    let view = charts.project("p".into(), "f".into(), &GalaxyData::default());
    assert_eq!(
        view.resource_reading("a", "belt", "ore"),
        Reading::Stale(100)
    );
    assert_eq!(view.galaxy.poi_records["belt"].resources[0].remaining, None);
}

#[tokio::test]
async fn intel_queued_page_requires_continuous_access_at_websocket_acceptance() {
    for change in [
        "unchanged",
        "renew",
        "inactive",
        "membership",
        "expired",
        "expired_regrant",
        "regrant",
        "replacement",
        "session_drop",
    ] {
        let (service, id, account, socket) = intel_fixture().await;
        let handle = service.get_session(id).await.unwrap();
        let requested = account.authenticated_player().map(|(_, v)| v);
        let mut access = info();
        handle
            .lock()
            .await
            .observe_intel_access(&account, requested, Some(&access));
        let (writer, drain) = spacemolt_lib_rs::transport::socket::delayed_socket();
        *socket.inner.delayed.lock().unwrap() = Some(writer);

        let mut refresh = Box::pin(service.refresh_intel_page(id));
        tokio::select! {
            biased;
            result = &mut refresh => panic!("page did not queue: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        if change == "session_drop" {
            service.sessions.write().remove(&id);
            let weak = Arc::downgrade(&handle);
            drop(handle);
            assert!(weak.upgrade().is_none());
        } else {
            let mut session = handle.lock().await;
            let deadline = Instant::now() + Duration::from_millis(20);
            match change {
                "inactive" => access.facilities[0].active = false,
                "membership" => access.is_member = false,
                "replacement" => access.facilities[0].facility_id = "other".into(),
                "regrant" => session.observe_intel_access(&account, requested, None),
                "expired" | "expired_regrant" | "renew" => {
                    session.set_intel_deadline(deadline);
                    if change != "renew" {
                        tokio::time::sleep_until(deadline.into()).await;
                    }
                }
                "unchanged" => {}
                _ => unreachable!(),
            }
            if !matches!(change, "unchanged" | "expired") {
                session.observe_intel_access(&account, requested, Some(&access));
            }
            if change == "renew" {
                tokio::time::sleep_until(deadline.into()).await;
            }
        }
        let frames = drain.await;
        let allowed = matches!(change, "unchanged" | "renew");
        assert_eq!(frames.len(), usize::from(allowed), "{change}");
        if let Some(frame) = frames.into_iter().next() {
            assert_eq!(frame.action, "query_intel");
            socket.server_send(RawFrame {
                kind: "result".into(),
                request_id: frame.request_id,
                payload: Some(
                    json!({"result":"ok","structuredContent":page(vec![report("a","b",100)],0,1)}),
                ),
            });
        }
        let result = tokio::time::timeout(Duration::from_millis(100), refresh)
            .await
            .expect("settled without a query timeout");
        if change == "session_drop" {
            assert!(matches!(result, Err(crate::SdkError::SessionNotFound)));
        } else {
            assert!(result.unwrap());
            assert_eq!(
                service.faction_intel(id, "p").await.unwrap().is_some(),
                allowed,
                "{change}"
            );
        }
    }
}
