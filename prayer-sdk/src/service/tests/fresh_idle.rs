use super::*;
use crate::FreshError;
use serde_json::json;
fn sample() -> Value {
    serde_json::from_str(include_str!("idle-status.json")).unwrap()
}
async fn setup() -> (Arc<RuntimeService>, Uuid, TestSocket) {
    let s = Arc::new(RuntimeService::new());
    let id = s.create_session();
    let mut seed = sample();
    seed["tick"] = json!(10);
    let (account, socket) = seeded_test_account_with_socket(Some("pilot".into()), seed).await;
    {
        let slot = s.get_session(id).await.unwrap();
        let mut session = slot.lock().await;
        let bot = crate::spacemolt_projection::project_account_state(&account.state()).bot;
        session.bot_id = Some(crate::BotId::from("pilot"));
        session.spacemolt_account = Some(account);
        super::super::knowledge::apply_live_state(&mut session, bot, &s.knowledge_state.snapshot());
    }
    (s, id, socket)
}
async fn answer(socket: &TestSocket, reply: Value) {
    let request = socket.wait_for_action("get_status").await;
    socket.server_send(RawFrame {
        kind: "result".into(),
        request_id: request.request_id,
        payload: Some(json!({"result":"ok","structuredContent":reply})),
    });
}
#[tokio::test]
async fn fresh_idle_merges_waiters_and_publishes_exact_version() {
    let (s, id, socket) = setup().await;
    let mut value = sample();
    value["ship"]["fuel"] = 12.into();
    value["player"]["credits"] = 77.into();
    let (a, b, ()) = tokio::join!(
        s.fresh_idle(id, "pilot"),
        s.fresh_idle(id, "pilot"),
        answer(&socket, value)
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(a.state_version, b.state_version);
    let snapshot = s.state_snapshot().await;
    let pilot = &snapshot.fleet.bots[&prayer_state::BotId::from("pilot")];
    assert_eq!(pilot.version, a.state_version);
    assert_eq!(pilot.observed_at, Some(a.observed_at));
    assert_eq!(pilot.state.fuel, 12);
    assert_eq!(pilot.state.player.credits, Some(77));
    assert_eq!(
        pilot.projection.sections["cargo"].observed_at,
        pilot.observed_at
    );
    assert_eq!(
        s.fresh_idle(id, "pilot").await.unwrap_err(),
        FreshError::Throttled
    );
    assert_eq!(socket.sent().len(), 1);
}
#[tokio::test]
async fn fresh_idle_rejects_hold_without_wire() {
    let (s, id, socket) = setup().await;
    let session = s.get_session(id).await.unwrap();
    session.lock().await.pending_write = Some(json!({}));
    assert_eq!(
        s.fresh_idle(id, "pilot").await.unwrap_err(),
        FreshError::Conflict
    );
    assert!(socket.sent().is_empty());
}
#[tokio::test]
async fn fresh_idle_rejects_races_and_incomplete_status_without_stamp() {
    for case in [
        "pilot",
        "ship",
        "queue",
        "movement",
        "missing",
        "hold",
        "delta",
        "replacement",
        "version",
        "wrong_balance",
        "malformed_tick",
        "expired_tick",
    ] {
        let (s, id, socket) = setup().await;
        let session = s.get_session(id).await.unwrap();
        let before = s.bot_snapshot(id).await.unwrap();
        let a = session.lock().await.spacemolt_account.clone().unwrap();
        let initial = a.state();
        let inject = async {
            socket.wait_for_action("get_status").await;
            let mut v = sample();
            v["ship"]["fuel"] = 2.into();
            match case {
                "pilot" => v["player"]["id"] = "x".into(),
                "ship" => v["ship"]["id"] = "x".into(),
                "queue" => v["queue"]["has_pending"] = true.into(),
                "movement" => v["location"]["in_transit"] = true.into(),
                "missing" => {
                    v.as_object_mut().unwrap().remove("cargo");
                }
                "version" => session.lock().await.touch_state(),
                "wrong_balance" => v["credits"] = json!(99),
                "malformed_tick" => v["tick"] = json!("late"),
                "expired_tick" => v["tick"] = json!(3),
                "hold" => session.lock().await.pending_write = Some(json!({})),
                "replacement" => {
                    session.lock().await.spacemolt_account =
                        Some(seeded_test_account(sample()).await)
                }
                _ => socket.server_send(RawFrame {
                    kind: "action_result".into(),
                    request_id: None,
                    payload: Some(
                        json!({"command":"travel","result":{"ship":{"fuel":37,"id":"ship"}}}),
                    ),
                }),
            }
            answer(&socket, v).await;
        };
        let (result, ()) = tokio::join!(s.fresh_idle(id, "pilot"), inject);
        assert!(result.is_err(), "{case}");
        let after = s.bot_snapshot(id).await.unwrap();
        assert_eq!(before.observed_at, after.observed_at);
        assert_eq!(before.version + u64::from(case == "version"), after.version);
        if case == "delta" {
            assert_eq!(a.state().ship().unwrap().unwrap().fuel, Some(37));
        } else {
            assert_eq!(initial, a.state(), "{case}");
        }
    }
}
#[tokio::test]
async fn fresh_idle_timeout_throttles_even_after_late_reply() {
    let (s, id, socket) = setup().await;
    let before = s.bot_snapshot(id).await.unwrap();
    assert!(s.fresh_idle(id, "pilot").await.is_err());
    answer(&socket, sample()).await;
    assert_eq!(
        s.fresh_idle(id, "pilot").await.unwrap_err(),
        FreshError::Throttled
    );
    assert_eq!(s.bot_snapshot(id).await.unwrap().version, before.version);
    assert_eq!(socket.sent().len(), 1);
}
