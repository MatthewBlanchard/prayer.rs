use super::*;
use crate::{PrayerSdk, PrayerSdkOptions};
use serde_json::json;

fn sdk() -> PrayerSdk {
    PrayerSdk::new(
        PrayerSdkOptions::new(
            Arc::new(crate::SpacemoltClient::default()),
            "http://example.invalid",
        )
        .with_state_directory(std::env::temp_dir().join(format!("arrival-{}", Uuid::new_v4()))),
    )
}

fn fixture(id: Uuid, request: Uuid) -> (Value, Value) {
    let run = "navigation";
    let claim = json!({"owner":{"owner_type":"manual","run_id":run},"generation":7});
    let actions = crate::action_envelopes(
        &prayer_actions::RunId(run.into()),
        vec![
            prayer_actions::Action::Go {
                destination: prayer_actions::GoTarget::Poi("port".into()),
            },
            prayer_actions::Action::Dock,
        ],
    );
    let hold = json!({"request_id":request,"index":0,"claim":claim,"action":actions[0],
        "player_id":"pilot","ship_id":"ship","base_id":null,"operation":"spacemolt/jump",
        "arguments":{"id":"beta"},"started":Utc::now(),"interrupt":false});
    let record = json!({"id":id,"label":"pilot","bot_id":"pilot","created_utc":Utc::now(),"last_updated_utc":Utc::now(),
        "hold":hold,"execution":{"schema_version":2,"active_continuation":null,
        "action_run":{"run_id":run,"actions":actions,"outcome":null},
        "producer":{"kind":"manual","checkpoint":{"schema_version":1,"run_id":run,"claim":claim}},
        "scheduler":{"schema_version":1,"generation":7,"claim":claim,"running":{"paused":false,
           "envelope":actions[0],"continuation":{"schema_version":1,"executor":"prayer-runtime",
              "state":{"Go":{"target":"port","resolved_system":"gamma","resolved_poi":"port","did_move":true,"origin":null}}}},
           "pending":[actions[1]],"completed":[],"interrupt_pending":[],"interrupt":null,"halted":false,"halt_reason":null}}});
    let wire = json!({"request_id":request,"type":"action_result","payload":{"command":"jump","tick":10,
        "result":{"details":{"action":"jumped","from_system":"Alpha","system":"Beta","system_id":"beta","poi":"belt","navigation_xp":1},
         "location":{"system_id":"beta","poi_id":"belt"},"ship":{"id":"ship"},"queue":{"has_pending":false}}}});
    (record, wire)
}

fn status() -> Value {
    json!({
        "queue":{"has_pending":false},
        "player":{"id":"pilot","username":"pilot","clan_tag":"","credits":0,"empire":"","home_base":"","is_cloaked":false,
            "primary_color":"","secondary_color":"","stats":{},"status_message":""},
        "location":{"system_id":"beta","system_name":"Beta","poi_id":"belt","poi_name":"Belt","poi_type":"belt",
            "connections":[],"nearby_empire_npcs":[],"nearby_leviathans":[],"nearby_pirates":[],"nearby_players":[],"nearby_prizes":[],"nearby_repeaters":[],"resources":[],
            "empire":"","security_status":"","nearby_empire_npc_count":0,"nearby_pirate_count":0,"nearby_player_count":0,"nearby_prize_count":0},
        "ship":{"id":"ship","class_id":"s","class_name":"S","armor":0,"cargo_capacity":1,"cargo_used":0,"cpu_capacity":1,"cpu_used":0,
            "crew_efficiency":1,"defense_slots":0,"effective_crew_capacity":0,"effective_marine_capacity":0,"fuel":50,"hull":1,"incapacitated":false,
            "max_fuel":50,"max_hull":1,"max_shield":1,"minimum_crew":0,"module_cpu":0,"module_power":0,"name":"ship","operational_speed":1,
            "personnel":{"fit_crew":0,"fit_marines":0,"injured_crew":0,"injured_marines":0},"power_capacity":1,"power_used":0,"shield":0,
            "shield_recharge":0,"speed":1,"utility_slots":0,"weapon_slots":0}
    })
}

#[tokio::test]
async fn jump_hold_requires_matching_receipt_owner_and_live_arrival() {
    let id = Uuid::new_v4();
    let request = Uuid::new_v4();
    let (record, wire) = fixture(id, request);
    for (path, value) in [
        ("/request_id", json!(Uuid::new_v4())),
        ("/payload/command", json!("travel")),
        ("/payload/result/details/system_id", json!("alpha")),
        ("/payload/result/location/poi_id", json!("other")),
        ("/payload/result/queue/has_pending", json!(true)),
        ("/payload/result/ship/id", json!("other")),
    ] {
        let mut wrong = wire.clone();
        *wrong.pointer_mut(path).unwrap() = value;
        let test = sdk();
        let service = test.service();
        service
            .session_store
            .archive(id, "uncertain", "navigation", &record["hold"])
            .unwrap();
        service
            .session_store
            .archive(id, "wire", &request.to_string(), &wrong)
            .unwrap();
        // A cross-request wire is already rejected by the journal reader.
        let result = service
            .restore_persisted_session(serde_json::from_value(record.clone()).unwrap())
            .await;
        if path == "/request_id" {
            assert!(result.is_err());
            continue;
        }
        result.unwrap();
        let s = service.get_session(id).await.unwrap();
        let s = s.lock().await;
        assert!(s.hold.is_some() && s.restored_runner.is_none(), "{path}");
    }
    let test = sdk();
    let service = test.service();
    let store = &service.session_store;
    store
        .archive(id, "uncertain", "navigation", &record["hold"])
        .unwrap();
    store
        .archive(id, "wire", &request.to_string(), &wire)
        .unwrap();
    service
        .restore_persisted_session(serde_json::from_value(record.clone()).unwrap())
        .await
        .unwrap();
    let session = service.get_session(id).await.unwrap();
    assert!(!service.resume_attached_runner(id).await.unwrap());
    let state = status();
    serde_json::from_value::<spacemolt_lib_rs::schema::V2GameState>(state.clone()).unwrap();
    let (account, socket) = seeded_test_account_with_socket(None, state.clone()).await;
    session.lock().await.spacemolt_account = Some(account);
    let server = socket.clone();
    let responder = tokio::spawn(async move {
        let mut cursor = 0;
        let mut read = 0;
        loop {
            for request in server.sent().into_iter().skip(cursor) {
                cursor += 1;
                let mut response = match request.action.as_str() {
                    "get_status" => {
                        read += 1;
                        state.clone()
                    }
                    "list_ships" => {
                        json!({"active_ship_class":"s","active_ship_id":"ship","count":1,"ships":[{"ship_id":"ship","class_id":"s","is_active":true}]})
                    }
                    _ => json!({}),
                };
                if request.action == "get_status" && read == 1 {
                    response["location"]["poi_id"] = json!("different");
                }
                server.server_send(RawFrame {
                    kind: "result".into(),
                    request_id: request.request_id,
                    payload: Some(json!({"result":"ok","structuredContent":response})),
                });
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    assert!(!service.resume_attached_runner(id).await.unwrap());
    {
        let s = session.lock().await;
        assert!(s.hold.is_some() && s.restored_runner.is_some());
        assert_eq!(s.engine.scheduler_snapshot().pending.len(), 1);
    }
    let (a, b) = tokio::join!(
        service.resume_attached_runner(id),
        service.resume_attached_runner(id)
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(
        store
            .read::<Value>(id, "jump-step", &request.to_string())
            .unwrap(),
        Some(record["hold"].clone())
    );
    assert!(store
        .read::<Value>(id, "uncertain", "navigation")
        .unwrap()
        .is_none());
    assert!(store
        .read::<Value>(id, "confirmed", "navigation")
        .unwrap()
        .is_none());
    assert!(!socket
        .sent()
        .iter()
        .any(|r| r.action == "jump" || r.action == "dock"));
    service.validate_journals().unwrap();
    responder.abort();
}

#[tokio::test]
async fn pause_waits_for_current_step_and_blocks_the_next_until_release() {
    let sdk = sdk();
    let service = sdk.service();
    let current = service.step_gate.read().await;
    let mut pause = Box::pin(sdk.pause_execution_steps());
    assert!(tokio::time::timeout(Duration::from_millis(10), &mut pause)
        .await
        .is_err());
    assert!(service.step_gate.try_read().is_err());
    drop(current);
    let guard = pause.await;
    let mut next = Box::pin(service.execute_step(Uuid::new_v4()));
    assert!(tokio::time::timeout(Duration::from_millis(10), &mut next)
        .await
        .is_err());
    drop(guard);
    assert!(next.await.is_err());
}

#[tokio::test]
async fn abandoned_pause_reopens_admission_and_shutdown_blocks_waiters() {
    let sdk = sdk();
    let service = sdk.service();
    let current = service.step_gate.read().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(10), sdk.pause_execution_steps())
            .await
            .is_err()
    );
    assert!(service.step_gate.try_read().is_ok());
    drop(current);
    let guard = sdk.pause_execution_steps().await;
    sdk.shutdown().await.unwrap();
    drop(guard);
    assert!(matches!(
        service.execute_step(Uuid::new_v4()).await,
        Err(crate::SdkError::ShutdownInProgress)
    ));
}

#[tokio::test]
async fn failed_final_save_is_reported_and_other_sessions_are_saved() {
    let sdk = sdk();
    let service = sdk.service();
    let first = service.create_session();
    let other = service.create_session();
    let lanes = service.options.session_state_path.with_extension("lanes");
    let blocked = lanes.join(format!("{first}.json"));
    if blocked.is_file() {
        std::fs::remove_file(&blocked).unwrap();
    }
    std::fs::create_dir_all(&blocked).unwrap();
    assert!(sdk.shutdown().await.is_err());
    assert!(lanes.join(format!("{other}.json")).is_file());
    std::fs::remove_dir(&blocked).unwrap();
    sdk.shutdown().await.unwrap();
    assert!(blocked.is_file());
}
