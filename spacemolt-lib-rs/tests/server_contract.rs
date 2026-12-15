use serde_json::{from_value, json, to_value};
use spacemolt_lib_rs::{
    actions::{find_action, ActionKind},
    commands::{SpacemoltFactionTreatyAmendParams, SpacemoltGetNotificationsParams},
    schema::{
        CatalogDumpItemsItem, DeployClaimBeaconResponse, DepositItemsResponse,
        FactionInfoResponse, MapDataSystem, NotificationMarketUpdate, StorageResponse,
    },
};

#[test]
fn treaty_and_notification_lists_remain_arrays_on_the_wire() {
    let body = json!({
        "treaty_id": "example",
        "add_faction_ids": ["guest"],
        "clauses": [{"type": "text", "text": "Example"}]
    });
    let params: SpacemoltFactionTreatyAmendParams = from_value(body.clone()).unwrap();
    assert_eq!(to_value(params).unwrap(), body);
    let filter = json!({"types":["chat","trade"]});
    let params: SpacemoltGetNotificationsParams = from_value(filter.clone()).unwrap();
    assert_eq!(to_value(params).unwrap(), filter);
    assert!(from_value::<SpacemoltFactionTreatyAmendParams>(
        json!({"treaty_id":"example","clauses":"[]"})
    )
    .is_err());
}

#[test]
fn treaty_writes_and_claim_deployment_are_mutations() {
    for action in [
        "accept", "amend", "cancel", "counter", "declare", "decline", "propose", "revoke",
        "withdraw",
    ] {
        let key = format!("spacemolt_faction/treaty_{action}");
        assert_eq!(find_action(&key).unwrap().kind, ActionKind::Mutation);
    }
    let deploy = find_action("spacemolt_facility/deploy_claim_beacon").unwrap();
    assert_eq!(deploy.kind, ActionKind::Mutation);
    assert_eq!(deploy.details_type, Some("DeployClaimBeaconResponse"));
    let response: DeployClaimBeaconResponse = from_value(json!({
        "poi_id":"port", "beacon":{"id":"example","faction_id":"guest","hull":3,"max_hull":5}
    }))
    .unwrap();
    assert_eq!(response.beacon.hull, 3);
}

#[test]
fn bulk_map_decodes_control_and_police_presence() {
    let system: MapDataSystem = from_value(json!({
        "id":"example","name":"Example","x":1.0,"y":2.0,"online":0,
        "connections":[],"police_level":50,
        "claims":[{"control":20,"faction_color":"#abcdef","faction_id":"guest",
                   "faction_name":"Example","faction_tag":"EX"}]
    }))
    .unwrap();
    assert_eq!(system.police_level, 50);
    assert_eq!(system.claims[0].control, 20);
}

#[test]
fn faction_info_ignores_additive_upstream_fields() {
    let response: FactionInfoResponse = from_value(json!({
        "id": "faction_example",
        "name": "Example Guild",
        "tag": "EXG",
        "description": "Synthetic test faction",
        "charter": "",
        "leader_id": "pilot_1",
        "leader_username": "pilot_one",
        "created_at": "2026-01-01T00:00:00Z",
        "member_count": 2,
        "owned_bases": 1,
        "total_fuel_reserve": 1000,
        "total_fuel_capacity": 5000,
        "primary_color": "#112233",
        "secondary_color": "#445566",
        "is_member": true,
        "is_ally": false,
        "is_enemy": false,
        "at_war": false,
        "treasury": 123456,
        "deny_docking_unpaid_fines": false,
        "recruitment_upkeep": {
            "active_agents": 10,
            "boards_per_day": 0,
            "boards_available": 5,
            "grace_seconds": 86400,
            "recruitment_blocked": false,
            "penalty_percent": 0
        },
        "roles": [{
            "id": "role_1",
            "name": "Officer",
            "priority": 50,
            "permissions": {
                "invite": true,
                "kick": false,
                "manage_bases": false,
                "manage_diplomacy": false,
                "manage_facilities": true,
                "manage_roles": false,
                "manage_treasury": true,
                "officer_room_access": true,
                "promote": false,
                "issue_fines": true
            }
        }],
        "members": [{
            "player_id": "pilot_1",
            "username": "pilot_one",
            "role": "Officer",
            "joined_at": "2026-01-01T00:00:00Z",
            "last_seen": "2026-01-02T00:00:00Z",
            "is_online": true,
            "future_member_field": "ignored"
        }]
    }))
    .unwrap();
    assert_eq!(response.id, "faction_example");
    assert_eq!(response.treasury, Some(123456));
    assert_eq!(response.roles.len(), 1);
    assert_eq!(response.members.len(), 1);
}

/// SpaceMolt adds response fields without notice. Union variants (here a
/// storage mutation, a market push and catalog entries) must ignore them
/// too, while untagged unions still pick the right variant.
#[test]
fn generated_responses_and_union_variants_ignore_additive_fields() {
    let deposit = json!({
        "action": "deposit_items",
        "item_id": "ore",
        "quantity": 2,
        "storage_total": 5,
        "cargo_remaining": 0,
        "cargo_space": 20,
        "future_field": {"nested": true}
    });
    let typed: DepositItemsResponse = from_value(deposit.clone()).unwrap();
    assert_eq!(typed.quantity, 2);
    assert!(matches!(
        from_value::<StorageResponse>(deposit).unwrap(),
        StorageResponse::DepositItemsResponse(_)
    ));

    let push: NotificationMarketUpdate = from_value(json!({
        "base_id": "base_1",
        "tick": 7,
        "future_field": 1,
        "items": [{
            "item_id": "ore",
            "buy_orders": [{"price_each": 5, "quantity": 3, "future_level_field": "x"}],
            "sell_orders": [],
            "future_book_field": []
        }]
    }))
    .unwrap();
    assert_eq!(push.items[0].buy_orders[0].price_each, 5);

    let item = json!({
        "id": "ore", "name": "Ore", "description": "", "category": "ore", "size": 1,
        "base_value": 2, "stackable": true, "tradeable": true, "future_field": 1
    });
    let module = json!({
        "id": "laser", "type_id": "laser", "type": "weapon", "slot": "weapon", "name": "Laser",
        "description": "", "size": 2, "base_value": 10, "cpu_usage": 1, "power_usage": 1,
        "future_field": 1
    });
    assert!(matches!(
        from_value::<CatalogDumpItemsItem>(item).unwrap(),
        CatalogDumpItemsItem::Item(_)
    ));
    assert!(matches!(
        from_value::<CatalogDumpItemsItem>(module).unwrap(),
        CatalogDumpItemsItem::Module(_)
    ));
}
