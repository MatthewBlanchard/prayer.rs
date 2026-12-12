use super::*;
use crate::{
    Action, ActionRunOutcome, BotHandle, PrayerSdk, PrayerSdkOptions, RunStatus, ScriptRunOutcome,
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
    let sdk = isolated_sdk();
    let id = sdk.service().create_session();
    let (account, socket) = seeded_test_account_with_socket(
        None,
        serde_json::json!({
            "player":{"id":"test","username":"test"},
            "ship":{"id":"ship","fuel":100,"max_fuel":100},
            "location":{"system_id":"alpha","poi_id":"poi_home"}
        }),
    )
    .await;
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
                if request.action == "job_add" {
                    if kind == "hold" {
                        continue;
                    }
                    server.server_send(RawFrame {
                        kind: kind.into(),
                        request_id: request.request_id,
                        payload: Some(payload.clone()),
                    });
                    continue;
                }
                let response = match request.action.as_str() {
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
    let invalid = |field: &str, value: serde_json::Value| {
        let mut frame = success.clone();
        frame["result"]["details"][field] = value;
        ("action_result", frame, Some("Unconfirmed"))
    };
    for (kind, payload, expected_error) in [
        (
            "error",
            json!({"code":"rate_limited","message":"Too many requests. Retry in 0 seconds."}),
            Some("rate_limited"),
        ),
        invalid("facility_id", json!("other")),
        invalid("recipe", json!("other")),
        invalid("runs", json!(2)),
        invalid("mode", json!("recycle")),
        invalid("kind", json!("queue")),
        invalid("action", json!("recycle")),
        invalid("job_id", json!(" ")),
        ("action_result", success.clone(), None),
        (
            "action_result",
            json!({"command":"job_add","tick":10,"result":{}}),
            Some("Unconfirmed"),
        ),
        (
            "action_error",
            json!({"command":"job_add","tick":10,"code":"no_service","message":"Unavailable"}),
            Some("no_service: Unavailable"),
        ),
    ] {
        let (sdk, bot, _, socket) = bot_with_job_response(kind, payload).await;
        let action = Action::FacilityJobAdd(crate::FacilityJobAddRequest {
            facility_id: "f".into(),
            recipe_id: "r".into(),
            source: Some("faction:inputs".into()),
            deliver_to: Some("storage".into()),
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
        match (outcome, expected_error) {
            (ActionRunOutcome::Queued { receipt: actual }, None) => {
                assert_eq!(json!(actual), receipt);
                let record =
                    super::super::load_runtime_sessions(&sdk.service().options.session_state_path)
                        .unwrap()
                        .pop()
                        .unwrap();
                let restored = isolated_sdk();
                restored
                    .service()
                    .restore_persisted_session(record)
                    .await
                    .unwrap();
                let restored_bot = restored.bot("test").await.unwrap();
                let restored_run = restored_bot.action_run(run.id().clone()).await.unwrap();
                assert_eq!(
                    restored_run.status().await.unwrap(),
                    RunStatus::Terminal(ActionRunOutcome::Queued { receipt: actual })
                );
                assert!(restored_bot.queue().await.unwrap().owner.is_none());
            }
            (ActionRunOutcome::Failed { message, .. }, Some(error)) => {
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
            "direction":"forward","source":"faction:inputs","deliver_to":"storage"}))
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
    // Read the last actual checkpoint while the upstream reply is outstanding.
    let record = super::super::load_runtime_sessions(&sdk.service().options.session_state_path)
        .unwrap()
        .pop()
        .unwrap();
    let action = record
        .execution
        .as_ref()
        .unwrap()
        .action_run
        .as_ref()
        .unwrap();
    assert_eq!(
        action.facility_dispatch,
        Some(prayer_runtime::execution::FacilityDispatch::Started)
    );
    assert!(action.outcome.is_none());
    // Free the transport slot so the original pending request cannot mask replay.
    socket.server_send(RawFrame {
        kind: "error".into(),
        request_id: request.request_id,
        payload: Some(serde_json::json!({"code":"no_service","message":"Unavailable"})),
    });
    run.wait().await.unwrap();
    let session = sdk.service().get_session(id).await.unwrap();
    let account = session.lock().await.spacemolt_account.clone();
    let restored = isolated_sdk();
    let service = restored.service();
    let resume = service.restore_persisted_session(record).await.unwrap();
    service
        .get_session(id)
        .await
        .unwrap()
        .lock()
        .await
        .spacemolt_account = account;
    if let Some(id) = resume {
        tokio::time::timeout(
            Duration::from_secs(2),
            service.execute_registered_script_run(id, "test restore", true),
        )
        .await
        .unwrap()
        .unwrap();
    }
    let restored_bot = restored.bot("test").await.unwrap();
    let restored_run = restored_bot.action_run(run.id().clone()).await.unwrap();
    assert!(matches!(restored_run.status().await.unwrap(),
        RunStatus::Terminal(ActionRunOutcome::Failed { message, .. }) if message.contains("Unconfirmed")));
    assert!(restored_bot.queue().await.unwrap().owner.is_none());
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
async fn facility_job_add_reservation_precedes_scheduling_and_recovers_an_empty_claim() {
    let (sdk, bot, _, socket) = script_bot().await;
    let path = &sdk.service().options.session_state_path;
    let result = bot.start_actions_with_reservation([facility_action()], |run_id| async move {
        let record = super::super::load_runtime_sessions(path).unwrap().pop().unwrap();
        let restored = isolated_sdk();
        assert!(restored.service().restore_persisted_session(record).await.unwrap().is_none());
        let restored_bot = restored.bot("test").await.unwrap();
        let run = restored_bot.action_run(run_id).await.unwrap();
        assert!(matches!(run.status().await.unwrap(),
            RunStatus::Terminal(ActionRunOutcome::Failed { message, .. }) if message.contains("before scheduling")));
        assert!(restored_bot.queue().await.unwrap().owner.is_none());
        Err(crate::SdkError::InvalidRuntimeState("reservation failed".into()))
    }).await;
    assert!(result.is_err());
    assert!(bot.queue().await.unwrap().owner.is_none());
    assert!(!socket.sent().iter().any(|r| r.action == "job_add"));
}

#[tokio::test]
async fn facility_job_add_checkpoint_failure_releases_lane_without_sending() {
    let (sdk, bot, _, socket) = script_bot().await;
    std::fs::create_dir_all(
        sdk.service()
            .options
            .session_state_path
            .with_extension("tmp"),
    )
    .unwrap();
    let run = bot.start_actions([facility_action()]).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(3), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, ActionRunOutcome::Failed { message, .. }
        if message.contains("checkpoint failed")));
    assert!(bot.queue().await.unwrap().owner.is_none());
    assert!(!socket.sent().iter().any(|r| r.action == "job_add"));
}

async fn check_script(source: &str, after_action: bool) {
    let (sdk, bot, id, socket) = script_bot().await;
    let previous = if after_action {
        let action = bot
            .start_actions([Action::Wait { ticks: 0 }])
            .await
            .unwrap();
        assert!(matches!(
            action.wait().await.unwrap(),
            ActionRunOutcome::Succeeded
        ));
        // A typed receipt can be visible before its runner unregisters.
        tokio::time::timeout(Duration::from_secs(2), async {
            while sdk.service().script_run_info(id).await.is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("typed runner did not exit");
        Some(action)
    } else {
        None
    };
    let run = bot.start_script(source).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(outcome, ScriptRunOutcome::Success { .. }),
        "{outcome:?} {:?}",
        socket.sent()
    );
    let names: Vec<_> = socket
        .sent()
        .into_iter()
        .filter(|frame| frame.action == "rename_ship")
        .map(|frame| frame.payload.unwrap()["name"].clone())
        .collect();
    assert_eq!(names, ["First", "Second"]);
    if let Some(previous) = previous {
        assert!(matches!(
            previous.status().await.unwrap(),
            RunStatus::Terminal(ActionRunOutcome::Succeeded)
        ));
    }
    assert!(bot.queue().await.unwrap().owner.is_none());
    let next = bot
        .start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap();
    assert!(matches!(
        next.wait().await.unwrap(),
        ActionRunOutcome::Succeeded
    ));
    let attached = bot.script_run(run.id().clone()).await.unwrap();
    assert_eq!(attached.prayerlang(), run.prayerlang());
    assert!(matches!(
        attached.status().await.unwrap(),
        RunStatus::Terminal(ScriptRunOutcome::Success { .. })
    ));
}

#[tokio::test]
async fn single_line_after_action() {
    check_script("rename_ship First; rename_ship Second;", true).await;
}

#[tokio::test]
async fn multiline_after_action() {
    check_script("rename_ship First;\nrename_ship Second;", true).await;
}

#[tokio::test]
async fn fresh_script() {
    check_script("rename_ship First; rename_ship Second;", false).await;
}

#[tokio::test]
async fn competing_starts_cannot_replace_an_admitted_script() {
    let (sdk, bot, id, socket) = script_bot().await;
    let session = sdk.service().get_session(id).await.unwrap();
    let refresh = session.lock().await.state_refresh_lock.clone();
    let block = refresh.lock().await;
    // Queue both callers behind the same session lock. The winner cannot
    // execute even its first step until the refresh barrier opens.
    let held = session.lock().await;
    let first = bot.start_script("rename_ship First;");
    let second = bot.start_script("rename_ship Second;");
    let (first, second, ()) = tokio::join!(biased; first, second, async { drop(held) });
    let run = first.unwrap();
    assert!(matches!(second, Err(crate::SdkError::BadRequest(_))));
    let queue = bot.queue().await.unwrap();
    assert!(!queue.running_action && queue.pending_actions == 0);
    assert!(matches!(run.status().await.unwrap(), RunStatus::Running));
    assert!(matches!(
        run.wait_with(crate::WaitOptions::default().with_timeout(Duration::from_millis(1)))
            .await,
        Err(crate::SdkError::WaitTimedOut { .. })
    ));
    assert!(socket.sent().is_empty());
    drop(block);
    assert!(matches!(
        run.wait().await.unwrap(),
        ScriptRunOutcome::Success { .. }
    ));
    assert_eq!(
        socket.wait_for_action("rename_ship").await.payload.unwrap()["name"],
        "First"
    );
}

#[tokio::test]
async fn override_wait_and_empty_queue_between_commands_are_not_terminal() {
    let (sdk, bot, id, _) = script_bot().await;
    let service = sdk.service();
    service
        .set_script(id, "refuel; go alpha;".into())
        .await
        .unwrap();
    let guard = service.begin_script_run(id, "test").await.unwrap();
    let run_id = bot
        .script_execution()
        .await
        .unwrap()
        .unwrap()
        .run_id
        .unwrap();
    let run = bot.script_run(run_id).await.unwrap();
    bot.execute_action_override(
        [Action::Wait { ticks: 1 }],
        crate::OverrideOptions {
            return_to_origin: false,
        },
    )
    .await
    .unwrap();
    assert!(service.execute_step(id).await.unwrap().paused);
    assert!(matches!(run.status().await.unwrap(), RunStatus::Running));
    let resumed = service.execute_step(id).await.unwrap();
    assert_eq!(resumed.result_message.as_deref(), Some("Waited 1 tick(s)."));
    assert!(matches!(run.status().await.unwrap(), RunStatus::Running));
    let first = service.execute_step(id).await.unwrap();
    assert_eq!(first.command_action.as_deref(), Some("refuel"));
    let queue = bot.queue().await.unwrap();
    assert!(!queue.running_action && queue.pending_actions == 0 && !queue.interrupt_active);
    assert!(matches!(run.status().await.unwrap(), RunStatus::Running));
    let response = service
        .execute_script_run_after_begin(id, true, guard)
        .await
        .unwrap();
    assert_eq!(response.steps_executed, 1);
    assert!(matches!(
        run.wait().await.unwrap(),
        ScriptRunOutcome::Success { .. }
    ));
    assert!(bot.queue().await.unwrap().owner.is_none());
}

#[tokio::test]
async fn invalid_input_and_runner_errors_leave_the_lane_available() {
    let (sdk, bot, id, socket) = script_bot().await;
    for source in ["  ", "refuel; unknown_command;", "wait 1;"] {
        let Err(error) = bot.start_script(source).await else {
            panic!("accepted {source:?}")
        };
        assert!(error.to_string().contains("dsl parse error"), "{error}");
        assert!(bot.queue().await.unwrap().owner.is_none());
        assert!(sdk.service().script_run_info(id).await.is_none());
    }
    assert!(socket.sent().is_empty());
    let failed = bot
        .start_script("go missing_destination; rename_ship Unreachable;")
        .await
        .unwrap();
    assert!(matches!(
        failed.wait().await.unwrap(),
        ScriptRunOutcome::Error {
            kind: crate::ScriptErrorKind::Runtime,
            ..
        }
    ));
    assert!(!socket
        .sent()
        .iter()
        .any(|frame| frame.action == "rename_ship"));
    assert!(bot.queue().await.unwrap().owner.is_none());
    sdk.service()
        .get_session(id)
        .await
        .unwrap()
        .lock()
        .await
        .spacemolt_account = None;
    let run = bot.start_script("refuel;").await.unwrap();
    assert!(
        matches!(run.wait().await.unwrap(), ScriptRunOutcome::Error {
        kind: crate::ScriptErrorKind::Internal, message
    } if message.contains("not connected"))
    );
    assert!(bot.queue().await.unwrap().owner.is_none());
}

#[tokio::test]
async fn late_finalization_cannot_stop_a_replacement() {
    let (sdk, bot, id, _) = script_bot().await;
    let service = sdk.service();
    service.set_script(id, "refuel;".into()).await.unwrap();
    let guard = service.begin_script_run(id, "test").await.unwrap();
    let old = bot.script_execution().await.unwrap().unwrap();
    let run = bot.script_run(old.run_id.clone().unwrap()).await.unwrap();
    service
        .halt(id, Some("operator stop".into()))
        .await
        .unwrap();
    service
        .execute_script_run_after_begin(id, true, guard)
        .await
        .unwrap();
    assert!(
        matches!(run.wait().await.unwrap(), ScriptRunOutcome::Error {
        kind: crate::ScriptErrorKind::UserHalt, message
    } if message == "operator stop")
    );

    service.set_script(id, "go alpha;".into()).await.unwrap();
    let replacement = service.begin_script_run(id, "test").await.unwrap();
    let session = service.get_session(id).await.unwrap();
    let mut session = session.lock().await;
    let claim = session.engine.normal_lane_claim().unwrap();
    session
        .finish_execution(
            old.id,
            crate::ScriptOutcomeDto::Success { message: None },
            true,
        )
        .unwrap();
    session
        .engine
        .fail_script(old.run_id.as_ref().unwrap(), "late failure")
        .unwrap();
    assert_eq!(session.engine.normal_lane_claim().unwrap(), claim);
    drop(session);
    assert!(matches!(
        run.status().await,
        Err(crate::SdkError::RunNotFound { .. })
    ));
    let current = bot.script_execution().await.unwrap().unwrap();
    let new_run = bot.script_run(current.run_id.unwrap()).await.unwrap();
    assert!(matches!(
        new_run.status().await.unwrap(),
        RunStatus::Running
    ));
    service
        .execute_script_run_after_begin(id, true, replacement)
        .await
        .unwrap();
    assert!(matches!(
        new_run.wait().await.unwrap(),
        ScriptRunOutcome::Success { .. }
    ));
}

async fn check_restored_script(disconnect: bool) {
    let (sdk, bot, id, socket) = script_bot().await;
    let session = sdk.service().get_session(id).await.unwrap();
    let account = session.lock().await.spacemolt_account.clone();
    if disconnect {
        session.lock().await.spacemolt_account = None;
    }
    let run = bot.start_script("rename_ship Once;").await.unwrap();
    let execution_id = bot.script_execution().await.unwrap().unwrap().id;
    let outcome = run.wait().await.unwrap();
    if disconnect {
        assert!(matches!(&outcome, ScriptRunOutcome::Error {
            kind: crate::ScriptErrorKind::Internal, message
        } if message.contains("not connected")));
    } else {
        assert!(matches!(outcome, ScriptRunOutcome::Success { .. }));
    }
    // Read the actual file immediately, without a shutdown or manual flush.
    let record = super::super::load_runtime_sessions(&sdk.service().options.session_state_path)
        .unwrap()
        .pop()
        .unwrap();
    let restored = isolated_sdk();
    let service = restored.service();
    let resume = service.restore_persisted_session(record).await.unwrap();
    let session = service.get_session(id).await.unwrap();
    session.lock().await.spacemolt_account = account;
    if let Some(id) = resume {
        service
            .execute_registered_script_run(id, "test restore", true)
            .await
            .unwrap();
    }
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "rename_ship")
            .count(),
        usize::from(!disconnect)
    );
    assert!(resume.is_none());
    let bot = restored.bot("test").await.unwrap();
    assert_eq!(
        bot.script_execution().await.unwrap().unwrap().id,
        execution_id
    );
    let attached = bot.script_run(run.id().clone()).await.unwrap();
    let RunStatus::Terminal(saved) = attached.status().await.unwrap() else {
        panic!("restored a running receipt")
    };
    assert_eq!(
        serde_json::to_value(saved).unwrap(),
        serde_json::to_value(outcome).unwrap()
    );
    assert!(bot.queue().await.unwrap().owner.is_none());
    let next = bot
        .start_actions([Action::Wait { ticks: 0 }])
        .await
        .unwrap();
    assert!(matches!(
        next.wait().await.unwrap(),
        ActionRunOutcome::Succeeded
    ));
}

#[tokio::test]
async fn success_is_terminal_on_restore() {
    check_restored_script(false).await;
}

#[tokio::test]
async fn disconnected_failure_does_not_replay_on_reconnect() {
    check_restored_script(true).await;
}

#[tokio::test]
async fn halting_typed_work_preserves_the_script_receipt() {
    let (sdk, bot, id, _) = script_bot().await;
    let run = bot.start_script("rename_ship Once;").await.unwrap();
    assert!(matches!(
        run.wait().await.unwrap(),
        ScriptRunOutcome::Success { .. }
    ));
    let before = bot.script_execution().await.unwrap();
    let session = sdk.service().get_session(id).await.unwrap();
    let refresh = session.lock().await.state_refresh_lock.clone();
    let block = refresh.lock().await;
    let _typed = bot
        .start_actions([Action::Wait { ticks: 1 }])
        .await
        .unwrap();
    bot.halt(Some("stop typed work".into())).await.unwrap();
    drop(block);
    let saved = super::super::load_runtime_sessions(&sdk.service().options.session_state_path)
        .unwrap()
        .pop()
        .unwrap();
    let expected = serde_json::to_value(before).unwrap();
    assert_eq!(
        serde_json::to_value(saved.script_execution).unwrap(),
        expected
    );
    assert_eq!(
        serde_json::to_value(bot.script_execution().await.unwrap()).unwrap(),
        expected
    );
}

#[tokio::test]
async fn guard_exit_checkpoints_before_terminal_poll() {
    let (sdk, bot, id, socket) = script_bot().await;
    let service = sdk.service();
    service
        .set_script(id, "rename_ship Never;".into())
        .await
        .unwrap();
    let guard = service.begin_script_run(id, "test").await.unwrap();
    let execution = bot.script_execution().await.unwrap().unwrap();
    let run = bot.script_run(execution.run_id.unwrap()).await.unwrap();
    let writer = service.session_store.writer.lock().await;
    drop(guard);
    assert!(matches!(run.status().await.unwrap(), RunStatus::Running));
    drop(writer);
    assert!(matches!(
        run.wait_with(crate::WaitOptions::default().with_timeout(Duration::from_secs(2)))
            .await
            .unwrap(),
        ScriptRunOutcome::Error {
            kind: crate::ScriptErrorKind::RunnerExited,
            ..
        }
    ));
    let record = super::super::load_runtime_sessions(&service.options.session_state_path)
        .unwrap()
        .pop()
        .unwrap();
    let restored = isolated_sdk();
    assert!(restored
        .service()
        .restore_persisted_session(record)
        .await
        .unwrap()
        .is_none());
    let bot = restored.bot("test").await.unwrap();
    assert_eq!(
        bot.script_execution().await.unwrap().unwrap().id,
        execution.id
    );
    assert!(matches!(
        bot.script_run(run.id().clone())
            .await
            .unwrap()
            .status()
            .await
            .unwrap(),
        RunStatus::Terminal(ScriptRunOutcome::Error {
            kind: crate::ScriptErrorKind::RunnerExited,
            ..
        })
    ));
    assert!(bot.queue().await.unwrap().owner.is_none());
    assert!(socket.sent().is_empty());
}

#[tokio::test]
async fn delayed_guard_exit_preserves_replacement_on_the_same_claim() {
    let (sdk, bot, id, socket) = script_bot().await;
    let service = sdk.service();
    service
        .set_script(id, "rename_ship Once;".into())
        .await
        .unwrap();
    let old = service.begin_script_run(id, "test").await.unwrap();
    let first = bot.script_execution().await.unwrap().unwrap();
    let writer = service.session_store.writer.lock().await;
    drop(old);
    let replacement = service.begin_script_run(id, "test").await.unwrap();
    let current = bot.script_execution().await.unwrap().unwrap();
    assert_ne!(first.id, current.id);
    assert_eq!(first.run_id, current.run_id);
    drop(writer);
    service
        .execute_script_run_after_begin(id, true, replacement)
        .await
        .unwrap();
    let record = super::super::load_runtime_sessions(&service.options.session_state_path)
        .unwrap()
        .pop()
        .unwrap();
    let saved = record.script_execution.unwrap();
    assert_eq!(saved.id, current.id);
    assert!(matches!(
        saved.state,
        crate::ScriptExecutionStateDto::Stopped {
            outcome: crate::ScriptOutcomeDto::Success { .. },
            ..
        }
    ));
    assert_eq!(
        socket
            .sent()
            .iter()
            .filter(|f| f.action == "rename_ship")
            .count(),
        1
    );
}
