use serde_json::{from_value, json, to_value};
use spacemolt_lib_rs::{
    actions::{find_action, ActionKind},
    commands::{SpacemoltFactionTreatyAmendParams, SpacemoltGetNotificationsParams},
    schema::{
        CatalogDumpItemsItem, DeployClaimBeaconResponse, DepositItemsResponse,
        FactionInfoResponse, GetChatHistoryResponse, MapDataSystem, NotificationMarketUpdate,
        StorageResponse,
    },
};

#[test]
fn treaty_and_notification_lists_remain_arrays_on_the_wire() {
    let body = json!({ "treaty_id": "example", "add_faction_ids": ["guest"], "clauses": [{"type": "text", "text": "Example"}] });
    assert_eq!(to_value(from_value::<SpacemoltFactionTreatyAmendParams>(body.clone()).unwrap()).unwrap(), body);
    let filter = json!({ "types": ["chat", "trade"] });
    assert_eq!(to_value(from_value::<SpacemoltGetNotificationsParams>(filter.clone()).unwrap()).unwrap(), filter);
    assert!(from_value::<SpacemoltFactionTreatyAmendParams>(json!({"treaty_id":"example","clauses":"[]"})).is_err());
}

#[test]
fn treaty_writes_and_claim_deployment_are_mutations() {
    for action in ["accept", "amend", "cancel", "counter", "declare", "decline", "propose", "revoke", "withdraw"] {
        assert_eq!(find_action(&format!("spacemolt_faction/treaty_{action}")).unwrap().kind, ActionKind::Mutation);
    }
    let deploy = find_action("spacemolt_facility/deploy_claim_beacon").unwrap();
    assert_eq!((deploy.kind, deploy.details_type), (ActionKind::Mutation, Some("DeployClaimBeaconResponse")));
    let response: DeployClaimBeaconResponse = from_value(json!({
        "poi_id":"port", "beacon":{"id":"example","faction_id":"guest","hull":3,"max_hull":5}
    })).unwrap();
    assert_eq!(response.beacon.hull, 3);
}

#[test]
fn bulk_map_decodes_control_and_police_presence() {
    let system: MapDataSystem = from_value(json!({
        "id":"example","name":"Example","x":1.0,"y":2.0,"online":0,"connections":[],"police_level":50,
        "claims":[{"control":20,"faction_color":"#abcdef","faction_id":"guest","faction_name":"Example","faction_tag":"EX"}]
    })).unwrap();
    assert_eq!((system.police_level, system.claims[0].control), (50, 20));
}

#[test]
fn faction_info_ignores_additive_upstream_fields() {
    let r: FactionInfoResponse = from_value(json!({
        "id":"faction_example","name":"Example Guild","tag":"EXG","description":"Synthetic test faction","charter":"",
        "leader_id":"pilot_1","leader_username":"pilot_one","created_at":"2026-01-01T00:00:00Z",
        "member_count":2,"owned_bases":1,"total_fuel_reserve":1000,"total_fuel_capacity":5000,
        "primary_color":"#112233","secondary_color":"#445566","is_member":true,"is_ally":false,"is_enemy":false,
        "at_war":false,"treasury":123456,"deny_docking_unpaid_fines":false,
        "recruitment_upkeep":{"active_agents":10,"boards_per_day":0,"boards_available":5,"grace_seconds":86400,"recruitment_blocked":false,"penalty_percent":0},
        "roles":[{"id":"role_1","name":"Officer","priority":50,"permissions":{"invite":true,"kick":false,"manage_bases":false,"manage_diplomacy":false,"manage_facilities":true,"manage_roles":false,"manage_treasury":true,"officer_room_access":true,"promote":false,"issue_fines":true}}],
        "members":[{"player_id":"pilot_1","username":"pilot_one","role":"Officer","joined_at":"2026-01-01T00:00:00Z","last_seen":"2026-01-02T00:00:00Z","is_online":true,"future_member_field":"ignored"}]
    })).unwrap();
    assert_eq!((r.id.as_str(), r.treasury, r.roles.len(), r.members.len()), ("faction_example", Some(123456), 1, 1));
}

#[test]
fn generated_responses_and_union_variants_ignore_additive_fields() {
    let deposit = json!({"action":"deposit_items","item_id":"ore","quantity":2,"storage_total":5,"cargo_remaining":0,"cargo_space":20,"future_field":{"nested":true}});
    assert_eq!(from_value::<DepositItemsResponse>(deposit.clone()).unwrap().quantity, 2);
    assert!(matches!(from_value::<StorageResponse>(deposit).unwrap(), StorageResponse::DepositItemsResponse(_)));
    let push: NotificationMarketUpdate = from_value(json!({
        "base_id":"base_1","tick":7,"future_field":1,
        "items":[{"item_id":"ore","buy_orders":[{"price_each":5,"quantity":3,"future_level_field":"x"}],"sell_orders":[],"future_book_field":[]}]
    })).unwrap();
    assert_eq!(push.items[0].buy_orders[0].price_each, 5);
    let item = json!({"id":"ore","name":"Ore","description":"","category":"ore","size":1,"base_value":2,"stackable":true,"tradeable":true,"future_field":1});
    let module = json!({"id":"laser","type_id":"laser","type":"weapon","slot":"weapon","name":"Laser","description":"","size":2,"base_value":10,"cpu_usage":1,"power_usage":1,"future_field":1});
    assert!(matches!(from_value::<CatalogDumpItemsItem>(item).unwrap(), CatalogDumpItemsItem::Item(_)));
    assert!(matches!(from_value::<CatalogDumpItemsItem>(module).unwrap(), CatalogDumpItemsItem::Module(_)));
}

#[test]
fn chat_history_decodes_tax_statement_with_null_and_progressive_brackets() {
    let response: GetChatHistoryResponse = serde_json::from_str(
        r#"{
            "channel": "private",
            "total_count": 1,
            "has_more": false,
            "messages": [{
                "id": "msg_tax_1",
                "channel": "private",
                "sender_id": "revenue_service",
                "sender": "Revenue Service",
                "content": "Weekly personal tax statement.",
                "timestamp_utc": "2026-01-08T00:00:00Z",
                "tax_statement": {
                    "period_started_at": "2026-01-01T00:00:00Z",
                    "assessed_at": "2026-01-08T00:00:00Z",
                    "tick": 1000,
                    "preview": false,
                    "inactivity_exempt": false,
                    "income_gross": 12000,
                    "income_by_category": {"market": 12000},
                    "market_purchases": 0,
                    "loss_carryforward_previous": 0,
                    "market_deduction": 0,
                    "loss_carryforward_next": 0,
                    "taxable_income": 12000,
                    "property_value": 50000,
                    "ships": [{"ship_id": "ship_1", "value": 50000}],
                    "income": [
                        {
                            "empire": "alpha",
                            "rate_bps": 500,
                            "gross": 600,
                            "credit": 0,
                            "owed": 600,
                            "paid": 600,
                            "unpaid": 0,
                            "brackets": null
                        },
                        {
                            "empire": "beta",
                            "rate_bps": 750,
                            "gross": 900,
                            "credit": 600,
                            "owed": 300,
                            "paid": 300,
                            "unpaid": 0,
                            "brackets": [{
                                "lower_bound": 0,
                                "upper_bound": 10000,
                                "rate_bps": 500,
                                "income_in_bracket": 10000,
                                "tax_from_bracket": 500
                            }]
                        }
                    ],
                    "property": [
                        {
                            "empire": "alpha",
                            "rate_bps": 100,
                            "owed": 500,
                            "paid": 500,
                            "unpaid": 0,
                            "brackets": null
                        },
                        {
                            "empire": "gamma",
                            "rate_bps": 100,
                            "owed": 200,
                            "paid": 200,
                            "unpaid": 0
                        }
                    ],
                    "paid_from_prepaid": 0,
                    "paid_from_wallet": 1600,
                    "refund": 0,
                    "total_owed": 1600,
                    "total_paid": 1600,
                    "total_unpaid": 0
                }
            }]
        }"#,
    )
    .unwrap();
    let statement = response.messages[0].tax_statement.as_ref().unwrap();
    assert!(statement.income[0].brackets.is_none());
    assert_eq!(statement.income[1].brackets.as_ref().unwrap().len(), 1);
    assert!(statement.property[0].brackets.is_none());
    assert!(statement.property[1].brackets.is_none());
}
