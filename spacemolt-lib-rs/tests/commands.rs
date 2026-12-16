mod mock_socket;

use serde_json::json;
use spacemolt_lib_rs::account::{Account, AccountOptions};
use spacemolt_lib_rs::commands::{
    CommandFuture, MarketDepthItem, MarketListingItem, OrderLevel, SpacemoltFacilityJobListParams,
    SpacemoltJumpParams, TypedQueryResult, ViewMarketResponse,
};
use spacemolt_lib_rs::schema::{
    FactionQueryIntelResponse, IntelEntry, IntelPoi, IntelResource, JumpCommandResponse, Position,
};

#[tokio::test]
async fn commands_facade_dispatches_a_query_with_the_right_tool_and_action() {
    let (account, socket) = mock_socket::connected().await;
    let pending = account.commands().spacemolt().get_status();
    socket.reply_structured(json!({ "credits": 5000 }));
    assert_eq!(pending.await.expect("query").structured_content.expect("state").credits, Some(5000));
    let last = socket.sent().pop().expect("sent");
    assert_eq!((last.tool.as_str(), last.action.as_str()), ("spacemolt", "get_status"));
}

#[tokio::test]
async fn commands_facade_dispatches_a_mutation_and_forwards_typed_params() {
    let (account, socket) = mock_socket::connected().await;
    let pending = account.commands().spacemolt().jump(SpacemoltJumpParams { id: "sol".into() });
    let id = socket.last_request_id();
    socket.reply_mutation(&id, "jump", 9, json!({
        "location": { "system_id": "sol" },
        "details": { "action": "jumped", "from_system": "alpha", "system": "Sol", "system_id": "sol", "navigation_xp": 5 }
    }));
    let res = pending.await.expect("mutation");
    assert_eq!((res.tick, &res.delta["location"]["system_id"]), (9, &json!("sol")));
    let JumpCommandResponse::JumpResponse(details) = res.details.expect("jump details") else { panic!("expected direct jump response"); };
    assert_eq!((details.system_id.as_str(), details.navigation_xp), ("sol", 5));
    assert_eq!(socket.sent().last().expect("sent").payload, Some(json!({ "id": "sol" })));
}

#[test]
fn commands_facade_is_grouped_by_tool() {
    let account = Account::new(AccountOptions::default());
    let commands = account.commands();
    let (_market, _spacemolt) = (commands.spacemolt_market(), commands.spacemolt());
}

#[test]
fn original_market_listing_keeps_vector_sides() {
    let _q = |a: &Account| -> CommandFuture<TypedQueryResult<ViewMarketResponse>> { a.commands().spacemolt_market().view_market(None) };
    let _c = |item: MarketListingItem| -> (Vec<OrderLevel>, Vec<OrderLevel>) { (item.buy_orders, item.sell_orders) };
}

#[test]
fn depth_distinguishes_missing_and_empty_sides_in_both_directions() {
    for side in ["buy_orders", "sell_orders"] {
        let mut data = json!({
            "item_id":"sample","item_name":"Sample","category":"test","best_buy":0,"best_buy_qty":0,
            "buy_price":0,"buy_quantity":0,"best_sell":0,"best_sell_qty":0,"sell_price":0,"sell_quantity":0
        });
        data[side] = json!([]);
        let item: MarketDepthItem = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(item.buy_orders, (side == "buy_orders").then(Vec::new));
        assert_eq!(item.sell_orders, (side == "sell_orders").then(Vec::new));
        assert_eq!(serde_json::to_value(item).unwrap(), data);
    }
}

#[tokio::test]
async fn original_intel_literals_and_query_signature_still_compile() {
    let resource = IntelResource { resource_id: "ore".into(), richness: 1, remaining: 0, depletion_percent: None, max_remaining: None, remaining_display: None };
    let poi = IntelPoi {
        deep_core: None, hazard: None, mines: vec![], mines_read_at_tick: None, read_at_tick: None,
        base_id: None, base_name: None, class: None, description: None, id: "belt".into(), name: "Belt".into(),
        position: Position { x: 0., y: 0. }, resources: vec![resource], type_: "asteroid_belt".into(),
    };
    let entry = IntelEntry {
        auto_synced: None, connections: vec![], description: None, empire: None, name: "System".into(),
        pois: vec![poi], police_level: 1, submitted_at_tick: 1, submitted_by: "p".into(), submitter_name: "Pilot".into(), system_id: "a".into(),
    };
    let response = FactionQueryIntelResponse {
        count: 1, current_tick: 1, entries: vec![entry], intel_level: 1, limit: None,
        live_systems: vec![], message: String::new(), offset: None, total: 1,
    };
    let (account, _socket) = mock_socket::connected().await;
    let _query: CommandFuture<TypedQueryResult<FactionQueryIntelResponse>> = account.commands().spacemolt_intel().query_intel(None);
    assert_eq!(response.entries[0].pois[0].resources[0].remaining, 0);
}

#[tokio::test]
async fn facility_queue_only_normalizes_confirmed_empty_lists() {
    let (account, socket) = mock_socket::connected().await;
    for (facility, count, jobs, empty) in [
        ("factory", 0, json!([]), true), ("factory", 0, json!(null), true),
        ("other", 0, json!(null), false), ("factory", 1, json!(null), false), ("factory", 0, json!("unknown"), false),
    ] {
        let pending = account.commands().spacemolt_facility().job_list(SpacemoltFacilityJobListParams { facility_id: "factory".into() });
        socket.reply_structured(json!({"action":"job_list","facility_id":facility,"venue":"station","total_jobs":count,"jobs":jobs}));
        let result = pending.await;
        if empty { assert!(result.unwrap().into_typed().unwrap().jobs.is_empty()); } else { assert!(result.is_err()); }
    }
}
