use super::*;
use serde_json::json;

fn contract(status: &str) -> Value {
    let mut c = json!({
        "base_reward":30,"destination_base_id":"end","failure_debt":9,"id":"order",
        "insurable":true,"listing_expires_at":"2030-02-01T00:00:00Z","max_speed_bonus":0,
        "origin_base_id":"start","package_id":"parcel","policy_status":"none",
        "posted_at":"2030-01-01T00:00:00Z","recipient":{"id":"buyer","kind":"player"},
        "reserved_exposure":0,"reward_escrow":30,"risk_band":"licensed","service_fee":1,
        "service_level":"standard","shipper":{"id":"seller","kind":"faction"},
        "shipping_house_id":"house","speed_bonus_escrow":0,"status":status,"visibility":"public"
    });
    if status != "posted" {
        c["contractor"] = json!({"kind":"player","id":"test"});
    }
    c
}

fn listing() -> Value {
    json!({"action":"list","page":1,"per_page":50,"total":1,"shipments":[{
        "contract":contract("posted"),"deadline_ticks":200,"eligible":true,"target_ticks":100,"recovery_ticks":40
    }]})
}

async fn setup(read: Value, base: &str) -> (PrayerSdk, BotHandle, Uuid, TestSocket) {
    seeded_job_bot(
        "shipping",
        read,
        json!({
            "player":{"id":"test","username":"test"},"ship":{"id":"ship","fuel":50,"max_fuel":50},
            "location":{"system_id":"alpha","poi_id":"dock","docked_at":base}
        }),
    )
    .await
}

fn accept() -> Action {
    Action::AcceptShipment(crate::ShipmentAcceptance {
        shipment_id: "order".into(),
        package_id: "parcel".into(),
        origin_base_id: "start".into(),
        destination_base_id: "end".into(),
        shipper_id: "seller".into(),
        shipper_kind: "faction".into(),
        base_reward: 30,
        failure_debt: 9,
        requires_hazmat: false,
        minimum_deadline_ticks: 150,
    })
}

fn deliver() -> Action {
    Action::DeliverShipment(crate::ShipmentDelivery {
        shipment_id: "order".into(),
        package_id: "parcel".into(),
    })
}

#[tokio::test]
async fn shipment_requires_a_key_isolation_and_exact_fresh_terms() {
    for (path, value) in [
        ("/eligible", json!(false)),
        ("/deadline_ticks", json!(149)),
        ("/warning", json!("changed")),
        ("/contract/failure_debt", json!(10)),
        ("/contract/base_reward", json!(25)),
        ("/contract/reward_escrow", json!(29)),
        ("/contract/requires_hazmat", json!(true)),
        ("/contract/shipper/id", json!("other")),
        ("/contract/status", json!("delivered")),
        ("/contract/destination_base_id", json!("other")),
    ] {
        let mut board = listing();
        let row = &mut board["shipments"][0];
        if let Some((head, key)) = path.rsplit_once('/') {
            row.pointer_mut(head).unwrap()[key] = value;
        }
        let (_sdk, bot, _, server) = setup(board, "start").await;
        assert!(bot.start_actions([accept()]).await.is_err());
        assert!(bot
            .start_keyed_actions([accept(), deliver()], "batch".into())
            .await
            .is_err());
        let run = bot
            .start_keyed_actions([accept()], "key".into())
            .await
            .unwrap();
        assert!(
            matches!(run.wait().await.unwrap(), ActionRunOutcome::Failed { .. }),
            "{path}"
        );
        assert!(server.sent().iter().any(|f| f.action == "list"));
        assert!(!server.sent().iter().any(|f| f.action == "accept"));
    }
    let mut other = contract("in_transit");
    other["contractor"]["id"] = json!("other");
    let (_sdk, bot, _, server) = setup(json!({"action":"get","contract":other}), "end").await;
    let run = bot
        .start_keyed_actions([deliver()], "delivery".into())
        .await
        .unwrap();
    assert!(matches!(
        run.wait().await.unwrap(),
        ActionRunOutcome::Failed { .. }
    ));
    assert!(!server.sent().iter().any(|f| f.action == "deliver"));
}

#[tokio::test]
async fn shipment_recovery_requires_original_typed_receipt_and_never_replays() {
    for (verb, base, action, read, details) in [
        (
            "accept",
            "start",
            accept(),
            listing(),
            json!({"action":"accept","contract":contract("in_transit")}),
        ),
        (
            "deliver",
            "end",
            deliver(),
            json!({"action":"get","contract":contract("in_transit")}),
            json!({"action":"deliver","contract":contract("delivered"),"carrier_payout":29}),
        ),
    ] {
        let (sdk, bot, id, server) = setup(read, base).await;
        let run = bot
            .start_keyed_actions([action.clone()], "key".into())
            .await
            .unwrap();
        let sent = tokio::time::timeout(Duration::from_secs(3), server.wait_for_action(verb))
            .await
            .unwrap_or_else(|_| panic!("missing {verb}: {:?}", server.sent()));
        let record =
            super::super::super::load_runtime_sessions(&sdk.service().options.session_state_path)
                .unwrap()
                .pop()
                .unwrap();
        let frame = RawFrame {
            kind: "action_result".into(),
            request_id: sent.request_id.clone(),
            payload: Some(json!({"command":"shipping","tick":21,"result":{"details":details}})),
        };
        let d = record.dispatch.as_ref().unwrap();
        let actor = crate::BotId::from("test");
        assert_eq!(d.shipment_proof(Some(&actor), &frame), Some(true));
        for (path, value) in [
            ("/command", json!("storage")),
            ("/tick", json!(-1)),
            ("/result/details/action", json!("return")),
            ("/result/details/contract/package_id", json!("wrong")),
            ("/result/details/contract/id", json!("wrong")),
            ("/result/details/contract/contractor/id", json!("wrong")),
            ("/result/details/contract/status", json!("posted")),
        ] {
            let mut bad = frame.clone();
            *bad.payload.as_mut().unwrap().pointer_mut(path).unwrap() = value;
            assert_eq!(d.shipment_proof(Some(&actor), &bad), None, "{path}");
        }
        let mut wrong = d.clone();
        wrong.arguments.as_mut().unwrap()["shipment_id"] = json!("different");
        assert_eq!(wrong.shipment_proof(Some(&actor), &frame), None);
        assert_eq!(
            d.shipment_proof(Some(&crate::BotId::from("other")), &frame),
            None
        );
        for mode in [
            "missing",
            "pending",
            "refused",
            "unavailable",
            "no_tick",
            "wrong_id",
            "extra",
        ] {
            let restart = isolated_sdk();
            if mode != "missing" {
                let mut bad = frame.clone();
                if mode == "pending" {
                    bad.payload.as_mut().unwrap()["result"]["extra"] = json!({"pending":true});
                } else {
                    bad.kind = "action_error".into();
                    bad.payload = Some(
                        json!({"command":"shipping","tick":21,"code":"not_docked","message":"dock required"}),
                    );
                }
                if !matches!(mode, "pending" | "refused") {
                    let mut payload = json!({"command":"shipping","tick":21,"code":"shipment_unavailable","message":"Listing unavailable"});
                    match mode {
                        "no_tick" => payload["tick"] = json!(0),
                        "wrong_id" => bad.request_id = Some("other".into()),
                        "extra" => payload["result"] = json!({}),
                        _ => {}
                    }
                    bad.payload = Some(payload);
                    if mode == "wrong_id" {
                        assert_eq!(d.shipment_proof(Some(&actor), &bad), None);
                        continue;
                    }
                }
                restart
                    .service()
                    .session_store
                    .archive(id, "wire", sent.request_id.as_deref().unwrap(), &bad)
                    .unwrap();
            }
            restart
                .service()
                .restore_persisted_session(record.clone())
                .await
                .unwrap();
            let pilot = restart.bot("test").await.unwrap();
            let handle = pilot.action_run(run.id().clone()).await.unwrap();
            let progress = handle
                .progress(&handle.status().await.unwrap())
                .await
                .unwrap();
            assert!(progress.shipment_details.is_none());
            if mode == "refused" || (mode == "unavailable" && verb == "accept") {
                assert_eq!(progress.reason, crate::ReceiptReason::Refused);
                assert_eq!(progress.native_success, Some(false));
            } else {
                assert_eq!(progress.reason, crate::ReceiptReason::UnknownEffect);
                assert!(matches!(
                    pilot.start_actions([Action::Wait { ticks: 1 }]).await,
                    Err(crate::SdkError::UnresolvedEffect)
                ));
            }
        }
        server.server_send(frame.clone());
        let outcome = tokio::time::timeout(Duration::from_secs(3), run.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(outcome, ActionRunOutcome::Succeeded),
            "{outcome:?}"
        );
        assert_eq!(
            bot.start_keyed_actions([action], "key".into())
                .await
                .unwrap()
                .id(),
            run.id()
        );
        assert!(bot
            .start_keyed_actions([Action::Wait { ticks: 1 }], "key".into())
            .await
            .is_err());
        let cold = isolated_sdk();
        cold.service()
            .session_store
            .archive(id, "wire", sent.request_id.as_deref().unwrap(), &frame)
            .unwrap();
        cold.service()
            .restore_persisted_session(record)
            .await
            .unwrap();
        let restored = cold
            .bot("test")
            .await
            .unwrap()
            .action_run(run.id().clone())
            .await
            .unwrap();
        for handle in [&run, &restored] {
            let status = handle.status().await.unwrap();
            assert!(matches!(
                status,
                RunStatus::Terminal(ActionRunOutcome::Succeeded)
            ));
            let progress = handle.progress(&status).await.unwrap();
            assert_eq!(progress.native_success, Some(true));
            assert_eq!(progress.tick, Some(21));
            assert_eq!(progress.shipment_details.as_ref(), Some(&details));
        }
        assert_eq!(server.sent().iter().filter(|f| f.action == verb).count(), 1);
    }
}
