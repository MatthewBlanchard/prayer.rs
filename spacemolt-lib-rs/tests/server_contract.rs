use serde_json::{from_value, json, to_value};
use spacemolt_lib_rs::{
    actions::{find_action, ActionKind},
    commands::{SpacemoltFactionTreatyAmendParams, SpacemoltGetNotificationsParams},
    schema::{DeployClaimBeaconResponse, MapDataSystem},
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
