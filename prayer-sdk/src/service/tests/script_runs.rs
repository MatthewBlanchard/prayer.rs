use super::*;
use crate::{
    Action, ActionRunOutcome, BotHandle, PrayerSdk, PrayerSdkOptions, RunStatus,
};

fn isolated_sdk() -> PrayerSdk {
    let directory = std::env::temp_dir().join(format!("script-test-{}", Uuid::new_v4()));
    let mut options = PrayerSdkOptions::new(
        Arc::new(crate::SpacemoltClient::default()),
        "http://example.invalid",
    )
    .with_state_directory(directory);
    options.runtime.script_wait_override = Some(Duration::ZERO);
    PrayerSdk::new(options)
}

async fn script_bot() -> (PrayerSdk, BotHandle, Uuid, TestSocket) {
    bot_with_job_response("action_result", serde_json::json!({})).await
}

async fn bot_with_job_response(
    kind: &'static str,
    payload: serde_json::Value,
) -> (PrayerSdk, BotHandle, Uuid, TestSocket) {
    seeded_job_bot(
        kind,
        payload,
        serde_json::json!({
            "player":{"id":"test","username":"test"},
            "ship":{"id":"ship","fuel":100,"max_fuel":100},
            "location":{"system_id":"alpha","poi_id":"poi_home","docked_at":"base"}
        }),
    )
    .await
}

async fn seeded_job_bot(
    kind: &'static str,
    payload: Value,
    state: Value,
) -> (PrayerSdk, BotHandle, Uuid, TestSocket) {
    let sdk = isolated_sdk();
    let id = sdk.service().create_session();
    let (account, socket) = seeded_test_account_with_socket(None, state.clone()).await;
    let session = sdk.service().get_session(id).await.unwrap();
    {
        let mut session = session.lock().await;
        session.bot_id = Some(crate::BotId::from("test"));
        session.spacemolt_account = Some(account);
    }
    let bot = sdk.bot("test").await.unwrap();
    let server = socket.clone();
    tokio::spawn(async move {
        let mut cursor = 0;
        loop {
            for request in server.sent().into_iter().skip(cursor) {
                cursor += 1;
                if kind == "shipping" && matches!(request.action.as_str(), "accept" | "deliver") {
                    continue;
                }
                if matches!(request.action.as_str(), "job_add" | "deposit" | "withdraw") {
                    if kind == "hold" {
                        continue;
                    }
                    if kind == "action_result" && payload["command"] == "facility" {
                        server.server_send(RawFrame {
                            kind: "result".into(),
                            request_id: request.request_id.clone(),
                            payload: Some(serde_json::json!({
                                "result":"pending", "structuredContent":{
                                    "pending":true, "command":"facility", "message":"pending"
                                }
                            })),
                        });
                    }
                    server.server_send(RawFrame {
                        kind: kind.into(),
                        request_id: request.request_id,
                        payload: Some(payload.clone()),
                    });
                    continue;
                }
                let response = match request.action.as_str() {
                    "list" | "get" if kind == "shipping" => payload.clone(),
                    "get_status" => state.clone(),
                    "list_ships" => serde_json::json!({
                        "active_ship_class":"test","active_ship_id":"ship","count":1,
                        "ships":[{"ship_id":"ship","class_id":"test","is_active":true}]
                    }),
                    "rename_ship" => serde_json::json!({"name":request.payload.unwrap()["name"]}),
                    _ => serde_json::json!({}),
                };
                server.server_send(RawFrame {
                    kind: "result".into(),
                    request_id: request.request_id,
                    payload: Some(serde_json::json!({"result":"ok","structuredContent":response})),
                });
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    (sdk, bot, id, socket)
}

#[tokio::test]
async fn facility_job_add_uses_one_mutation_and_retains_the_terminal_receipt() {
    use serde_json::json;
    let receipt = json!({
        "action":"craft","kind":"job","mode":"craft","job_id":"j","recipe":"r",
        "facility_id":"f","runs":1,"effective_time_per_run":2.0,"est_completion_tick":12,
        "venue":"test","venue_type":"station","escrowed":{"fee":3},"message":"accepted",
        "produces":[{"item_id":"plate","name":"Plate","quantity":8},
                    {"item_id":"slag","name":"Slag","quantity":2}]
    });
    let success = json!({"command":"job_add","tick":10,"result":{"details":receipt}});
    let facility = json!({"command":"facility","tick":10,"result":{
        "cargo":[],"details":receipt,"message":"outer message"
    }});
    let mut alternate = facility.clone();
    alternate["structuredContent"] = json!({"details":receipt});
    let mut nested_error = facility.clone();
    nested_error["result"]["error"] = json!({"code":"failed"});
    let mut missing_tick = facility.clone();
    missing_tick.as_object_mut().unwrap().remove("tick");
    let mut no_message = facility.clone();
    no_message["result"]["details"]
        .as_object_mut()
        .unwrap()
        .remove("message");
    let mut conflict = facility.clone();
    conflict["result"]["job_id"] = json!("another");
    let mut error = facility.clone();
    error["error"] = json!({"code":"rejected"});
    let mut wrong_command = facility.clone();
    wrong_command["command"] = json!("craft");
    let mut missing_command = facility.clone();
    missing_command.as_object_mut().unwrap().remove("command");
    let mut two = facility.clone();
    two["details"] = receipt.clone();
    let mut paused = receipt.clone();
    paused["recipe"] = json!("Make Plate");
    paused["action"] = json!("job_add");
    paused["message"] = json!("Queued, paused until storage is available");
    let mut extended = paused.clone();
    extended["recipe_id"] = json!("r");
    let mut display = facility.clone();
    display["result"]["details"] = extended.clone();
    let mut no_id = display.clone();
    no_id["result"]["details"] = paused.clone();
    let mut wrong_id = display.clone();
    wrong_id["result"]["details"]["recipe_id"] = json!("other");
    let mut wrong_name = display.clone();
    wrong_name["result"]["details"]["recipe"] = json!("Different Name");
    let mut other_job = receipt.clone();
    other_job["job_id"] = json!("Case-Sensitive-003");
    let mut ordinary = display.clone();
    ordinary["command"] = json!("job_add");
    let synchronous = json!({"result":"ok","structuredContent":{
        "command":"job_add","details":extended,"message":"outer message"
    }});
    let empty: &[(&str, &str)] = &[];
    let unique: &[_] = &[("r", "Make Plate")];
    let duplicate: &[_] = &[("r", "Make Plate"), ("other", "Make Plate")];
    let collision: &[_] = &[("r", "Make Plate"), ("other", "r")];
    let mut explicit_raw = success.clone();
    explicit_raw["result"]["details"]["recipe_id"] = json!("r");
    let mut competing = synchronous.clone();
    competing["result"] = json!({"structuredContent":{"details":{"job_id":"another"}}});
    let mut missing_result = synchronous.clone();
    missing_result.as_object_mut().unwrap().remove("result");
    let mut failed_text = synchronous.clone();
    failed_text["result"] = json!("Failed");
    let mut pending_status = synchronous.clone();
    pending_status["result"] = json!({"status":"pending"});
    let mut pending = synchronous.clone();
    pending["pending"] = json!(true);
    let mut pending_delta = facility.clone();
    pending_delta["result"]["pending_command"] = json!("facility");
    let mut mixed_ack = synchronous.clone();
    mixed_ack["structuredContent"]["pending"] = json!(true);
    let mut pending_text = synchronous.clone();
    pending_text["result"] = json!("pending");
    let invalid = |field: &str, value: serde_json::Value| {
        let mut frame = success.clone();
        frame["result"]["details"][field] = value;
        ("action_result", frame, empty, Err("Unconfirmed"))
    };
    for (kind, payload, catalog, expected) in [
        ("result", competing, unique, Err("Unconfirmed")),
        ("result", missing_result, unique, Err("Unconfirmed")),
        ("result", failed_text, unique, Err("Unconfirmed")),
        ("result", pending_status, unique, Err("Unconfirmed")),
        ("result", pending, unique, Err("Unconfirmed")),
        ("result", pending_text, unique, Err("Unconfirmed")),
        ("result", mixed_ack, unique, Err("Unconfirmed")),
        ("action_result", pending_delta, empty, Err("Unconfirmed")),
        (
            "action_error",
            json!({"command":"facility","tick":1,"code":"bad","message":"bad",
                "details":{"success":true,"result":{"details":receipt}}}),
            empty,
            Err("Unconfirmed"),
        ),
        (
            "error",
            json!({"code":"bad","message":"bad","details":{"success":true}}),
            empty,
            Err("Unconfirmed"),
        ),
        (
            "error",
            json!({"code":"bad","message":"bad","details":{"context":[{"job_id":"j"}]}}),
            empty,
            Err("Unconfirmed"),
        ),
        (
            "action_result",
            success.clone(),
            collision,
            Err("Unconfirmed"),
        ),
        ("action_result", explicit_raw, collision, Ok(&receipt)),
        ("action_result", facility, empty, Ok(&receipt)),
        (
            "action_result",
            json!({"command":"facility","tick":12,"result":{"details":other_job}}),
            empty,
            Ok(&other_job),
        ),
        ("action_result", display.clone(), empty, Ok(&paused)),
        ("action_result", ordinary, unique, Ok(&paused)),
        ("action_result", no_id.clone(), unique, Ok(&paused)),
        ("action_result", no_id.clone(), empty, Err("Unconfirmed")),
        ("action_result", no_id, duplicate, Err("Unconfirmed")),
        ("action_result", wrong_id, unique, Err("Unconfirmed")),
        ("action_result", wrong_name, unique, Err("Unconfirmed")),
        ("result", synchronous, unique, Ok(&paused)),
        ("action_result", display, unique, Ok(&paused)),
        (
            "error",
            json!({"code":"rate_limited","message":"Too many requests. Retry in 0 seconds."}),
            empty,
            Err("rate_limited"),
        ),
        ("action_result", alternate, empty, Err("Unconfirmed")),
        ("action_result", nested_error, empty, Err("Unconfirmed")),
        ("action_result", missing_tick, empty, Err("Unconfirmed")),
        ("action_result", no_message, empty, Err("Unconfirmed")),
        ("action_result", conflict, empty, Err("Unconfirmed")),
        ("action_result", error, empty, Err("Unconfirmed")),
        ("action_result", wrong_command, empty, Err("Unconfirmed")),
        ("action_result", missing_command, empty, Err("Unconfirmed")),
        ("action_result", two, empty, Err("Unconfirmed")),
        (
            "action_error",
            json!({"command":"other","tick":1,"code":"bad","message":"bad"}),
            empty,
            Err("Unconfirmed"),
        ),
        (
            "action_error",
            json!({"command":"facility","tick":1,"code":"bad","message":"bad","details":receipt}),
            empty,
            Err("Unconfirmed"),
        ),
        ("error", json!({}), empty, Err("Unconfirmed")),
        invalid("recipe_id", json!("other")),
        invalid("recipe_id", json!(null)),
        invalid("recipe_id", json!(1)),
        invalid("escrowed", json!(null)),
        invalid("facility_id", json!("other")),
        invalid("recipe", json!("other")),
        invalid("runs", json!(2)),
        invalid("mode", json!("recycle")),
        invalid("kind", json!("queue")),
        invalid("action", json!("recycle")),
        invalid("job_id", json!(" ")),
        ("action_result", success.clone(), empty, Ok(&receipt)),
        (
            "action_result",
            json!({"command":"job_add","tick":10,"result":{}}),
            empty,
            Err("Unconfirmed"),
        ),
        (
            "action_error",
            json!({"command":"job_add","tick":10,"code":"no_service","message":"Unavailable"}),
            empty,
            Err("no_service: Unavailable"),
        ),
    ] {
        let (sdk, bot, _, socket) = bot_with_job_response(kind, payload).await;
        for &(id, name) in catalog {
            let entry = serde_json::from_value(json!({
                "id":id,"name":name,"description":"test","category":"test",
                "inputs":[],"outputs":[],"produced_by_facility_ids":[],"crafting_time":1
            }))
            .unwrap();
            let mut knowledge = sdk.service().knowledge_state.write();
            Arc::make_mut(&mut knowledge.catalog)
                .recipes
                .insert(id.into(), entry);
        }
        let action = Action::FacilityJobAdd(crate::FacilityJobAddRequest {
            facility_id: "f".into(),
            recipe_id: "r".into(),
            source: Some("faction:inputs".into()),
            deliver_to: Some("faction:outputs".into()),
        });
        assert!(bot
            .start_actions([action.clone(), Action::Dock])
            .await
            .is_err());
        assert!(bot.queue().await.unwrap().owner.is_none());
        let run = bot.start_actions([action]).await.unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(3), run.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            bot.action_run(run.id().clone())
                .await
                .unwrap()
                .wait()
                .await
                .unwrap(),
            outcome
        );
        match (outcome, expected) {
            (ActionRunOutcome::Queued { receipt: actual }, Ok(expected)) => {
                assert_eq!(&json!(actual), expected);
            }
            (ActionRunOutcome::Failed { message, .. }, Err(error)) => {
                assert!(message.contains(error), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert!(bot.queue().await.unwrap().owner.is_none());
        let calls: Vec<_> = socket
            .sent()
            .into_iter()
            .filter(|r| r.action == "job_add" || r.action == "craft")
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].tool, "spacemolt_facility");
        assert_eq!(calls[0].action, "job_add");
        assert_eq!(
            calls[0].payload,
            Some(json!({"facility_id":"f","recipe_id":"r","quantity":1,
            "direction":"forward","source":"faction:inputs","deliver_to":"faction:outputs"}))
        );
    }
}

fn facility_action() -> Action {
    Action::FacilityJobAdd(crate::FacilityJobAddRequest {
        facility_id: "f".into(),
        recipe_id: "r".into(),
        source: None,
        deliver_to: None,
    })
}

#[tokio::test]
async fn facility_job_add_interrupted_after_send_never_replays() {
    let (sdk, bot, id, socket) = bot_with_job_response("hold", serde_json::Value::Null).await;
    let run = bot.start_actions([facility_action()]).await.unwrap();
    let request = socket.wait_for_action("job_add").await;
    {
        let handle = sdk.service().get_session(id).await.unwrap();
        let session = handle.lock().await;
        let action = session.engine.action_run(run.id()).unwrap();
        assert_eq!(
            action.facility_dispatch,
            Some(prayer_runtime::execution::FacilityDispatch::Started)
        );
        assert!(action.outcome.is_none());
    }
    // A restart mid-dispatch drops in-flight work: the bot comes back idle
    // and nothing replays the job.
    let record = sdk.service().persisted_session_records().await.pop().unwrap();
    socket.server_send(RawFrame {
        kind: "error".into(),
        request_id: request.request_id,
        payload: Some(serde_json::json!({"code":"no_service","message":"Unavailable"})),
    });
    run.wait().await.unwrap();
    let restored = isolated_sdk();
    let service = restored.service();
    assert_eq!(service.restore_persisted_session(record).await.unwrap(), Some(id));
    let restored_bot = restored.bot("test").await.unwrap();
    assert!(restored_bot.queue().await.unwrap().owner.is_none());
    assert!(restored_bot.action_run(run.id().clone()).await.is_err());
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|r| r.action == "job_add")
            .count(),
        1
    );
}

#[tokio::test]
async fn displaced_actions_keep_original_receipts_in_process() {
    let (sdk, bot, _, socket) = script_bot().await;
    let batch = bot
        .start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap();
    let expected = batch.wait().await.unwrap();
    let first = bot
        .start_actions(vec![
            Action::RenameShip { name: "First".into() },
            Action::RenameShip { name: "Second".into() },
        ])
        .await
        .unwrap();
    first.wait().await.unwrap();
    let second = bot
        .start_actions(vec![Action::RenameShip { name: "Third".into() }])
        .await
        .unwrap();
    second.wait().await.unwrap();
    let cold = sdk.bot("test").await.unwrap();
    assert_eq!(
        cold.action_run(batch.id().clone())
            .await
            .unwrap()
            .wait()
            .await
            .unwrap(),
        expected
    );
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "rename_ship")
            .count(),
        3
    );
}

fn gift() -> Action {
    Action::Transfer(prayer_actions::TransferRequest {
        subject: prayer_actions::TransferSubject::Credits { quantity: 7 },
        from: prayer_actions::TransferEndpoint::Cargo,
        to: prayer_actions::TransferEndpoint::Faction,
    })
}

#[tokio::test]
async fn delayed_native_transfer_reports_unknown_without_holding_the_lane() {
    let (sdk, bot, id, socket) = bot_with_job_response("hold", Value::Null).await;
    let run = bot.start_actions([gift()]).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(4), run.wait())
        .await
        .unwrap()
        .unwrap();
    let status = RunStatus::Terminal(outcome.clone());
    let progress = run.progress(&status).await.unwrap();
    assert_eq!(
        progress.reason,
        crate::ReceiptReason::UnknownEffect,
        "{outcome:?} {:?}",
        socket.sent()
    );
    assert_eq!(progress.disposition, crate::Disposition::Reconcile);
    let request = socket
        .sent()
        .into_iter()
        .find(|f| f.action == "deposit")
        .unwrap();
    assert_eq!(
        request.request_id,
        progress.request_id.map(|id| id.to_string())
    );
    {
        let handle = sdk.service().get_session(id).await.unwrap();
        let session = handle.lock().await;
        assert!(session.dispatch.is_none());
        assert!(session.engine.normal_lane_claim().is_none());
    }
    // The late receipt settles the report for the original run.
    socket.server_send(RawFrame{kind:"action_result".into(),request_id:request.request_id,
        payload:Some(serde_json::json!({"command":"deposit","tick":42,"result":{"success":true,"details":{"action":"faction_deposit_credits","amount":7,"player_credits":93,"faction_credits":107}}}))});
    let mut settled = None;
    for _ in 0..200 {
        let p = run.progress(&status).await.unwrap();
        if p.reason != crate::ReceiptReason::UnknownEffect {
            settled = Some(p);
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let settled = settled.expect("late receipt settles the report");
    assert_eq!(settled.reason, crate::ReceiptReason::Confirmed);
    assert_eq!(settled.native_success, Some(true));
    assert_eq!((settled.tick, settled.request_id), (Some(42), progress.request_id));
    // The lane was never held: the next run is admitted immediately.
    bot.start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "deposit")
            .count(),
        1
    );
}

#[tokio::test]
async fn explicit_transfer_refusal_is_terminal() {
    let (_,bot,_,socket)=bot_with_job_response("action_error",serde_json::json!({"command":"deposit","tick":41,"code":"insufficient_credits","message":"declined"})).await;
    let run = bot.start_actions([gift()]).await.unwrap();
    let outcome = run.wait().await.unwrap();
    let proof = run.progress(&RunStatus::Terminal(outcome)).await.unwrap();
    assert_eq!(proof.reason, crate::ReceiptReason::Refused);
    assert_eq!(proof.native_success, Some(false));
    assert_eq!(proof.upstream_code.as_deref(), Some("insufficient_credits"));
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "deposit")
            .count(),
        1
    );
    bot.start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap()
        .wait()
        .await
        .unwrap();
}

#[tokio::test]
async fn in_flight_dispatch_only_accepts_matching_terminal_proof() {
    let (sdk, bot, session, socket) = bot_with_job_response("hold", Value::Null).await;
    let _run = bot.start_actions([gift()]).await.unwrap();
    let request = socket.wait_for_action("deposit").await;
    let dispatch = sdk
        .service()
        .get_session(session)
        .await
        .unwrap()
        .lock()
        .await
        .dispatch
        .clone()
        .unwrap();
    assert_eq!(request.request_id, Some(dispatch.request_id.to_string()));
    let receipt = serde_json::json!({"command":"deposit","tick":82,"result":{"details":{
        "action":"faction_deposit_credits","amount":7,"player_credits":93,"faction_credits":107
    }}});
    for bad in [
        serde_json::json!({"action":"send_gift","recipient":"other","credits_sent":7,"base_id":"x"}),
        serde_json::json!({"item_id":"credits","quantity":7}),
        serde_json::json!({"base_id":"wrong"}),
        serde_json::json!({"recipient":"other"}),
        serde_json::json!({"credits_sent":8}),
        serde_json::json!({"nested":{"pending":true}}),
        serde_json::json!({"nested":{"error":"failed"}}),
        serde_json::json!({"action":"deposit_items","item_id":"credits","quantity":7,"cargo_remaining":1,"cargo_space":5,"storage_total":7}),
    ] {
        let mut proof = receipt.clone();
        proof["result"]["details"]
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert_eq!(
            dispatch.transfer_proof(&RawFrame {
                kind: "action_result".into(),
                request_id: request.request_id.clone(),
                payload: Some(proof)
            }),
            None,
            "{bad}"
        );
    }
    assert_eq!(
        dispatch.transfer_proof(&RawFrame {
            kind: "action_result".into(),
            request_id: request.request_id.clone(),
            payload: Some(receipt)
        }),
        Some(true)
    );
}

#[tokio::test]
async fn cancellation_during_dispatch_reports_reconcile_and_frees_the_lane() {
    let (_sdk, bot, _, socket) = bot_with_job_response("hold", Value::Null).await;
    let run = bot.start_actions([gift()]).await.unwrap();
    socket.wait_for_action("deposit").await;
    run.cancel("cancel").await.unwrap();
    let status = run.status().await.unwrap();
    assert_eq!(
        run.progress(&status).await.unwrap().disposition,
        crate::Disposition::Reconcile
    );
    bot.start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "deposit")
            .count(),
        1
    );
}

#[tokio::test]
async fn restart_drops_queued_work_and_restores_the_bot_idle() {
    let (sdk, _, id, socket) = script_bot().await;
    let original = sdk.service();
    let run = prayer_actions::RunId("queued".into());
    let claim = original
        .try_acquire_action_lane(id, run.clone())
        .await
        .unwrap();
    original
        .submit_action_batch(
            id,
            &claim,
            crate::action_envelopes(&run, vec![Action::Wait { ticks: 0 }]),
        )
        .await
        .unwrap();
    let record = original
        .persisted_session_records()
        .await
        .pop()
        .unwrap();
    let cold = isolated_sdk();
    let service = cold.service();
    assert_eq!(
        service.restore_persisted_session(record).await.unwrap(),
        Some(id)
    );
    {
        let handle = service.get_session(id).await.unwrap();
        let session = handle.lock().await;
        let lane = session.engine.scheduler_snapshot();
        assert!(lane.claim.is_none() && lane.running.is_none() && lane.pending.is_empty());
        assert!(!session.engine.has_unfinished_action_run());
        assert!(session.engine.action_run(&run).is_none());
    }
    service
        .try_acquire_action_lane(id, prayer_actions::RunId("fresh".into()))
        .await
        .unwrap();
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "deposit")
            .count(),
        0
    );
}

#[tokio::test]
async fn exact_player_and_bulk_receipts_only() {
    use prayer_actions::{TransferEndpoint as E, TransferItem, TransferSubject as S};
    use serde_json::json;
    let (sdk, bot, id, socket) = bot_with_job_response("hold", Value::Null).await;
    let _run = bot.start_actions([gift()]).await.unwrap();
    let request = socket.wait_for_action("deposit").await;
    let mut effect = {
        let service = sdk.service();
        let handle = service.get_session(id).await.unwrap();
        let session = handle.lock().await;
        session.dispatch.clone().unwrap()
    };
    let evidence = |details: Value| RawFrame {
        kind: "result".into(),
        request_id: request.request_id.clone(),
        payload: Some(json!({"result":"ok","structuredContent":{"details":details}})),
    };
    let gift = json!({"action":"send_gift","recipient":"sample","base_id":"base","source":"cargo","credits_sent":7});
    assert_eq!(effect.transfer_proof(&evidence(gift.clone())), None);
    effect.base_id = Some("base".into());
    let Action::Transfer(intent) = &mut effect.action.action else {
        panic!()
    };
    intent.to = E::Player("sample".into());
    effect.arguments.as_mut().unwrap()["target"] = "sample".into();
    assert_eq!(effect.transfer_proof(&evidence(gift.clone())), Some(true));
    for (field, value) in [
        ("recipient", json!("other")),
        ("base_id", json!("other")),
        ("source", json!("storage")),
        ("credits_sent", json!(8)),
        ("item_id", json!("ore")),
    ] {
        let mut wrong = gift.clone();
        wrong[field] = value;
        assert_eq!(effect.transfer_proof(&evidence(wrong)), None)
    }
    let Action::Transfer(intent) = &mut effect.action.action else {
        panic!()
    };
    intent.to = E::Storage;
    intent.subject = S::Items {
        items: vec![
            TransferItem {
                id: "ore".into(),
                quantity: 2,
            },
            TransferItem {
                id: "ice".into(),
                quantity: 3,
            },
        ],
    };
    effect.arguments = Some(
        json!({"source":"cargo","target":"self","items":[{"item_id":"ore","quantity":2},{"item_id":"ice","quantity":3}]}),
    );
    let bulk = json!({"action":"bulk_deposit","target":"self","requested":2,"succeeded":2,"failed":0,"results":[{"item_id":"ice","quantity":3,"success":true},{"item_id":"ore","quantity":2,"success":true}]});
    assert_eq!(effect.transfer_proof(&evidence(bulk.clone())), Some(true));
    for (field, value) in [
        ("quantity", json!(4)),
        ("item_id", json!("ore")),
        ("success", json!(false)),
        ("result", json!({"pending":true})),
        ("error", json!("failure")),
    ] {
        let mut wrong = bulk.clone();
        wrong["results"][0][field] = value;
        assert_eq!(effect.transfer_proof(&evidence(wrong)), None)
    }
}

#[tokio::test]
async fn crossing_buy_validates_withdrawal_without_completing_parent() {
    use serde_json::json;
    for mode in ["partial", "full", "refused", "wrong", "pending", "one-line"] {
        let sdk = isolated_sdk();
        let service = sdk.service();
        let id = service.create_session();
        let state = json!({"player":{"id":"test","username":"test","credits":500},
            "ship":{"id":"ship","fuel":100,"max_fuel":100,"cargo_capacity":50,"cargo_used":0},
            "location":{"system_id":"alpha","poi_id":"home","docked_at":"base"},"cargo":[]});
        let (account, socket) = seeded_test_account_with_socket(None, state.clone()).await;
        let session = service.get_session(id).await.unwrap();
        {
            let mut s = session.lock().await;
            s.bot_id = Some(crate::BotId::from("test"));
            s.spacemolt_account = Some(account);
        }
        service.knowledge_state.write().storage_by_player = HashMap::from([(
            "test".into(),
            HashMap::from([("home".into(), HashMap::from([("ore".into(), 2)]))]),
        )]);
        let bot = sdk.bot("test").await.unwrap();
        let action = if mode == "one-line" {
            Action::Transfer(prayer_actions::TransferRequest {
                subject: prayer_actions::TransferSubject::Items {
                    items: vec![prayer_actions::TransferItem {
                        id: "ore".into(),
                        quantity: 2,
                    }],
                },
                from: prayer_actions::TransferEndpoint::Storage,
                to: prayer_actions::TransferEndpoint::Cargo,
            })
        } else {
            Action::Buy(prayer_actions::BuyRequest {
                item: "ore".into(),
                quantity: if mode == "full" { 2 } else { 5 },
                max_price: Some(10),
                place_order: true,
                deliver_to: None,
            })
        };
        let run = bot.start_actions([action.clone()]).await.unwrap();
        let mut cursor = 0;
        let mut writes = vec![];
        for _ in 0..400 {
            for request in socket.sent().into_iter().skip(cursor) {
                cursor += 1;
                let name = request.action.as_str();
                let mut kind = "result";
                let body = match name {
                    "create_buy_order" if writes.is_empty() => {
                        writes.push(name.to_owned());
                        kind = "error";
                        let conflicts = if mode == "full" {
                            json!({"order_ids":["one"]})
                        } else {
                            json!({"order_id":"one"})
                        };
                        json!({"code":"crossing_order","message":"crossing","details":conflicts})
                    }
                    "cancel_order" | "create_buy_order" => {
                        writes.push(name.to_owned());
                        if name == "create_buy_order" {
                            assert_eq!(
                                request.payload.unwrap()["quantity"],
                                3,
                                "{mode} {:?}",
                                socket.sent()
                            );
                        }
                        json!({"result":"ok","structuredContent":{"message":"ok"}})
                    }
                    "withdraw" => {
                        writes.push(name.to_owned());
                        assert_eq!(request.payload.unwrap()["quantity"], 2);
                        let dispatch = session.lock().await.dispatch.clone().unwrap();
                        assert_eq!(dispatch.action.action, action);
                        let mut result = json!({"command":"withdraw","tick":14,"result":{"player":{"id":"test","credits":500},"credits":500,"ship":{"id":"ship","fuel":100},"cargo":[{"item_id":"ore","quantity":2}],"details":{"action":"withdraw_items","item_id":"ore","quantity":2,"cargo_space":48,"cargo_total":2,"storage_remaining":0}}});
                        let frame = |v: Value| RawFrame {
                            kind: "action_result".into(),
                            request_id: request.request_id.clone(),
                            payload: Some(v),
                        };
                        assert_eq!(
                            dispatch.synchronous_storage_proof(&frame(result.clone())),
                            Some(true)
                        );
                        if mode != "one-line" {
                            assert_eq!(dispatch.transfer_proof(&frame(result.clone())), None);
                        }
                        for (field, value) in [
                            ("player", json!({"id":"other"})),
                            ("credits", json!(499)),
                            ("ship", json!({"id":"other"})),
                            ("cargo", json!([{"pending":true}])),
                        ] {
                            let mut bad = result.clone();
                            bad["result"][field] = value;
                            assert_eq!(dispatch.synchronous_storage_proof(&frame(bad)), None);
                        }
                        kind = "action_result";
                        match mode {
                            "wrong" => result["result"]["details"]["quantity"] = 3.into(),
                            "pending" => result["result"]["pending"] = true.into(),
                            "refused" => {
                                kind = "error";
                                result = json!({"code":"insufficient_items","message":"empty"});
                            }
                            _ => {}
                        }
                        result
                    }
                    _ => {
                        let data = match name {
                            "get_status" => state.clone(),
                            "view_storage" | "view" => {
                                json!({"action":"view_storage","base_id":"base","items":[{"item_id":"ore","quantity":2}],"ships":[],"locations":[],"hint":""})
                            }
                            "list_ships" => {
                                json!({"active_ship_class":"test","active_ship_id":"ship","count":1,"ships":[{"ship_id":"ship","class_id":"test","is_active":true}]})
                            }
                            _ => json!({}),
                        };
                        json!({"result":"ok","structuredContent":data})
                    }
                };
                socket.server_send(RawFrame {
                    kind: kind.into(),
                    request_id: request.request_id,
                    payload: Some(body),
                });
            }
            if matches!(run.status().await.unwrap(), RunStatus::Terminal(_)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let status = run.status().await.unwrap();
        assert_eq!(
            writes.iter().filter(|v| *v == "withdraw").count(),
            1,
            "{mode} {status:?} {:?}",
            socket.sent()
        );
        if mode != "one-line" {
            assert_eq!(
                &writes[..3],
                ["create_buy_order", "cancel_order", "withdraw"]
            );
        }
        assert_eq!(
            run.progress(&status).await.unwrap().reason == crate::ReceiptReason::UnknownEffect,
            matches!(mode, "wrong" | "pending"),
            "{mode} {status:?}"
        );
        if !matches!(mode, "wrong" | "pending") {
            assert_eq!(
                matches!(status, RunStatus::Terminal(ActionRunOutcome::Succeeded)),
                mode != "refused",
                "{mode} {status:?}"
            );
        }
        assert_eq!(
            writes.iter().filter(|v| *v == "create_buy_order").count(),
            match mode {
                "partial" => 2,
                "one-line" => 0,
                _ => 1,
            }
        );
    }
}

#[tokio::test]
async fn storage_inventory_receipt_requires_exact_identity_and_balances() {
    use prayer_actions::{TransferEndpoint as E, TransferRequest, TransferSubject};
    use serde_json::json;

    let (sdk, bot, id, socket) = bot_with_job_response("hold", Value::Null).await;
    let run = bot.start_actions([gift()]).await.unwrap();
    socket.wait_for_action("deposit").await;
    let service = sdk.service();
    let handle = service.get_session(id).await.unwrap();
    let mut effect = handle.lock().await.dispatch.clone().unwrap();
    effect.base_id = Some("base".into());
    effect.ship_id = Some("ship".into());
    let sender = crate::BotId::from("test");
    let verify = |dispatch: &super::super::persistence::Dispatch, body: &Value| {
        let store = service.session_store.clone();
        let dispatch = dispatch.clone();
        let sender = sender.clone();
        let frame = RawFrame {
            kind: "action_result".into(),
            request_id: Some(effect.request_id.to_string()),
            payload: Some(body.clone()),
        };
        async move { store.native_storage_receipt(&dispatch, Some(&sender), &frame).await }
    };
    let item = TransferSubject::Item {
        id: "ore".into(),
        quantity: Some(2),
    };
    for (endpoint, target, prefix) in [
        (E::Storage, "self", ""),
        (E::Faction, "faction", "faction_"),
    ] {
        let mut dispatch = effect.clone();
        dispatch.operation = "spacemolt_storage/withdraw".into();
        dispatch.arguments = Some(json!({"target":target,"item_id":"ore","quantity":2}));
        dispatch.action.action = Action::Transfer(TransferRequest {
            from: endpoint.clone(),
            to: E::Cargo,
            subject: item.clone(),
        });
        let mut frame = json!({"command":"storage","tick":20,"result":{
            "location":{"docked_at":"base","resources":[],"nearby_players":[]},
            "ship":{"id":"ship","cargo_used":8,"cargo_capacity":20,"crew_efficiency":1},
            "cargo":[{"item_id":"ore","quantity":2,"size":4}],
            "details":{"action":format!("{prefix}withdraw_items"),"item_id":"ore","quantity":2,
                "storage_remaining":0,"cargo_total":2,"cargo_space":12}
        }});
        assert_eq!(verify(&dispatch, &frame).await, Some(true));
        for (path, value) in [
            ("/tick", json!(-1)),
            ("/command", json!("other")),
            ("/result/location/docked_at", json!("elsewhere")),
            ("/result/ship/id", json!("other")),
            ("/result/details/action", json!("deposit_items")),
            ("/result/details/quantity", json!(1)),
            ("/result/details/item_id", json!("ice")),
            ("/result/details/cargo_total", json!(3)),
            ("/result/details/cargo_space", json!(11)),
            ("/result/details/storage_remaining", json!(-1)),
            ("/result/cargo/0/size", json!(5)),
            ("/result/cargo/0/size", json!("4")),
            ("/result/cargo/0/size", json!(-1)),
            ("/result/cargo/0/quantity", json!(0)),
        ] {
            let mut bad = frame.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert_eq!(verify(&dispatch, &bad).await, None, "{path}");
        }
        for stack in [
            json!({"item_id":"ore","quantity":2}),
            json!({"item_id":"ice","quantity":1,"size":1}),
            json!({"item_id":"ice","quantity":3,"size":i64::MAX}),
            json!({"item_id":"ice","quantity":2,"size":i64::MAX}),
        ] {
            let mut bad = frame.clone();
            bad["result"]["cargo"].as_array_mut().unwrap().push(stack);
            assert_eq!(verify(&dispatch, &bad).await, None);
        }
        frame["result"]["cargo"][0]
            .as_object_mut()
            .unwrap()
            .remove("size");
        assert_eq!(verify(&dispatch, &frame).await, Some(true));
        dispatch.operation = "spacemolt_storage/deposit".into();
        dispatch.action.action = Action::Transfer(TransferRequest {
            from: E::Cargo,
            to: endpoint,
            subject: item.clone(),
        });
        dispatch.arguments.as_mut().unwrap()["source"] = json!("cargo");
        frame["result"]["details"] = json!({"action":format!("{prefix}deposit_items"),
            "item_id":"ore","quantity":2,"cargo_remaining":0,"storage_total":2,"cargo_space":12});
        assert_eq!(verify(&dispatch, &frame).await, None);
        frame["result"]["cargo"] = json!([]);
        assert_eq!(verify(&dispatch, &frame).await, Some(true));
        frame["result"]["cargo"] = json!([{"item_id":"ice","quantity":2,"size":5}]);
        assert_eq!(verify(&dispatch, &frame).await, None);
    }

    let mut gift_dispatch = effect.clone();
    gift_dispatch.action.action = Action::Transfer(TransferRequest {
        from: E::Cargo,
        to: E::Player("Guest".into()),
        subject: item.clone(),
    });
    gift_dispatch.arguments =
        Some(json!({"target":"Guest","source":"cargo","item_id":"ore","quantity":2}));
    let mut gift_frame = json!({"command":"storage","tick":10,"result":{
        "player":{"id":"test"},"location":{"docked_at":"base"},"cargo":[],
        "ship":{"id":"ship","cargo_capacity":20,"cargo_used":0},
        "details":{"action":"send_gift","base_id":"base","item_id":"ore","quantity":2,"recipient":"Guest"}
    }});
    assert_eq!(verify(&gift_dispatch, &gift_frame).await, Some(true));
    gift_frame["result"]["details"]["recipient"] = json!("Other");
    assert_eq!(verify(&gift_dispatch, &gift_frame).await, None);

    let target = "0123456789abcdef0123456789abcdef";
    let mut dispatch = effect.clone();
    dispatch.action.action = Action::Transfer(TransferRequest {
        from: E::Storage,
        to: E::Player(target.into()),
        subject: item,
    });
    dispatch.arguments =
        Some(json!({"target":target,"source":"storage","item_id":"ore","quantity":2}));
    let mut body = json!({"command":"storage","tick":10,"result":{
        "player":{"id":"test","credits":50},"location":{"docked_at":"base"},"cargo":[],
        "details":{"action":"send_gift","base_id":"base","source":"storage",
                   "item_id":"ore","quantity":2,"recipient":"Guest"}
    }});
    assert_eq!(verify(&dispatch, &body).await, None);
    let recipient = service.create_session();
    let lane = service.get_session(recipient).await.unwrap();
    {
        let mut session = lane.lock().await;
        session.bot_id = Some(crate::BotId::from(target));
        session.label = "Guest".into();
    }
    service.persist_required(recipient).await.unwrap();
    assert_eq!(verify(&dispatch, &body).await, None);
    lane.lock().await.spacemolt_account_selector = Some("Guest".into());
    service.persist_required(recipient).await.unwrap();
    assert_eq!(verify(&dispatch, &body).await, Some(true));
    body["result"]["details"]["storage_remaining"] = json!(12);
    assert_eq!(verify(&dispatch, &body).await, Some(true));
    for (path, value) in [
        ("/result/details/storage_remaining", json!(-1)),
        ("/result/details/recipient", json!("Other")),
        ("/result/details/source", json!("cargo")),
        ("/result/player/id", json!("other")),
        ("/result/details/base_id", json!("elsewhere")),
        ("/result/details/item_id", json!("credits")),
    ] {
        let mut wrong = body.clone();
        *wrong.pointer_mut(path).unwrap() = value;
        assert_eq!(verify(&dispatch, &wrong).await, None);
    }
    let mut pending = body.clone();
    pending["pending"] = json!(true);
    assert_eq!(verify(&dispatch, &pending).await, None);
    let mut wrong = dispatch.clone();
    wrong.player_id = Some("other".into());
    assert_eq!(verify(&wrong, &body).await, None);
    wrong = dispatch.clone();
    wrong.arguments.as_mut().unwrap()["target"] = json!("Guest");
    assert_eq!(verify(&wrong, &body).await, None);
    wrong = dispatch.clone();
    wrong.request_id = Uuid::new_v4();
    assert_eq!(verify(&wrong, &body).await, None);
    let other = service.create_session();
    service
        .get_session(other)
        .await
        .unwrap()
        .lock()
        .await
        .spacemolt_account_selector = Some("guest".into());
    service.persist_required(other).await.unwrap();
    assert_eq!(verify(&dispatch, &body).await, None);
    run.cancel("done").await.unwrap();
}

#[tokio::test]
async fn storage_receipt_settles_the_inventory_run_once() {
    use prayer_actions::{TransferEndpoint, TransferRequest, TransferSubject};
    use serde_json::json;
    let (_sdk, bot, _id, server) = seeded_job_bot(
        "hold",
        Value::Null,
        json!({
            "player":{"id":"test","username":"test","credits":20},
            "ship":{"id":"ship","fuel":50,"max_fuel":50,"cargo_capacity":20,"cargo_used":2},
            "location":{"system_id":"alpha","poi_id":"poi_home","docked_at":"base"},
            "cargo":[{"item_id":"ore","quantity":2,"size":1}]
        }),
    )
    .await;
    let run = bot
        .start_actions([Action::Transfer(TransferRequest {
            from: TransferEndpoint::Cargo,
            to: TransferEndpoint::Storage,
            subject: TransferSubject::Item {
                id: "ore".into(),
                quantity: Some(2),
            },
        })])
        .await
        .unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(3), server.wait_for_action("deposit"))
        .await
        .unwrap();
    let proof = RawFrame {
        kind: "action_result".into(),
        request_id: sent.request_id.clone(),
        payload: Some(json!({"command":"storage","tick":21,"result":{
            "location":{"docked_at":"base"},"ship":{"id":"ship","cargo_capacity":20,"cargo_used":0},
            "cargo":[],"details":{"action":"deposit_items","item_id":"ore","quantity":2,
                "storage_total":2,"cargo_remaining":0,"cargo_space":20}
        }})),
    };
    server.server_send(proof.clone());
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), run.wait())
            .await
            .unwrap()
            .unwrap(),
        ActionRunOutcome::Succeeded
    ));

    let status = run.status().await.unwrap();
    let progress = run.progress(&status).await.unwrap();
    assert_eq!(progress.native_success, Some(true));
    assert_eq!(
        progress.request_id.unwrap().to_string(),
        sent.request_id.unwrap()
    );
    assert_eq!(
        server
            .sent()
            .iter()
            .filter(|f| f.action == "deposit")
            .count(),
        1
    );
}

#[tokio::test]
async fn native_credit_receipts_match_the_exact_transfer_and_balance() {
    use prayer_actions::{TransferEndpoint as E, TransferRequest, TransferSubject};
    use serde_json::json;
    let target = "0123456789abcdef0123456789abcdef";
    for (from, to, verb, balance, details) in [
        (
            E::Cargo,
            E::Faction,
            "deposit",
            13,
            json!({"action":"faction_deposit_credits","amount":7,"player_credits":13,"faction_credits":32}),
        ),
        (
            E::Faction,
            E::Cargo,
            "withdraw",
            27,
            json!({"action":"faction_withdraw_credits","amount":7,"player_credits":27,"faction_credits":18}),
        ),
        (
            E::Cargo,
            E::Player(target.into()),
            "deposit",
            13,
            json!({"action":"send_gift","base_id":"base","recipient":"Guest","credits_sent":7,"wallet_remaining":13}),
        ),
    ] {
        let (sdk, bot, id, socket) =
            seeded_job_bot("hold", Value::Null, storage_test_state()).await;
        let service = sdk.service();
        let run = bot
            .start_actions([Action::Transfer(TransferRequest {
                from,
                to,
                subject: TransferSubject::Credits { quantity: 7 },
            })])
            .await
            .unwrap();
        let request = socket.wait_for_action(verb).await;
        let effect = service
            .get_session(id)
            .await
            .unwrap()
            .lock()
            .await
            .dispatch
            .clone()
            .unwrap();
        let actor = crate::BotId::from("test");
        let frame = RawFrame {
            kind: "action_result".into(),
            request_id: request.request_id.clone(),
            payload: Some(json!({"command":"storage","tick":9,"result":{
                "details":details,"player":{"id":"test","faction_id":"group","credits":balance},
                "location":{"docked_at":"base"},"cargo":[]}})),
        };
        let inspect = |frame: &RawFrame| {
            let store = service.session_store.clone();
            let effect = effect.clone();
            let actor = actor.clone();
            let frame = frame.clone();
            async move { store.native_storage_receipt(&effect, Some(&actor), &frame).await }
        };
        if details["action"] == "send_gift" {
            assert_eq!(inspect(&frame).await, None);
            let peer = service.create_session();
            {
                let lane = service.get_session(peer).await.unwrap();
                let mut s = lane.lock().await;
                s.bot_id = Some(crate::BotId::from(target));
                s.spacemolt_account_selector = Some("Guest".into());
            }
            service.persist_required(peer).await.unwrap();
        }
        assert_eq!(inspect(&frame).await, Some(true));
        for (key, value) in [
            ("amount", json!(99)),
            ("credits_sent", json!(8)),
            ("action", json!("deposit_items")),
            ("player_credits", json!(1)),
            ("wallet_remaining", json!(-1)),
            ("faction_credits", json!(-1)),
        ] {
            let mut wrong = frame.clone();
            wrong.payload.as_mut().unwrap()["result"]["details"][key] = value;
            assert_eq!(inspect(&wrong).await, None, "{key}");
        }
        let mut wrong = frame.clone();
        wrong.payload.as_mut().unwrap()["result"]["player"]["credits"] = json!(8);
        assert_eq!(inspect(&wrong).await, None);
        socket.server_send(frame);
        let outcome = tokio::time::timeout(Duration::from_secs(4), run.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(outcome, ActionRunOutcome::Succeeded),
            "{outcome:?}"
        );
        let progress = run.progress(&RunStatus::Terminal(outcome)).await.unwrap();
        assert_eq!(progress.native_success, Some(true));
        assert_eq!(
            progress.request_id.unwrap().to_string(),
            request.request_id.unwrap()
        );
    }
}


#[tokio::test]
async fn gift_receipt_waits_for_busy_recipient_session_lock() {
    use prayer_actions::{TransferEndpoint as E, TransferRequest, TransferSubject};
    use serde_json::json;

    let target = "0123456789abcdef0123456789abcdef";
    let (sdk, bot, _id, socket) =
        seeded_job_bot("hold", Value::Null, storage_test_state()).await;
    let service = sdk.service();
    let peer = service.create_session();
    let peer_lane = service.get_session(peer).await.unwrap();
    {
        let mut s = peer_lane.lock().await;
        s.bot_id = Some(crate::BotId::from(target));
        s.spacemolt_account_selector = Some("Guest".into());
    }
    service.persist_required(peer).await.unwrap();

    let run = bot
        .start_actions([Action::Transfer(TransferRequest {
            from: E::Cargo,
            to: E::Player(target.into()),
            subject: TransferSubject::Credits { quantity: 7 },
        })])
        .await
        .unwrap();
    let request = socket.wait_for_action("deposit").await;

    // Hold the recipient's session lock while the gift action_result arrives,
    // simulating concurrent recipient activity (e.g. state refresh or tick).
    let peer_guard = peer_lane.clone().lock_owned().await;
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(peer_guard);
    });

    socket.server_send(RawFrame {
        kind: "action_result".into(),
        request_id: request.request_id.clone(),
        payload: Some(json!({
            "command": "storage",
            "tick": 9,
            "result": {
                "details": {
                    "action": "send_gift",
                    "base_id": "base",
                    "recipient": "Guest",
                    "credits_sent": 7,
                    "wallet_remaining": 13
                },
                "player": {"id": "test", "faction_id": "group", "credits": 13},
                "location": {"docked_at": "base"},
                "cargo": []
            }
        })),
    });

    let outcome = tokio::time::timeout(Duration::from_secs(4), run.wait())
        .await
        .unwrap()
        .unwrap();
    release.await.unwrap();
    assert!(
        matches!(outcome, ActionRunOutcome::Succeeded),
        "expected Succeeded while recipient lock was transiently busy, got {outcome:?}"
    );
    let progress = run.progress(&RunStatus::Terminal(outcome)).await.unwrap();
    assert_eq!(progress.native_success, Some(true));
}

fn storage_test_state() -> Value {
    serde_json::json!({
        "player":{"id":"test","username":"test","credits":20,"faction_id":"group"},
        "ship":{"id":"ship","fuel":50,"max_fuel":50,"cargo_capacity":20,"cargo_used":2},
        "location":{"system_id":"alpha","poi_id":"poi_home","docked_at":"base"},
        "cargo":[{"item_id":"ore","quantity":2,"size":1}]
    })
}

#[tokio::test]
async fn late_storage_receipt_settles_the_report_without_holding_the_lane() {
    use prayer_actions::{TransferEndpoint as E, TransferRequest, TransferSubject as S};
    use serde_json::json;
    let deposit = |id: &str| {
        Action::Transfer(TransferRequest {
            from: E::Cargo,
            to: E::Storage,
            subject: S::Item {
                id: id.into(),
                quantity: Some(2),
            },
        })
    };
    let draw = Action::Transfer(TransferRequest {
        from: E::Faction,
        to: E::Cargo,
        subject: S::Credits { quantity: 7 },
    });
    let send = Action::Transfer(TransferRequest {
        from: E::Cargo,
        to: E::Player("Guest".into()),
        subject: S::Credits { quantity: 7 },
    });
    for (actions, verb, result) in [
        (
            vec![draw.clone(), send],
            "withdraw",
            json!({
            "details":{"action":"faction_withdraw_credits","amount":7,"player_credits":27,"faction_credits":18},
            "player":{"id":"test","faction_id":"group","credits":27},
            "location":{"docked_at":"base"},"cargo":[]}),
        ),
        (
            vec![deposit("ore"), deposit("ice")],
            "deposit",
            json!({
            "details":{"action":"deposit_items","item_id":"ore","quantity":2,"storage_total":3,"cargo_remaining":0,"cargo_space":20},
            "ship":{"id":"ship","cargo_capacity":20,"cargo_used":0},
            "location":{"docked_at":"base"},"cargo":[]}),
        ),
        (
            vec![draw, Action::Wait { ticks: 1 }],
            "withdraw",
            json!({
            "details":{"action":"faction_withdraw_credits","amount":7,"player_credits":27,"faction_credits":18},
            "player":{"id":"test","faction_id":"group","credits":27},
            "location":{"docked_at":"base"},"cargo":[]}),
        ),
    ] {
        let (sdk, bot, id, socket) =
            seeded_job_bot("hold", Value::Null, storage_test_state()).await;
        let run = bot.start_actions(actions).await.unwrap();
        let request = socket.wait_for_action(verb).await;
        let outcome = tokio::time::timeout(Duration::from_secs(4), run.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &outcome,
                ActionRunOutcome::Failed {
                    action_index: 0,
                    ..
                }
            ),
            "{outcome:?}"
        );
        let original = RunStatus::Terminal(outcome);
        assert_eq!(
            run.progress(&original).await.unwrap().reason,
            crate::ReceiptReason::UnknownEffect
        );
        socket.server_send(RawFrame {
            kind: "action_result".into(),
            request_id: request.request_id.clone(),
            payload: Some(json!({"command":"storage","tick":19,"result":result})),
        });
        let current = run.status().await.unwrap();
        assert_eq!(current, original);
        let progress = run.progress(&current).await.unwrap();
        assert_eq!(
            progress.request_id.unwrap().to_string(),
            request.request_id.unwrap()
        );
        assert_eq!(progress.action_index, Some(0));
        assert_eq!(progress.native_success, Some(true));
        // The receipt proves only the first step; the batch stays stopped.
        assert_eq!(progress.reason, crate::ReceiptReason::Rejected);
        assert_eq!(progress.disposition, crate::Disposition::Stop);
        let lane = sdk.service().get_session(id).await.unwrap();
        let session = lane.lock().await;
        assert!(session.dispatch.is_none());
        assert!(session.engine.normal_lane_claim().is_none());
        assert!(session.engine.scheduler_snapshot().pending.is_empty());
        assert_eq!(
            socket
                .sent()
                .iter()
                .filter(|f| matches!(f.action.as_str(), "deposit" | "withdraw"))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn legacy_hold_fields_load_idle_and_never_block_the_lane() {
    let first = isolated_sdk();
    let service = first.service();
    let id = service.create_session();
    let mut record = serde_json::to_value(service.persisted_session_records().await.pop().unwrap())
        .unwrap();
    // Fields written by older builds that bricked the bot until reconciled.
    record["pending_write"] = serde_json::json!({"action":"example/write","payload":{"amount":4}});
    record["hold"] = serde_json::json!({"request_id": Uuid::new_v4(), "opaque": true});
    record["dispatch"] = serde_json::json!({"anything": "goes"});
    let record = serde_json::from_value(record).unwrap();
    let second = isolated_sdk();
    let restored = second.service();
    assert_eq!(restored.restore_persisted_session(record).await.unwrap(), Some(id));
    {
        let lane = restored.get_session(id).await.unwrap();
        let saved = lane.lock().await;
        assert!(saved.dispatch.is_none());
        assert!(saved.engine.normal_lane_claim().is_none());
    }
    restored
        .try_acquire_action_lane(id, prayer_actions::RunId("after-restart".into()))
        .await
        .unwrap();
}

#[path = "shipments.rs"]
mod shipments;

#[tokio::test]
async fn immediate_generated_orders_cancel_before_the_create_reply_without_a_retry() {
    use serde_json::json;
    use spacemolt_lib_rs::{
        commands::{SpacemoltMarketCancelOrderParams, SpacemoltMarketCreateBuyOrderParams},
        ClientError,
    };
    let (account, socket) = seeded_test_account_with_socket(
        None,
        json!({"player":{"id":"test"},"location":{"docked_at":"station"}}),
    )
    .await;
    let group = Uuid::new_v4();
    let scoped = account.immediate_mutations(group);
    let create = scoped.commands().spacemolt_market().create_buy_order(Some(
        SpacemoltMarketCreateBuyOrderParams {
            item_id: Some("ore".into()),
            quantity: Some(3),
            price_each: Some(5),
            deliver_to: Some("storage".into()),
            orders: None,
        },
    ));
    let sent = socket.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].action, "create_buy_order");
    let buy_id = sent[0].request_id.clone().unwrap();
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: Some(buy_id.clone()),
        payload: Some(json!({"result":"pending","structuredContent":{
            "pending":true,"command":"create_buy_order"
        }})),
    });
    let cancel = |key| {
        account
            .immediate_mutations(key)
            .commands()
            .spacemolt_market()
            .cancel_order(Some(SpacemoltMarketCancelOrderParams {
                order_id: Some("single-order".into()),
                order_ids: None,
            }))
    };
    assert!(matches!(
        cancel(Uuid::new_v4()).await,
        Err(ClientError::MutationBusy)
    ));
    let paired = cancel(group);
    let sent = socket.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].action, "cancel_order");
    assert_eq!(sent[1].payload, Some(json!({"order_id":"single-order"})));
    let cancel_id = sent[1].request_id.clone().unwrap();
    assert_ne!(buy_id, cancel_id);
    let rate_limit = |request_id: String, command: &str| {
        socket.server_send(RawFrame {
            kind: "action_error".into(),
            request_id: Some(request_id),
            payload: Some(json!({
                "command":command, "tick":7, "code":"rate_limited", "message":"retry later"
            })),
        })
    };
    rate_limit(cancel_id, "cancel_order");
    assert!(matches!(paired.await, Err(ClientError::Server(e)) if e.code == "rate_limited"));
    assert!(matches!(cancel(group).await, Err(ClientError::MutationBusy)));
    rate_limit(buy_id, "create_buy_order");
    assert!(matches!(create.await, Err(ClientError::Server(e)) if e.code == "rate_limited"));
    assert_eq!(socket.sent().len(), 2);
}

#[tokio::test]
async fn immediate_buy_uses_current_depth_and_checkpoints_local_stops() {
    use crate::ReceiptReason;
    use serde_json::json;
    for mode in ["empty", "capped", "filled", "uncertain", "best", "tied"] {
        let sdk = isolated_sdk();
        let service = sdk.service();
        let id = service.create_session();
        let state = json!({"player":{"id":"test","username":"test","credits":500},
            "ship":{"id":"ship","fuel":100,"max_fuel":100,"cargo_capacity":50,"cargo_used":0},
            "location":{"system_id":"alpha","poi_id":"home","docked_at":"base"},"cargo":[]});
        let (account, socket) = seeded_test_account_with_socket(None, state.clone()).await;
        let session = service.get_session(id).await.unwrap();
        {
            let mut s = session.lock().await;
            s.bot_id = Some(crate::BotId::from("test"));
            s.spacemolt_account = Some(account);
        }
        let bot = sdk.bot("test").await.unwrap();
        let run = bot
            .start_actions([
                Action::Wait { ticks: 0 },
                Action::Buy(prayer_actions::BuyRequest {
                    item: "ore".into(),
                    quantity: 5,
                    max_price: (!matches!(mode, "best" | "tied")).then_some(10),
                    place_order: false,
                    deliver_to: Some("storage".into()),
                }),
            ])
            .await
            .unwrap();
        let (mut cursor, mut reads, mut writes) = (0, 0, 0);
        for _ in 0..400 {
            for request in socket.sent().into_iter().skip(cursor) {
                cursor += 1;
                let mut kind = "result";
                let data = match request.action.as_str() {
                    "view_market" => {
                        reads += 1;
                        let q = request.payload.unwrap();
                        assert_eq!(q["item_id"], "ore");
                        assert!(q.get("since").is_none());
                        let mut book = json!({"action":"view_market","base":"Base","base_id":"base",
                            "current_tick":37,"items":[]});
                        if mode != "empty" {
                            let price = if mode == "capped" { 11 } else { 9 };
                            book["items"] = json!([{"item_id":"ore","item_name":"Ore","category":"sample",
                                "best_buy":0,"best_buy_qty":0,"buy_price":0,"buy_quantity":0,
                                "best_sell":price,"best_sell_qty":3,"sell_price":price,"sell_quantity":8,
                                "buy_orders":[],"sell_orders":[{"price_each":price,"quantity":3,"my_quantity":1},
                                {"price_each":15,"quantity":5}]}]);
                        }
                        if mode == "tied" {
                            book["items"][0]["sell_orders"][1]["quantity"] = json!(4);
                            book["items"][0]["sell_orders"]
                                .as_array_mut()
                                .unwrap()
                                .push(json!({"price_each":9,"quantity":1}));
                        }
                        book
                    }
                    "create_buy_order" => {
                        writes += 1;
                        let q = request.payload.unwrap();
                        assert_eq!(q["quantity"], if mode == "tied" { 3 } else { 2 });
                        assert_eq!(
                            q["price_each"],
                            if matches!(mode, "best" | "tied") {
                                9
                            } else {
                                10
                            }
                        );
                        assert_eq!(q["deliver_to"], "storage");
                        if mode == "uncertain" {
                            kind = "error";
                        }
                        json!({"message":"ok"})
                    }
                    "get_status" => state.clone(),
                    "view_storage" | "view" => {
                        json!({"action":"view_storage","base_id":"base","items":[],"ships":[],"locations":[],"hint":""})
                    }
                    "list_ships" => {
                        json!({"active_ship_class":"test","active_ship_id":"ship","count":1,"ships":[{"ship_id":"ship","class_id":"test","is_active":true}]})
                    }
                    _ => json!({}),
                };
                let body = if kind == "error" {
                    json!({"code":"action_pending","message":"missing reply"})
                } else {
                    json!({"result":"ok","structuredContent":data})
                };
                socket.server_send(RawFrame {
                    kind: kind.into(),
                    request_id: request.request_id,
                    payload: Some(body),
                });
            }
            if matches!(run.status().await.unwrap(), RunStatus::Terminal(_)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let status = run.status().await.unwrap();
        assert_eq!(reads, 1, "{mode} {status:?}");
        assert_eq!(
            writes,
            usize::from(matches!(mode, "filled" | "uncertain" | "best" | "tied")),
            "{mode} {status:?}"
        );
        let proof = run.progress(&status).await.unwrap();
        if matches!(mode, "filled" | "best" | "tied") {
            assert_eq!(proof.reason, ReceiptReason::Confirmed);
            assert!(proof.request_id.is_some());
        } else if mode == "uncertain" {
            assert_eq!(proof.reason, ReceiptReason::UnknownEffect);
            // Unknown outcomes are reported, never held: the lane is free.
            let s = session.lock().await;
            assert!(s.dispatch.is_none());
            assert!(s.engine.normal_lane_claim().is_none());
        } else {
            let expected = if mode == "empty" {
                ReceiptReason::EmptyBook
            } else {
                ReceiptReason::NoMatchingAsk
            };
            assert_eq!(proof.reason, expected, "{status:?}");
            assert_eq!(proof.action_index, Some(1));
            assert!(proof.request_id.is_none());
        }
    }
}

/// An upgraded host may hold its only roster copy in per-session legacy
/// `.lanes/*.json` checkpoints, including bricking `hold`/`pending_write`
/// fields and in-flight execution. Every bot must come back, idle.
#[tokio::test]
async fn legacy_lane_checkpoints_migrate_every_bot_idle() {
    use serde_json::json;
    let directory = std::env::temp_dir().join(format!("roster-migration-{}", Uuid::new_v4()));
    let path = directory.join("sessions.json");
    let lanes = path.with_extension("lanes");
    std::fs::create_dir_all(&lanes).unwrap();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let row = |id: Uuid, label: &str, bot: &str, updated: &str| {
        json!({
            "id": id, "label": label, "bot_id": bot,
            "created_utc": "2026-01-01T00:00:00Z", "last_updated_utc": updated,
            "spacemolt_account_selector": bot, "spacemolt_base_url": "https://game.example",
        })
    };
    let in_flight = |mut v: Value| {
        let held = json!({"request_id": Uuid::new_v4(), "operation": "spacemolt_storage/deposit"});
        v["hold"] = held.clone();
        v["dispatch"] = held;
        v["pending_write"] = json!({"action": "spacemolt_storage/deposit", "payload": {"quantity": 2}});
        v["execution"] = json!({"scheduler": {"claim": {"owner": "x"}, "running": {}, "pending": [{}]},
            "action_run": {"run_id": "stale", "actions": []}, "active_continuation": {"opaque": true}});
        v
    };
    // a: roster file is older than its lane; c: roster file is newer.
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"session_schema_version": 3, "sessions": [
            row(a, "alpha-old", "pilot-a", "2026-01-02T00:00:00Z"),
            row(c, "gamma", "pilot-c", "2026-01-05T00:00:00Z"),
        ]}))
        .unwrap(),
    )
    .unwrap();
    for (id, value) in [
        (a, in_flight(row(a, "alpha", "pilot-a", "2026-01-03T00:00:00Z"))),
        (b, in_flight(row(b, "beta", "pilot-b", "2026-01-03T00:00:00Z"))),
        (c, in_flight(row(c, "gamma-stale", "pilot-c", "2026-01-04T00:00:00Z"))),
    ] {
        std::fs::write(lanes.join(format!("{id}.json")), serde_json::to_vec(&value).unwrap())
            .unwrap();
    }
    std::fs::write(lanes.join(format!("{}.json", Uuid::new_v4())), b"{truncated").unwrap();

    let mut options = PrayerSdkOptions::new(
        Arc::new(crate::SpacemoltClient::default()),
        "http://example.invalid",
    )
    .with_state_directory(&directory);
    options.runtime.session_state_path = path.clone();
    let sdk = PrayerSdk::new(options);
    let service = sdk.service().clone();
    service.validate_journals().unwrap();
    service.clone().restore_persisted_sessions_on_startup().await.unwrap();

    let mut labels = Vec::new();
    for id in [a, b, c] {
        let handle = service.get_session(id).await.unwrap();
        let session = handle.lock().await;
        let lane = session.engine.scheduler_snapshot();
        assert!(session.dispatch.is_none(), "{id}");
        assert!(lane.claim.is_none() && lane.running.is_none() && lane.pending.is_empty());
        assert!(!session.engine.has_unfinished_action_run());
        assert_eq!(session.spacemolt_base_url.as_deref(), Some("https://game.example"));
        labels.push(session.label.clone());
    }
    assert_eq!(labels, ["alpha", "beta", "gamma"]);
    service
        .try_acquire_action_lane(b, prayer_actions::RunId("after-upgrade".into()))
        .await
        .unwrap();

    // The merged roster is now in the roster file alone, without in-flight
    // fields, and the legacy directory is left for rollback.
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let sessions = saved["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 3);
    for row in sessions {
        for field in ["hold", "dispatch", "pending_write", "execution"] {
            assert!(row.get(field).is_none(), "{field}");
        }
    }
    std::fs::remove_dir_all(&lanes).unwrap();
    let mut reloaded = super::super::load_runtime_sessions(&path)
        .unwrap()
        .into_iter()
        .map(|r| r.label)
        .collect::<Vec<_>>();
    reloaded.sort();
    assert_eq!(reloaded, ["alpha", "beta", "gamma"]);
    assert!(!path.with_extension("receipts").exists());
    let _ = std::fs::remove_dir_all(directory);
}
